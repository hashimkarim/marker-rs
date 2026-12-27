//! Surya's pages as Marker's.

use std::sync::Arc;

use imgops::Rgb;
use surya::Manager;

use super::{BlockResult, LayoutBox, LayoutResult, PageResult};
use crate::Result;
use crate::schema::Polygon;

fn size(image: &Rgb) -> [f64; 2] {
    [image.w as f64, image.h as f64]
}

fn borrow(images: &[Arc<Rgb>]) -> Vec<&Rgb> {
    images.iter().map(Arc::as_ref).collect()
}

pub fn layout(manager: &Manager, images: &[Arc<Rgb>]) -> Result<Vec<LayoutResult>> {
    let layouts = surya::layout(manager, &borrow(images))?;
    let result = |(layout, image): (surya::Layout, &Arc<Rgb>)| LayoutResult {
        boxes: layout
            .boxes
            .into_iter()
            .map(|b| LayoutBox {
                polygon: Polygon::new(b.polygon),
                label: b.label,
                count: b.count,
                confidence: b.confidence,
            })
            .collect(),
        size: size(image),
        error: layout.error,
    };
    Ok(layouts.into_iter().zip(images).map(result).collect())
}

pub fn read(
    manager: &Manager,
    images: &[Arc<Rgb>],
    layouts: Option<&[LayoutResult]>,
    full_page: bool,
) -> Result<Vec<PageResult>> {
    let to_surya = |layout: &LayoutResult| surya::Layout {
        boxes: layout
            .boxes
            .iter()
            .map(|b| surya::LayoutBox {
                polygon: b.polygon.corners,
                label: b.label.clone(),
                count: b.count,
                confidence: b.confidence,
            })
            .collect(),
        error: layout.error,
    };
    let layouts: Option<Vec<surya::Layout>> = layouts.map(|l| l.iter().map(to_surya).collect());
    let pages = surya::read(manager, &borrow(images), layouts.as_deref(), full_page)?;
    let result = |(page, image): (surya::PageResult, &Arc<Rgb>)| PageResult {
        blocks: page
            .blocks
            .into_iter()
            .map(|b| BlockResult {
                polygon: Polygon::new(b.polygon),
                label: b.label,
                html: b.html,
                skipped: b.skipped,
                error: b.error,
            })
            .collect(),
        size: size(image),
    };
    Ok(pages.into_iter().zip(images).map(result).collect())
}
