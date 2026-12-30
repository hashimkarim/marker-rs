//! Not in Marker: finds formulas on a page image and reads them as LaTeX.
//!
//! PP-DocLayoutV4 finds them, PP-FormulaNet plus-M reads them. What happens to
//! an image before the model and to the text after it is as in PaddleX 3.8,
//! `inference/models/formula_recognition`; `parity/formulas.sh` compares both.

mod detect;
mod latex;
mod read;

use std::path::Path;

use imgops::Gray;
use indra::{Formula, Result, with_threads};

use detect::Detector;
pub use read::{Reader, input, unpack};

/// An inline formula that is less than this many times as wide as it is high is
/// a symbol or two. Each reading takes about as long, and Indra reads those.
const MIN_WIDTH: f32 = 4.0;
/// Pixels around a formula that are read with it.
const MARGIN: f32 = 2.0;

/// The models.
pub struct Formulas {
    detector: Detector,
    reader: Reader,
}

impl Formulas {
    /// `layout` and `reader` are the folders of the two models.
    pub fn load(layout: &Path, reader: &Path) -> Result<Formulas> {
        let threads = cores::allowed();
        with_threads(threads, || {
            let detector = Detector::load(layout, threads)?;
            Ok(Formulas { detector, reader: Reader::load(reader, threads)? })
        })
    }

    /// The formulas of a page. Inline ones without LaTeX are left as they are.
    /// Works on all cores: a second copy of the reader makes pages full of
    /// formulas 15% faster, but takes 0.6 GB.
    pub fn of_page(&self, page: &Gray) -> Result<Vec<Formula>> {
        with_threads(cores::allowed(), || {
            let mut out = self.detector.find(page)?;
            for formula in &mut out {
                let [x0, y0, x1, y1] = formula.bbox;
                if !formula.display && x1 - x0 < MIN_WIDTH * (y1 - y0) {
                    continue;
                }
                let from = |v: f32| (v - MARGIN).max(0.0) as usize;
                let to = |v: f32| (v + MARGIN + 1.0).max(0.0) as usize;
                let latex = self.reader.read(&page.crop(from(x0), from(y0), to(x1), to(y1)))?;
                formula.latex = latex.map(|t| latex::join_names(t.trim())).filter(|t| is_whole(t));
            }
            out.retain(|f| !f.display || f.latex.is_some());
            Ok(out)
        })
    }
}

/// Whether LaTeX can stand between dollar signs.
fn is_whole(latex: &str) -> bool {
    let mut depth = 0;
    let mut chars = latex.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => drop(chars.next()),
            '{' => depth += 1,
            '}' if depth == 0 => return false,
            '}' => depth -= 1,
            '$' => return false,
            _ => {}
        }
    }
    depth == 0 && !latex.is_empty()
}

#[cfg(test)]
mod tests {
    use super::is_whole;

    #[test]
    fn latex_that_would_break_the_text_around_it_is_not_whole() {
        assert!(is_whole(r"\frac{a}{b}\}"));
        for broken in ["", "a$b", r"\frac{a}{b", "a}b{", r"\{a}"] {
            assert!(!is_whole(broken), "{broken}");
        }
    }
}
