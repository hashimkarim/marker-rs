//! The parts of Pango, Fontconfig and HarfBuzz that WeasyPrint calls. They
//! are loaded from the system when they are first needed.

#![allow(non_snake_case)]

use std::ffi::{c_char, c_double, c_float, c_int, c_uint, c_void};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use libloading::Library;

/// Pango's units in a pixel.
pub const SCALE: f64 = 1024.0;

/// An object that only the libraries look into.
macro_rules! opaque {
    ($($name:ident)*) => {
        $(#[repr(C)] pub struct $name { _private: [u8; 0] })*
    };
}

opaque! {
    PangoLayout PangoContext PangoFontMap PangoFontMetrics PangoLanguage PangoTabArray PangoFontDescription
    PangoAttrList PangoAttribute PangoFont FcConfig FcPattern HbFace HbBlob HbFont HbSubsetInput HbSet
}

#[repr(C)]
pub struct PangoAttributeHead {
    pub class: *const c_void,
    pub start_index: c_uint,
    pub end_index: c_uint,
}

#[repr(C)]
#[derive(Default, Debug, Clone, Copy)]
pub struct PangoRectangle {
    pub x: c_int,
    pub y: c_int,
    pub width: c_int,
    pub height: c_int,
}

#[repr(C)]
pub struct PangoAnalysis {
    pub shape_engine: *mut c_void,
    pub lang_engine: *mut c_void,
    pub font: *mut PangoFont,
    /// `level`, `gravity`, `flags` and `script`, one byte each.
    pub bytes: [u8; 4],
    pub language: *mut PangoLanguage,
    pub extra_attrs: *mut c_void,
}

#[repr(C)]
pub struct PangoItem {
    pub offset: c_int,
    pub length: c_int,
    pub num_chars: c_int,
    pub char_offset: c_int,
    pub analysis: PangoAnalysis,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PangoGlyphInfo {
    pub glyph: c_uint,
    pub width: c_int,
    pub x_offset: c_int,
    pub y_offset: c_int,
    pub attr: c_uint,
}

#[repr(C)]
pub struct PangoGlyphString {
    pub num_glyphs: c_int,
    pub glyphs: *mut PangoGlyphInfo,
    pub log_clusters: *mut c_int,
}

#[repr(C)]
pub struct PangoGlyphItem {
    pub item: *mut PangoItem,
    pub glyphs: *mut PangoGlyphString,
}

#[repr(C)]
pub struct Runs {
    pub data: *mut PangoGlyphItem,
    pub next: *mut Runs,
}

#[repr(C)]
pub struct PangoLayoutLine {
    pub layout: *mut PangoLayout,
    pub start_index: c_int,
    pub length: c_int,
    pub runs: *mut Runs,
    pub flags: c_uint,
}

/// A library, by its name without what differs from system to system. The
/// folder where the first one is has to have the others too, as those of two
/// installations do not fit together.
fn open(name: &str, version: &str, folder: &mut Option<PathBuf>) -> Result<Library, String> {
    let mut failed = None;
    for candidate in candidates(name, version, folder.as_deref()) {
        // SAFETY: loading these libraries has no effect on this program.
        #[cfg(windows)]
        let library = unsafe {
            use libloading::os::windows;
            // What a library needs is searched where it is itself.
            let flags = if candidate.is_absolute() { windows::LOAD_WITH_ALTERED_SEARCH_PATH } else { 0 };
            windows::Library::load_with_flags(&candidate, flags).map(Library::from)
        };
        #[cfg(not(windows))]
        let library = unsafe { Library::new(&candidate) };
        match library {
            Ok(library) => {
                folder.get_or_insert_with(|| candidate.parent().map(Path::to_owned).unwrap_or_default());
                return Ok(library);
            }
            // The first says what is missing by its usual name.
            Err(error) => failed = failed.or(Some(error)),
        }
    }
    let error = failed.map(|e| match std::error::Error::source(&e) {
        Some(reason) => format!("{e}: {reason}"),
        None => e.to_string(),
    });
    let error = error.unwrap_or_default();
    Err(format!("HTML and Office files need Pango, which was not found ({INSTALL}): {error}"))
}

const INSTALL: &str = if cfg!(windows) {
    "install MSYS2 and run `pacman -S mingw-w64-ucrt-x86_64-pango` in it"
} else if cfg!(target_os = "macos") {
    "run `brew install pango`"
} else {
    "install Pango and HarfBuzz with the package manager of the system"
};

#[cfg(not(any(windows, target_os = "macos")))]
fn candidates(name: &str, version: &str, _: Option<&Path>) -> Vec<PathBuf> {
    vec![format!("lib{name}.so.{version}").into()]
}

/// The loader does not look in Homebrew's folder, nor in that of MacPorts.
#[cfg(target_os = "macos")]
fn candidates(name: &str, version: &str, folder: Option<&Path>) -> Vec<PathBuf> {
    let file = format!("lib{name}.{version}.dylib");
    match folder {
        Some(folder) => vec![folder.join(file)],
        None => ["", "/opt/homebrew/lib", "/opt/local/lib", "/usr/local/lib"].map(|f| Path::new(f).join(&file)).into(),
    }
}

/// `WEASYPRINT_DLL_DIRECTORIES`, as WeasyPrint has it, then `PATH`, then the
/// usual folders of MSYS2 and of the GTK runtime.
#[cfg(windows)]
fn candidates(name: &str, version: &str, folder: Option<&Path>) -> Vec<PathBuf> {
    let files = [format!("lib{name}-{version}.dll"), format!("{name}-{version}.dll"), format!("{name}.dll")];
    let list = |name: &str| -> Vec<PathBuf> {
        std::env::var_os(name).map(|v| std::env::split_paths(&v).collect()).unwrap_or_default()
    };
    let mut folders = match folder {
        Some(folder) => vec![folder.to_owned()],
        None => [list("WEASYPRINT_DLL_DIRECTORIES"), list("PATH")].concat(),
    };
    if folder.is_none() {
        const USUAL: [&str; 3] =
            [r"C:\msys64\ucrt64\bin", r"C:\msys64\mingw64\bin", r"C:\Program Files\GTK3-Runtime Win64\bin"];
        folders.extend(USUAL.map(PathBuf::from));
    }
    let paths = folders.iter().filter(|f| f.is_absolute()).flat_map(|f| files.iter().map(move |file| f.join(file)));
    let mut found: Vec<PathBuf> = paths.filter(|p| p.is_file()).collect();
    if found.is_empty() {
        // For the message.
        found.push(files[0].clone().into());
    }
    found
}

macro_rules! libraries {
    ($($library:literal $version:literal { $(fn $name:ident($($argument:ident: $kind:ty),* $(,)?) $(-> $result:ty)?;)* })*) => {
        /// The functions of all libraries.
        pub struct Api {
            $($(pub $name: unsafe extern "C" fn($($argument: $kind),*) $(-> $result)?,)*)*
        }

        impl Api {
            /// # Safety
            ///
            /// The libraries must have functions with these arguments.
            unsafe fn load() -> Result<Api, String> {
                let mut folder = None;
                $(
                    // They are never closed.
                    let library = std::mem::ManuallyDrop::new(open($library, $version, &mut folder)?);
                    $(
                        let $name = *unsafe { library.get(concat!(stringify!($name), "\0").as_bytes()) }
                            .map_err(|e| format!("{e}: {} in {}", stringify!($name), $library))?;
                    )*
                )*
                Ok(Api { $($($name,)*)* })
            }
        }
    };
}

libraries! {
    "gobject-2.0" "0" {
        fn g_object_unref(object: *mut c_void);
        fn g_object_ref(object: *mut c_void) -> *mut c_void;
    }
    "glib-2.0" "0" {
        fn g_free(memory: *mut c_void);
    }
    "pango-1.0" "0" {
        fn pango_layout_new(context: *mut PangoContext) -> *mut PangoLayout;
        fn pango_layout_set_width(layout: *mut PangoLayout, width: c_int);
        fn pango_layout_get_attributes(layout: *mut PangoLayout) -> *mut PangoAttrList;
        fn pango_layout_set_attributes(layout: *mut PangoLayout, attributes: *mut PangoAttrList);
        fn pango_layout_set_text(layout: *mut PangoLayout, text: *const c_char, length: c_int);
        fn pango_layout_set_tabs(layout: *mut PangoLayout, tabs: *mut PangoTabArray);
        fn pango_layout_set_font_description(layout: *mut PangoLayout, font: *const PangoFontDescription);
        fn pango_layout_set_wrap(layout: *mut PangoLayout, wrap: c_int);
        fn pango_layout_set_single_paragraph_mode(layout: *mut PangoLayout, is_single: c_int);
        fn pango_layout_set_ellipsize(layout: *mut PangoLayout, mode: c_int);
        fn pango_layout_get_baseline(layout: *mut PangoLayout) -> c_int;
        fn pango_layout_line_get_extents(
            line: *mut PangoLayoutLine, ink: *mut PangoRectangle, logical: *mut PangoRectangle,
        );
        fn pango_layout_get_line_readonly(layout: *mut PangoLayout, line: c_int) -> *mut PangoLayoutLine;
        fn pango_font_get_hb_font(font: *mut PangoFont) -> *mut HbFont;
        fn pango_font_get_font_map(font: *mut PangoFont) -> *mut PangoFontMap;
        fn pango_font_describe(font: *mut PangoFont) -> *mut PangoFontDescription;
        fn pango_font_get_metrics(font: *mut PangoFont, language: *mut PangoLanguage) -> *mut PangoFontMetrics;
        fn pango_font_get_glyph_extents(
            font: *mut PangoFont, glyph: c_uint, ink: *mut PangoRectangle, logical: *mut PangoRectangle,
        );
        fn pango_font_description_new() -> *mut PangoFontDescription;
        fn pango_font_description_free(font: *mut PangoFontDescription);
        fn pango_font_description_set_family(font: *mut PangoFontDescription, family: *const c_char);
        fn pango_font_description_set_style(font: *mut PangoFontDescription, style: c_int);
        fn pango_font_description_set_stretch(font: *mut PangoFontDescription, stretch: c_int);
        fn pango_font_description_set_weight(font: *mut PangoFontDescription, weight: c_int);
        fn pango_font_description_set_absolute_size(font: *mut PangoFontDescription, size: c_double);
        fn pango_font_description_set_variations(font: *mut PangoFontDescription, variations: *const c_char);
        fn pango_font_description_unset_fields(font: *mut PangoFontDescription, fields: c_uint);
        fn pango_font_description_get_family(font: *const PangoFontDescription) -> *const c_char;
        fn pango_font_description_get_variations(font: *const PangoFontDescription) -> *const c_char;
        fn pango_font_description_get_weight(font: *const PangoFontDescription) -> c_int;
        fn pango_font_description_get_style(font: *const PangoFontDescription) -> c_int;
        fn pango_font_description_get_size(font: *const PangoFontDescription) -> c_int;
        fn pango_font_description_to_string(font: *const PangoFontDescription) -> *mut c_char;
        fn pango_font_description_hash(font: *const PangoFontDescription) -> c_uint;
        fn pango_font_map_create_context(map: *mut PangoFontMap) -> *mut PangoContext;
        fn pango_context_get_metrics(
            context: *mut PangoContext, font: *const PangoFontDescription, language: *mut PangoLanguage,
        ) -> *mut PangoFontMetrics;
        fn pango_context_set_round_glyph_positions(context: *mut PangoContext, is_rounded: c_int);
        fn pango_context_set_language(context: *mut PangoContext, language: *mut PangoLanguage);
        fn pango_font_metrics_unref(metrics: *mut PangoFontMetrics);
        fn pango_font_metrics_get_ascent(metrics: *mut PangoFontMetrics) -> c_int;
        fn pango_font_metrics_get_descent(metrics: *mut PangoFontMetrics) -> c_int;
        fn pango_font_metrics_get_underline_thickness(metrics: *mut PangoFontMetrics) -> c_int;
        fn pango_font_metrics_get_underline_position(metrics: *mut PangoFontMetrics) -> c_int;
        fn pango_font_metrics_get_strikethrough_thickness(metrics: *mut PangoFontMetrics) -> c_int;
        fn pango_font_metrics_get_strikethrough_position(metrics: *mut PangoFontMetrics) -> c_int;
        fn pango_attr_list_new() -> *mut PangoAttrList;
        fn pango_attr_list_unref(list: *mut PangoAttrList);
        fn pango_attr_list_insert(list: *mut PangoAttrList, attribute: *mut PangoAttribute);
        fn pango_attr_list_change(list: *mut PangoAttrList, attribute: *mut PangoAttribute);
        fn pango_attr_font_features_new(features: *const c_char) -> *mut PangoAttribute;
        fn pango_attr_letter_spacing_new(spacing: c_int) -> *mut PangoAttribute;
        fn pango_attr_insert_hyphens_new(inserts: c_int) -> *mut PangoAttribute;
        fn pango_tab_array_new(size: c_int, is_in_pixels: c_int) -> *mut PangoTabArray;
        fn pango_tab_array_set_tab(tabs: *mut PangoTabArray, index: c_int, alignment: c_int, position: c_int);
        fn pango_tab_array_free(tabs: *mut PangoTabArray);
        fn pango_language_from_string(language: *const c_char) -> *mut PangoLanguage;
        fn pango_language_get_default() -> *mut PangoLanguage;
        fn pango_get_log_attrs(
            text: *const c_char, length: c_int, level: c_int, language: *mut PangoLanguage, attributes: *mut c_uint,
            count: c_int,
        );
    }
    "pangoft2-1.0" "0" {
        fn pango_ft2_font_map_new() -> *mut PangoFontMap;
        fn pango_fc_font_map_set_config(map: *mut PangoFontMap, config: *mut FcConfig);
        fn pango_fc_font_map_config_changed(map: *mut PangoFontMap);
        fn pango_fc_font_map_get_hb_face(map: *mut PangoFontMap, font: *mut PangoFont) -> *mut HbFace;
    }
    "fontconfig" "1" {
        fn FcInitLoadConfigAndFonts() -> *mut FcConfig;
        fn FcConfigDestroy(config: *mut FcConfig);
        fn FcConfigAppFontAddFile(config: *mut FcConfig, file: *const c_char) -> c_int;
        fn FcConfigParseAndLoadFromMemory(config: *mut FcConfig, buffer: *const c_char, complains: c_int) -> c_int;
        fn FcDefaultSubstitute(pattern: *mut FcPattern);
        fn FcConfigSubstitute(config: *mut FcConfig, pattern: *mut FcPattern, kind: c_int) -> c_int;
        fn FcPatternCreate() -> *mut FcPattern;
        fn FcPatternDestroy(pattern: *mut FcPattern);
        fn FcPatternAddString(pattern: *mut FcPattern, object: *const c_char, text: *const c_char) -> c_int;
        fn FcPatternGetString(
            pattern: *mut FcPattern, object: *const c_char, index: c_int, text: *mut *const c_char,
        ) -> c_int;
        fn FcFontMatch(config: *mut FcConfig, pattern: *mut FcPattern, result: *mut c_int) -> *mut FcPattern;
    }
    "harfbuzz" "0" {
        fn hb_face_destroy(face: *mut HbFace);
        fn hb_face_reference_blob(face: *mut HbFace) -> *mut HbBlob;
        fn hb_face_get_index(face: *const HbFace) -> c_uint;
        fn hb_face_get_upem(face: *const HbFace) -> c_uint;
        fn hb_face_get_table_tags(
            face: *const HbFace, start: c_uint, count: *mut c_uint, tags: *mut c_uint,
        ) -> c_uint;
        fn hb_blob_get_data(blob: *mut HbBlob, length: *mut c_uint) -> *const c_char;
        fn hb_blob_destroy(blob: *mut HbBlob);
        fn hb_ot_color_has_png(face: *mut HbFace) -> c_int;
        fn hb_ot_color_glyph_reference_png(font: *mut HbFont, glyph: c_uint) -> *mut HbBlob;
        fn hb_ot_color_has_svg(face: *mut HbFace) -> c_int;
        fn hb_ot_color_glyph_reference_svg(face: *mut HbFace, glyph: c_uint) -> *mut HbBlob;
        fn hb_version_atleast(major: c_uint, minor: c_uint, micro: c_uint) -> c_int;
        fn hb_set_add_sorted_array(set: *mut HbSet, codes: *const c_uint, count: c_uint);
    }
    "harfbuzz-subset" "0" {
        fn hb_subset_input_create_or_fail() -> *mut HbSubsetInput;
        fn hb_subset_input_destroy(input: *mut HbSubsetInput);
        fn hb_subset_input_glyph_set(input: *mut HbSubsetInput) -> *mut HbSet;
        fn hb_subset_input_set(input: *mut HbSubsetInput, kind: c_uint) -> *mut HbSet;
        fn hb_subset_input_set_flags(input: *mut HbSubsetInput, flags: c_uint);
        fn hb_subset_input_pin_axis_to_default(input: *mut HbSubsetInput, face: *mut HbFace, axis: c_uint) -> c_int;
        fn hb_subset_input_pin_axis_location(
            input: *mut HbSubsetInput, face: *mut HbFace, axis: c_uint, value: c_float,
        ) -> c_int;
        fn hb_subset_or_fail(source: *mut HbFace, input: *const HbSubsetInput) -> *mut HbFace;
    }
}

static API: OnceLock<Result<Api, String>> = OnceLock::new();

/// Loads the libraries. Everything else here needs this to have worked.
pub fn load() -> Result<&'static Api, String> {
    let api = API.get_or_init(|| {
        // Pango asks the locale for the language, as in Python.
        unsafe { libc::setlocale(libc::LC_CTYPE, c"".as_ptr()) };
        unsafe { Api::load() }
    });
    api.as_ref().map_err(Clone::clone)
}

/// The functions, after `load` worked.
pub fn api() -> &'static Api {
    load().unwrap_or_else(|error| panic!("Pango is not loaded: {error}"))
}
