//! Corrections of single blocks, which are all asked for at the same time.

use serde_json::Value;

use super::{Asked, converse, count_error, html_of, image_of, is_fine, service, text, unfence};
use crate::config::Config;
use crate::processors::{Context, Processor};
use crate::schema::{BlockId, BlockType, Document};
use crate::services::{Question, Schema};
use crate::{Result, log, settings};

/// Corrects blocks of some types, each with one question.
pub trait SimpleProcessor {
    /// The name of the Python class.
    fn name(&self) -> &'static str;

    fn schema(&self) -> Schema;

    /// The margin around a block's image.
    fn expansion(&self) -> f64;

    /// The blocks to correct and what to ask about them.
    fn prompts(&self, document: &Document) -> Vec<(BlockId, String)>;

    /// Uses the answer about a block; `false` if it is of no use.
    fn rewrite(&self, document: &mut Document, id: BlockId, answer: &Value) -> Result<bool>;
}

settings! {
    /// Runs the simple processors together.
    MetaSettings {
        use_llm: bool = false,
        max_concurrency: usize = 3,
    }
}

pub struct LLMSimpleBlockMetaProcessor {
    settings: MetaSettings,
    processors: Vec<Box<dyn SimpleProcessor>>,
}

impl LLMSimpleBlockMetaProcessor {
    pub fn new(processors: Vec<Box<dyn SimpleProcessor>>, config: &Config) -> Result<Self> {
        let settings = MetaSettings::named("LLMSimpleBlockMetaProcessor", config)?;
        Ok(LLMSimpleBlockMetaProcessor { settings, processors })
    }
}

impl Processor for LLMSimpleBlockMetaProcessor {
    fn name(&self) -> &'static str {
        "LLMSimpleBlockMetaProcessor"
    }

    fn run(&self, document: &mut Document, context: &Context) -> Result<()> {
        let Some(service) = service(self.settings.use_llm, context) else { return Ok(()) };
        // All prompts come before the first change.
        let prompts = self.processors.iter().flat_map(|p| p.prompts(document).into_iter().map(move |q| (p, q)));
        let prompts: Vec<_> = prompts.map(|(p, (id, prompt))| (p.as_ref(), id, prompt)).collect();
        let mut answers: Vec<Option<Result<Value>>> = prompts.iter().map(|_| None).collect();
        let (mut asked, mut used) = (0, 0);
        converse(document, service, self.settings.max_concurrency, |document, event| {
            let Some((job, answer)) = event else {
                let Some((processor, block, prompt)) = prompts.get(asked) else { return Ok(None) };
                let images = vec![image_of(document, *block, processor.expansion())?];
                let question = Question { prompt: prompt.clone(), images, schema: processor.schema() };
                asked += 1;
                return Ok(Some(Asked { job: asked - 1, block: *block, question }));
            };
            answers[job] = Some(answer);
            // The order of the answers must not matter.
            while let Some(answer) = answers.get_mut(used).and_then(Option::take) {
                let (processor, id, _) = &prompts[used];
                used += 1;
                match answer {
                    Err(e) => log::warning(&format!("Error processing LLM response: {e}")),
                    Ok(answer) => match processor.rewrite(document, *id, &answer) {
                        Ok(true) => {}
                        Ok(false) => count_error(document, *id),
                        Err(e) => log::warning(&format!("Error rewriting block in {}: {e}", processor.name())),
                    },
                }
            }
            Ok(None)
        })
    }
}

/// Whether an answer has at least `share` of the length of the old text.
fn is_long(new: &str, old: &str, share: f64) -> bool {
    pyext::len(new) as f64 >= pyext::len(old) as f64 * share
}

/// The HTML of a model's Markdown.
fn html_of_markdown(text: &str) -> Result<String> {
    markdown::markdown(unfence(text, "markdown")).ok_or_else(|| "the Markdown cannot be converted".into())
}

settings! {
    LLMFormProcessor {
        image_expansion_ratio: f64 = 0.01,
        block_types: Vec<BlockType> = vec![BlockType::Form],
        form_rewriting_prompt: String = include_str!("prompts/form.txt").into(),
    }
}

impl SimpleProcessor for LLMFormProcessor {
    fn name(&self) -> &'static str {
        "LLMFormProcessor"
    }

    fn schema(&self) -> Schema {
        Schema("FormSchema")
    }

    fn expansion(&self) -> f64 {
        self.image_expansion_ratio
    }

    fn prompts(&self, document: &Document) -> Vec<(BlockId, String)> {
        let has_content = |id: &BlockId| {
            document.block(*id).html().is_some() || !document.contained(*id, Some(&[BlockType::TableCell])).is_empty()
        };
        let forms = document.all_contained(Some(&self.block_types)).into_iter().filter(has_content);
        forms.map(|id| (id, self.form_rewriting_prompt.replace("{block_html}", &html_of(document, id)))).collect()
    }

    fn rewrite(&self, document: &mut Document, id: BlockId, answer: &Value) -> Result<bool> {
        let Some(html) = text(answer, "corrected_html")? else { return Ok(false) };
        if is_fine(html) {
            return Ok(true);
        }
        if !is_long(html, &html_of(document, id), 0.33) {
            return Ok(false);
        }
        document.block_mut(id).html = Some(unfence(html, "html").to_owned());
        Ok(true)
    }
}

settings! {
    LLMComplexRegionProcessor {
        image_expansion_ratio: f64 = 0.01,
        block_types: Vec<BlockType> = vec![BlockType::ComplexRegion],
        complex_region_prompt: String = include_str!("prompts/complex_region.txt").into(),
    }
}

impl SimpleProcessor for LLMComplexRegionProcessor {
    fn name(&self) -> &'static str {
        "LLMComplexRegionProcessor"
    }

    fn schema(&self) -> Schema {
        Schema("ComplexSchema")
    }

    fn expansion(&self) -> f64 {
        self.image_expansion_ratio
    }

    fn prompts(&self, document: &Document) -> Vec<(BlockId, String)> {
        let prompt = |id| self.complex_region_prompt.replace("{extracted_text}", &document.raw_text(id));
        document.all_contained(Some(&self.block_types)).into_iter().map(|id| (id, prompt(id))).collect()
    }

    fn rewrite(&self, document: &mut Document, id: BlockId, answer: &Value) -> Result<bool> {
        let Some(corrected) = text(answer, "corrected_markdown")? else { return Ok(false) };
        if corrected.to_lowercase().contains("no corrections") {
            return Ok(true);
        }
        if !is_long(corrected, &document.raw_text(id), 0.5) {
            return Ok(false);
        }
        document.block_mut(id).ignore_for_output = false;
        document.block_mut(id).html = Some(html_of_markdown(corrected)?);
        Ok(true)
    }
}

settings! {
    LLMImageDescriptionProcessor {
        image_expansion_ratio: f64 = 0.01,
        block_types: Vec<BlockType> = vec![BlockType::Picture, BlockType::Figure, BlockType::Diagram],
        /// Pictures are described only if they are not kept.
        extract_images: bool = true,
        image_description_prompt: String = include_str!("prompts/image_description.txt").into(),
    }
}

impl SimpleProcessor for LLMImageDescriptionProcessor {
    fn name(&self) -> &'static str {
        "LLMImageDescriptionProcessor"
    }

    fn schema(&self) -> Schema {
        Schema("ImageSchema")
    }

    fn expansion(&self) -> f64 {
        self.image_expansion_ratio
    }

    fn prompts(&self, document: &Document) -> Vec<(BlockId, String)> {
        if self.extract_images {
            return Vec::new();
        }
        let prompt = |id| self.image_description_prompt.replace("{raw_text}", &document.raw_text(id));
        document.all_contained(Some(&self.block_types)).into_iter().map(|id| (id, prompt(id))).collect()
    }

    fn rewrite(&self, document: &mut Document, id: BlockId, answer: &Value) -> Result<bool> {
        let description = text(answer, "image_description")?.filter(|d| pyext::len(d) >= 10);
        let Some(description) = description else { return Ok(false) };
        document.block_mut(id).description = Some(description.to_owned());
        Ok(true)
    }
}

settings! {
    LLMEquationProcessor {
        /// The boxes of equations are sometimes too tight.
        image_expansion_ratio: f64 = 0.05,
        block_types: Vec<BlockType> = vec![BlockType::Equation],
        /// Lower equations, for the height of the page, are left alone unless
        /// `redo_inline_math` is set.
        min_equation_height: f64 = 0.06,
        redo_inline_math: bool = false,
        equation_latex_prompt: String = include_str!("prompts/equation.txt").into(),
    }
}

impl LLMEquationProcessor {
    fn text(document: &Document, id: BlockId) -> String {
        document.block(id).html().map_or_else(|| document.raw_text(id), str::to_owned)
    }
}

impl SimpleProcessor for LLMEquationProcessor {
    fn name(&self) -> &'static str {
        "LLMEquationProcessor"
    }

    fn schema(&self) -> Schema {
        Schema("EquationSchema")
    }

    fn expansion(&self) -> f64 {
        self.image_expansion_ratio
    }

    fn prompts(&self, document: &Document) -> Vec<(BlockId, String)> {
        let is_low = |id: &BlockId| {
            let page = document.page(id.page).block.polygon.height();
            document.block(*id).polygon.height() / page < self.min_equation_height
        };
        let equations = document.all_contained(Some(&self.block_types)).into_iter();
        let equations = equations.filter(|id| self.redo_inline_math || !is_low(id));
        let prompt = |id| self.equation_latex_prompt.replace("{equation}", &Self::text(document, id));
        equations.map(|id| (id, prompt(id))).collect()
    }

    fn rewrite(&self, document: &mut Document, id: BlockId, answer: &Value) -> Result<bool> {
        let Some(html) = text(answer, "corrected_equation")? else { return Ok(false) };
        if is_fine(html) {
            return Ok(true);
        }
        let is_balanced = html.matches("<math").count() == html.matches("</math>").count();
        let old = pyext::len(&Self::text(document, id)) as f64;
        if html.is_empty() || !is_balanced || pyext::len(html) as f64 <= old * 0.3 {
            return Ok(false);
        }
        document.block_mut(id).html = Some(html.to_owned());
        Ok(true)
    }
}

settings! {
    LLMHandwritingProcessor {
        image_expansion_ratio: f64 = 0.01,
        block_types: Vec<BlockType> = vec![BlockType::Handwriting, BlockType::Text],
        handwriting_generation_prompt: String = include_str!("prompts/handwriting.txt").into(),
    }
}

impl SimpleProcessor for LLMHandwritingProcessor {
    fn name(&self) -> &'static str {
        "LLMHandwritingProcessor"
    }

    fn schema(&self) -> Schema {
        Schema("HandwritingSchema")
    }

    fn expansion(&self) -> f64 {
        self.image_expansion_ratio
    }

    fn prompts(&self, document: &Document) -> Vec<(BlockId, String)> {
        // Text that has been read needs no second reading.
        let is_read = |id: &BlockId| {
            id.kind == BlockType::Text
                && (!document.contained(*id, Some(&[BlockType::Line])).is_empty()
                    || !pyext::strip(&document.raw_text(*id)).is_empty())
        };
        let blocks = document.all_contained(Some(&self.block_types)).into_iter().filter(|id| !is_read(id));
        blocks.map(|id| (id, self.handwriting_generation_prompt.clone())).collect()
    }

    fn rewrite(&self, document: &mut Document, id: BlockId, answer: &Value) -> Result<bool> {
        let Some(corrected) = text(answer, "markdown")? else { return Ok(false) };
        if !is_long(corrected, &document.raw_text(id), 0.5) {
            return Ok(false);
        }
        document.block_mut(id).html = Some(html_of_markdown(corrected)?);
        Ok(true)
    }
}
