use serde_json::Value;

use super::{Job, block_json, changed_blocks, id_parts, parse_id, rewrite, run_jobs, service, text, tolerate};
use crate::processors::{Context, Processor};
use crate::schema::{BlockId, Document};
use crate::services::{Question, Schema};
use crate::{Result, log, pyjson, settings};

const PROMPT: &str = include_str!("prompts/page_correction.txt");

/// The tags the model may use: those for text, then those of each block type.
const TAGS: &str = concat!(
    r#"["b", "i", "u", "del", "math", "sub", "sup", "a", "code", "p", "img", "#,
    r#""table", "tbody", "tr", "td", "th", "ul", "li", "#,
    r#""form", "input", "select", "textarea", "table", "tbody", "tr", "td", "th", "#,
    r#""pre", "table", "tbody", "tr", "td", "th"]"#
);

/// How often a page may be reordered before its text is corrected. Python has
/// no limit but its call stack.
const MAX_ROUNDS: usize = 100;

settings! {
    /// Corrects whole pages as the user asks for it.
    LLMPageCorrectionProcessor {
        use_llm: bool = false,
        max_concurrency: usize = 3,
        /// What to correct; nothing is done without it.
        block_correction_prompt: Option<String> = None,
    }
}

impl Processor for LLMPageCorrectionProcessor {
    fn name(&self) -> &'static str {
        "LLMPageCorrectionProcessor"
    }

    fn run(&self, document: &mut Document, context: &Context) -> Result<()> {
        let Some(service) = service(self.use_llm, context) else { return Ok(()) };
        let Some(wish) = self.block_correction_prompt.as_deref().filter(|p| !p.is_empty()) else { return Ok(()) };
        let jobs = (0..document.pages.len()).map(|page| PageJob { wish, page, rounds: 0 }).collect();
        tolerate(self.name(), run_jobs(document, service, self.max_concurrency, jobs))
    }
}

struct PageJob<'a> {
    wish: &'a str,
    /// The position of the page.
    page: usize,
    rounds: usize,
}

impl Job for PageJob<'_> {
    fn step(&mut self, document: &mut Document, answer: Option<&Value>) -> Result<Option<(BlockId, Question)>> {
        if let Some(answer) = answer {
            let Some(correction) = text(answer, "correction_type")? else {
                log::warning("LLM did not return a valid response");
                return Ok(None);
            };
            match correction {
                "no_corrections" => return Ok(None),
                "reorder" | "reorder_first" => reorder(document, self.page, &changed_blocks(answer)?),
                "rewrite" => rewrite(document, &changed_blocks(answer)?),
                _ => log::warning(&format!("Unknown correction type: {correction}")),
            }
            // Rewriting comes after reordering.
            self.rounds += 1;
            if correction != "reorder_first" || self.rounds == MAX_ROUNDS {
                return Ok(None);
            }
        }
        let page = &document.pages[self.page];
        let blocks: Vec<Value> = page.structure_ids().iter().map(|id| block_json(document, *id)).collect();
        let prompt = PROMPT.replace("{{page_json}}", &pyjson::dumps(&blocks.into(), None));
        let prompt = prompt.replace("{{format_tags}}", TAGS).replace("{{user_prompt}}", self.wish);
        let question = Question {
            prompt,
            images: vec![(*document.page_image(page, false)?).clone()],
            schema: Schema("PageSchema"),
        };
        Ok(Some((page.block.id, question)))
    }
}

/// Puts the blocks of a page in a new order, if it has all of them.
fn reorder(document: &mut Document, page: usize, blocks: &[Value]) {
    let page = &mut document.pages[page];
    let names = || blocks.iter().filter_map(|b| b["id"].as_str());
    let number = page.number().to_string();
    let mut pages = names().filter_map(id_parts).map(|[page, ..]| page).peekable();
    if pages.peek().is_none() || pages.any(|p| p != number) {
        log::debug("Some page IDs in the response do not match the document's pages");
        return;
    }
    let order: Vec<BlockId> = names().filter_map(parse_id).collect();
    let is_same = order.iter().all(|id| page.structure().contains(id));
    if is_same && page.structure().iter().all(|id| order.contains(id)) {
        page.block.structure = Some(order);
    } else {
        log::debug(&format!("The response does not have the same blocks as page {number}"));
    }
}
