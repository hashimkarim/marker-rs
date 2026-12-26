use std::io::Write;
use std::path::PathBuf;

use clap::Parser;
use pdftext::{Options, dictionary_output, plain_text_output};

/// Extract plain text or JSON from PDF.
#[derive(Parser)]
#[command(name = "pdftext", version)]
struct Args {
    pdf_path: PathBuf,
    /// Path to the output text file, defaults to stdout
    #[arg(long = "out_path")]
    out_path: Option<PathBuf>,
    /// Output json instead of plain text
    #[arg(long)]
    json: bool,
    /// Attempt to sort the text by reading order
    #[arg(long)]
    sort: bool,
    /// Keep hyphens in words
    #[arg(long = "keep_hyphens")]
    keep_hyphens: bool,
    /// Page numbers or ranges to extract, comma separated like 1,2-4,10
    #[arg(long = "page_range")]
    page_range: Option<String>,
    /// Flatten form fields and annotations into page contents
    #[arg(long = "flatten_pdf")]
    flatten_pdf: bool,
    /// Keep character level information
    #[arg(long = "keep_chars")]
    keep_chars: bool,
    /// Accepted for compatibility; extraction runs in this process
    #[arg(long)]
    workers: Option<usize>,
    /// Password for encrypted PDFs
    #[arg(long)]
    password: Option<String>,
}

fn parse_range(range: &str) -> Result<Vec<usize>, String> {
    let mut pages = Vec::new();
    for token in range.split(',') {
        let number = |s: &str| {
            s.trim()
                .parse::<usize>()
                .map_err(|_| format!("Invalid page range token '{token}'; expected a number or 'start-end'"))
        };
        match token.split_once('-') {
            Some((start, end)) => {
                let (start, end) = (number(start)?, number(end)?);
                if start > end {
                    return Err(format!("Invalid page range '{token}'; expected 'start-end' with 0 <= start <= end"));
                }
                pages.extend(start..=end);
            }
            None => pages.push(number(token)?),
        }
    }
    pages.sort_unstable();
    pages.dedup();
    Ok(pages)
}

fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    let options = Options {
        sort: args.sort,
        page_range: args.page_range.as_deref().map(parse_range).transpose()?,
        keep_chars: args.keep_chars,
        flatten_pdf: args.flatten_pdf,
        disable_links: true,
        password: args.password,
        ..Options::default()
    };
    let text = if args.json {
        let pages = dictionary_output(&args.pdf_path, &options)?;
        let json: Vec<_> = pages.iter().map(|p| p.to_json(options.keep_chars)).collect();
        serde_json::to_string_pretty(&json)?
    } else {
        plain_text_output(&args.pdf_path, args.keep_hyphens, &options)?
    };
    match args.out_path {
        Some(path) => std::fs::write(path, text)?,
        None => std::io::stdout().write_all(format!("{text}\n").as_bytes())?,
    }
    Ok(())
}

fn main() {
    if let Err(error) = run(Args::parse()) {
        eprintln!("Error: {error}");
        std::process::exit(1);
    }
}
