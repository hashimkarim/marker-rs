# Port contract

## Reference

marker-pdf 2.2.1, indra-ocr 1.3.1, surya-ocr 0.24.1, pdftext 0.7.1 (all
Apache-2.0 code). Pin these exactly, along with the model revisions they
download. Do not follow upstream until the port is complete.

## Scope

Everything marker-pdf 2.2.1 does for a user:

- **Input:** PDF and images first, then DOCX, PPTX, XLSX, HTML and EPUB.
- **Modes:** `no_ocr`, `fast`, `balanced` and `vllm`. The large models stay
  behind `llama-server` or vLLM, as they do in Python; port the client,
  server management, prompts and parsers, not the inference engine.
- **Pipeline:** providers, builders, all processors (including the optional
  LLM ones), schema, converters (PDF, table, OCR and any others present).
- **Output:** Markdown, JSON, HTML, chunks, OCR JSON, extracted images,
  metadata.
- **LLM services:** each one in `marker/services`.
- **Interface:** the CLI commands, their options and config files, and the
  HTTP server. (Version 2.2.1 has no Streamlit viewer any more: its viewer is a
  page of the HTTP server, and is ported.)

Work in this order, finishing each with its comparison before the next:

1. Comparison harness: capture Python's intermediate results per stage, and
   compare final outputs.
2. pdftext (PDFium text layer) and the PDF provider.
3. Indra OCR and layout on ONNX Runtime.
4. Schema, builders, processors, renderers: `no_ocr` and `fast` end to end.
5. `balanced` and `vllm`.
6. LLM processors and services.
7. Other input formats, batch CLI, server.
8. Performance: profile, then optimise without changing output.

## Definition of done

- Every module and option of the reference is listed in the status table as
  done, or as out of scope with a reason.
- **Stage parity:** intermediate results equal Python's on the corpora: text,
  structure, the order of keys, and the bits and kind (`0` or `0.0`) of numbers.
- **Output parity:** `no_ocr` and `fast` output is identical to Python's on
  the 210-page olmOCR-Bench sample and the five full documents, or each
  difference is explained under "Deliberate differences". `balanced` depends
  on model sampling, so compare it with Python's own run-to-run variation.
- **Accuracy:** the olmOCR-Bench sample score is no lower than Python's, both
  measured on the same machine. Earlier laptop scores for Python: `fast` 65.7,
  `balanced` 78.5, `no_ocr` 39.0.
- **Cost:** wall time, CPU time, peak RAM and install size are measured
  against Python in alternating runs with the same cores.
- `cargo fmt --check`, `cargo clippy -D warnings` and `cargo test` pass in CI.
- An independent review has compared the port with the Python source, module
  by module, looking for missing behaviour.

## Known so far

- `oar-ocr` 0.12.0 (Apache-2.0) ports Indra 1.1.2. It is a possible starting
  point with attribution, but the reference here is 1.3.1. It scored 59.0
  on the sample, against 65.7 for Python Marker 2 `fast`, with the largest
  gaps in arXiv math, scanned math and tables. The cause is unproven.
- Marker 2 `fast` kept no images in earlier runs. Reproduce that behaviour
  first. An improvement would be a separate option, off by default.
- In one profile of `fast`, ONNX Runtime was 47% of the time, so most of any
  speed gain has to come from the rest.

## Accuracy

`parity/score.sh` with olmOCR's own scorer on the 210-page sample, both sides
on this machine:

| Mode | Python | Rust |
| --- | --- | --- |
| `no_ocr` | 39.0 | 39.0 |
| `fast` | 65.7 | 65.7 |
| `balanced`, first run | 78.3 | 78.3 |
| `balanced`, second run | 78.4 | 78.4 |

In `no_ocr` and `fast` every suite has the same number of passed tests in both.
`balanced` uses llama.cpp with the same model and sampling for both sides, and
its answers change from run to run: of the 210 pages, 17 differ between the two
runs of Python, 18 between the two runs of Rust, and 13 to 21 between a run of
Python and one of Rust. The passed tests are the same in all four runs but for
one suite (`old_scans_math`: Python 292 and 294, Rust 292 and 294).

## Cost

`parity/cost.py`: median of three runs that take turns, on a Ryzen 7 3700X (8
cores, 16 threads). Python → Rust. Memory is the sum over all processes.

All cores (`parity/cost.py 3 0-15 no_ocr fast -- <files>`):

| Files | Mode | Wall time, s | CPU time, s | Peak memory, MB |
| --- | --- | --- | --- | --- |
| Census, 62 pages | `no_ocr` | 89.1 → 2.6 | 140 → 14 | 1930 → 1188 |
| | `fast` | 38.7 → 8.8 | 156 → 57 | 2289 → 3181 |
| NACA 1135, scan, 12 pages | `no_ocr` | 10.2 → 3.5 | 52 → 20 | 868 → 981 |
| | `fast` | 11.0 → 3.6 | 55 → 20 | 899 → 1208 |
| NIST ITL, 23 slides | `no_ocr` | 5.1 → 0.7 | 15 → 2.9 | 793 → 552 |
| | `fast` | 7.2 → 0.9 | 31 → 5.0 | 855 → 684 |
| NIST SP 800-37, 183 pages | `no_ocr` | 20.0 → 2.3 | 53 → 9.1 | 2720 → 1583 |
| | `fast` | 39.0 → 6.7 | 189 → 45 | 1984 → 1617 |
| ResNet, 12 pages | `no_ocr` | 5.9 → 0.6 | 14 → 1.6 | 899 → 407 |
| | `fast` | 10.8 → 2.9 | 49 → 19 | 980 → 1258 |
| 210 olmOCR pages, one file each | `no_ocr` | 32.2 → 13.6 | 351 → 78 | 5321 → 3518 |
| | `fast` | 68.8 → 41.7 | 932 → 245 | 6446 → 4210 |

Four threads, like a small laptop (`parity/cost.py 3 0-3 no_ocr fast -- <files>`):

| Files | Mode | Wall time, s | CPU time, s | Peak memory, MB |
| --- | --- | --- | --- | --- |
| Census | `no_ocr` | 92.3 → 3.1 | 116 → 9.8 | 1928 → 1070 |
| | `fast` | 45.4 → 11.2 | 129 → 38 | 2332 → 2563 |
| NACA 1135 | `no_ocr` | 14.4 → 4.8 | 44 → 15 | 866 → 702 |
| | `fast` | 15.0 → 4.7 | 47 → 16 | 853 → 866 |
| NIST ITL | `no_ocr` | 5.7 → 0.9 | 9.9 → 2.1 | 793 → 388 |
| | `fast` | 8.8 → 1.2 | 21 → 4.1 | 856 → 472 |
| NIST SP 800-37 | `no_ocr` | 20.4 → 3.0 | 38 → 8.1 | 2720 → 1472 |
| | `fast` | 50.3 → 8.5 | 150 → 30 | 1990 → 764 |
| ResNet | `no_ocr` | 6.1 → 0.7 | 10 → 1.3 | 898 → 351 |
| | `fast` | 14.2 → 3.8 | 41 → 12 | 988 → 915 |

With many cores the port needs more memory than Python in some `fast` runs,
because it works on one page per core at a time.

Install size: Python's environment has 732 MB. The port has four programs of
about 23 MB each, ONNX Runtime (35 MB) and PDFium (8 MB). Both download the
same 110 MB of models. `balanced` time is the model's: 1050 s in Python and
about 1000 s here for the 210 pages.

## Additions

These are not in Marker. They are off by default, and with them off the output
is the same as Python's.

### `--cpu_limit`

`--cpu_limit 25` keeps a program to a quarter of the processor. All four
programs have it, and it covers what they start: workers, inference servers.
On Linux the program may then only run on that share of the processors
(rounded down, at least one, and on different cores first) and has a lower
priority, so it cannot use more, whatever its libraries do. Two programs with a
limit share the same processors, so together they also stay within the larger
one. It does not limit graphics cards.

Windows does the same with `SetProcessAffinityMask` and a lower priority class,
which children inherit; with more than 64 processors it refuses the option.
macOS has nothing like it. There the program and its workers together work with
only that many threads, so an own thread that waits for another program is not
counted, and `marker` and the servers convert at most as many files at a time.
All of them, and an inference server, have a lower priority, but the inference
server is not limited.

Without it, pages are read on all cores but not on the second thread of each, so
a processor with hyper-threading rarely shows more than half its load in `fast`.

Census (62 pages) in `fast` on a busy Ryzen 3700X (16 threads), one run each, the output
the same every time:

| Limit | Wall time | Processor used | Peak memory |
| --- | --- | --- | --- |
| none | 21.9 s | 25.5% | 2.8 GB |
| 50 | 16.3 s | 26.9% | 3.9 GB |
| 25 | 23.2 s | 20.1% | 2.5 GB |
| 10 (one of 16) | 53.5 s | 6.2% | 1.5 GB |

### `--extract_figures`

Keeps the figures of a PDF in `fast` and `no_ocr`, whose layout model does not
know pictures. It also works from a config file (`"extract_figures": true`),
but not through the HTTP server, whose fields are Marker's. The other modes
find pictures themselves and ignore it, and so does `--disable_image_extraction`.

It uses no model. The `figures` crate looks at the images and paths of a page,
joins those that touch, and keeps what looks like a figure: images, curves and
slanted lines, bars, boxes with connectors. A caption ("Figure 5: …") joins the
panels of a figure and confirms drawings that do not look like one alone, and
drawings beside each other that have a caption each stay apart.
Page-wide backgrounds, frames around text, rules, table borders, icons, and
logos or headers that repeat are left out. The picture is cut from the page image at 192 dpi, as Marker cuts its own.

A page is a scan if an image covers it and no visible text is drawn on that. Its
layout and its text are uncertain, so there the ink decides (`scan.rs`): ink
that is connected and larger than letters is a drawing. Drawings that are near
each other and not parted by a paragraph belong together. A caption says whose
figure they are, also when it was misread ("Flgure 3. -"); what lies between
them is part of the figure. Without a caption, a large drawing is a figure
unless it is a frame, a table (only straight lines, with text in them), a form
or a cover (many words), or handwriting.

- **Output.** Figures are Marker's `Figure` or `Picture` blocks, with its image
  names, links and groups with captions, in every output format. A figure stands
  next to its caption, or without one before the text below it in its column.
- **Text in a figure.** Short labels in a figure leave the text flow, where they
  would be noise, and become the description of the picture: the `alt` text in
  Markdown and HTML, `<p role="img">` in JSON and chunks. A paragraph that lies
  in a figure stays in the text. A chart that the layout took for a table becomes
  a figure if it has a figure's caption; its numbers go to the description, too.
- **Accuracy: expect about 87% of the figures, and 8 of 10 pictures right.**
  This is the one run on the test set, 16 PDFs with 100 figures that were marked
  and committed (`5b831dd`) before the port had seen them. The rules were fixed
  before that and have not changed since.

  | Test set, `fast` | Recall | Precision |
  | --- | --- | --- |
  | All 16 files | **87/100 = 87%** | **89/112 = 79%** |
  | 8 scans: NACA, NASA, NBS, USGS | 45/53 = 85% | 46/57 = 81% |
  | 8 born-digital: arXiv, PLOS, USGS | 42/47 = 89% | 43/55 = 78% |

  `parity/figures.py parity/figures/test.json $MARKER_RS_DATA/bench/figures-test`
  compares the pictures with the marks. A figure counts as found if the pictures
  within its outer box cover at least 90% of it. Logos and cover art count
  neither way. Six of the 13 figures that were
  not found were cut out, but not whole (67 to 89% of the marked box). One figure
  was forgotten in marking (page 21 of `nasa-19660030325.pdf`); the port cuts it
  out with a stamp above it, and that counts as a wrong picture here. The first
  start of the run stopped while it drew the pages, for want of a Python package,
  and was repeated with the same program.

  What went wrong: stamps and headings of a scan that become part of the figure;
  panels in a row that are not joined, so that one figure gives up to six wrong
  pictures; the text beside a figure cut out with it; a coloured cover, and the
  coloured head of a table; a chart of bars that was not found; a diagram made of
  loose arrows and text.

  The other sets were used to make the rules, so they only show that nothing got
  worse:

  | Development set | `fast` | `no_ocr` |
  | --- | --- | --- |
  | `development`: 14 papers and scanned reports, 107 figures | 103/107, 105/108 | 93/107, 103/118 |
  | `documents`: the five documents, 44 figures | 42/44, 42/45 | 40/44, 40/44 |
  | `reports`: 9 papers and reports, 58 figures | 57/58, 57/58 | 57/58, 57/58 |
  | `scans`: 6 scanned NACA and NASA reports, 75 figures | 72/75, 78/80 | 71/75, 82/84 |
  | `olmocr`: the 210 pages, 57 figures | 50/57, 52/56 | 46/57, 48/61 |

- **Known misses**, besides those: on scans, small drawings without a caption and
  photographs on one black plate. Elsewhere, charts made only of grid lines,
  figures side by side whose captions are on one line of text, and slides with a
  diagram of loose photos. Notes below a chart are sometimes cut out with it.
- **Score.** olmOCR-Bench with the option: `fast` 65.9 (65.7 without), `no_ocr`
  39.5 (39.0 without). One table test is lost, because a forest plot becomes a
  figure.
- **Cost**, measured before the last change of the rules, `parity/cost.py --figures`, median wall time without → with, for
  Census, NACA scan, ITL slides, SP 800-37 and ResNet. `fast`, all cores (five
  runs): 9.0 → 9.4, 3.7 → 4.0, 0.9 → 1.4, 6.5 → 6.8, 2.9 → 2.9 s; four threads
  (three runs): 10.8 → 11.3, 4.7 → 5.1, 1.2 → 1.8, 8.4 → 8.8, 3.9 → 4.0 s.
  `no_ocr` takes 0.03 to 0.5 s more. The 210 olmOCR pages, many of
  them scans: 41.7 → 44.3 s in `fast` with all cores (three runs). Peak memory
  with it is at most 0.3 GB higher (Census, four threads) and as often lower; it
  varies about as much between runs.
- **A layout model instead of the rules**, evaluated but not added:
  PP-DocLayout-S and -M (Apache-2.0), the boxes `image` and `chart` alone,
  without captions or rules. `parity/layout_model.py` runs them,
  `parity/figures.py --found` scores them on the same marks. The threshold was
  chosen on the development sets (S 0.45, M 0.5), then the test set was run once.

  | | Rules | S | M |
  | --- | --- | --- | --- |
  | Test, recall | 87/100 | 90/100 | 88/100 |
  | Test, precision | 89/112 | 93/126 | 90/104 |
  | Test, scans | 45/53, 46/57 | 47/53, 49/69 | 47/53, 48/56 |
  | Test, born-digital | 42/47, 43/55 | 43/47, 44/57 | 41/47, 42/48 |
  | Development sets, recall | 324/341 | 265/341 | 264/341 |
  | Development sets, precision | 334/347 | 271/452 | 282/375 |
  | Download | none | 4.9 MB | 23.5 MB |
  | Time a page, 1 / 2 / 4 threads | | 40 / 25 / 20 ms | 192 / 110 / 72 ms |
  | Memory for it | | about 80 MB | about 210 MB |

  The development sets favour the rules, which were made with them. On files new
  to both, the models find about as much; M has fewer wrong pictures (87% right
  against 79%). They fail on other pages than the rules: M gets the NASA and NBS
  scans that the rules cut badly, the rules get panels that M parts. M with the
  captions and the panels of the rules would be the thing to try next; that
  combination was not measured. Time is for the model without drawing the page,
  on a machine that did other work. The ONNX files were made from Paddle's with
  `paddle2onnx` 2.1.0 and give the same boxes on three pages (largest
  difference 0.0002 of a pixel).

### `--read_formulas`

Reads the formulas of a PDF in `fast` with models made for them, on the
processor. It also works from a config file (`"read_formulas": true`), but not
through the HTTP server, whose fields are Marker's. The other modes ignore it:
`no_ocr` reads nothing, and in `balanced` and `vllm` the large model does it.

PP-DocLayoutV4 finds the formulas of a page and PP-FormulaNet plus-M writes them
as LaTeX (`crates/formulas`). `indra/src/formula.rs` then puts them in the place
of what Indra read: a display formula becomes a block of its own, where the
reading order had the lines it covers; an inline one goes into its line. As that
happens before Marker's blocks are made, all output formats have them. The rules:

- **Which pages.** Only pages on which Indra's own small model for formulas read
  one of at least eight symbols; finding formulas takes about 2 s of processor
  time a page. Of the olmOCR pages on which that model read anything, this skips
  16 of the 19 without a formula to read, and 3 of the 73 with one.
- **Which formulas.** All display formulas, and inline ones that are at least
  four times as wide as high. Shorter ones are a symbol or two, which Indra reads.
- **What is not used.** LaTeX with unequal braces or a dollar sign, a reading
  without an end, and Chinese on a page that has none. Indra's reading stays there.

The number of an equation stays only if Indra read it, and mostly it does not,
with or without the option.

If the models cannot be loaded or run, the conversion ends with an error, not
with Indra's formulas.

- **Score.** olmOCR-Bench with `parity/score.sh`, without → with, passed tests
  in brackets, both with `--extract_figures`:

  | Suite | without | with |
  | --- | --- | --- |
  | overall | 65.9 | 71.0 |
  | arXiv maths | 60.6 (100/165) | 76.4 (126/165) |
  | maths in old scans | 24.8 (97/391) | 49.9 (195/391) |
  | headers and footers | 83.8 (62/74) | 83.8 (62/74) |
  | long tiny text | 84.2 (170/202) | 84.2 (170/202) |
  | several columns | 68.9 (82/119) | 68.9 (82/119) |
  | old scans | 29.4 (45/153) | 29.4 (45/153) |
  | tables | 75.6 (124/164) | 75.6 (124/164) |

- **Cost.** `parity/cost.py --formulas 3 0-3 fast` on the documents (the 210
  pages once), four threads. A formula takes about 1.5 s of processor time, so it
  depends on how many there are; files without any take as long as before.
  MinerU's `basic`, which reads formulas with the same model, takes 20 s for
  ResNet and 100 s for NACA on these cores (mineru-rs), so for a file full of
  formulas this option is no faster than that:

  | Files | Wall time, s | CPU time, s | Peak memory, MB |
  | --- | --- | --- | --- |
  | Census | 10.5 → 10.6 | 37 → 37 | 2748 → 2636 |
  | NACA 1135, 195 formulas | 4.6 → 114 | 15 → 363 | 874 → 1646 |
  | NIST ITL | 1.2 → 1.1 | 3.9 → 3.8 | 513 → 486 |
  | NIST SP 800-37 | 8.5 → 8.5 | 30 → 31 | 923 → 852 |
  | ResNet, 9 formulas | 3.7 → 10.1 | 12 → 33 | 927 → 1567 |
  | 210 olmOCR pages | 56 → 340 | 222 → 1203 | 4120 → 3018 |

- **`marker`** has at most two workers with it, unless `--workers` says otherwise,
  as each loads the models (about 0.9 GB). With six the 210 pages took 305 s and
  7.9 GB.
- **The first time** it downloads 340 MB. ONNX Runtime would need 2.5 GB and
  seconds to unpack the 8-bit weights each time it loads them, so that is done
  once: ResNet took 28 s and 3.1 GB then. After that the models take 0.63 GB in
  the cache folder.
- **Against PaddleX.** `parity/formulas.sh`: on 215 formulas from the olmOCR
  pages and papers, the model gets the same values as from PaddleX 3.8, to the
  last bit, and the LaTeX is what PaddleX's code makes with the same model.
  It is also that of the official model with full weights, 215 of 215.
  Two things differ from PaddleX by intent: a reading that has repeated itself
  for 256 symbols is stopped, and `\operatorname{l o g}` loses its spaces.
- **Other papers.** In DDPM and GAN, which are not in olmOCR-Bench, `fast` has 11
  and 4 display formulas, some of them wrong, and with the option 26 and 10.
- **Rejected.** Only the display formulas (the overall score would be about
  69.8), only those that Marker's layout finds (66.9), and leaving out inline
  ones in lines that Indra's model has read already (12 tests fewer). A second
  copy of the reader for more formulas at a time (NACA 15% faster, ResNet not,
  0.6 GB more).
- **Models**, pinned by revision and SHA-256 in `marker/src/ocr/formulas.rs`:
  `PaddlePaddle/PP-DocLayoutV4_onnx` (official) and, for the reader,
  `opendatalab/MinerU-4.5_models_onnx`, a smaller form of PaddlePaddle's model
  that MinerU's authors made. PaddlePaddle has no ONNX file of it. Both are under
  the Apache License 2.0 by their model cards.

## Status

| Component | State | Proof |
| --- | --- | --- |
| Comparison harness (`parity/`) | done | `parity/all.sh` runs every comparison below. `parity/compare.py` is exact: files on both sides, order of keys, kind and bits of numbers. `parity/selftest.sh` replaces the port by one that crashes, stops silently, or has one small fault (a bit, a sign, `0` for `0.0`, a letter, the order of keys, an extra or missing file), and expects every script to fail: 17/17 scripts pass as they are and fail with each of their faults, 100 in all |
| pdftext 0.7.1: text, links, references, tables, plain text, CLI | done | `parity/stage.sh pdftext`: 5/5 documents and 210/210 olmOCR pages equal, tolerance 0 |
| numpy, OpenCV and Pillow operations used by Indra (`imgops`, `pyext`) | done | `parity/ops.sh`: all random cases equal, tolerance 0 |
| Indra 1.3.1: detection, recognition with its language models, script routing, page reading (auto and OCR), tables, math, reading order, layout, Markdown | done | `parity/stage.sh indra`: 210/210 olmOCR pages and the first 12 pages of 5/5 documents equal, tolerance 0 |
| Beautiful Soup 4.15 on `html.parser`, `html.unescape` (`soup`) | done | `parity/calls.sh soup`: 60000/60000 random calls equal |
| markdownify 1.2.4 with Marker's overrides, `cleanup_text` | done | `parity/calls.sh markdown`: 60000/60000 random calls equal |
| ftfy 6.3 `fix_text` | done | `parity/calls.sh ftfy`: 40000/40000 random calls equal |
| JPEG encoding of images (Pillow defaults) | done | `parity/ops.sh jpeg`: 3000/3000 files byte-equal |
| PDF provider | done | `parity/stage.sh provider`: 5/5 documents and 210/210 pages equal, tolerance 0 |
| Blank-area check (`utils/image.py`) | done | `parity/ops.sh ink`: 20000/20000 equal |
| Text helpers of the builders and processors: `fix_latex`, `clean_html`, garble score, script check, header similarity, heading levels (k-means) | done | `parity/calls.sh blocks`: 100000/100000 calls and 4000/4000 heading sets equal |
| Schema, builders, the 19 processors without a language model, renderers: Markdown, HTML, JSON, chunks, OCR JSON, images, metadata; `no_ocr` | done | `parity/stage.sh no_ocr`: 5/5 documents and 210/210 pages equal after every processor and in every output, tolerance 0 |
| The same in `fast` | done | `parity/stage.sh fast`: 5/5 documents and 210/210 pages equal, tolerance 0 |
| Surya 0.24.1 client (`surya`): prompts, requests and retries, image scaling, decoder of the compact format, parsers, merged cells, blank blocks, server start and reuse (vLLM, llama-server, llama-cli, mlx) | done | `parity/calls.sh surya`: 200000/200000 random calls equal; `parity/backends.py`: 22/22 cases equal in the programs' arguments, questions, output, exit codes and log, with stand-ins for docker, podman, llama-server, llama-cli and mlx-vlm; `parity/ops.sh lanczos`: 1500/1500 images equal; the requests, by the stages below |
| `vllm` | done with made-up answers | `parity/surya.sh vllm made-up`: 5/5 documents and 210/210 pages equal, tolerance 0; every question of the port was also asked by Python |
| `balanced` | done with made-up answers | `parity/surya.sh balanced made-up`: 5/5 documents and 210/210 pages equal (one in a process of its own, as in `no_ocr`), tolerance 0; the same questions |
| markdown2 2.5.6 with `tables` (`markdown`) | done | `parity/calls.sh markdown2`: 40000/40000 random texts equal |
| WebP encoding (Pillow defaults) | done | `parity/ops.sh webp`: 1000/1000 files byte-equal |
| The same with a real server: `balanced` with llama.cpp's answers | done | `parity/surya.sh balanced real`: 10/10, 5/5 documents and 210/210 pages equal (one in a process of its own), tolerance 0, when both sides get the same answers |
| Language model processors (table, table merge, form, complex region, image description, equation, handwriting, math block, section headers, page correction) and services (Gemini, Vertex, Claude, OpenAI, Azure, OpenRouter, Ollama) | done with made-up answers; no real service was used | `parity/llm.sh <service> <mode>`: a stand-in HTTP server answers both sides. Request bodies, schemas and headers come from the Python clients' real requests. `fast` with every service: 10/10 documents equal, for OpenAI also with three questions at a time (on longer documents Python itself crashes with three). `vllm` with Gemini, Vertex, Claude, OpenAI and OpenRouter: 210/210 pages equal; tolerance 0; the same questions |
| Debug processor | done | `parity/stage.sh debug`: 2/2 documents and 210/210 pages equal in `blocks.json` and page images; the drawn text differs, see below |
| Image files (`pictures`): PNG, JPEG, GIF, WebP, BMP, TIFF, ICO, PSD, JPEG 2000, AVIF in all of Pillow's colour modes; choice of the provider by content | done | `parity/images.sh`: 117/117 ordinary files equal at both resolutions; of 327 files in rare layouts 279 equal, 48 differ for the reasons in `parity/odd-images.known`; of 348 AVIF files (libavif's and AOM's public test files and 120 from Pillow) 340 equal, 8 broken ones differ for the reasons in `parity/avif.known`. `parity/files.sh $MARKER_RS_DATA/bench/images no_ocr fast` and `CORPORA=images parity/surya.sh balanced made-up`: 117/117 equal, tolerance 0 |
| DOCX, PPTX, XLSX, EPUB to HTML (`office`: mammoth, python-pptx, openpyxl, ebooklib with libxml2's HTML repair, and Marker's providers) | done | `parity/files.sh <folder> html`: 292/292 DOCX, 210/210 PPTX, 45/45 XLSX and 46/46 EPUB files from the test suites of mammoth, python-docx, python-pptx, ebooklib, pandoc and Tika and the IDPF samples; 500/500 workbooks of `parity/make_sheets.py` and 2000/2000 books of `parity/make_books.py` with broken HTML; 2000/2000 made-up EPUB packages of `parity/make_packages.py` (507 of them refused by both sides); for books, where the port has its own words for what is wrong, both sides have to refuse the same ones (`ANY_ERROR=1`); tolerance 0, images compared by their pixels |
| HTML to PDF (WeasyPrint 63.1 with tinyhtml5, tinycss2, cssselect2, pydyf; `weasy`): HTML parser, styles, text shaping through Pango, layout, drawing, SVG, images, web fonts (WOFF, WOFF 2), links, bookmarks | done | `parity/files.sh <folder> dom layout pdf`: 720/720 real pages (package documentation), 1992/1992 pages of WeasyPrint's test suite (5 of them differ in `pdf`: attachments, see below), 292/292 DOCX, 210/210 PPTX, 45/45 XLSX files, 500/500 made-up workbooks, 2000/2000 made-up books and 38/38 pages with WOFF 2 fonts equal, tolerance 0. `parity/fonts.sh <folder>`: 1254067 glyphs in the embedded fonts have exactly the same outlines, widths and characters |
| DOCX, PPTX, XLSX, HTML, EPUB to the final outputs | done | `parity/files.sh <folder> no_ocr`: 292/292 DOCX, 210/210 PPTX, 45/45 XLSX, 720/720 HTML files equal in every output, tolerance 0; 44/46 EPUB files (`bench/books-output`), each in a process of its own: on `jlreq-in-english` Python crashes (see below), and `mahabharata` (36 MB of HTML) needs more than the 19 GB that this machine can spare in Python, so it was not compared. `fast`: 50/50 HTML files and 83/100 DOCX and PPTX files equal; the other 17 are blank, where Python crashes, see below |
| Table and OCR converters | done | `parity/stage.sh table`, `parity/stage.sh ocr` (`fast`), `parity/surya.sh table_balanced made-up`, `parity/surya.sh ocr_balanced made-up`: 5/5 documents and 210/210 pages equal in each, tolerance 0 |
| Command lines: Click's rules, messages and help pages, the options of all classes, `ConfigParser` | done | `parity/calls.sh command`: 4000/4000 random command lines and 12/12 help pages equal |
| `marker` and `marker_single`: files, folders, chunks of a batch, skipping, workers, skill, output files | done | `parity/commands.sh`: all 21 cases equal: every output file byte by byte, standard output, usage errors, exit codes |
| `OUTPUT_IMAGE_FORMAT` (JPEG, PNG, WebP, BMP, TIFF) and `OUTPUT_ENCODING` (UTF-8, UTF-16, UTF-32, Latin-1, ASCII, code pages) | done | `parity/ops.sh plain encodings webp`: BMP 300/300, TIFF 300/300, WebP 1000/1000, text 40/40 equal; `parity/commands.sh png webp tiff encoding` |
| Accuracy and run-to-run variation of `balanced` with a real model | done | see Accuracy |
| Reader of formulas (`--read_formulas`, an addition) | done | `parity/formulas.sh`: 215/215 formulas equal to PaddleX 3.8's; `parity/ops.sh pillow`: 6000/6000 equal |
| Cost | done | see Cost |
| Independent review of the port against the Python source | done for 78a1db9 | its ten findings are fixed or listed under "Deliberate differences" |
| Block types and other settings from config files | done | `parity/stage.sh configs`: 40 configs on 10 documents equal |
| Files that ask for more memory than there is, or nest hundreds of thousands deep | done | `parity/hostile.sh` with 68 files and 6 GB of memory: 3 have an unknown extension, 43 are refused with a message and 22 converted, none crashes or hangs; `marker --workers 1` converts the good files among them, and `marker_server` answers for each and goes on |
| Large files, under a memory limit | done | `parity/memory.py`: finds the lowest limit on memory under which Python converts a file (`parity/make_large.py`: pictures of 108 to 380 million pixels in seven formats, an A0 scan at 300 dpi in three modes, a page of 5000 points, a wide table, a picture in a DOCX, a workbook with one far cell), and runs the port under the same limit: 21/21 cases are converted. Where it was measured, the port needs about half |
| Files that take all memory while they are converted | done | `parity/heavy.sh` on `parity/make_heavy.py` (a DOCX of 2.5 MB that unpacks to 400 MB of tiny paragraphs, HTML with a million cells, a PDF whose content of 5 MB is far larger unpacked), in 4 GB without swap: `marker_server` answers with an error for each and converts what comes after it, `marker` converts the other files; the system ends no process |
| Recent papers (YOLO, GAN, DDPM, Adam, Bitcoin) | done | `parity/stage.sh fast papers`: 5/5 equal; `parity/stage.sh no_ocr papers`: 3/5 equal, on the two of `parity/papers-no_ocr.known` Python fails, see "Tables that are texts" |
| Files that are nested as deep as Python can read | done | `parity/files.sh` on `parity/make_deep.py`: 175/175 books and documents equal in `html` and `dom`; in `pdf` and `no_ocr` 158/158, on the 17 of `parity/deep.known` Python fails; 24/24 pages equal in `pdf` and `no_ocr` |
| End of the programs | done | `parity/exits.sh`: 20 rounds of the harness, `marker`, `marker_single` and `marker_server`, with threads that unload PDFium as late as possible, and with Ctrl-C in the middle of the work: every exit code is right |
| pdf.js's test files | done | `parity/stage.sh no_ocr pdfjs`: 1128/1131 PDFs equal, 25 of them fail in both with the same message; the other three are in `parity/pdfjs-no_ocr.known`. Three more are left out: two tiling patterns that keep PDFium busy for more than 12 minutes in Python and for more than 100 s here, and `jpx_numcomps`, on which PDFium ends both programs |
| `repr(float)` and pydantic's floats | done | `parity/calls.sh floats`: 199952/199952 equal |
| `marker_server` and `marker_gui`: the HTTP interface and the web viewer | done | `parity/server.sh`: 80/80 answers equal |
| Packages for Windows x64 and macOS arm64 | done | `package.yml`: `tools/check_package.sh` passes on both; `parity/systems.py` against Linux: 39/50 files equal, the other 11 are in `parity/systems.known`, see "Windows and macOS" |

### Options without effect

All 491 fields of Marker's classes were compared with the port's. These exist
and are accepted, but do nothing, mostly because they do nothing in Python:

- `disable_tqdm`: there are no progress bars to hide.
- `ocr_error_batch_size`: Marker 2 loads no OCR error model.
- `include_slide_number`: Python reads it after the slides are converted, so it
  is always off.
- `DEBUG_DATA_FOLDER`: Python never uses it.
- `override_map`, `default_llm_service`: need Python classes.

### Out of scope in Surya

- The encoder of the compact format and its canonical form: only used to train
  the model.
- Text detection, text line recognition and the OCR error model: Marker 2 does
  not load them.

### Out of scope in Indra

Marker never reaches these, so they are not ported:

- `math_spans`, `math_rescore`, the mask model (`CenterMask`), the stacked math
  decoder: off by default and never switched on by Marker, or their model file
  is not published.
- The picture channel of the detection model: the published model has none, so
  the detector never finds pictures. Picture and figure blocks do exist: Python
  makes one for each caption that has none near it, and so does the port.
- The `tiny` model variant, `words` output, `rotation` argument, converter mode
  `text`, image files through Indra's own converter, area thumbnails, and
  `tsr_rel_span` values other than the published `rel2`.
- `indra-ocr-native`: a compiled accelerator that gives the same results.

## Deliberate differences

- **Escaped marks in the text of an image.** markdown2 hides `\*` in
  `![a \* b](c)` behind a random name and forgets to put it back, so its output
  has `md5-…` there. The port writes the character.
- **Encoded e-mail addresses.** markdown2 encodes the characters of `<me@a.b>`
  at random, differently in each run. The port always encodes them the same way.

- **`strip_existing_ocr` works.** With the pinned pypdfium2, Python stops with
  `AttributeError: 'PdfImage' object has no attribute 'get_pos'` when it looks
  for a page-wide image. The port reads the image's bounds, as that code
  intends.
- **Heading levels with more than 256 headings.** scikit-learn adds partial sums
  in the order its threads finish, so Python does not always agree with itself.
  The port gives Python's result with one thread (`OMP_NUM_THREADS=1`), which
  the comparison uses.
- **Some image files work that Python cannot read,** such as TIFF planes with
  an extra channel, 4-bit BMP grays, big-endian BigTIFF and AVIF files with a
  broken gain map; files that Pillow
  decodes to noise are decoded right. TIFF with Zstandard or LZMA compression
  is not supported. `parity/odd-images.known` and `parity/avif.known` list every case.
- **Debug images are drawn.** Pillow stops with `raqm_layout() failed` when the
  text of a line ends in a newline, and so does Python with `--debug`. The port
  draws the image. Boxes are the same; the labels are drawn by another
  rasterizer, so their pixels differ.
- **Several questions at once to a language model.** In `fast`, Python renders
  the page images for `max_concurrency` questions on several threads. PDFium
  does not allow that: Python crashes or draws wrong pixels now and then. The
  port draws on one thread and only asks on several.
- **Page correction ends.** Python asks for a new page order until the model is
  satisfied or Python's recursion limit is reached. The port stops after 100
  rounds for a page.
- **The font is downloaded when it is first needed,** not on every start.
- **Google credentials.** Service account keys, user credentials and the
  metadata server work. External account, impersonated and GDCH credentials are
  not supported: they are separate sign-in systems of Google's library that
  Marker does not mention.
- **Only Marker's own classes** can be named in `--processors`,
  `--converter_cls` and `--llm_service`; a Python class of the user's cannot be
  loaded.
- **Default output folder.** Python writes to `conversion_results` next to its
  installed packages, the port to `conversion_results` in the working folder.
  `OUTPUT_DIR` changes it for both.
- **A crashed worker** fails the file it had, and another takes its place, also
  with `--workers 1`. Python's pool waits forever.
- **Conversions in processes of their own.** `marker_server` and `marker_gui`
  convert in worker processes, which stay for the next request, so models are
  loaded once. What ends a worker fails its request only. On Linux and Windows
  each worker has a limit on its memory (`RLIMIT_DATA`; on Windows a job object
  with a limit on what the process has committed): a request to the server gets half of what is
  free then, the files of `marker` equal parts, and at least 1 GB. A
  document that does not fit is tried once more alone, with all that is free. So
  a file cannot end the server through memory, as long as other programs do not
  take what was free. The limit does not count swap. macOS has no such limit;
  there only the separate process protects the server.
  `marker_single` has no second process: a file can still take all the memory,
  and the system then ends the program, as it does Python's.
- **Files that ask for too much memory at once** fail with "not enough memory":
  before a buffer is made whose size comes from the file (page images, pictures,
  fonts, gradients, tables), the port checks its size against the memory and swap
  that is left, in a container also of its limit. What Python can convert in the
  same memory is not refused (`parity/memory.py`). Python takes the memory until
  the system ends it. On macOS memory counts as free if it is unused or
  holds copies of files, and the room on the disk counts as swap.
- **Office files and books** may unpack to 500 MB and have 10,000 entries, as in
  Marker, but the port counts the bytes that really come out, not those that the
  archive declares.
- **Books that name a file many times.** A small book can put one picture on
  thousands of pages, or list one file thousands of times. The port refuses a
  book of which more than 1 GB would be read, or whose HTML would be larger.
  Python takes the memory.
- **What is wrong with a book** is said in the port's own words. Python passes
  on whatever error its library runs into.
- **Processing instructions in the metadata of a book.** Python stops with
  `'…cython_function_or_method' object has no attribute 'rfind'` when one is
  directly in the `metadata` of the package. The port ignores it, as Python does
  everywhere else.
- **No progress bars** except one for the files of a batch.
- **`marker_gui`** reads its options by the rules of the other commands, so an
  unknown option is an error.
- **The HTTP server** reports broken JSON with the same status and position but
  its own words. It converts up to 8 documents at a time.
- **Array formulas in Excel files.** Python writes the address of an object
  (`<openpyxl.worksheet.formula.ArrayFormula object at 0x…>`), a different one
  in each run. The port writes the formula. Cells of data tables, where Python
  does the same, stay empty.
- **Parts of Excel files that are not used.** openpyxl checks styles, charts and
  drawings strictly and refuses a file for a wrong value in them. The port reads
  the cells.
- **Blank pages in `fast`.** Python stops with `TypeError: 'NoneType' object is
  not iterable` in the section header processor when a page has nothing on it,
  and gives no output for the whole file. The port gives an empty page.
- **System libraries for HTML and office files.** Like WeasyPrint, the port
  loads Pango, fontconfig and HarfBuzz from the system when it first needs them.
  On macOS it looks in the folders of Homebrew and MacPorts, on Windows in
  `WEASYPRINT_DLL_DIRECTORIES`, in `PATH`, and in the folders of MSYS2 and of the
  GTK runtime. Without them these files fail with a message that says how to
  install Pango; PDFs and images do not need it.
- **One web page at a time.** Pango's font caches are not safe with several
  threads, so a process converts one HTML or office file to PDF at a time.
- **No warnings from WeasyPrint.** It logs CSS rules and addresses that it
  ignores. The port ignores the same ones silently.
- **Attachments of web pages** (`rel=attachment` with a `data:` address) are not
  put into the PDF. They have no effect on Marker's output.
- **Rare CSS that WeasyPrint fails on.** `[*|attribute]` selectors and an empty
  side in a grid template stop the conversion in Python and are ignored here.
- **Deep nesting.** Python stops with `maximum recursion depth exceeded` when
  boxes are some 130 to 330 levels deep in each other, tables in a DOCX file some
  70, rules in rules some 100 to 300. The port goes on to 1000 levels of boxes
  and 300 of rules, and then fails with `elements are nested too deeply`. It
  also stops at 10,000 elements in each other that have no boxes or are in an
  Office file; Python reads hidden ones. The HTML of books ends at 256 open
  elements on both sides, as in libxml2.
- **Slow layouts.** The time for grids, flex boxes and columns in each other, and
  for variables that name another one twice, doubles or more with each level,
  as in WeasyPrint: six columns in each other take Python 31 s and the port 6 s.
  A page with 60 of them takes the port longer than anyone waits.
- **SVG images** stop at 300 nested elements, about where Python reaches its
  recursion limit. Numbers after the end of a path end the drawing; Python
  never returns.
- **More pages at a time.** A long file is read, drawn and laid out on all
  cores, with a copy of PDFium per thread. This takes more memory in `fast`.
- **Page images are drawn when something needs them,** in `fast` too.
- **`local.env`** is searched from the working folder upwards. Python starts at
  its installed package.
- **Output image formats** other than JPEG, PNG, WebP, BMP and TIFF, and output
  encodings with several bytes per character other than Unicode's, are errors.
  PNG files hold the same pixels but are compressed differently.
- **Surya's log is shown.** Python leaves its logger without a handler, so
  what it says about starting and stopping servers is lost.
- **Stopping a model server** takes as long as the server needs. Python never
  collects its child process, takes it for alive, and waits ten seconds.
- **`mlx`** runs the `python3` in `PATH`, as there is no Python around the port.
- **Pictures in books and office files.** Python deletes the PDF that it made
  from the file as soon as nothing seems to use it, at times before the pictures
  are cut out of it, and then stops with `FileNotFoundError`. The port keeps it
  until the end.

- **Tables that are texts.** When Marker takes a table for a text block it only
  changes its type, and stops later with `"Table" object has no field
  "has_continuation"` if the text goes on in the next block. The port makes it a
  text block.
- **Blocks in right-to-left pages.** WeasyPrint stops with an `AssertionError` in
  `avoid_collisions` when a block with its own formatting context, such as one
  with `overflow: hidden`, is in an element with `direction: rtl`, so Marker
  cannot convert many Arabic and Hebrew web pages. The port puts the block at the
  right edge, as WeasyPrint does with tables and pictures, and converts the page.
- **Codes that are no characters.** Some fonts give PDFium codes above
  0x10FFFF. Python stops with `chr() arg not in range(0x110000)` (pdf.js's
  `issue11768_reduced`) or `Python int too large to convert to C int`
  (`issue18117`). The port writes U+FFFD for them.
- **Wrong values in a config file** (a text for a number, `null` for a setting
  that cannot be empty) are an error at the start. Python only fails when it uses
  the value, or not at all.
- **Hyphenation.** Only the patterns of eight languages may be in the program, see
  [THIRD_PARTY.md](../THIRD_PARTY.md). For the others, HTML with `hyphens: auto`
  is not hyphenated unless `MARKER_HYPHENATION_DIR` names a folder with them, as
  it does in the comparisons.
- **The order of equal keys,** see below.

### The order of equal keys

`np.argsort` and `np.argpartition` leave the order of equal keys open, and it
depends on the processor: with AVX2 or AVX-512 numpy uses other algorithms. On
the W3C's flexbox specification, `NPY_DISABLE_CPU_FEATURES=X86_V3` changes 14
values of Python's own result; the port differs from Python with AVX2 in 6 and
from Python without it in 18. There is no order to follow, so the port keeps
equal keys in the order they came in, everywhere. `parity/web.known` names the
only file of all corpora on which it shows: two texts at exactly the same place
in a table, and one `colspan`.

| Where in Python | Equal keys are | What can change |
| --- | --- | --- |
| `indra_ocr/layout_post.py:88`, `table_verify.py:85` | lines with the same middle | which of them starts a row, so a row or a `colspan`, if texts overlap |
| `marker/ocr/indra.py:1031` | lines of an equation with the same middle | the order of two parts |
| `indra_ocr/order_post.py:86` | blocks with the same score | nothing in practice: the scores are sums of model outputs |
| `indra_ocr/order_post.py:133, 168` | blocks with the same edge | nothing: a gap needs a larger edge than all before it, so blocks with the same one stay on the same side |
| `indra_ocr/det_post.py:75` | lines of the same height | which one gets the pixels where two overlap |
| `indra_ocr/line_mask.py:78` | windows of the same width | nothing: only which are computed together |
| `indra_ocr/pipeline.py:215` | angles with the same score | which one is refined first; the best is the same |
| `indra_ocr/pipeline.py:357, 359`, `math.py:647` | classes with the same logit | which reading is tried first |
| `indra_ocr/pipeline.py:1416, 1442` | lines of the same width | which lines are read to find the direction of a page |
| `indra_ocr/lm.py:58` | none: the keys are unique | nothing |
| `marker/processors/sectionheader.py:93` | headings of the same height | nothing: they have the same level |

`np.lexsort` and Python's `sort` are stable, and the port follows them.

## Windows and macOS

The comparisons with Python above ran on Linux. The packages for Windows and
macOS are compared with the one for Linux instead, by `package.yml`: it builds
each on its own system, uses it on another machine without Rust, Python or
setup (`tools/check_package.sh`), and compares the outputs
(`parity/systems.py`).

The files are arXiv 1512.03385, a paper by pdf.js, a scan, a TIFF image and a
DOCX file, 29 pages, in `no_ocr` and `fast`, as Markdown and JSON:

| Package | Files the same as on Linux, byte by byte | Pages that differ |
| --- | --- | --- |
| macOS arm64 | 39 of 50 | 3 of 29 |
| Windows x64 | 39 of 50 | the same 3 |

All differences are in arXiv 1512.03385, on the pages 0, 4 and 7. These name
Helvetica and Times-Roman and do not contain them. PDFium then takes Arial and
Times New Roman, which Windows and macOS have; on Linux it has its own
replacement unless fonts of these names are installed. Python uses the same
PDFium, so it depends on the fonts of the system too. The job `fonts` gives the
Linux package fonts of these names: it then differs from itself on the same
three pages.

- In `no_ocr`, boxes move by up to 0.9 points, two of the counts in the metadata
  change by 1 and 2, and four pictures are drawn with other letters. The Markdown
  is the same.
- In `fast`, which looks at the picture of a page, the text in the figures is
  read differently, so blocks there become other kinds of blocks (hence numbers
  that differ by up to 382), and some cells of the table on page 4 change
  ("7.6 ×103" on Linux, "7.6 >100" elsewhere; both are wrong). One heading gets
  another number, which page 8 repeats.
- Rounding in ONNX Runtime, which has other code for arm64, changed nothing in
  the other 26 pages.

`parity/systems.known` lists this by file and page. Anything else fails.

How long `fast` takes for these files and what `--cpu_limit 25` does with arXiv
1512.03385, on the machines of GitHub Actions, one run each:

| System | Files | Processor without a limit | With `--cpu_limit 25` |
| --- | --- | --- | --- |
| Linux, 4 processors | 5.3 s | 227%, 3.0 s | 99%, 5.1 s |
| macOS, 3 processors | 15.1 s | 214%, 7.9 s | 93%, 14.4 s |
| Windows, 4 processors | 16.1 s | 228%, 9.4 s | 92%, 19.0 s |

What else is different:

- **Models run on the processor**, also on macOS. ONNX Runtime can choose CoreML
  there: it took 54 to 85 s instead of 9 s for arXiv 1512.03385.
- **PDFium is copied** to the folder for temporary files, once for each thread
  that reads pages. Linux keeps the copies in memory. They go at the end of the
  program; those of a program that was ended by force go when the next one
  starts.
- **ONNX Runtime's reports** go through ETW on Windows, which
  `ORT_DISABLE_TELEMETRY` does not turn off. `ORT_RUNNING_UNIT_TESTS` does:
  `package.yml` records 3 events for the library alone and none for
  `marker_single`.
- **No signatures.** The programs for macOS have the ad-hoc signature that arm64
  needs, and are not notarised. The mark of a browser's download goes from the
  archive to the programs with `tar` too, and `spctl` rejects them; `curl` sets
  no mark. On the test machines marked programs ran from a terminal on both
  systems, so what Finder and the Explorer say was not seen.
- **No Intel Macs**: ONNX Runtime 1.32.0 has no build for them.

## CI

`ci.yml` checks the format, clippy and all tests on Linux, Windows and macOS.
`package.yml` builds, uses and compares the packages when the scripts, the
versions of the crates or the known differences change. `release.yml` does the
same for a tag and then publishes the three packages with their SHA-256. The
comparisons with Python need its environment, models and corpora, so they are
run by hand.
