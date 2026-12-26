//! What the model is asked. It was trained on exactly these words.

use serde_json::{Value, json};

pub const LAYOUT: &str = "Output the layout of this image as JSON. Each entry is a dict with \"label\", \"bbox\", and \"count\" fields. Bbox is x0 y0 x1 y1, normalized 0-1000.";
pub const BLOCK: &str = "OCR this block image to HTML.";
pub const FULL_PAGE: &str =
    "OCR this image to HTML. Each block is a div with data-label and data-bbox (x0 y0 x1 y1, normalized 0-1000).";

/// The model's labels and Surya's names for them.
pub const LABELS: [(&str, &str); 19] = [
    ("Caption", "Caption"),
    ("Footnote", "Footnote"),
    ("Equation-Block", "Equation"),
    ("List-Group", "ListGroup"),
    ("Page-Header", "PageHeader"),
    ("Page-Footer", "PageFooter"),
    ("Image", "Picture"),
    ("Section-Header", "SectionHeader"),
    ("Table", "Table"),
    ("Text", "Text"),
    ("Complex-Block", "Figure"),
    ("Code-Block", "Code"),
    ("Form", "Form"),
    ("Table-Of-Contents", "TableOfContents"),
    ("Figure", "Figure"),
    ("Chemical-Block", "ChemicalBlock"),
    ("Diagram", "Diagram"),
    ("Bibliography", "Bibliography"),
    ("Blank-Page", "BlankPage"),
];

/// Surya's name for a label of the model.
pub fn canonical(label: &str) -> &str {
    LABELS.iter().find(|l| l.0 == label).map_or(label, |l| l.1)
}

/// Blocks that hold text, which cannot be where the page is blank.
pub fn is_text(label: &str) -> bool {
    const TEXT: [&str; 8] =
        ["Text", "SectionHeader", "PageHeader", "PageFooter", "Caption", "Footnote", "Code", "Bibliography"];
    TEXT.contains(&label)
}

/// Blocks that are not read.
pub fn is_skipped(label: &str) -> bool {
    ["Figure", "Picture", "Diagram", "BlankPage"].contains(&label)
}

/// The form that a server can force the layout into.
pub fn layout_schema() -> Value {
    json!({
        "type": "array",
        "maxItems": 200,
        "items": {
            "type": "object",
            "properties": {
                "label": {"type": "string", "enum": LABELS.map(|l| l.0)},
                "bbox": {"type": "string", "pattern": "^[0-9]{1,4} [0-9]{1,4} [0-9]{1,4} [0-9]{1,4}$"},
                "count": {"type": "integer", "minimum": 0, "maximum": 10000},
            },
            "required": ["label", "bbox", "count"],
            "additionalProperties": false,
        },
    })
}
