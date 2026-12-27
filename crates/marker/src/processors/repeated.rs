use std::collections::HashMap;

use pyext::{is_digit, is_numeric, split_ws, strip};

use super::simple_processor;
use crate::schema::{BlockId, BlockType, Document};
use crate::table_recon::most_common;
use crate::{Result, regex, settings};

settings! {
    /// Hides text that repeats at the top or the bottom of pages.
    IgnoreTextProcessor {
        block_types: Vec<BlockType> = vec![BlockType::Text, BlockType::SectionHeader, BlockType::TextInlineMath],
        common_element_threshold: f64 = 0.2,
        common_element_min_blocks: usize = 3,
        max_streak: usize = 3,
        text_match_threshold: f64 = 90.0,
    }
}

settings! {
    /// Hides line numbers.
    LineNumbersProcessor {
        block_types: Vec<BlockType> = vec![BlockType::Text, BlockType::TextInlineMath],
        strip_numbers_threshold: f64 = 0.6,
        min_lines_in_block: usize = 4,
        min_line_length: i64 = 10,
        min_line_number_span_ratio: f64 = 0.6,
    }
}

simple_processor!(IgnoreTextProcessor, "IgnoreTextProcessor");
simple_processor!(LineNumbersProcessor, "LineNumbersProcessor");

/// `rapidfuzz.fuzz.ratio`: 100 for equal texts, 0 for no letter in common.
pub fn fuzz_ratio(a: &str, b: &str) -> f64 {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let total = a.len() + b.len();
    if total == 0 {
        return 100.0;
    }
    // The longest common subsequence, one row at a time.
    let mut row = vec![0usize; b.len() + 1];
    for x in &a {
        let mut diagonal = 0;
        for (j, y) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = if x == y { diagonal + 1 } else { above.max(row[j]) };
            diagonal = above;
        }
    }
    let distance = total - 2 * row[b.len()];
    (1.0 - distance as f64 / total as f64) * 100.0
}

/// A text without the page numbers around it.
fn without_numbers(text: &str) -> String {
    regex!(START, r"^\p{Nd}+~*");
    regex!(END, r"~*\p{Nd}+$");
    let text = text.replace('\n', "");
    let text = START.replace(strip(&text), "").into_owned();
    END.replace(&text, "").into_owned()
}

impl IgnoreTextProcessor {
    fn process(&self, document: &mut Document) -> Result<()> {
        let (mut first, mut last) = (Vec::new(), Vec::new());
        for i in 0..document.pages.len() {
            let mut blocks = document.page_contained(i, Some(&self.block_types));
            blocks.retain(|id| document.block(*id).structure.is_some());
            first.extend(blocks.first().copied());
            last.extend(blocks.last().copied());
        }
        self.hide_common(document, &first);
        self.hide_common(document, &last);
        Ok(())
    }

    fn hide_common(&self, document: &mut Document, blocks: &[BlockId]) {
        if blocks.len() < self.common_element_min_blocks {
            return;
        }
        let texts: Vec<String> = blocks.iter().map(|id| without_numbers(&document.raw_text(*id))).collect();
        let mut streaks: HashMap<&str, usize> = HashMap::new();
        for run in texts.chunk_by(|a, b| a == b) {
            let longest = streaks.entry(&run[0]).or_default();
            *longest = run.len().max(*longest);
        }
        let mut common = most_common(texts.iter().map(String::as_str));
        common.retain(|(text, count)| {
            let is_frequent = *count as f64 >= blocks.len() as f64 * self.common_element_threshold;
            (is_frequent || streaks[text] >= self.max_streak) && *count >= self.common_element_min_blocks
        });
        for (id, text) in blocks.iter().zip(&texts) {
            if common.iter().any(|(c, _)| fuzz_ratio(text, c) > self.text_match_threshold) {
                document.block_mut(*id).ignore_for_output = true;
            }
        }
    }
}

/// `str.isdigit`
fn is_digits(text: &str) -> bool {
    !text.is_empty() && text.chars().all(is_digit)
}

impl LineNumbersProcessor {
    fn process(&self, document: &mut Document) -> Result<()> {
        self.hide_spans(document);
        self.hide_line_ends(document);
        self.hide_blocks(document);
        Ok(())
    }

    /// Hides the first span of lines where most lines start with a number.
    fn hide_spans(&self, document: &mut Document) {
        for i in 0..document.pages.len() {
            let mut lines = document.page_contained(i, Some(&[BlockType::Line]));
            lines.retain(|id| document.block(*id).structure.is_some());
            let left = |id: &BlockId| document.block(*id).polygon.bbox()[0];
            let leftmost = |line: &BlockId| {
                let spans = document.contained(*line, Some(&[BlockType::Span]));
                spans.into_iter().reduce(|a, b| if left(&b) < left(&a) { b } else { a })
            };
            let is_number = |id: &BlockId| {
                let text = document.block(*id).span.as_ref().map_or("", |s| strip(&s.text));
                !text.is_empty() && text.chars().all(is_numeric)
            };
            let numbers: Vec<BlockId> = lines.iter().filter_map(leftmost).filter(is_number).collect();
            if !lines.is_empty() && numbers.len() as f64 / lines.len() as f64 > self.min_line_number_span_ratio {
                numbers.iter().for_each(|id| document.block_mut(*id).ignore_for_output = true);
            }
        }
    }

    /// Hides numbers at the start or the end of most lines of a block.
    fn hide_line_ends(&self, document: &mut Document) {
        for id in document.all_contained(Some(&self.block_types)) {
            let block = document.block(id);
            if block.structure.is_none() || block.structure().len() < self.min_lines_in_block {
                continue;
            }
            let (mut starts, mut ends) = (Vec::new(), Vec::new());
            for line in block.structure() {
                let spans = document.block(*line).structure();
                let [first, .., last] = spans else { continue };
                let length = pyext::len(&document.raw_text(*line)) as i64;
                let is_number = |id: &BlockId| {
                    let text = document.raw_text(*id);
                    let text = strip(&text);
                    is_digits(text) && length - pyext::len(text) as i64 > self.min_line_length
                };
                starts.extend(Some(*first).filter(is_number));
                ends.extend(Some(*last).filter(is_number));
            }
            let lines = block.structure().len() as f64;
            for numbers in [starts, ends] {
                if numbers.len() as f64 / lines > self.strip_numbers_threshold {
                    numbers.iter().for_each(|id| document.block_mut(*id).ignore_for_output = true);
                }
            }
        }
    }

    /// Hides tall blocks of numbers.
    fn hide_blocks(&self, document: &mut Document) {
        for id in document.all_contained(Some(&self.block_types)) {
            let text = document.raw_text(id);
            let tokens: Vec<&str> = split_ws(&text).collect();
            let numbers = tokens.iter().filter(|t| is_digits(t)).count();
            let [w, h] = document.block(id).polygon.size();
            if tokens.len() >= 4 && numbers as f64 / tokens.len() as f64 > self.strip_numbers_threshold && h > w {
                document.block_mut(id).ignore_for_output = true;
            }
        }
    }
}
