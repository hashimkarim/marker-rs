use std::sync::Arc;

use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bbox(pub [f64; 4]);

impl Bbox {
    pub fn width(&self) -> f64 {
        self.0[2] - self.0[0]
    }

    pub fn height(&self) -> f64 {
        self.0[3] - self.0[1]
    }

    pub fn area(&self) -> f64 {
        self.width() * self.height()
    }

    pub fn center(&self) -> [f64; 2] {
        [(self.0[0] + self.0[2]) / 2.0, (self.0[1] + self.0[3]) / 2.0]
    }

    /// `Bbox(bbox, ensure_nonzero_area=True)`.
    pub fn inflated(&self) -> Self {
        let [x0, y0, x1, y1] = self.0;
        Self([x0, y0, py_max(x0, x1 + 1.0), py_max(y0, y1 + 1.0)])
    }

    pub fn merge(&mut self, other: &Self) {
        let o = other.0;
        if o[0] < self.0[0] {
            self.0[0] = o[0];
        }
        if o[1] < self.0[1] {
            self.0[1] = o[1];
        }
        if o[2] > self.0[2] {
            self.0[2] = o[2];
        }
        if o[3] > self.0[3] {
            self.0[3] = o[3];
        }
    }

    pub fn intersection_area(&self, other: &Self) -> f64 {
        let x = py_max(0.0, py_min(self.0[2], other.0[2]) - py_max(self.0[0], other.0[0]));
        let y = py_max(0.0, py_min(self.0[3], other.0[3]) - py_max(self.0[1], other.0[1]));
        x * y
    }

    pub fn intersection_pct(&self, other: &Self) -> f64 {
        let area = self.area();
        if area <= 0.0 { 0.0 } else { self.intersection_area(other) / area }
    }

    pub fn rotate(&self, page_width: f64, page_height: f64, rotation: i32) -> Self {
        let [x_min, y_min, x_max, y_max] = self.0;
        let [a, b, c, d] = match rotation {
            90 => [page_height - y_max, x_min, page_height - y_min, x_max],
            180 => [page_width - x_max, page_height - y_max, page_width - x_min, page_height - y_min],
            270 => [y_min, page_width - x_max, y_max, page_width - x_min],
            _ => return *self,
        };
        Self([py_min(a, c), py_min(b, d), py_max(a, c), py_max(b, d)])
    }

    pub fn rescale(&self, img_size: [f64; 2], page: &Page) -> Self {
        let w = if page.width != 0 { img_size[0] / page.width as f64 } else { 1.0 };
        let h = if page.height != 0 { img_size[1] / page.height as f64 } else { 1.0 };
        Self([self.0[0] * w, self.0[1] * h, self.0[2] * w, self.0[3] * h])
    }
}

/// `min(a, b)`: the first argument wins ties and NaN comparisons.
pub(crate) fn py_min(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}

/// `max(a, b)`: the first argument wins ties and NaN comparisons.
pub(crate) fn py_max(a: f64, b: f64) -> f64 {
    if b > a { b } else { a }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Font {
    pub name: String,
    pub flags: i32,
    pub size: f64,
    pub weight: i32,
}

#[derive(Debug, Clone)]
pub struct Char {
    pub bbox: Bbox,
    pub char: char,
    pub rotation: f64,
    pub font: Arc<Font>,
    pub char_idx: usize,
}

#[derive(Debug, Clone)]
pub struct Span {
    pub bbox: Bbox,
    pub text: String,
    pub font: Arc<Font>,
    pub rotation: f64,
    pub char_start_idx: usize,
    pub char_end_idx: usize,
    /// `None` is Python's `None`, which differs from an empty string: a link
    /// without a target still splits spans.
    pub url: Option<String>,
    pub superscript: bool,
    pub subscript: bool,
    pub chars: Vec<Char>,
    /// Made from a span with links. Python writes its keys in another order.
    pub from_links: bool,
}

#[derive(Debug, Clone)]
pub struct Line {
    pub spans: Vec<Span>,
    pub bbox: Bbox,
    pub rotation: f64,
}

#[derive(Debug, Clone)]
pub struct Block {
    pub lines: Vec<Line>,
    pub bbox: Bbox,
}

#[derive(Debug, Clone)]
pub struct Page {
    pub page: usize,
    pub bbox: [f64; 4],
    pub width: i64,
    pub height: i64,
    pub rotation: i32,
    pub blocks: Vec<Block>,
    pub refs: Vec<Reference>,
}

/// A link target on a page.
#[derive(Debug, Clone, PartialEq)]
pub struct Reference {
    pub idx: usize,
    pub page: i64,
    pub coord: Vec<f64>,
}

impl Reference {
    pub fn anchor(&self) -> String {
        format!("page-{}-{}", self.page, self.idx)
    }

    pub fn url(&self) -> String {
        format!("#{}", self.anchor())
    }
}

impl Font {
    fn to_json(&self) -> Value {
        json!({"name": self.name, "flags": self.flags, "size": self.size, "weight": self.weight})
    }
}

impl Page {
    /// The dictionary Python's `dictionary_output` returns for this page.
    pub fn to_json(&self, keep_chars: bool) -> Value {
        let span_json = |s: &Span| {
            let chars = || {
                s.chars
                    .iter()
                    .map(|c| {
                        json!({
                            "bbox": c.bbox.0,
                            "char": c.char,
                            "rotation": c.rotation,
                            "font": c.font.to_json(),
                            "char_idx": c.char_idx,
                        })
                    })
                    .collect::<Value>()
            };
            let mut v = json!({"bbox": s.bbox.0, "text": s.text});
            if s.from_links {
                v["rotation"] = json!(s.rotation);
            }
            v["font"] = s.font.to_json();
            v["rotation"] = json!(s.rotation);
            v["char_start_idx"] = json!(s.char_start_idx);
            v["char_end_idx"] = json!(s.char_end_idx);
            if s.from_links && keep_chars {
                v["chars"] = chars();
            }
            v["url"] = json!(s.url);
            v["superscript"] = json!(s.superscript);
            v["subscript"] = json!(s.subscript);
            if !s.from_links && keep_chars {
                v["chars"] = chars();
            }
            v
        };
        let blocks: Vec<Value> = self
            .blocks
            .iter()
            .map(|b| {
                let lines: Vec<Value> = b
                    .lines
                    .iter()
                    .map(|l| json!({"spans": l.spans.iter().map(span_json).collect::<Vec<_>>(), "bbox": l.bbox.0}))
                    .collect();
                json!({"lines": lines, "bbox": b.bbox.0})
            })
            .collect();
        let refs: Vec<Value> =
            self.refs.iter().map(|r| json!({"idx": r.idx, "page": r.page, "coord": r.coord})).collect();
        json!({
            "page": self.page, "bbox": self.bbox, "width": self.width, "height": self.height,
            "rotation": self.rotation, "blocks": blocks, "refs": refs,
        })
    }
}
