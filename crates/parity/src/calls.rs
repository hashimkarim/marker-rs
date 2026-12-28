//! `parity calls`: repeats the calls that `parity/calls.py` writes to its
//! output, and reports where the results differ.

use marker_cli::options::ADDED;
use std::collections::BTreeMap;
use std::io::BufRead;

use marker::renderers::markdownify;
use serde_json::{Value, json};

fn call(name: &str, args: &[Value]) -> Option<Value> {
    let text = |i: usize| args[i].as_str().unwrap();
    let flag = |i: usize| args[i].as_bool().unwrap();
    Some(match name {
        "normalize" => soup::normalize(text(0)).into(),
        "get_text" => soup::Soup::parse(text(0)).text(0, " ", true).into(),
        "unescape" => soup::unescape(text(0)).into(),
        "markdown" => {
            let options = markdownify::Options {
                paginate_output: flag(1),
                html_tables_in_markdown: flag(2),
                ..Default::default()
            };
            json!(markdownify::convert(text(0), &options).ok()?)
        }
        "cleanup" => markdownify::cleanup(text(0)).into(),
        "fix_text" => ftfy::fix_text(text(0)).into(),
        "fix_latex" => marker::processors::fix_latex(text(0)).into(),
        "clean_html" => marker::builders::clean_html(text(0)).into(),
        "garble" => json!(marker::builders::score_text_garble(text(0))),
        "non_latin" => marker::builders::has_non_latin_script(text(0)).into(),
        "ratio" => json!(marker::processors::fuzz_ratio(text(0), text(1))),
        "headings" => {
            let heights: Vec<f64> = args[0].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
            json!(marker::processors::bucket_headings(&heights, 4, 0.25))
        }
        "sanitize" => surya::sanitize_ocr_html(text(0)).into(),
        "decode" => surya::decode(text(0)).into(),
        "merged_cells" => surya::convert_merged_cells(text(0)).into(),
        "clean_block" => surya::clean_block_html(text(0)).into(),
        "full_page" => {
            let blocks = surya::parse_full_page_html(text(0));
            blocks.iter().map(|b| json!([b.label, b.bbox, b.html, b.truncated])).collect()
        }
        "layout" => {
            let blocks = surya::parse_layout(text(0)).ok()?;
            blocks.iter().map(|b| json!([b.label, b.bbox, b.count])).collect()
        }
        "markdown2" => json!(markdown::markdown(text(0))),
        "repr" => pyext::float_repr(f64::from_bits(args[0].as_u64().unwrap())).into(),
        "to_json" => json!(f64::from_bits(args[0].as_u64().unwrap())).to_string().into(),
        "help" => {
            let width = (args[1].as_u64().unwrap() as usize).min(80).saturating_sub(2).max(50);
            let mut command = command(text(0));
            // Only the options that the port adds are left out.
            command.options.retain(|o| !ADDED.contains(&o.key.as_str()));
            command.help_page(width).into()
        }
        "command" => {
            use marker_cli::{click::Parsed, config};
            let words: Vec<String> = serde_json::from_value(args[1].clone()).unwrap();
            match command(text(0)).parse(&words) {
                Err(e) => json!({"error": e.to_string()}),
                Ok(Parsed::Print(_)) => "exit".into(),
                Ok(Parsed::Run { argument, values }) => {
                    let (config, service) = (config::config(&values).ok()?, config::llm_service(&values));
                    let mut out = json!({"argument": argument, "values": values, "config": config, "service": service});
                    // What the port adds is a value, off, and no part of the settings.
                    for name in ADDED {
                        let value = out["values"].as_object_mut()?.shift_remove(name);
                        assert!(matches!(value, Some(Value::Null | Value::Bool(false))));
                    }
                    out
                }
            }
        }
        "loop" => surya::has_repeat_loop(text(0)).into(),
        _ => panic!("no function {name}"),
    })
}

/// The command that Click calls this.
fn command(name: &str) -> marker_cli::click::Command {
    if name == "convert-cli" { marker_cli::options::marker() } else { marker_cli::options::marker_single() }
}

/// Returns whether every call agreed.
pub fn run() -> bool {
    let mut counts: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for line in std::io::stdin().lock().lines() {
        let case: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let name = case["fn"].as_str().unwrap();
        let args = case["args"].as_array().unwrap();
        let ours = std::panic::catch_unwind(|| call(name, args)).unwrap_or(Some("panicked".into()));
        // As text: `Value` takes 0.0 and -0.0 for equal and ignores the order of keys.
        let [ours, theirs] = [ours.unwrap_or(Value::Null).to_string(), case["out"].to_string()];
        let equal = ours == theirs;
        let count = counts.entry(name.into()).or_default();
        count.0 += equal as usize;
        count.1 += 1;
        if !equal && count.1 - count.0 <= 5 {
            let ours = std::panic::catch_unwind(|| call(name, args)).unwrap_or(Some("panicked".into()));
            println!("{name}{}\n  python {}\n  rust   {}", json!(args), case["out"], ours.unwrap_or(Value::Null));
        }
    }
    for (name, (equal, total)) in &counts {
        println!("{name}: {equal}/{total} equal");
    }
    let passed = !counts.is_empty() && counts.values().all(|(equal, total)| equal == total);
    println!("{} {}", if passed { "PASS" } else { "FAIL" }, counts.values().map(|(_, total)| total).sum::<usize>());
    passed
}
