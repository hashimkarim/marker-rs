use serde_json::Value;

use super::{Job, count_error, html_of, image_of, is_fine, run_jobs, service, text, tolerate, unwrap_paragraph};
use crate::processors::{Context, Processor};
use crate::schema::{BlockId, BlockType, Document};
use crate::services::{Question, Schema};
use crate::{Result, settings};

const PROMPT: &str = include_str!("prompts/inline_math.txt");

settings! {
    /// Corrects text with formulas.
    LLMMathBlockProcessor {
        block_types: Vec<BlockType> = vec![BlockType::TextInlineMath],
        use_llm: bool = false,
        max_concurrency: usize = 3,
        image_expansion_ratio: f64 = 0.01,
        redo_inline_math: bool = false,
        /// From this share of blocks with formulas on, all are taken to have
        /// some.
        inlinemath_min_ratio: f64 = 0.4,
    }
}

impl Processor for LLMMathBlockProcessor {
    fn name(&self) -> &'static str {
        "LLMMathBlockProcessor"
    }

    fn run(&self, document: &mut Document, context: &Context) -> Result<()> {
        let Some(service) = service(self.use_llm && self.redo_inline_math, context) else { return Ok(()) };
        let jobs = self.blocks(document);
        let jobs = jobs.into_iter().map(|id| MathJob { config: self, id, text: String::new() }).collect();
        tolerate(self.name(), run_jobs(document, service, self.max_concurrency, jobs))
    }
}

impl LLMMathBlockProcessor {
    /// The blocks to correct. As in Python, those with formulas come twice on
    /// a page that has many of them.
    fn blocks(&self, document: &Document) -> Vec<BlockId> {
        use BlockType::*;
        let mut marked = document.all_contained(Some(&self.block_types));
        let has_maths =
            |id: &BlockId| document.contained(*id, Some(&[Line])).iter().any(|line| document.block(*line).has_math);
        let others = document.all_contained(Some(&[Text, Caption, SectionHeader, Footnote, ListItem]));
        marked.extend(others.into_iter().filter(has_maths));
        let mut extra = Vec::new();
        for (i, page) in document.pages.iter().enumerate() {
            let count = marked.iter().filter(|id| id.page == page.number()).count();
            let all = document.page_contained(i, Some(&[Text, Caption, SectionHeader, Footnote, TextInlineMath]));
            if count as f64 / all.len().max(1) as f64 >= self.inlinemath_min_ratio {
                extra.extend(all);
            }
        }
        marked.extend(extra);
        marked
    }
}

struct MathJob<'a> {
    config: &'a LLMMathBlockProcessor,
    id: BlockId,
    text: String,
}

impl Job for MathJob<'_> {
    fn step(&mut self, document: &mut Document, answer: Option<&Value>) -> Result<Option<(BlockId, Question)>> {
        let id = self.id;
        let Some(answer) = answer else {
            self.text = unwrap_paragraph(&html_of(document, id));
            let prompt = PROMPT.replace("{extracted_html}", &self.text);
            let images = vec![image_of(document, id, self.config.image_expansion_ratio)?];
            return Ok(Some((id, Question { prompt, images, schema: Schema("LLMTextSchema") })));
        };
        let is_long = |html: &&str| !html.is_empty() && pyext::len(html) as f64 >= pyext::len(&self.text) as f64 * 0.6;
        match text(answer, "corrected_html")? {
            Some(html) if is_fine(html) => {}
            Some(html) if is_long(&html) => document.block_mut(id).html = Some(html.to_owned()),
            _ => count_error(document, id),
        }
        Ok(None)
    }
}
