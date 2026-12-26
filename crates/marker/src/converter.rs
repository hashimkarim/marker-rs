//! From a file to its output.

use std::path::Path;
use std::rc::Rc;

use serde_json::json;

use crate::builders::{DocumentBuilder, LayoutBuilder, LineBuilder, OcrBuilder, StructureBuilder};
use crate::config::{Config, Setting};
use crate::ocr::{Models, is_vlm_mode};
use crate::processors::llm::*;
use crate::processors::{
    BlankPageProcessor, BlockRelabelProcessor, BlockquoteProcessor, CodeProcessor, Context, DocumentTocProcessor,
    EquationProcessor, FootnoteProcessor, IgnoreTextProcessor, LineMergeProcessor, LineNumbersProcessor, ListProcessor,
    MarginaliaProcessor, PageHeaderProcessor, Processor, ReferenceProcessor, SectionHeaderProcessor, TableProcessor,
    TextProcessor,
};
use crate::renderers::{Format, Rendered, Renderer};
use crate::schema::Document;
use crate::services::{self, Service};
use crate::{Result, providers};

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

/// Converts files with one configuration.
pub struct Converter {
    config: Config,
    models: Rc<Models>,
    format: Format,
    processors: Vec<Box<dyn Processor>>,
    llm: Option<Box<dyn Service>>,
}

/// Whether the machine has an NVIDIA graphics card.
fn has_nvidia_gpu() -> bool {
    Path::new("/dev/nvidia0").exists() || Path::new("/proc/driver/nvidia/version").exists()
}

/// The mode for this machine: the large model needs a graphics card.
fn default_mode() -> &'static str {
    let device = std::env::var("TORCH_DEVICE").ok();
    let is_cuda = device.map_or_else(has_nvidia_gpu, |d| d == "cuda");
    if is_cuda { "balanced" } else { "fast" }
}

/// A step of its own, or one that shares its questions with others.
enum Step {
    Own(Box<dyn Processor>),
    Simple(Box<dyn SimpleProcessor>),
}

/// The step of a Python class, or `None` if it does nothing.
fn step(name: &str, config: &Config) -> Result<Option<Step>> {
    Ok(Some(Step::Simple(match name {
        "LLMFormProcessor" => Box::new(LLMFormProcessor::new(config)?),
        "LLMComplexRegionProcessor" => Box::new(LLMComplexRegionProcessor::new(config)?),
        "LLMImageDescriptionProcessor" => Box::new(LLMImageDescriptionProcessor::new(config)?),
        "LLMEquationProcessor" => Box::new(LLMEquationProcessor::new(config)?),
        "LLMHandwritingProcessor" => Box::new(LLMHandwritingProcessor::new(config)?),
        _ => return Ok(processor(name, config)?.map(Step::Own)),
    })))
}

/// The steps with these names, or import paths. The simple ones are put
/// together, about where the last of them stands.
fn steps<'a>(names: impl Iterator<Item = &'a str>, config: &Config) -> Result<Vec<Box<dyn Processor>>> {
    let (mut own, mut simple, mut last) = (Vec::new(), Vec::new(), 0usize);
    let mut count = 0;
    for name in names {
        match step(name.rsplit('.').next().unwrap_or(name), config)? {
            Some(Step::Own(processor)) => own.push(processor),
            Some(Step::Simple(processor)) => {
                last = count;
                simple.push(processor);
            }
            None => continue,
        }
        count += 1;
    }
    if !simple.is_empty() {
        let at = (last + 1).saturating_sub(simple.len());
        own.insert(at, Box::new(LLMSimpleBlockMetaProcessor::new(simple, config)?));
    }
    Ok(own)
}

fn processor(name: &str, config: &Config) -> Result<Option<Box<dyn Processor>>> {
    Ok(Some(match name {
        "BlockRelabelProcessor" => Box::new(BlockRelabelProcessor::new(config)?),
        "LineMergeProcessor" => Box::new(LineMergeProcessor::new(config)?),
        "BlockquoteProcessor" => Box::new(BlockquoteProcessor::new(config)?),
        "CodeProcessor" => Box::new(CodeProcessor),
        "EquationProcessor" => Box::new(EquationProcessor::new(config)?),
        "FootnoteProcessor" => Box::new(FootnoteProcessor),
        "IgnoreTextProcessor" => Box::new(IgnoreTextProcessor::new(config)?),
        "LineNumbersProcessor" => Box::new(LineNumbersProcessor::new(config)?),
        "ListProcessor" => Box::new(ListProcessor::new(config)?),
        "PageHeaderProcessor" => Box::new(PageHeaderProcessor),
        "MarginaliaProcessor" => Box::new(MarginaliaProcessor::new(config)?),
        "SectionHeaderProcessor" => Box::new(SectionHeaderProcessor::new(config)?),
        "TableProcessor" => Box::new(TableProcessor::new(config)?),
        "LLMTableProcessor" => Box::new(LLMTableProcessor::new(config)?),
        "LLMTableMergeProcessor" => Box::new(LLMTableMergeProcessor::new(config)?),
        "LLMMathBlockProcessor" => Box::new(LLMMathBlockProcessor::new(config)?),
        "LLMSectionHeaderProcessor" => Box::new(LLMSectionHeaderProcessor::new(config)?),
        "LLMPageCorrectionProcessor" => Box::new(LLMPageCorrectionProcessor::new(config)?),
        "TextProcessor" => Box::new(TextProcessor::new(config)?),
        "DocumentTOCProcessor" => Box::new(DocumentTocProcessor),
        "ReferenceProcessor" => Box::new(ReferenceProcessor),
        "BlankPageProcessor" => Box::new(BlankPageProcessor::new(config)?),
        "DebugProcessor" => return Ok(None),
        _ => return Err(format!("unknown processor {name}").into()),
    }))
}

impl Converter {
    /// `processors` replaces the usual steps after the blocks of a document are
    /// known, and `llm_service` the usual language model; both are names of
    /// Python classes.
    pub fn new(
        mut config: Config,
        models: Rc<Models>,
        format: Format,
        processors: Option<&[String]>,
        llm_service: Option<&str>,
    ) -> Result<Self> {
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
            None => steps(PROCESSORS.into_iter(), &config)?,
        };
        let uses_llm = config.get("use_llm").is_some_and(|v| bool::read(v) == Some(true));
        let service = llm_service.or(uses_llm.then_some("GoogleGeminiService"));
        let llm = service.map(|name| services::open(name, &config)).transpose()?;
        Ok(Converter { config, models, format, processors, llm })
    }

    /// The document after every step; `after` sees it after each one.
    pub fn build(&self, path: &Path, mut after: impl FnMut(&str, &Document)) -> Result<Document> {
        let config = &self.config;
        let provider = providers::open(path, config)?;
        let mut document = DocumentBuilder::new(config)?.build(
            provider,
            &self.models,
            &LayoutBuilder::new(config)?,
            &LineBuilder::new(config)?,
            &OcrBuilder::new(config)?,
        )?;
        after("DocumentBuilder", &document);
        StructureBuilder::new(config)?.build(&mut document);
        after("StructureBuilder", &document);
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
