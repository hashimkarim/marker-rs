use std::collections::HashMap;

use pyext::mean;

use super::kmeans::kmeans;
use super::simple_processor;
use crate::schema::{BlockId, BlockType, Document};
use crate::{Result, regex, settings};

settings! {
    /// Gives headings a level: larger ones a higher one.
    SectionHeaderProcessor {
        block_types: Vec<BlockType> = vec![BlockType::SectionHeader],
        level_count: usize = 4,
        merge_threshold: f64 = 0.25,
        default_level: usize = 2,
        height_tolerance: f64 = 0.99,
    }
}

simple_processor!(SectionHeaderProcessor, "SectionHeaderProcessor");

/// The ranges of line height that make a level, largest first.
pub fn bucket_headings(heights: &[f64], levels: usize, merge_threshold: f64) -> Vec<(f64, f64)> {
    if heights.len() <= levels {
        return Vec::new();
    }
    let labels = kmeans(heights, levels);
    let mut rows: Vec<(f64, usize)> = heights.iter().copied().zip(labels).collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mean_of = |label: usize| mean(&rows.iter().filter(|r| r.1 == label).map(|r| r.0).collect::<Vec<_>>());
    let means: Vec<f64> = (0..levels).map(mean_of).collect();
    let mut ranges: Vec<(f64, f64)> = Vec::new();
    let mut previous: Option<usize> = None;
    let mut starts_new = true;
    for &(height, label) in &rows {
        if let Some(previous) = previous.filter(|p| *p != label) {
            starts_new |= means[label] * merge_threshold < means[previous];
        }
        match ranges.last_mut() {
            Some(range) if !starts_new => range.1 = range.1.max(height),
            _ => ranges.push((height, height)),
        }
        starts_new = false;
        previous = Some(label);
    }
    ranges.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.total_cmp(&a.1)));
    ranges
}

impl SectionHeaderProcessor {
    fn process(&self, document: &mut Document) -> Result<()> {
        regex!(HEADING, r"(?i)<h(\p{Nd})");
        let ids: Vec<BlockId> = document
            .pages
            .iter()
            .flat_map(|p| &p.children)
            .filter(|b| self.block_types.contains(&b.kind()))
            .map(|b| b.id)
            .collect();
        let mut heights: Vec<(BlockId, f64)> = Vec::new();
        for id in ids {
            let height = document.line_height(id);
            let block = document.block_mut(id);
            if let Some(html) = block.html() {
                // The model that read it chose the level.
                if let Some(level) = HEADING.captures(html).and_then(|c| crate::util::py_int(&c[1]).ok()) {
                    block.heading_level = Some(level.min(6) as usize);
                }
            } else if block.structure().is_empty() {
                block.ignore_for_output = true;
                heights.push((id, 0.0));
            } else {
                heights.push((id, height));
            }
        }
        if self.level_count == 0 && !heights.is_empty() {
            return Err("level_count has to be at least 1".into());
        }
        let flat: Vec<f64> = heights.iter().map(|h| h.1).collect();
        let ranges = bucket_headings(&flat, self.level_count, self.merge_threshold);
        for (id, height) in HashMap::<BlockId, f64>::from_iter(heights) {
            let level = ranges.iter().position(|r| height > 0.0 && height >= r.0 * self.height_tolerance);
            let block = document.block_mut(id);
            block.heading_level = level.map(|l| l + 1).or(block.heading_level).or(Some(self.default_level));
        }
        Ok(())
    }
}
