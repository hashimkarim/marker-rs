<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/readme/header-dark.svg">
    <img src="assets/readme/header-light.svg" width="100%" alt="marker-rs: documents to Markdown, without Python">
  </picture>
</p>

<p>
  <a href="LICENSE"><picture><source media="(prefers-color-scheme: dark)" srcset="assets/readme/license-dark.svg"><img alt="license: Apache-2.0" src="assets/readme/license-light.svg"></picture></a>
  <a href="https://github.com/datalab-to/marker"><picture><source media="(prefers-color-scheme: dark)" srcset="assets/readme/port-dark.svg"><img alt="port of: Marker 2.2.1" src="assets/readme/port-light.svg"></picture></a>
  <picture><source media="(prefers-color-scheme: dark)" srcset="assets/readme/python-dark.svg"><img alt="python needed: none" src="assets/readme/python-light.svg"></picture>
  <picture><source media="(prefers-color-scheme: dark)" srcset="assets/readme/platform-dark.svg"><img alt="tested on: Linux, macOS, Windows" src="assets/readme/platform-light.svg"></picture>
</p>

marker-rs turns PDFs, scans, Office files, web pages and EPUB books into
Markdown, JSON, HTML or chunks. It is a Rust port of
[Marker](https://github.com/datalab-to/marker) that gives the same output in
less time.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/times-dark.svg">
  <img src="assets/readme/times-light.svg" width="100%" alt="Seconds to convert five documents with four processor threads: marker-rs takes 1.2 to 11.2, Marker in Python 8.8 to 50.3">
</picture>

<sub>Median of three runs on a Ryzen 7 3700X. Memory, other settings and how it was measured are under [Cost](docs/PORT.md#cost).</sub>

## Start

Download the file for your system from the
[releases](https://github.com/hashimkarim/marker-rs/releases), and unpack it in a
terminal:

| System | Commands |
| --- | --- |
| Linux x86-64 | `tar xzf marker-rs-linux-x64.tar.gz` |
| macOS on Apple silicon | `tar xzf marker-rs-macos-arm64.tar.gz`<br>`xattr -dr com.apple.quarantine marker-rs` |
| Windows x64 | `tar -xf marker-rs-windows-x64.zip` |

Then convert a file (on Windows, `marker-rs\marker_single`):

```sh
marker-rs/marker_single paper.pdf --mode fast --output_dir out
```

PDFs and images need nothing else. The first run downloads 110 MB of models to
`.cache` in your home folder. To build it yourself, with a current Rust (and Git
Bash on Windows): `tools/package.sh <folder>`.

| Program | For |
| --- | --- |
| `marker_single` | one file |
| `marker` | a folder of files, several at a time |
| `marker_server` | other programs, over HTTP |
| `marker_gui` | a viewer in the browser |

## Choose a mode

| `--mode` | Use it for | Needs |
| --- | --- | --- |
| `no_ocr` | PDFs that have good text | any processor |
| `fast` | most files, scans too | any processor |
| `balanced` | hard tables, formulas and scans | a graphics card, in practice |
| `vllm` | every page read by the large model | a graphics card |

Without `--mode`, it takes `balanced` if there is a graphics card and `fast` if not.

## Keep the computer usable

Pages are read on all processor cores at once, and `marker` also converts several
files at a time. To leave room for other work, set a limit:

```sh
marker papers/ --mode fast --cpu_limit 25
```

The program, and everything it starts, then stays on a quarter of the processor
and lets other programs go first. The output is the same; it takes longer. The
limit is for the processor only, not for a graphics card.

## Keep the figures

`--extract_figures` saves the pictures and drawings of a PDF in `fast` and
`no_ocr`, which Marker leaves out there. On 16 PDFs it had never seen, half of
them scans, it found 87 of 100 figures, and 89 of the 112 pictures it made were
right.

## How close it is to Marker

`no_ocr` and `fast` give the same output as Marker on the test files. So do
`balanced` and `vllm` when the large model gives the same answers. Two reviews
by others than its author have compared the code with Marker's.
[docs/PORT.md](docs/PORT.md) has every comparison with the command that makes
it, and every known difference.

The programs send no usage data. ONNX Runtime's own reports to Microsoft are
turned off.

## Not affiliated with Datalab

This is an unofficial port. Marker's code is under the Apache License 2.0, and so
is this. The models are downloaded separately and are not free for everyone:
their [licence](licenses/indra_ocr-1.3.1.txt) allows personal use and research,
but not use by a company with more than 5 million US dollars in yearly revenue
or in funding, or by anyone whose product competes with Datalab's. Read it
before you use them at work.
[THIRD_PARTY.md](THIRD_PARTY.md) lists the work of others in here.
