//! The options of `marker` and `marker_single`: their own, and one for each
//! setting of Marker's classes.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde_json::Value;

use crate::click::{Command, Kind, Opt};

pub const MODES: [&str; 8] = ["auto", "no_ocr", "fast", "balanced", "vllm", "indra", "surya", "accurate"];
pub const FORMATS: [&str; 4] = ["markdown", "json", "html", "chunks"];

/// The groups of classes with their settings, from `tools/gen_options.py`.
static CLASSES: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("classes.json")).expect("classes.json is JSON"));

fn items<'a>(value: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    value[key].as_array().into_iter().flatten()
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn lines(setting: &Value) -> Vec<&str> {
    items(setting, "help").filter_map(Value::as_str).collect()
}

fn kind(setting: &Value) -> Option<Kind> {
    Some(match setting["kind"].as_str()? {
        "bool" if setting["flag"] == true => Kind::Flag,
        "bool" => Kind::Bool,
        "int" => Kind::Int,
        "float" => Kind::Float,
        _ => Kind::Text,
    })
}

/// All classes with their settings, in Python's order.
fn classes() -> impl Iterator<Item = &'static Value> {
    CLASSES.as_array().into_iter().flatten().flat_map(|group| items(group, "classes"))
}

/// An option for each setting, then one for each setting of each class.
fn class_options(own: &[Opt]) -> Vec<Opt> {
    let mut shared: Vec<(&str, &Value, Vec<&str>)> = Vec::new();
    let mut places: BTreeMap<&str, usize> = BTreeMap::new();
    for class in classes() {
        for setting in items(class, "settings") {
            let name = text(setting, "name");
            let place = *places.entry(name).or_insert_with(|| {
                shared.push((name, setting, Vec::new()));
                shared.len() - 1
            });
            shared[place].2.push(text(class, "name"));
        }
    }
    let is_own = |name: &str| own.iter().any(|o| o.key == name);
    let mut out: Vec<Opt> = Vec::new();
    for (name, setting, classes) in shared {
        let Some(kind) = kind(setting).filter(|_| !is_own(name)) else { continue };
        let help = format!("{} (Applies to: {})", lines(setting).join(" "), classes.join(", "));
        let is_value_optional = kind != Kind::Flag;
        out.push(Opt { is_value_optional, ..Opt::new(name, kind, &help) }.default(Value::Null));
    }
    for class in classes() {
        for setting in items(class, "settings") {
            let Some(kind) = kind(setting) else { continue };
            let name = format!("{}_{}", text(class, "name"), text(setting, "name"));
            out.push(Opt::new(&name, kind, &lines(setting).join(" ")).default(Value::Null));
        }
    }
    out
}

/// The list of all settings, which `config --help` prints.
pub fn config_help() -> String {
    let mut out = "Here is a list of all the Builders, Processors, Converters, Providers and Renderers in Marker along with their attributes:\n".to_owned();
    for group in CLASSES.as_array().into_iter().flatten() {
        out += &format!("{}s:\n", text(group, "name"));
        for class in items(group, "classes").filter(|c| items(c, "settings").next().is_some()) {
            out += &format!("\n  {}: {}\n    Attributes:\n", text(class, "name"), text(class, "doc"));
            for setting in items(class, "settings") {
                out += &format!("        {} ({}):\n", text(setting, "name"), text(setting, "type"));
                lines(setting).iter().for_each(|line| out += &format!("            {line}\n"));
            }
        }
    }
    out
}

/// Where output goes unless the user names a folder.
pub fn default_output_dir() -> String {
    pyext::env::var("OUTPUT_DIR").unwrap_or_else(|| "conversion_results".into())
}

/// `ConfigParser.common_options`
fn common() -> Vec<Opt> {
    vec![
        Opt::new(
            "mode",
            Kind::Choice(&MODES),
            "Conversion mode. 'no_ocr' disables OCR and uses lightweight models on the PDF text layer. 'fast' / 'indra' uses in-process Indra ONNX layout and OCR. 'balanced' uses smart routing (pdftext + Indra on clean prose, Surya VLM on tables/math/CJK/scanned pages). 'vllm' ('surya'/'accurate') runs full-page Surya VLM OCR on every page. 'auto' (default) picks 'balanced' on GPU and 'fast' on CPU/MPS.",
        ),
        Opt::new(
            "keep_server",
            Kind::Flag,
            "Keep the Surya inference server (vLLM/llama.cpp) running after this command exits so later commands reuse it.",
        ),
        Opt::new(
            "keep_headers_footers",
            Kind::Flag,
            "Keep running page headers and footers in the output instead of stripping them.",
        ),
        Opt::new(
            "llm_service",
            Kind::Text,
            "LLM service to use - should be full import path, like marker.services.gemini.GoogleGeminiService",
        ),
        Opt::new("converter_cls", Kind::Text, "Converter class to use.  Defaults to PDF converter."),
        Opt::new(
            "page_range",
            Kind::Text,
            "Page range to convert, specify comma separated page numbers or ranges.  Example: 0,5-10,20",
        ),
        Opt::new("disable_image_extraction", Kind::Flag, "Disable image extraction."),
        Opt::new(
            "disable_multiprocessing",
            Kind::Flag,
            "Run pdftext extraction single-process (sets pdftext_workers=1).",
        ),
        Opt::new("config_json", Kind::Text, "Path to JSON file with additional configuration."),
        Opt::new("processors", Kind::Text, "Comma separated list of processors to use.  Must use full module path."),
        Opt::new("output_format", Kind::Choice(&FORMATS), "Format to output results in.").default("markdown"),
        Opt::new("debug", Kind::Flag, "Enable debug mode.").short("-d"),
        Opt::new("output_dir", Kind::Path, "Directory to save output.").default(default_output_dir()),
    ]
}

fn skill() -> [Opt; 2] {
    [
        Opt::new("skill", Kind::Flag, "Print the Marker AI agent skill (SKILL.md) to stdout and exit."),
        Opt::new(
            "install_skill",
            Kind::Text,
            "Install the Marker SKILL.md into the given directory (e.g. .agents/skills) and exit.",
        ),
    ]
}

/// Options that Python does not have.
pub const ADDED: [&str; 3] = ["extract_figures", "read_formulas", "cpu_limit"];

fn added() -> [Opt; 3] {
    let figures = "Keep the images and drawings of a PDF in the modes 'fast' and 'no_ocr'. Not in the Python version.";
    let formulas = "Read formulas with a model made for them in the mode 'fast', which takes longer. Downloads 340 MB the first time. Not in the Python version.";
    [Opt::new(ADDED[0], Kind::Flag, figures), Opt::new(ADDED[1], Kind::Flag, formulas), cpu_limit()]
}

fn cpu_limit() -> Opt {
    let help = if cfg!(target_os = "macos") {
        "Work with only so many threads that they use at most this percentage of the processor, from 1 to 100, and let other programs go first. macOS cannot limit a program itself, so an inference server is not limited. Not in the Python version."
    } else {
        "Use at most this percentage of the processor, from 1 to 100, and let other programs go first. Not in the Python version."
    };
    Opt::new(ADDED[2], Kind::Int, help)
}

fn command(name: &'static str, help: &'static str, argument: &'static str, mut options: Vec<Opt>) -> Command {
    options.extend(skill());
    options.extend(common());
    options.extend(added());
    options.extend(class_options(&options));
    Command { name, help, has_version: true, argument: Some(argument), options }
}

pub fn marker_single() -> Command {
    let stdout = "Write converted output directly to stdout instead of saving to a directory.";
    command(
        "marker_single",
        "Convert a single PDF, image, or Office document to Markdown, JSON, Chunks, or HTML.",
        "FPATH",
        vec![Opt::new("stdout", Kind::Flag, stdout)],
    )
}

pub fn marker() -> Command {
    command(
        "marker",
        "Convert a folder of documents (or a single file) to Markdown, JSON, Chunks, or HTML.",
        "IN_FOLDER",
        vec![
            Opt::new("chunk_idx", Kind::Int, "This node's shard index (multi-node: give each node a distinct chunk_idx).").default(0),
            Opt::new("num_chunks", Kind::Int, "Shard the file list into this many chunks (multi-node batch runs: one marker invocation per node, each with its own inference server).").default(1),
            Opt::new("max_files", Kind::Int, "Maximum number of files to convert."),
            Opt::new("recursive", Kind::Flag, "Recursively search subdirectories for documents.").short("-r"),
            Opt::new("skip_existing", Kind::Flag, "Skip existing converted files."),
            Opt::new("debug_print", Kind::Flag, "Print debug information."),
            Opt::new("max_tasks_per_worker", Kind::Int, "Maximum number of tasks per worker process before recycling.").default(200),
            Opt::new("workers", Kind::Int, "Number of worker processes to use. Set automatically by default, but can be overridden."),
        ],
    )
}

pub fn marker_server() -> Command {
    Command {
        name: "marker_server",
        help: "",
        has_version: false,
        argument: None,
        options: vec![
            Opt::new("port", Kind::Int, "Port to run the server on").default(8000),
            Opt::new("host", Kind::Text, "Host to run the server on").default("127.0.0.1"),
            cpu_limit(),
        ],
    }
}

pub fn marker_gui() -> Command {
    Command {
        name: "marker_gui",
        help: "Launch the Marker interactive web viewer.",
        has_version: true,
        argument: None,
        options: vec![
            Opt::new("port", Kind::Int, "Port to run the viewer on").default(8000),
            Opt::new("host", Kind::Text, "Host to bind the viewer to").default("127.0.0.1"),
            Opt::new("dpi", Kind::Int, "Initial render resolution (DPI)").default(150),
            Opt::new("max-pages", Kind::Int, "Initial page limit per document").default(20),
            Opt::new("mode", Kind::Choice(&MODES[..5]), "Initial conversion mode").default("auto"),
            cpu_limit(),
        ],
    }
}
