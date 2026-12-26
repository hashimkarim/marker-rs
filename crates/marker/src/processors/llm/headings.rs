use serde_json::Value;

use super::{Job, block_json, changed_blocks, find_block, rewrite, run_jobs, service, text, tolerate};
use crate::processors::{Context, Processor};
use crate::schema::{BlockId, BlockType, Document};
use crate::services::{Question, Schema};
use crate::{Result, log, pyjson, regex, settings};

const PROMPT: &str = include_str!("prompts/section_headers.txt");

settings! {
    /// Corrects the levels of all headings at once.
    LLMSectionHeaderProcessor {
        use_llm: bool = false,
    }
}

impl Processor for LLMSectionHeaderProcessor {
    fn name(&self) -> &'static str {
        "LLMSectionHeaderProcessor"
    }

    fn run(&self, document: &mut Document, context: &Context) -> Result<()> {
        let Some(service) = service(self.use_llm, context) else { return Ok(()) };
        tolerate(self.name(), run_jobs(document, service, 1, vec![HeadingJob]))
    }
}

struct HeadingJob;

/// A heading for the prompt.
fn heading_json(document: &Document, id: BlockId) -> Value {
    let mut heading = block_json(document, id);
    let side = |i: usize| heading["bbox"][i].as_f64().expect("a box of numbers");
    let (width, height) = (side(2) - side(0), side(3) - side(1));
    heading["page"] = id.page.to_string().into();
    heading["width"] = width.into();
    heading["height"] = height.into();
    heading.as_object_mut().expect("an object").shift_remove("block_type");
    heading
}

impl Job for HeadingJob {
    fn step(&mut self, document: &mut Document, answer: Option<&Value>) -> Result<Option<(BlockId, Question)>> {
        let Some(answer) = answer else {
            let headings = document.pages.iter().flat_map(|p| p.structure_blocks());
            let headings = headings.filter(|b| b.kind() == BlockType::SectionHeader);
            let headings: Vec<Value> = headings.map(|b| heading_json(document, b.id)).collect();
            if headings.is_empty() {
                return Ok(None);
            }
            let prompt = PROMPT.replace("{{section_header_json}}", &pyjson::dumps(&headings.into(), None));
            let question = Question { prompt, images: Vec::new(), schema: Schema("SectionHeaderSchema") };
            return Ok(Some((document.pages[0].block.id, question)));
        };
        match super::field(answer, "correction_type")? {
            None => {
                log::warning("LLM did not return a valid response");
                return Ok(None);
            }
            Some(kind) if kind == "no_corrections" => return Ok(None),
            Some(_) => {}
        }
        let blocks = changed_blocks(answer)?;
        rewrite(document, &blocks);
        regex!(LEVEL, r"(?i)<h([1-6])\b");
        for id in blocks.iter().filter_map(|b| find_block(document, text(b, "id").ok()??)).collect::<Vec<_>>() {
            let block = document.block_mut(id);
            if block.class != BlockType::SectionHeader {
                continue; // other blocks have no level
            }
            let level = block.html().and_then(|html| LEVEL.captures(html)?[1].parse().ok());
            block.heading_level = level.or(block.heading_level);
        }
        Ok(None)
    }
}
