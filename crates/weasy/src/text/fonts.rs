//! The fonts of a document: those of the system and its `@font-face` rules.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::io::Read;
use std::path::PathBuf;
use std::rc::Rc;

use tempfile::TempDir;

use super::ffi::{self, FcConfig, PangoFont, PangoFontDescription, PangoFontMap, api};
use crate::css::property::Property as P;
use crate::css::sheet::FontFace;
use crate::css::style::Style;
use crate::css::value::Value;

/// OpenType features and their values, in the order in which they were set.
pub type Features = Vec<(String, i64)>;

/// Text for C, without the characters that would end it.
pub fn c_text(text: &str) -> CString {
    CString::new(text.replace('\0', "")).unwrap_or_default()
}

/// The height of lines and their baselines, by font.
type Struts = RefCell<HashMap<String, (f64, f64)>>;

pub struct Fonts {
    pub(super) map: *mut PangoFontMap,
    /// `None` for the fonts of the system alone, which have no features.
    document: Option<(*mut FcConfig, TempDir)>,
    /// Which rules have been read, and the files of their fonts.
    faces: RefCell<Vec<(FontFace, PathBuf)>>,
    pub(super) struts: Struts,
}

impl Drop for Fonts {
    fn drop(&mut self) {
        // The map has the only reference to the configuration.
        unsafe { (api().g_object_unref)(self.map.cast()) };
    }
}

impl Fonts {
    /// The fonts of the system, to compute styles.
    pub fn of_system() -> Rc<Fonts> {
        thread_local! {
            static SYSTEM: Rc<Fonts> = Rc::new(Fonts {
                map: unsafe { (api().pango_ft2_font_map_new)() },
                document: None,
                faces: RefCell::default(),
                struts: RefCell::default(),
            });
        }
        SYSTEM.with(Rc::clone)
    }

    pub fn new() -> Result<Fonts, String> {
        let api = ffi::load()?;
        let folder = tempfile::Builder::new().prefix("weasyprint-").tempdir().map_err(|e| e.to_string())?;
        let (map, config) = unsafe {
            let config = (api.FcInitLoadConfigAndFonts)();
            let map = (api.pango_ft2_font_map_new)();
            (api.pango_fc_font_map_set_config)(map, config);
            // The map has its own reference.
            (api.FcConfigDestroy)(config);
            (map, config)
        };
        Ok(Fonts { map, document: Some((config, folder)), faces: RefCell::default(), struts: RefCell::default() })
    }

    pub(super) fn has_features(&self) -> bool {
        self.document.is_some()
    }

    /// Adds the font of a `@font-face` rule.
    pub fn add_face(&self, face: &FontFace) {
        let Some((config, folder)) = &self.document else { return };
        let mut faces = self.faces.borrow_mut();
        if faces.iter().any(|(f, _)| f == face) {
            return;
        }
        let path = folder.path().join(format!("font{}", faces.len()));
        for (kind, source) in &face.sources {
            if source.is_empty() || &**kind == "internal" {
                continue;
            }
            let data = if &**kind == "local" {
                local_font(*config, source).and_then(|path| std::fs::read(path).ok())
            } else {
                crate::url::fetch(source).map(|resource| resource.data)
            };
            let Some(data) = data.and_then(super::woff::decode) else { continue };
            if std::fs::write(&path, data).is_err() {
                continue;
            }
            // From now on the rule counts as read, even if the font is broken.
            if !faces.iter().any(|(f, _)| f == face) {
                faces.push((face.clone(), path.clone()));
            }
            let path = path.to_string_lossy();
            let xml = c_text(&configuration(face, &path));
            let is_added = unsafe {
                (api().FcConfigParseAndLoadFromMemory)(*config, xml.as_ptr(), 1);
                (api().FcConfigAppFontAddFile)(*config, c_text(&path).as_ptr())
            };
            if is_added != 0 {
                unsafe { (api().pango_fc_font_map_config_changed)(self.map) };
                return;
            }
        }
    }
}

/// The file of the installed font with this name.
fn local_font(config: *mut FcConfig, name: &str) -> Option<PathBuf> {
    const MATCH_FONT: i32 = 1;
    let api = api();
    let name = c_text(name);
    unsafe {
        let pattern = (api.FcPatternCreate)();
        (api.FcConfigSubstitute)(config, pattern, MATCH_FONT);
        (api.FcDefaultSubstitute)(pattern);
        (api.FcPatternAddString)(pattern, c"fullname".as_ptr(), name.as_ptr());
        (api.FcPatternAddString)(pattern, c"postscriptname".as_ptr(), name.as_ptr());
        let mut result = 0;
        let found = (api.FcFontMatch)(config, pattern, &mut result);
        (api.FcPatternDestroy)(pattern);
        if found.is_null() {
            return None;
        }
        let text = |object: &CStr| {
            let mut text = std::ptr::null();
            let result = (api.FcPatternGetString)(found, object.as_ptr(), 0, &mut text);
            (result == 0 && !text.is_null()).then(|| CStr::from_ptr(text).to_bytes().to_vec())
        };
        let wanted = name.as_bytes().to_ascii_lowercase();
        let has_name = |object: &CStr| {
            let name = text(object).unwrap_or_default().to_ascii_lowercase();
            name.windows(wanted.len().max(1)).any(|part| part == wanted)
        };
        let path = (has_name(c"fullname") || has_name(c"postscriptname")).then(|| text(c"file")).flatten();
        (api.FcPatternDestroy)(found);
        path.map(|path| PathBuf::from(String::from_utf8_lossy(&path).into_owned()))
    }
}

/// How Fontconfig should see the font of a rule.
fn configuration(face: &FontFace, path: &str) -> String {
    let escape = |text: &str| text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let path = escape(path);
    let mut edits =
        format!("<edit name=\"family\" mode=\"assign_replace\"><string>{}</string></edit>", escape(&face.family));
    let mut edit = |name: &str, kind: &str, value: &str| {
        edits += &format!("<edit name=\"{name}\" mode=\"assign_replace\"><{kind}>{value}</{kind}></edit>");
    };
    if let Some(style) = &face.style {
        edit("slant", "const", if style.is("normal") { "roman" } else { style.text() });
    }
    if let Some(weight) = &face.weight {
        let weight = match weight {
            Value::Word(w) if &**w == "bold" => 700,
            Value::Word(_) => 400,
            weight => weight.num() as i64,
        };
        edit(
            "weight",
            "int",
            match weight {
                100 => "0",
                200 => "40",
                300 => "50",
                400 => "80",
                500 => "100",
                600 => "180",
                700 => "200",
                800 => "205",
                _ => "210",
            },
        );
    }
    if let Some(stretch) = &face.stretch {
        edit("width", "const", &stretch.text().replace('-', ""));
    }
    let variant = |property: P| {
        let variants = face.variants.iter().flatten();
        variants.filter(|(p, _)| *p == property).map(|(_, value)| value.clone()).next_back()
    };
    let settings = face.feature_settings.clone();
    let features = features(|property| match property {
        P::FontFeatureSettings => settings.clone().unwrap_or(Value::Word("normal".into())),
        property => variant(property).unwrap_or(Value::Word("normal".into())),
    });
    let features: String =
        features.iter().map(|(key, value)| format!("<string>{} {value}</string>", escape(key))).collect();
    let head = "<?xml version=\"1.0\"?>\n<!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n<fontconfig>";
    let test = format!("<test name=\"file\" compare=\"eq\"><string>{path}</string></test>");
    format!(
        "{head}<match target=\"scan\">{test}{edits}</match><match target=\"font\">{test}\
         <edit name=\"fontfeatures\" mode=\"assign_replace\">{features}</edit></match></fontconfig>"
    )
}

/// The OpenType features that the values of the font properties turn on or
/// off.
pub fn features(value: impl Fn(P) -> Value) -> Features {
    let mut features = Features::new();
    let mut set = |key: &str, value: i64| match features.iter_mut().find(|(k, _)| k == key) {
        Some((_, old)) => *old = value,
        None => features.push((key.to_owned(), value)),
    };
    let kerning = value(P::FontKerning);
    if !kerning.is("auto") {
        set("kern", kerning.is("normal").into());
    }
    let ligatures = value(P::FontVariantLigatures);
    if ligatures.is("none") {
        for key in ["liga", "clig", "hlig", "dlig", "calt"] {
            set(key, 0);
        }
    }
    for ligature in ligatures.items() {
        let text = ligature.text();
        let name = text.strip_prefix("no-");
        let keys: &[&str] = match name.unwrap_or(text) {
            "common-ligatures" => &["liga", "clig"],
            "historical-ligatures" => &["hlig"],
            "discretionary-ligatures" => &["dlig"],
            _ => &["calt"],
        };
        for key in keys {
            set(key, name.is_none().into());
        }
    }
    match value(P::FontVariantPosition).text() {
        "sub" => set("subs", 1),
        "super" => set("sups", 1),
        _ => {}
    }
    let keys: &[&str] = match value(P::FontVariantCaps).text() {
        "small-caps" => &["smcp"],
        "all-small-caps" => &["c2sc", "smcp"],
        "petite-caps" => &["pcap"],
        "all-petite-caps" => &["c2pc", "pcap"],
        "unicase" => &["unic"],
        "titling-caps" => &["titl"],
        _ => &[],
    };
    for key in keys {
        set(key, 1);
    }
    for number in value(P::FontVariantNumeric).items() {
        set(
            match number.text() {
                "lining-nums" => "lnum",
                "oldstyle-nums" => "onum",
                "proportional-nums" => "pnum",
                "tabular-nums" => "tnum",
                "diagonal-fractions" => "frac",
                "stacked-fractions" => "afrc",
                "ordinal" => "ordn",
                _ => "zero",
            },
            1,
        );
    }
    if value(P::FontVariantAlternates).is("historical-forms") {
        set("hist", 1);
    }
    for form in value(P::FontVariantEastAsian).items() {
        set(
            match form.text() {
                "jis78" => "jp78",
                "jis83" => "jp83",
                "jis90" => "jp90",
                "jis04" => "jp04",
                "simplified" => "smpl",
                "traditional" => "trad",
                "full-width" => "fwid",
                "proportional-width" => "pwid",
                _ => "ruby",
            },
            1,
        );
    }
    for setting in value(P::FontFeatureSettings).items() {
        set(setting.at(0).text(), setting.at(1).num() as i64);
    }
    features
}

/// The font that a style asks for.
pub struct Description(pub *mut PangoFontDescription);

impl Drop for Description {
    fn drop(&mut self) {
        unsafe { (api().pango_font_description_free)(self.0) };
    }
}

impl Description {
    pub fn of(style: &Style) -> Description {
        let api = api();
        let family = style.get(P::FontFamily);
        let families: Vec<&str> = family.items().iter().map(Value::text).collect();
        let slant = match style.get(P::FontStyle).text() {
            "oblique" => 1,
            "italic" => 2,
            _ => 0,
        };
        let stretch = match style.get(P::FontStretch).text() {
            "ultra-condensed" => 0,
            "extra-condensed" => 1,
            "condensed" => 2,
            "semi-condensed" => 3,
            "semi-expanded" => 5,
            "expanded" => 6,
            "extra-expanded" => 7,
            "ultra-expanded" => 8,
            _ => 4,
        };
        let size = (style.num(P::FontSize) * ffi::SCALE).trunc();
        unsafe {
            let font = (api.pango_font_description_new)();
            (api.pango_font_description_set_family)(font, c_text(&families.join(",")).as_ptr());
            (api.pango_font_description_set_style)(font, slant);
            (api.pango_font_description_set_stretch)(font, stretch);
            (api.pango_font_description_set_weight)(font, style.num(P::FontWeight) as i32);
            (api.pango_font_description_set_absolute_size)(font, size);
            let variations = style.get(P::FontVariationSettings);
            if !variations.items().is_empty() {
                let variations: Vec<String> = variations
                    .items()
                    .iter()
                    .map(|v| format!("{}={}", v.at(0).text(), pyext::float_repr(v.at(1).num())))
                    .collect();
                (api.pango_font_description_set_variations)(font, c_text(&variations.join(",")).as_ptr());
            }
            Description(font)
        }
    }

    /// The description of a font that Pango chose.
    ///
    /// # Safety
    ///
    /// The font must be alive.
    pub unsafe fn of_font(font: *mut PangoFont) -> Description {
        Description(unsafe { (api().pango_font_describe)(font) })
    }
}

/// Reads at most `limit` bytes of compressed data.
pub(super) fn inflate(data: &[u8], limit: usize) -> Option<Vec<u8>> {
    let mut inflated = Vec::new();
    flate2::read::ZlibDecoder::new(data).take(limit as u64).read_to_end(&mut inflated).ok()?;
    Some(inflated)
}
