//! Improve a document after its blocks are known.

mod blocks;
mod debug;
mod equation;
mod headings;
mod kmeans;
mod lists;
pub mod llm;
mod marginalia;
mod quotes;
mod repeated;
mod table;
mod text;

use crate::Result;
use crate::ocr::Models;
use crate::schema::Document;
use crate::services::Service;

pub use blocks::{
    BlankPageProcessor, BlockRelabelProcessor, CodeProcessor, DocumentTocProcessor, FootnoteProcessor,
    PageHeaderProcessor, ReferenceProcessor,
};
pub use debug::DebugProcessor;
pub use equation::{EquationProcessor, fix_latex};
pub use headings::{SectionHeaderProcessor, bucket_headings};
pub use lists::ListProcessor;
pub use marginalia::MarginaliaProcessor;
pub use quotes::BlockquoteProcessor;
pub use repeated::{IgnoreTextProcessor, LineNumbersProcessor, fuzz_ratio};
pub use table::TableProcessor;
pub use text::{LineMergeProcessor, TextProcessor};

/// What processors use besides the document.
pub struct Context<'a> {
    pub models: &'a Models,
    /// The language model that corrects what was read, if one is set up.
    pub llm: Option<&'a dyn Service>,
}

/// One step after the blocks of a document are known.
pub trait Processor {
    /// The name of the Python class.
    fn name(&self) -> &'static str;

    fn run(&self, document: &mut Document, context: &Context) -> Result<()>;
}

/// Implements [`Processor`] for steps that need nothing but the document.
macro_rules! simple_processor {
    ($type:ident, $name:literal) => {
        impl $crate::processors::Processor for $type {
            fn name(&self) -> &'static str {
                $name
            }

            fn run(
                &self,
                document: &mut $crate::schema::Document,
                _: &$crate::processors::Context,
            ) -> $crate::Result<()> {
                self.process(document)
            }
        }
    };
}
pub(crate) use simple_processor;
