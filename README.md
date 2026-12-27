# marker-rs

A Rust port of [Marker](https://github.com/datalab-to/marker) 2.2.1, which
converts PDFs and other documents to Markdown, JSON, HTML and chunks.

Status: complete, and reviewed twice by others than its author. `no_ocr` and `fast`
give the same output as Marker on the test files, and so do `balanced` and
`vllm` when the model gives the same answers. [docs/PORT.md](docs/PORT.md) has
the comparisons, the cost, and every known difference.

```sh
source env.sh
cargo build --release
"$CARGO_TARGET_DIR"/release/marker_single paper.pdf --mode fast --extract_figures
```

`tools/package.sh <folder>` makes a folder that runs without this setup: the
programs with PDFium and ONNX Runtime next to them, and the licences. It is for
Linux with glibc. The first run downloads the models (110 MB) to `~/.cache`.
HTML and office files also need Pango from the system. The programs send no
usage data; ONNX Runtime's own reports to Microsoft are turned off.

`--extract_figures` is not in Marker: it keeps the pictures and drawings of a
PDF in the modes without a large model. On 16 PDFs it had never seen, half of
them scans, it found 87 of 100 figures, and 89 of the 112 pictures it made were
right; the others were parts of figures, had text in them or were no figures.

This is an unofficial port and is not affiliated with Datalab. Marker's code
is Apache-2.0. The model weights are downloaded separately and have their own
licences. [THIRD_PARTY.md](THIRD_PARTY.md) lists all work of others in here, and
why the Git history may not be published.
