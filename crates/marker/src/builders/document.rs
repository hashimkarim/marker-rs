use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use super::{LayoutBuilder, LineBuilder, OcrBuilder};
use crate::ocr::{Models, is_vlm_mode};
use crate::providers::Provider;
use crate::schema::{BlockType, Document, Method, Page};
use crate::{Result, settings};

settings! {
    DocumentBuilder {
        lowres_image_dpi: f64 = 96.0,
        highres_image_dpi: f64 = 192.0,
        disable_ocr: bool = false,
        mode: String = "balanced".into(),
        /// What the default processors crop from the high-resolution image.
        highres_block_types: Vec<BlockType> = vec![
            BlockType::Table, BlockType::Form, BlockType::TableOfContents, BlockType::Equation,
            BlockType::ChemicalBlock,
        ],
    }
}

impl DocumentBuilder {
    /// `after` is told when the layout is known, before pages are read.
    #[allow(clippy::too_many_arguments)]
    pub fn build(
        &self,
        provider: Rc<dyn Provider>,
        models: &Models,
        layout: &LayoutBuilder,
        line: &LineBuilder,
        ocr: &OcrBuilder,
        after: &mut impl FnMut(&str, &Document),
    ) -> Result<Document> {
        let disable_ocr = self.disable_ocr || self.mode == "no_ocr";
        // Indra renders the pages itself.
        let reads_pdf = !disable_ocr && layout.force_layout_block.is_none() && ocr.reads_pdf_with_indra(&*provider);
        let mut document = self.pages(provider.clone(), !reads_pdf)?;
        if reads_pdf {
            after("LayoutBuilder", &document);
            ocr.read_pdf(&mut document, &*provider, models)?;
            return Ok(document);
        }
        layout.build(&mut document, &*provider, models)?;
        line.build(&mut document, &*provider)?;
        self.render_highres(&document, &*provider)?;
        after("LayoutBuilder", &document);
        if !disable_ocr {
            ocr.build(&mut document, &*provider, models)?;
        }
        Ok(document)
    }

    /// The pages without blocks, if wanted with an image to find the layout on.
    fn pages(&self, provider: Rc<dyn Provider>, with_images: bool) -> Result<Document> {
        let numbers = provider.page_range();
        let images = if with_images { provider.images(numbers, self.lowres_image_dpi)? } else { Vec::new() };
        let mut images = images.into_iter();
        let pages = numbers.iter().map(|&number| {
            let mut page = Page::new(number, provider.page_bbox(number));
            page.lowres_image = images.next().map(|i| OnceLock::from(Arc::new(i))).unwrap_or_default();
            page.refs = provider.page_refs(number).to_vec();
            page.pdftext_page = provider.pdftext_page(number);
            page
        });
        Ok(Document {
            filepath: provider.path().to_owned(),
            pages: pages.collect(),
            table_of_contents: None,
            debug_data_path: None,
            lowres_image_dpi: self.lowres_image_dpi,
            highres_image_dpi: self.highres_image_dpi,
            provider: Some(provider.clone()),
        })
    }

    /// Renders the pages that need it in one go; others are rendered when an
    /// optional processor asks for them.
    fn render_highres(&self, document: &Document, provider: &dyn Provider) -> Result<()> {
        let needs = |page: &&Page| {
            page.block.method == Some(Method::Surya)
                || is_vlm_mode(&self.mode)
                || page.children.iter().any(|b| self.highres_block_types.contains(&b.kind()))
        };
        let pages: Vec<&Page> =
            document.pages.iter().filter(|p| p.highres_image.get().is_none()).filter(needs).collect();
        if pages.is_empty() {
            return Ok(());
        }
        let numbers: Vec<usize> = pages.iter().map(|p| p.number()).collect();
        for (page, image) in pages.iter().zip(provider.images(&numbers, self.highres_image_dpi)?) {
            page.highres_image.get_or_init(|| Arc::new(image));
        }
        Ok(())
    }
}
