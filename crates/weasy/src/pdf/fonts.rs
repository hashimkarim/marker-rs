//! Fonts in the PDF file, with the glyphs that the document uses.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::ffi::{CStr, c_uint};
use std::rc::Rc;

use super::bitmap;
use super::canvas::Shared;
use super::md5::md5;
use super::object::{Dict, Handle, Object, Pdf, indirect, stream};
use super::sfnt::Tables;
use crate::text::ffi::{HbBlob, HbFace, PangoFont, PangoFontDescription, SCALE, api};

const NO_HINTING: c_uint = 1;
const RETAIN_GIDS: c_uint = 2;
const DESUBROUTINIZE: c_uint = 4;
const SET_OVERLAPS: c_uint = 0x10;
const PASS_UNKNOWN_TABLES: c_uint = 0x20;
const DROP_TABLES: c_uint = 3;
const STYLE_ITALIC: i32 = 2;

pub struct Font {
    pango: *mut PangoFont,
    pub face: *mut HbFace,
    description: *mut PangoFontDescription,
    /// In Pango's units.
    size: i32,
    style: i32,
    family: String,
    /// The settings of a variable font.
    variations: Vec<(String, f64)>,
    pub hash: String,
    /// The name in the file, with its slash.
    name: String,
    ascent: i64,
    descent: i64,
    flags: u32,
    tables: Vec<[u8; 4]>,
    pub is_bitmap: bool,
    pub has_png: bool,
    pub has_svg: bool,
    pub units_per_em: f64,
    /// The widths of the glyphs in use, in thousandths.
    pub widths: RefCell<BTreeMap<u32, i64>>,
    pub texts: RefCell<Texts>,
}

/// The text of each glyph, in the order of their first use.
#[derive(Default)]
pub struct Texts {
    known: HashMap<u32, usize>,
    list: Vec<(u32, String)>,
}

impl Texts {
    pub fn add(&mut self, glyph: u32, text: impl FnOnce() -> String) {
        self.known.entry(glyph).or_insert_with(|| {
            self.list.push((glyph, text()));
            self.list.len() - 1
        });
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        unsafe {
            (api().pango_font_description_free)(self.description);
            (api().g_object_unref)(self.pango.cast());
        }
    }
}

/// The data of a blob, which this frees.
pub(crate) fn blob_data(blob: *mut HbBlob) -> Vec<u8> {
    let mut length = 0;
    unsafe {
        let data = (api().hb_blob_get_data)(blob, &mut length);
        let copy =
            if data.is_null() { Vec::new() } else { std::slice::from_raw_parts(data.cast(), length as usize).to_vec() };
        (api().hb_blob_destroy)(blob);
        copy
    }
}

fn tag(name: &[u8; 4]) -> c_uint {
    u32::from_be_bytes(*name)
}

/// The number by which Pango knows a font, whatever its size.
pub(crate) fn font_key(font: *mut PangoFont) -> u32 {
    const SIZE_AND_GRAVITY: c_uint = 1 << 5 | 1 << 6;
    let api = api();
    unsafe {
        let description = (api.pango_font_describe)(font);
        (api.pango_font_description_unset_fields)(description, SIZE_AND_GRAVITY);
        let key = (api.pango_font_description_hash)(description);
        (api.pango_font_description_free)(description);
        key
    }
}

impl Font {
    pub(crate) fn new(font: *mut PangoFont) -> Font {
        let api = api();
        unsafe {
            (api.g_object_ref)(font.cast());
            let face = (api.pango_fc_font_map_get_hb_face)((api.pango_font_get_font_map)(font), font);
            let metrics = (api.pango_font_get_metrics)(font, std::ptr::null_mut());
            let description = (api.pango_font_describe)(font);
            let size = (api.pango_font_description_get_size)(description);
            let style = (api.pango_font_description_get_style)(description);
            let family = CStr::from_ptr((api.pango_font_description_get_family)(description));
            let mut variations = Vec::new();
            let text = (api.pango_font_description_get_variations)(description);
            if !text.is_null() {
                for part in CStr::from_ptr(text).to_string_lossy().split(',') {
                    if let Some((axis, value)) = part.split_once('=')
                        && let Ok(value) = value.parse::<f64>()
                    {
                        variations.push((axis.to_owned(), value));
                    }
                }
            }
            let setting = |name: &str| variations.iter().rev().find(|(axis, _)| axis == name).map(|(_, value)| *value);
            if let Some(weight) = setting("weight").filter(|w| *w != 0.0) {
                (api.pango_font_description_set_weight)(description, weight.round_ties_even() as i32);
            }
            if setting("ital").is_some_and(|v| v != 0.0) {
                (api.pango_font_description_set_style)(description, STYLE_ITALIC);
            } else if setting("slnt").is_some_and(|v| v != 0.0) {
                (api.pango_font_description_set_style)(description, 1);
            }
            if let Some(width) = setting("wdth") {
                let widths = [50.0, 62.5, 75.0, 87.5, 100.0, 112.5, 125.0, 150.0, 200.0];
                let distance = |i: &usize| (widths[*i] - width).abs();
                let nearest = (0..widths.len()).min_by(|a, b| distance(a).total_cmp(&distance(b)));
                (api.pango_font_description_set_stretch)(description, nearest.unwrap_or(4) as i32);
            }
            let text = (api.pango_font_description_to_string)(description);
            let full_name = CStr::from_ptr(text).to_bytes().to_vec();
            (api.g_free)(text.cast());
            let hash: String = md5(&full_name)[..6].iter().map(|byte| char::from(65 + byte % 26)).collect();
            let full_name = String::from_utf8_lossy(&full_name).into_owned();
            let mut fields: Vec<&str> = full_name.split(' ').collect();
            if fields.last().is_some_and(|last| last.contains('=')) {
                fields.pop();
            }
            if fields.pop().is_none() {
                fields = vec!["Unknown"];
            }
            let relative = |metric: i32| {
                if size == 0 { 0 } else { (f64::from(metric) / f64::from(size) * 1000.0) as i64 }
            };
            let ascent = relative((api.pango_font_metrics_get_ascent)(metrics));
            let descent = -relative((api.pango_font_metrics_get_descent)(metrics));
            (api.pango_font_metrics_unref)(metrics);
            let mut tags = [0; 100];
            let mut count = 100;
            (api.hb_face_get_table_tags)(face, 0, &mut count, tags.as_mut_ptr());
            let tables: Vec<[u8; 4]> = tags[..count as usize].iter().map(|tag| tag.to_be_bytes()).collect();
            // Its characters are its own, it is italic, it has serifs.
            let flags = 4 | if style != 0 { 64 } else { 0 } | if fields.contains(&"Serif") { 2 } else { 0 };
            Font {
                pango: font,
                face,
                size,
                style,
                family: family.to_string_lossy().into_owned(),
                name: format!("/{hash}+{}", fields.join("-")),
                hash,
                ascent,
                descent,
                flags,
                is_bitmap: tables.contains(b"EBDT") && tables.contains(b"EBLC"),
                tables,
                has_png: (api.hb_ot_color_has_png)(face) != 0,
                has_svg: (api.hb_ot_color_has_svg)(face) != 0,
                units_per_em: f64::from((api.hb_face_get_upem)(face)),
                variations,
                description,
                widths: RefCell::default(),
                texts: RefCell::default(),
            }
        }
    }

    fn data(&self) -> Vec<u8> {
        blob_data(unsafe { (api().hb_face_reference_blob)(self.face) })
    }

    /// The file with only these glyphs, for a font that does not vary.
    fn embedded(&self, glyphs: &[u32]) -> Vec<u8> {
        let mut data = self.data();
        if let Some(subset) = self.subset(glyphs) {
            data = subset;
        }
        if self.has_png || self.has_svg {
            // The images are drawn on their own.
            data = Tables::read(&data).map(|tables| tables.without_glyphs().write()).unwrap_or(data);
        }
        data
    }

    fn subset(&self, glyphs: &[u32]) -> Option<Vec<u8>> {
        let last = *glyphs.last()?;
        let api = api();
        unsafe {
            let subset = |face: *mut HbFace, glyphs: &[u32], flags: c_uint, prepare: &dyn Fn(_)| {
                let input = (api.hb_subset_input_create_or_fail)();
                if input.is_null() {
                    return std::ptr::null_mut();
                }
                let set = (api.hb_subset_input_glyph_set)(input);
                (api.hb_set_add_sorted_array)(set, glyphs.as_ptr(), glyphs.len() as c_uint);
                let flags = flags | PASS_UNKNOWN_TABLES | DESUBROUTINIZE;
                (api.hb_subset_input_set_flags)(input, flags);
                prepare(input);
                let new = (api.hb_subset_or_fail)(face, input);
                (api.hb_subset_input_destroy)(input);
                new
            };
            let drop_tables = |input| {
                let mut names =
                    [b"BASE", b"DSIG", b"EBDT", b"EBLC", b"EBSC", b"GPOS", b"GSUB", b"JSTF", b"LTSH", b"PCLT", b"SVG "]
                        .map(tag);
                names.sort_unstable();
                let set = (api.hb_subset_input_set)(input, DROP_TABLES);
                (api.hb_set_add_sorted_array)(set, names.as_ptr(), names.len() as c_uint);
            };
            let first = subset(self.face, glyphs, RETAIN_GIDS, &drop_tables);
            if first.is_null() {
                return None;
            }
            // Now the empty glyphs after the last one go away.
            let kept: Vec<u32> = (0..=last).collect();
            let mut face = subset(first, &kept, NO_HINTING, &drop_tables);
            (api.hb_face_destroy)(first);
            if face.is_null() {
                return None;
            }
            if self.tables.contains(b"fvar") {
                let data = blob_data((api.hb_face_reference_blob)(face));
                let axes = Tables::read(&data).map(|tables| tables.axes()).unwrap_or_default();
                let settings = self.settings(&axes);
                let pin = |input| {
                    for axis in &axes {
                        let setting = settings.iter().rev().find(|(name, _)| name.as_bytes() == axis.tag);
                        match setting {
                            Some((_, value)) => {
                                (api.hb_subset_input_pin_axis_location)(input, face, tag(&axis.tag), *value as f32)
                            }
                            None => (api.hb_subset_input_pin_axis_to_default)(input, face, tag(&axis.tag)),
                        };
                    }
                };
                let fixed = subset(face, &kept, RETAIN_GIDS | NO_HINTING | SET_OVERLAPS, &pin);
                if !fixed.is_null() {
                    (api.hb_face_destroy)(face);
                    face = fixed;
                }
            }
            let data = blob_data((api.hb_face_reference_blob)(face));
            (api.hb_face_destroy)(face);
            (!data.is_empty()).then_some(data)
        }
    }

    /// Where the font is on its axes.
    fn settings(&self, axes: &[super::sfnt::Axis]) -> Vec<(String, f64)> {
        let mut settings = self.variations.clone();
        let mut add = |name: &str, value: f64| {
            if !settings.iter().any(|(axis, _)| axis == name) {
                settings.push((name.to_owned(), value));
            }
        };
        add("wght", unsafe { (api().pango_font_description_get_weight)(self.description) }.into());
        add("opsz", f64::from(self.size) / SCALE);
        let slant = axes.iter().find(|axis| &axis.tag == b"slnt" && self.style == 1);
        add("slnt", slant.map_or(0.0, |axis| if axis.max == 0.0 { axis.min } else { axis.max }));
        add("ital", if self.style == STYLE_ITALIC { 1.0 } else { 0.0 });
        settings
    }

    fn to_unicode(&self) -> Vec<u8> {
        let texts = &self.texts.borrow().list;
        let mut out = "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo\n\
            << /Registry (Adobe)\n/Ordering (UCS)\n/Supplement 0\n>> def\n/CMapName /Adobe-Identity-UCS def\n\
            /CMapType 2 def\n1 begincodespacerange\n<0000> <ffff>\nendcodespacerange\n"
            .to_owned();
        out += &format!("{} beginbfchar\n", texts.len());
        for (glyph, text) in texts {
            let codes: String = text.encode_utf16().map(|unit| format!("{unit:04x}")).collect();
            out += &format!("<{glyph:04x}> <{codes}>\n");
        }
        out += "endbfchar\nendcmap\nCMapName currentdict /CMap defineresource pop\nend\nend";
        out.into_bytes()
    }

    fn describe(&self, dict: &mut Dict, pdf: &mut Pdf, file: &Handle, is_otf: bool) {
        let widths = self.widths.borrow();
        let is_fixed = widths.len() > 1 && widths.values().all(|w| Some(w) == widths.values().next());
        let max_x = widths.values().copied().max().unwrap_or(0);
        let number = |value: i64| Object::Number(value as f64);
        let bounds: Vec<Object> = [0, self.descent, max_x, self.ascent].into_iter().map(number).collect();
        let mut descriptor = Dict::new([
            ("Type", "/FontDescriptor".into()),
            ("FontName", self.name.clone().into()),
            ("FontFamily", Object::Text(self.family.clone())),
            ("Flags", number((self.flags + u32::from(is_fixed)).into())),
            ("FontBBox", bounds.into()),
            ("ItalicAngle", 0usize.into()),
            ("Ascent", number(self.ascent)),
            ("Descent", number(self.descent)),
            ("CapHeight", number(self.ascent)),
            ("StemV", 80usize.into()),
            ("StemH", 80usize.into()),
            (if is_otf { "FontFile3" } else { "FontFile2" }, file.into()),
        ]);
        if is_otf {
            descriptor.set("Subtype", "/OpenType");
        }
        let descriptor = indirect(descriptor);
        pdf.add(&descriptor);
        let mut groups: Vec<(u32, Vec<Object>)> = Vec::new();
        for (glyph, width) in widths.iter() {
            match groups.last_mut() {
                Some((first, group)) if *first + group.len() as u32 == *glyph => group.push(number(*width)),
                _ => groups.push((*glyph, vec![number(*width)])),
            }
        }
        let groups = groups.into_iter().flat_map(|(first, group)| [number(first.into()), group.into()]);
        let system = Dict::new([
            ("Registry", Object::Text("Adobe".into())),
            ("Ordering", Object::Text("Identity".into())),
            ("Supplement", 0usize.into()),
        ]);
        let inner = indirect(Dict::new([
            ("Type", "/Font".into()),
            ("Subtype", if is_otf { "/CIDFontType0" } else { "/CIDFontType2" }.into()),
            ("BaseFont", self.name.clone().into()),
            ("CIDSystemInfo", system.into()),
            ("CIDToGIDMap", "/Identity".into()),
            ("W", groups.collect::<Vec<_>>().into()),
            ("FontDescriptor", (&descriptor).into()),
        ]));
        pdf.add(&inner);
        dict.set("Encoding", "/Identity-H");
        dict.set("DescendantFonts", Object::Array(vec![(&inner).into()]));
    }
}

/// Adds all fonts to the file, and a list of them.
pub fn add_fonts(pdf: &mut Pdf, shared: &Shared) -> Handle {
    let fonts: Vec<Rc<Font>> = shared.used_fonts.borrow().iter().map(|(_, font)| font.clone()).collect();
    let mut files: Vec<(&str, Handle, bool)> = Vec::new();
    for font in &fonts {
        if font.is_bitmap || files.iter().any(|(hash, ..)| **hash == font.hash) {
            continue;
        }
        // Different fonts can have the same name.
        let same = fonts.iter().filter(|other| other.hash == font.hash);
        let mut glyphs: Vec<u32> =
            same.flat_map(|f| f.texts.borrow().list.iter().map(|(glyph, _)| *glyph).collect::<Vec<_>>()).collect();
        glyphs.sort_unstable();
        glyphs.dedup();
        let data = font.embedded(&glyphs);
        let is_otf = data.starts_with(b"OTTO");
        let extra = if is_otf {
            Dict::new([("Subtype", "/OpenType".into())])
        } else {
            Dict::new([("Length1", data.len().into())])
        };
        let file = stream(extra, data);
        pdf.add(&file);
        files.push((&font.hash, file, is_otf));
    }
    let mut list = Dict::default();
    for font in &fonts {
        let texts = stream(Dict::default(), font.to_unicode());
        pdf.add(&texts);
        let mut dict = Dict::new([
            ("Type", "/Font".into()),
            ("Subtype", if font.is_bitmap { "/Type3" } else { "/Type0" }.into()),
            ("BaseFont", font.name.clone().into()),
            ("ToUnicode", (&texts).into()),
        ]);
        if let Some((_, file, is_otf)) = files.iter().find(|(hash, ..)| **hash == font.hash) {
            font.describe(&mut dict, pdf, file, *is_otf);
        } else {
            let mut glyphs: Vec<u32> = font.texts.borrow().list.iter().map(|(glyph, _)| *glyph).collect();
            glyphs.sort_unstable();
            bitmap::describe(&mut dict, pdf, &font.data(), &glyphs, &font.widths.borrow());
        }
        let handle = indirect(dict);
        pdf.add(&handle);
        list.set(&font.hash, &handle);
    }
    let list = indirect(list);
    pdf.add(&list);
    list
}
