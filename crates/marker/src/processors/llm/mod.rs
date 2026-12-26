//! Steps that ask a language model to correct what was read.

mod headings;
mod inline_math;
mod page;
mod simple;
mod table;
mod table_merge;

use std::sync::mpsc;

use pyext::strip;
use serde_json::{Value, json};
use soup::Soup;

use super::Context;
use crate::renderers::json_to_html;
use crate::schema::{BlockId, BlockType, Document, RenderConfig};
use crate::services::{Answer, Question, Service};
use crate::util::py_int;
use crate::{Result, log};

pub use headings::LLMSectionHeaderProcessor;
pub use inline_math::LLMMathBlockProcessor;
pub use page::LLMPageCorrectionProcessor;
pub use simple::{
    LLMComplexRegionProcessor, LLMEquationProcessor, LLMFormProcessor, LLMHandwritingProcessor,
    LLMImageDescriptionProcessor, LLMSimpleBlockMetaProcessor, SimpleProcessor,
};
pub use table::{LLMTableProcessor, parse_table};
pub use table_merge::LLMTableMergeProcessor;

/// A question about a block, which gets its cost noted.
struct Asked {
    /// The number of the job it belongs to.
    job: usize,
    block: BlockId,
    question: Question,
}

/// Asks at most `limit` questions at a time.
///
/// `next(document, None)` starts the next job and gives its first question,
/// or none if there are no more jobs. `next(document, Some((job, answer)))`
/// takes an answer and may ask again. An error ends its job only; the first
/// one is returned when all jobs are done.
fn converse(
    document: &mut Document,
    service: &dyn Service,
    limit: usize,
    mut next: impl FnMut(&mut Document, Option<(usize, Result<Value>)>) -> Result<Option<Asked>>,
) -> Result<()> {
    let (send, receive) = mpsc::channel::<(usize, BlockId, Result<Answer>)>();
    let (mut busy, mut has_more, mut error) = (0, true, None);
    std::thread::scope(|scope| {
        loop {
            let event = if has_more && busy < limit.max(1) {
                None
            } else if busy > 0 {
                let (job, block, answer) = receive.recv().expect("this function holds a sender");
                busy -= 1;
                let answer = answer.map(|answer| {
                    if answer.usage.requests > 0 {
                        let metadata = match block.kind {
                            BlockType::Page => document.page_mut(block.page).block.metadata_mut(),
                            _ => document.block_mut(block).metadata_mut(),
                        };
                        metadata.llm_request_count += answer.usage.requests;
                        metadata.llm_tokens_used += answer.usage.tokens;
                    }
                    answer.value
                });
                Some((job, answer))
            } else {
                break;
            };
            let is_start = event.is_none();
            match next(document, event) {
                Ok(Some(Asked { job, block, question })) => {
                    busy += 1;
                    let send = send.clone();
                    scope.spawn(move || drop(send.send((job, block, service.ask(&question)))));
                }
                Ok(None) if is_start => has_more = false,
                Ok(None) => {}
                Err(e) => drop(error.get_or_insert(e)),
            }
        }
    });
    error.map_or(Ok(()), Err)
}

/// One or more questions about a part of the document.
trait Job {
    /// Uses the answer to the last question, and gives the next one.
    fn step(&mut self, document: &mut Document, answer: Option<&Value>) -> Result<Option<(BlockId, Question)>>;
}

fn run_jobs<J: Job>(document: &mut Document, service: &dyn Service, limit: usize, mut jobs: Vec<J>) -> Result<()> {
    let (count, mut started) = (jobs.len(), 0);
    converse(document, service, limit, |document, event| {
        let mut step = |job: usize, answer: Option<&Value>| {
            let asked = jobs[job].step(document, answer)?;
            Ok(asked.map(|(block, question)| Asked { job, block, question }))
        };
        if let Some((job, answer)) = event {
            return step(job, Some(&answer?));
        }
        while started < count {
            started += 1;
            if let Some(asked) = step(started - 1, None)? {
                return Ok(Some(asked));
            }
        }
        Ok(None)
    })
}

/// The service, if the step is switched on.
fn service<'a>(use_llm: bool, context: &Context<'a>) -> Option<&'a dyn Service> {
    context.llm.filter(|_| use_llm)
}

/// As in Python, a step that fails leaves the document as it is by then.
fn tolerate(name: &str, result: Result<()>) -> Result<()> {
    if let Err(e) = result {
        log::warning(&format!("Error rewriting blocks in {name}: {e}"));
    }
    Ok(())
}

/// A field of an answer, or `None` if the answer is empty or lacks it.
fn field<'a>(answer: &'a Value, name: &str) -> Result<Option<&'a Value>> {
    match answer {
        Value::Object(fields) => Ok(fields.get(name)),
        Value::Null | Value::Bool(false) => Ok(None),
        Value::String(s) if !s.contains(name) => Ok(None),
        Value::Array(a) if !a.iter().any(|v| v == name) => Ok(None),
        Value::Number(n) if n.as_f64() == Some(0.0) => Ok(None),
        _ => Err(format!("the answer is not an object: {answer}").into()),
    }
}

/// [`field`] for a text.
fn text<'a>(answer: &'a Value, name: &str) -> Result<Option<&'a str>> {
    let as_text = |v: &'a Value| v.as_str().ok_or_else(|| format!("{name} is not a text: {v}").into());
    field(answer, name)?.map(as_text).transpose()
}

fn is_fine(text: &str) -> bool {
    text.to_lowercase().contains("no corrections needed")
}

/// The text inside a code fence.
fn unfence<'a>(text: &'a str, language: &str) -> &'a str {
    let text = strip(text);
    let text = text.strip_prefix(&format!("```{language}")).unwrap_or(text);
    let text = text.strip_prefix("```").unwrap_or(text);
    strip(text.strip_suffix("```").unwrap_or(text))
}

/// The whole HTML of a block.
fn html_of(document: &Document, id: BlockId) -> String {
    json_to_html(&document.render_block(id, &[], Default::default(), &RenderConfig::default()))
}

/// Notes that the answer about a block was of no use.
fn count_error(document: &mut Document, id: BlockId) {
    document.block_mut(id).metadata_mut().llm_error_count += 1;
}

/// The high-resolution image of a block with a margin.
fn image_of(document: &Document, id: BlockId, expansion: f64) -> Result<imgops::Rgb> {
    let image = document.block_image(id, true, [expansion; 2])?;
    Ok(std::sync::Arc::unwrap_or_clone(image))
}

/// A block as the model sees it, with its box on a scale of 0 to 1000.
fn block_json(document: &Document, id: BlockId) -> Value {
    let [width, height] = document.page(id.page).block.polygon.size();
    let [x0, y0, x1, y1] = document.block(id).polygon.bbox();
    let bbox = [x0 / width * 1000.0, y0 / height * 1000.0, x1 / width * 1000.0, y1 / height * 1000.0];
    json!({"id": id.to_string(), "block_type": id.kind.name(), "bbox": bbox, "html": html_of(document, id)})
}

/// The parts of `/page/0/Text/1`.
fn id_parts(id: &str) -> Option<[&str; 3]> {
    let parts: Vec<&str> = strip(id).trim_start_matches('/').split('/').collect();
    let [_, page, kind, block] = parts[..] else { return None };
    Some([page, kind, block])
}

fn parse_id(id: &str) -> Option<BlockId> {
    let [page, kind, block] = id_parts(id)?;
    let number = |s| py_int(s).ok()?.try_into().ok();
    Some(BlockId { page: number(page)?, block: Some(number(block)?), kind: kind.parse().ok()? })
}

/// The block an id of the model stands for; its type may be wrong.
fn find_block(document: &Document, id: &str) -> Option<BlockId> {
    let id = parse_id(id)?;
    let page = document.pages.iter().find(|p| p.number() == id.page)?;
    Some(page.children.get(id.index())?.id)
}

/// The changed blocks of an answer, which may come as JSON in a text.
fn changed_blocks(answer: &Value) -> Result<Vec<Value>> {
    let blocks = field(answer, "blocks")?.ok_or("the answer has no blocks")?;
    let parsed;
    let blocks = match blocks {
        Value::String(text) => {
            parsed = serde_json::from_str(text)?;
            &parsed
        }
        blocks => blocks,
    };
    let blocks = blocks.as_array().ok_or("the blocks are not a list")?;
    let has_id = |b: &&Value| b["id"].is_string();
    if let Some(bad) = blocks.iter().find(|b| !has_id(b)) {
        return Err(format!("a block without an id: {bad}").into());
    }
    Ok(blocks.clone())
}

/// Puts new HTML into the blocks it is for.
fn rewrite(document: &mut Document, blocks: &[Value]) {
    use BlockType::*;
    for block in blocks {
        let name = block["id"].as_str().unwrap_or("");
        let (Some(id), Some(html)) = (find_block(document, name), block["html"].as_str()) else {
            log::debug(&format!("Error parsing block ID {name}"));
            continue;
        };
        if !matches!(id.kind, Line | Char | Page | Reference | TableCell) {
            document.block_mut(id).html = Some(html.to_owned());
        }
    }
}

/// The HTML without a `<p>` around all of it.
fn unwrap_paragraph(html: &str) -> String {
    let mut soup = Soup::parse(html);
    if let [only] = *soup.children(0)
        && soup.name(only) == Some("p")
    {
        soup.unwrap(only);
    }
    soup.to_string()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn answers() {
        assert_eq!(super::unfence(" ```html\n<p>``` ", "html"), "<p>");
        assert_eq!(super::unfence("``````x", "html"), "```x");
        assert_eq!(super::text(&json!({"a": "b"}), "a").unwrap(), Some("b"));
        assert_eq!(super::text(&json!([]), "a").unwrap(), None);
        assert!(super::text(&json!({"a": 1}), "a").is_err());
        assert!(super::text(&json!(["a"]), "a").is_err());
        assert_eq!(super::unwrap_paragraph("<p a='b'>x<b>y</b></p>"), "x<b>y</b>");
        assert_eq!(super::unwrap_paragraph("<p>x</p><p>y</p>"), "<p>x</p><p>y</p>");
    }
}
