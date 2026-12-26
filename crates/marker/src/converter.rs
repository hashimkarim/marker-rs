//! From a file to its output.

use std::path::Path;
use std::rc::Rc;

use serde_json::json;

use crate::builders::{DocumentBuilder, LayoutBuilder, LineBuilder, OcrBuilder, StructureBuilder};
use crate::config::Config;
use crate::ocr::{Models, is_vlm_mode};
use crate::processors::{
    BlankPageProcessor, BlockRelabelProcessor, BlockquoteProcessor, CodeProcessor, Context, DocumentTocProcessor,
    EquationProcessor, FootnoteProcessor, IgnoreTextProcessor, LineMergeProcessor, LineNumbersProcessor, ListProcessor,
    MarginaliaProcessor, PageHeaderProcessor, Processor, ReferenceProcessor, SectionHeaderProcessor, TableProcessor,
    TextProcessor,
};
use crate::renderers::{Format, Rendered, Renderer};
use crate::schema::Document;
use crate::{Result, providers};

/// `PdfConverter.default_processors`
const PROCESSORS: [&str; 19] = [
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
    "TextProcessor",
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

fn processor(name: &str, config: &Config) -> Result<Option<Box<dyn Processor>>> {
    // Processors can be named by their import path.
    Ok(Some(match name.rsplit('.').next().unwrap_or(name) {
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
        "TextProcessor" => Box::new(TextProcessor::new(config)?),
        "DocumentTOCProcessor" => Box::new(DocumentTocProcessor),
        "ReferenceProcessor" => Box::new(ReferenceProcessor),
        "BlankPageProcessor" => Box::new(BlankPageProcessor::new(config)?),
        "DebugProcessor" => return Ok(None),
        _ => return Err(format!("unknown processor {name}").into()),
    }))
}

impl Converter {
    pub fn new(mut config: Config, models: Rc<Models>, format: Format, processors: Option<&[String]>) -> Result<Self> {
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
        let default = || PROCESSORS.map(str::to_owned).to_vec();
        let mut steps = Vec::new();
        for name in processors.map_or_else(default, <[String]>::to_vec) {
            steps.extend(processor(&name, &config)?);
        }
        Ok(Converter { config, models, format, processors: steps })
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
        let context = Context { models: &self.models };
        for processor in &self.processors {
            processor.run(&mut document, &context)?;
            after(processor.name(), &document);
        }
        Ok(document)
    }

    pub fn render(&self, document: &mut Document) -> Result<Rendered> {
        Renderer::new(self.format, &self.config)?.render(document)
    }

    pub fn convert(&self, path: &Path) -> Result<Rendered> {
        let mut document = self.build(path, |_, _| {})?;
        self.render(&mut document)
    }
}
