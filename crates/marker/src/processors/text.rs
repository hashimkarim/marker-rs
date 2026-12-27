use pyext::{category, strip};

use super::lists::is_in_first_quadrant;
use super::simple_processor;
use crate::schema::{BlockId, BlockType, Document};
use crate::util::intersection_area;
use crate::{Result, settings};

settings! {
    /// Marks paragraphs that go on in the next column or on the next page.
    TextProcessor {
        block_types: Vec<BlockType> = vec![BlockType::Text, BlockType::TextInlineMath],
        column_gap_ratio: f64 = 0.02,
    }
}

settings! {
    /// Joins the pieces of lines that maths cut up, before an LLM reads them.
    LineMergeProcessor {
        block_types: Vec<BlockType> = vec![
            BlockType::Text,
            BlockType::TextInlineMath,
            BlockType::Caption,
            BlockType::Footnote,
            BlockType::SectionHeader,
        ],
        min_merge_pct: f64 = 0.015,
        block_expand_threshold: f64 = 0.05,
        intersection_pct_threshold: f64 = 0.5,
        vertical_overlap_pct_threshold: f64 = 0.8,
        use_llm: bool = false,
    }
}

simple_processor!(TextProcessor, "TextProcessor");
simple_processor!(LineMergeProcessor, "LineMergeProcessor");

fn ends_with_hyphen(text: &str) -> bool {
    let mut last = strip(text).chars().rev();
    matches!(last.next(), Some('-' | '—' | '¬'))
        && last.next().is_some_and(|c| c == '|' || matches!(category(c), "Ll" | "Nd"))
}

impl TextProcessor {
    fn process(&self, document: &mut Document) -> Result<()> {
        for id in document.all_contained(Some(&self.block_types)) {
            if document.block(id).structure().len() >= 2 && self.continues(document, id) {
                document.block_mut(id).has_continuation = true;
            }
        }
        Ok(())
    }

    fn continues(&self, document: &Document, id: BlockId) -> bool {
        let Some(next) = document.next_block(id, &[BlockType::PageHeader, BlockType::PageFooter]) else {
            return false;
        };
        let (block, after) = (document.block(id), document.block(next));
        if !self.block_types.contains(&next.kind) || after.structure.is_none() || after.ignore_for_output {
            return false;
        }
        let (a, b) = (block.polygon.bbox(), after.polygon.bbox());
        let is_next = if next.page == id.page {
            let gap = block.polygon.width() * self.column_gap_ratio;
            b[1].floor() <= a[1].ceil() && b[0] > a[2] + gap
        } else {
            is_in_first_quadrant(document, next)
        };
        if !is_next {
            return false;
        }
        let boxes = |ids: &[BlockId]| ids.iter().map(|l| document.block(*l).polygon.bbox()).collect::<Vec<_>>();
        let below = boxes(after.structure());
        let left = below.iter().map(|b| b[0]).fold(f64::INFINITY, f64::min).ceil();
        if below.first().is_none_or(|first| first[0] > left) {
            return false;
        }
        let lines: Vec<BlockId> =
            block.structure().iter().filter(|l| document.block(**l).polygon.width() > 1.0).copied().collect();
        let own = boxes(&lines);
        let right = own.iter().map(|b| b[2]).fold(f64::NEG_INFINITY, f64::max).floor();
        let Some((last, last_box)) = lines.last().zip(own.last()) else { return false };
        last_box[2] >= right || ends_with_hyphen(&document.raw_text(*last))
    }
}

impl LineMergeProcessor {
    fn process(&self, document: &mut Document) -> Result<()> {
        if !self.use_llm {
            return Ok(());
        }
        for id in document.all_contained(Some(&self.block_types)) {
            if document.block(id).structure().len() >= 2 {
                self.merge_lines(document, id);
            }
        }
        Ok(())
    }

    fn merge_lines(&self, document: &mut Document, id: BlockId) {
        let mut lines = document.contained(id, Some(&[BlockType::Line]));
        // Vertical lines stay as they are.
        lines.retain(|l| {
            let [w, h] = document.block(*l).polygon.size();
            w * 5.0 > h
        });
        let polygons: Vec<_> = lines.iter().map(|l| document.block(*l).polygon).collect();
        let boxes: Vec<_> = polygons.iter().map(|p| p.expand(self.block_expand_threshold, 0.0).bbox()).collect();
        let mut runs: Vec<Vec<usize>> = Vec::new();
        let mut run: Vec<usize> = Vec::new();
        for (i, polygon) in polygons.iter().enumerate() {
            let Some(&first) = run.first() else {
                run.push(i);
                continue;
            };
            // Only what is on the left counts.
            let shared = |j: usize| if j == i || j == i + 1 { 0.0 } else { intersection_area(&boxes[i], &boxes[j]) };
            let with_run = run.iter().fold(0.0, |a, &j| a + shared(j));
            let with_all = (0..boxes.len()).fold(0.0, |a, j| a + shared(j));
            let (a, b) = (polygons[first].bbox(), polygon.bbox());
            let height = (a[3].min(b[3]) - a[1].max(b[1])).max(0.0);
            if with_run / polygon.area().max(1.0) >= self.min_merge_pct
                && height / polygon.height().max(1.0) > self.vertical_overlap_pct_threshold
                && with_run / with_all.max(1.0) > self.intersection_pct_threshold
            {
                run.push(i);
            } else {
                runs.push(std::mem::take(&mut run));
            }
        }
        runs.push(run);
        for run in runs.iter().filter(|r| r.len() > 1) {
            for &i in &run[1..] {
                let other = document.block_mut(lines[i]);
                other.removed = true;
                let (polygon, structure) = (other.polygon, other.structure.clone());
                let line = document.block_mut(lines[run[0]]);
                line.polygon = line.polygon.merge([&polygon]);
                if let Some(structure) = structure {
                    line.structure.get_or_insert_default().extend(structure);
                }
                document.block_mut(id).remove_from_structure(&[lines[i]]);
            }
            // Text rarely comes in such pieces, unless it is maths.
            document.block_mut(lines[run[0]]).has_math = true;
        }
    }
}
