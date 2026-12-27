//! From a file to its output.

use std::path::Path;
use std::process::Command;
use std::rc::Rc;

use serde_json::json;

use crate::builders::{DocumentBuilder, FigureBuilder, LayoutBuilder, LineBuilder, OcrBuilder, StructureBuilder};
use crate::config::{Config, Setting};
use crate::ocr::{Models, is_vlm_mode};
use crate::processors::llm::*;
use crate::processors::{
    BlankPageProcessor, BlockRelabelProcessor, BlockquoteProcessor, CodeProcessor, Context, DebugProcessor,
    DocumentTocProcessor, EquationProcessor, FootnoteProcessor, IgnoreTextProcessor, LineMergeProcessor,
    LineNumbersProcessor, ListProcessor, MarginaliaProcessor, PageHeaderProcessor, Processor, ReferenceProcessor,
    SectionHeaderProcessor, TableProcessor, TextProcessor,
};
use crate::renderers::{Format, Rendered, Renderer};
use crate::schema::{BlockType, Document};
use crate::services::{self, Service};
use crate::{Result, providers, settings};

/// `PdfConverter.default_processors`
pub const PROCESSORS: [&str; 29] = [
    "BlockRelabelProcessor",
    "LineMergeProcessor",
    "BlockquoteProcessor",
    "CodeProcessor",
    "EquationProcessor",
    "FootnoteProcessor",
    "IgnoreTextProcessor",
    "LineNumbersProcessor",
    "ListProcessor",
    "PageHeaderProcessor",
    "MarginaliaProcessor",
    "SectionHeaderProcessor",
    "TableProcessor",
    "LLMTableProcessor",
    "LLMTableMergeProcessor",
    "LLMFormProcessor",
    "TextProcessor",
    "LLMComplexRegionProcessor",
    "LLMImageDescriptionProcessor",
    "LLMEquationProcessor",
    "LLMHandwritingProcessor",
    "LLMMathBlockProcessor",
    "LLMSectionHeaderProcessor",
    "LLMPageCorrectionProcessor",
    "DocumentTOCProcessor",
    "ReferenceProcessor",
    "BlankPageProcessor",
    "DebugProcessor",
    "DocumentTOCProcessor",
];

/// `TableConverter.default_processors`
const TABLE_PROCESSORS: [&str; 5] =
    ["TableProcessor", "LLMTableProcessor", "LLMTableMergeProcessor", "LLMFormProcessor", "LLMComplexRegionProcessor"];

/// What a conversion produces: Python's converter classes.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Kind {
    /// The whole document, `PdfConverter`.
    #[default]
    Document,
    /// Only the tables and forms, `TableConverter`.
    Tables,
    /// The text of each line as read from the page image, `OCRConverter`.
    Ocr,
}

impl Kind {
    /// The kind of a converter's import path.
    pub fn from_class(path: &str) -> Option<Self> {
        Some(match path.rsplit('.').next()? {
            "PdfConverter" => Kind::Document,
            "TableConverter" => Kind::Tables,
            "OCRConverter" => Kind::Ocr,
            _ => return None,
        })
    }

    /// The names of the usual steps after the blocks are known.
    pub fn processors(self) -> &'static [&'static str] {
        match self {
            Kind::Document => &PROCESSORS,
            Kind::Tables => &TABLE_PROCESSORS,
            Kind::Ocr => &["EquationProcessor"],
        }
    }
}

settings! {
    TableConverter {
        converter_block_types: Vec<BlockType> = vec![BlockType::Table, BlockType::Form, BlockType::TableOfContents],
    }
}

/// Converts files with one configuration.
pub struct Converter {
    kind: Kind,
    config: Config,
    models: Rc<Models>,
    format: Format,
    processors: Vec<Box<dyn Processor>>,
    llm: Option<Box<dyn Service>>,
}

/// Whether the machine has an NVIDIA graphics card.
fn has_nvidia_gpu() -> bool {
    let lists_gpu = || {
        let output = Command::new("nvidia-smi").arg("-L").output();
        output.is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).contains("GPU"))
    };
    Path::new("/dev/nvidia0").exists() || Path::new("/proc/driver/nvidia/version").exists() || lists_gpu()
}

/// `TORCH_DEVICE_MODEL`: what the machine can compute on.
pub fn device() -> String {
    let own = || {
        let is_apple = cfg!(all(target_os = "macos", target_arch = "aarch64"));
        if has_nvidia_gpu() {
            "cuda"
        } else if is_apple {
            "mps"
        } else {
            "cpu"
        }
        .to_owned()
    };
    pyext::env::var("TORCH_DEVICE").unwrap_or_else(own)
}

/// The mode for this machine: the large model needs a graphics card.
pub fn default_mode() -> &'static str {
    if device() == "cuda" { "balanced" } else { "fast" }
}

/// A step of its own, or one that shares its questions with others.
enum Step {
    Own(Box<dyn Processor>),
    Simple(Box<dyn SimpleProcessor>),
}

/// The step of a Python class.
fn step(name: &str, config: &Config) -> Result<Step> {
    Ok(Step::Simple(match name {
        "LLMFormProcessor" => Box::new(LLMFormProcessor::new(config)?),
        "LLMComplexRegionProcessor" => Box::new(LLMComplexRegionProcessor::new(config)?),
        "LLMImageDescriptionProcessor" => Box::new(LLMImageDescriptionProcessor::new(config)?),
        "LLMEquationProcessor" => Box::new(LLMEquationProcessor::new(config)?),
        "LLMHandwritingProcessor" => Box::new(LLMHandwritingProcessor::new(config)?),
        _ => return Ok(Step::Own(processor(name, config)?)),
    }))
}

/// The steps with these names, or import paths. The simple ones are put
/// together, about where the last of them stands.
fn steps<'a>(names: impl Iterator<Item = &'a str>, config: &Config) -> Result<Vec<Box<dyn Processor>>> {
    let (mut own, mut simple, mut last) = (Vec::new(), Vec::new(), 0usize);
    for (i, name) in names.enumerate() {
        match step(name.rsplit('.').next().unwrap_or(name), config)? {
            Step::Own(processor) => own.push(processor),
            Step::Simple(processor) => {
                last = i;
                simple.push(processor);
            }
        }
    }
    if !simple.is_empty() {
        let at = (last + 1).saturating_sub(simple.len());
        own.insert(at, Box::new(LLMSimpleBlockMetaProcessor::new(simple, config)?));
    }
    Ok(own)
}

fn processor(name: &str, config: &Config) -> Result<Box<dyn Processor>> {
    Ok(match name {
        "BlockRelabelProcessor" => Box::new(BlockRelabelProcessor::new(config)?),
        "LineMergeProcessor" => Box::new(LineMergeProcessor::new(config)?),
        "BlockquoteProcessor" => Box::new(BlockquoteProcessor::new(config)?),
        "CodeProcessor" => Box::new(CodeProcessor::new(config)?),
        "EquationProcessor" => Box::new(EquationProcessor::new(config)?),
        "FootnoteProcessor" => Box::new(FootnoteProcessor::new(config)?),
        "IgnoreTextProcessor" => Box::new(IgnoreTextProcessor::new(config)?),
        "LineNumbersProcessor" => Box::new(LineNumbersProcessor::new(config)?),
        "ListProcessor" => Box::new(ListProcessor::new(config)?),
        "PageHeaderProcessor" => Box::new(PageHeaderProcessor::new(config)?),
        "MarginaliaProcessor" => Box::new(MarginaliaProcessor::new(config)?),
        "SectionHeaderProcessor" => Box::new(SectionHeaderProcessor::new(config)?),
        "TableProcessor" => Box::new(TableProcessor::new(config)?),
        "LLMTableProcessor" => Box::new(LLMTableProcessor::new(config)?),
        "LLMTableMergeProcessor" => Box::new(LLMTableMergeProcessor::new(config)?),
        "LLMMathBlockProcessor" => Box::new(LLMMathBlockProcessor::new(config)?),
        "LLMSectionHeaderProcessor" => Box::new(LLMSectionHeaderProcessor::new(config)?),
        "LLMPageCorrectionProcessor" => Box::new(LLMPageCorrectionProcessor::new(config)?),
        "TextProcessor" => Box::new(TextProcessor::new(config)?),
        "DocumentTOCProcessor" => Box::new(DocumentTocProcessor::named("DocumentTOCProcessor", config)?),
        "ReferenceProcessor" => Box::new(ReferenceProcessor),
        "BlankPageProcessor" => Box::new(BlankPageProcessor::new(config)?),
        "DebugProcessor" => Box::new(DebugProcessor::new(config)?),
        _ => return Err(format!("unknown processor {name}").into()),
    })
}

impl Converter {
    /// `processors` replaces the usual steps after the blocks of a document are
    /// known, and `llm_service` the usual language model; both are names of
    /// Python classes.
    pub fn new(
        kind: Kind,
        mut config: Config,
        models: Rc<Models>,
        format: Format,
        processors: Option<&[String]>,
        llm_service: Option<&str>,
    ) -> Result<Self> {
        if kind == Kind::Ocr {
            config.insert("force_ocr".into(), true.into());
        }
        let format = if kind == Kind::Ocr { Format::OcrJson } else { format };
        let mode = config.get("mode").and_then(|m| m.as_str()).filter(|m| !m.is_empty()).map(str::to_owned);
        match mode.as_deref() {
            None => {
                let disable_ocr = config.get("disable_ocr").is_some_and(|v| *v == json!(true));
                config.insert("mode".into(), if disable_ocr { "no_ocr" } else { default_mode() }.into());
            }
            Some("no_ocr") => drop(config.insert("disable_ocr".into(), true.into())),
            Some(mode) if is_vlm_mode(mode) => drop(config.insert("force_ocr".into(), true.into())),
            Some(_) => {}
        }
        let processors = match processors {
            Some(names) => steps(names.iter().map(String::as_str), &config)?,
            None => steps(kind.processors().iter().copied(), &config)?,
        };
        let uses_llm = config.get("use_llm").is_some_and(|v| bool::read(v) == Some(true));
        let service = llm_service.or(uses_llm.then_some("GoogleGeminiService"));
        let llm = service.map(|name| services::open(name, &config)).transpose()?;
        Ok(Converter { kind, config, models, format, processors, llm })
    }

    /// The mode, also if it was left to the machine.
    pub fn mode(&self) -> &str {
        self.config.get("mode").and_then(|m| m.as_str()).unwrap_or_default()
    }

    /// The document after every step; `after` sees it after each one.
    pub fn build(&self, path: &Path, mut after: impl FnMut(&str, &Document)) -> Result<Document> {
        let config = &self.config;
        let provider = providers::open(path, config)?;
        let (mut builder, mut layout) = (DocumentBuilder::new(config)?, LayoutBuilder::new(config)?);
        if self.kind == Kind::Tables {
            // Without OCR, tables can only come from the layout.
            (layout.force_ocr, layout.ocr_full_page) = (false, false);
            builder.disable_ocr = true;
        }
        let (line, ocr) = (LineBuilder::new(config)?, OcrBuilder::new(config)?);
        let mut document = builder.build(provider, &self.models, &layout, &line, &ocr, &mut after)?;
        after("DocumentBuilder", &document);
        match self.kind {
            Kind::Document => {
                FigureBuilder::new(config)?.build(&mut document)?;
                StructureBuilder::new(config)?.build(&mut document);
                after("StructureBuilder", &document);
            }
            Kind::Tables => {
                let kinds = TableConverter::new(config)?.converter_block_types;
                for page in &mut document.pages {
                    page.block.structure.iter_mut().for_each(|s| s.retain(|id| kinds.contains(&id.kind)));
                }
            }
            Kind::Ocr => {}
        }
        self.process(&mut document, after)?;
        Ok(document)
    }

    /// Runs the steps after the blocks of a document are known.
    pub fn process(&self, document: &mut Document, mut after: impl FnMut(&str, &Document)) -> Result<()> {
        let context = Context { models: &self.models, llm: self.llm.as_deref() };
        for processor in &self.processors {
            processor.run(document, &context)?;
            after(processor.name(), document);
        }
        Ok(())
    }

    pub fn render(&self, document: &mut Document) -> Result<Rendered> {
        Renderer::new(self.format, &self.config)?.render(document)
    }

    pub fn convert(&self, path: &Path) -> Result<Rendered> {
        let mut document = self.build(path, |_, _| {})?;
        self.render(&mut document)
    }
}
