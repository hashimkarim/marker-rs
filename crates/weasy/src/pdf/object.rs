//! What PDF files consist of, and how they are written.

use std::cell::{Cell, RefCell};
use std::io::Write;
use std::rc::Rc;

use flate2::Compression;
use flate2::write::ZlibEncoder;

#[derive(Debug, Clone)]
pub enum Object {
    Number(f64),
    /// A name with its slash, or a keyword.
    Raw(String),
    Text(String),
    Array(Vec<Object>),
    Dict(Dict),
    Reference(Handle),
}

impl From<f64> for Object {
    fn from(number: f64) -> Object {
        Object::Number(number)
    }
}

impl From<usize> for Object {
    fn from(number: usize) -> Object {
        Object::Number(number as f64)
    }
}

impl From<&str> for Object {
    fn from(name: &str) -> Object {
        Object::Raw(name.to_owned())
    }
}

impl From<String> for Object {
    fn from(name: String) -> Object {
        Object::Raw(name)
    }
}

impl From<Dict> for Object {
    fn from(dict: Dict) -> Object {
        Object::Dict(dict)
    }
}

impl From<&Handle> for Object {
    fn from(handle: &Handle) -> Object {
        Object::Reference(handle.clone())
    }
}

impl<T: Into<Object>> From<Vec<T>> for Object {
    fn from(values: Vec<T>) -> Object {
        Object::Array(values.into_iter().map(Into::into).collect())
    }
}

impl<T: Into<Object> + Copy, const N: usize> From<[T; N]> for Object {
    fn from(values: [T; N]) -> Object {
        Object::Array(values.into_iter().map(Into::into).collect())
    }
}

/// Entries in the order in which they were added.
#[derive(Debug, Clone, Default)]
pub struct Dict(pub Vec<(String, Object)>);

impl Dict {
    pub fn new<const N: usize>(entries: [(&str, Object); N]) -> Dict {
        Dict(entries.into_iter().map(|(key, value)| (key.to_owned(), value)).collect())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut Object> {
        self.0.iter_mut().find(|(k, _)| k == key).map(|(_, value)| value)
    }

    pub fn set(&mut self, key: &str, value: impl Into<Object>) {
        let value = value.into();
        match self.get_mut(key) {
            Some(old) => *old = value,
            None => self.0.push((key.to_owned(), value)),
        }
    }
}

/// The content of a stream.
#[derive(Debug, Clone)]
pub struct Content {
    pub data: Vec<u8>,
    /// Images have their own compression.
    pub is_compressed: bool,
}

/// An object with a number that others can refer to.
#[derive(Debug, Default)]
pub struct Indirect {
    pub number: Cell<usize>,
    pub value: RefCell<Option<Object>>,
    pub content: RefCell<Option<Content>>,
}

pub type Handle = Rc<Indirect>;

pub fn indirect(value: impl Into<Object>) -> Handle {
    Rc::new(Indirect { number: Cell::new(0), value: RefCell::new(Some(value.into())), content: RefCell::new(None) })
}

pub fn stream(extra: Dict, data: Vec<u8>) -> Handle {
    let handle = indirect(extra);
    *handle.content.borrow_mut() = Some(Content { data, is_compressed: false });
    handle
}

impl Indirect {
    pub fn set(&self, key: &str, value: impl Into<Object>) {
        self.edit(|dict| dict.set(key, value));
    }

    pub fn edit(&self, edit: impl FnOnce(&mut Dict)) {
        if let Some(Object::Dict(dict)) = &mut *self.value.borrow_mut() {
            edit(dict);
        }
    }
}

/// A number, with at most six decimals.
pub fn write_number(out: &mut Vec<u8>, number: f64) {
    if number.fract() == 0.0 {
        // Without the sign of zero.
        let _ = write!(out, "{:.0}", number + 0.0);
    } else {
        let start = out.len();
        let _ = write!(out, "{number:.6}");
        while out.len() > start && out.last() == Some(&b'0') {
            out.pop();
        }
    }
}

pub fn write_text(out: &mut Vec<u8>, text: &str) {
    if text.is_ascii() {
        out.push(b'(');
        for byte in text.bytes() {
            if matches!(byte, b'\\' | b'(' | b')') {
                out.push(b'\\');
            }
            out.push(byte);
        }
        out.push(b')');
    } else {
        out.extend(b"<feff");
        for unit in text.encode_utf16() {
            let _ = write!(out, "{unit:04x}");
        }
        out.push(b'>');
    }
}

impl Object {
    /// As in a file.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.write(&mut out);
        out
    }

    fn write(&self, out: &mut Vec<u8>) {
        match self {
            Object::Number(number) => write_number(out, *number),
            Object::Raw(text) => out.extend(text.bytes()),
            Object::Text(text) => write_text(out, text),
            Object::Array(items) => {
                out.push(b'[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(b' ');
                    }
                    item.write(out);
                }
                out.push(b']');
            }
            Object::Dict(dict) => {
                out.extend(b"<<");
                for (key, value) in &dict.0 {
                    out.push(b'/');
                    out.extend(key.bytes());
                    out.push(b' ');
                    value.write(out);
                }
                out.extend(b">>");
            }
            Object::Reference(handle) => {
                let _ = write!(out, "{} 0 R", handle.number.get());
            }
        }
    }
}

fn compress(data: &[u8]) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    // Writing to memory does not fail.
    let _ = encoder.write_all(data);
    encoder.finish().unwrap_or_default()
}

/// The objects of a file, by number. The first one stays free.
pub struct Pdf {
    pub objects: Vec<Handle>,
    pub pages: Vec<Handle>,
    /// The parent of all pages.
    pub page_tree: Handle,
    pub catalog: Handle,
    pub info: Dict,
}

impl Drop for Pdf {
    fn drop(&mut self) {
        // The objects refer to each other.
        self.objects.iter().for_each(|object| *object.value.borrow_mut() = None);
    }
}

impl Pdf {
    pub fn new() -> Pdf {
        let page_tree = indirect(Dict::new([
            ("Type", "/Pages".into()),
            ("Kids", Object::Array(Vec::new())),
            ("Count", 0usize.into()),
        ]));
        let catalog = indirect(Dict::new([("Type", "/Catalog".into()), ("Pages", (&page_tree).into())]));
        let mut pdf = Pdf {
            objects: vec![Handle::default()],
            pages: Vec::new(),
            page_tree: page_tree.clone(),
            catalog: catalog.clone(),
            info: Dict::default(),
        };
        pdf.add(&page_tree);
        pdf.add(&catalog);
        pdf
    }

    pub fn add(&mut self, object: &Handle) {
        object.number.set(self.objects.len());
        self.objects.push(object.clone());
    }

    pub fn add_page(&mut self, page: &Handle) {
        self.add(page);
        self.pages.push(page.clone());
        self.page_tree.set("Count", self.pages.len());
        self.page_tree.set("Kids", self.pages.iter().map(Object::from).collect::<Vec<_>>());
    }

    pub fn write(mut self) -> Vec<u8> {
        let info = indirect(std::mem::take(&mut self.info));
        self.add(&info);
        let mut out = b"%PDF-1.7\n%\xf0\x9f\x96\xa4\n".to_vec();
        // Where each object is: in the file, or in the stream of objects.
        let mut places = vec![(0u8, 0usize, 65535usize)];
        let mut packed: Vec<(usize, Vec<u8>)> = Vec::new();
        let start = |out: &mut Vec<u8>, number: usize| {
            let at = out.len();
            let _ = writeln!(out, "{number} 0 obj");
            (1, at, 0)
        };
        let object_stream = self.objects.len();
        for (number, object) in self.objects.iter().enumerate().skip(1) {
            let value = object.value.borrow();
            let Some(content) = &*object.content.borrow() else {
                let mut data = Vec::new();
                value.iter().for_each(|value| value.write(&mut data));
                places.push((2, object_stream, packed.len()));
                packed.push((number, data));
                continue;
            };
            places.push(start(&mut out, number));
            let extra = if let Some(Object::Dict(dict)) = &*value { dict.clone() } else { Dict::default() };
            write_stream(&mut out, extra, content);
        }
        let mut index = String::new();
        let mut data = Vec::new();
        for (number, object) in &packed {
            index += &format!("{number} {} ", data.len());
            data.extend(object);
            data.push(b'\n');
        }
        let index = index.trim_end();
        let extra = Dict::new([
            ("Type", "/ObjStm".into()),
            ("N", packed.len().into()),
            ("First", (index.len() + 1).into()),
        ]);
        let mut content = index.as_bytes().to_vec();
        content.push(b'\n');
        content.append(&mut data);
        places.push(start(&mut out, object_stream));
        write_stream(&mut out, extra, &Content { data: content, is_compressed: false });

        // The table of all places is an object itself.
        let table = object_stream + 1;
        let table_at = out.len();
        places.push(start(&mut out, table));
        let mut data = Vec::new();
        for (kind, at, extra) in &places {
            data.push(*kind);
            data.extend((*at as u64).to_be_bytes());
            data.extend((*extra as u32).to_be_bytes());
        }
        let extra = Dict::new([
            ("Type", "/XRef".into()),
            ("Index", [0, table + 1].into()),
            ("W", [1usize, 8, 4].into()),
            ("Size", (table + 1).into()),
            ("Root", (&self.catalog).into()),
            ("Info", (&info).into()),
        ]);
        write_stream(&mut out, extra, &Content { data, is_compressed: false });
        let _ = write!(out, "startxref\n{table_at}\n%%EOF\n");
        out
    }
}

fn write_stream(out: &mut Vec<u8>, mut extra: Dict, content: &Content) {
    let compressed;
    let data = if content.is_compressed {
        &content.data
    } else {
        extra.set("Filter", "/FlateDecode");
        compressed = compress(&content.data);
        &compressed
    };
    extra.set("Length", data.len());
    Object::Dict(extra).write(out);
    out.extend(b"\nstream\n");
    out.extend(data);
    out.extend(b"\nendstream\nendobj\n");
}
