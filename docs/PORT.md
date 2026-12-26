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
- **Stage parity:** intermediate results equal Python's on the corpora:
  exact for text and structure, within a stated tolerance for floats.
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

Every suite has the same number of passed tests in both.

## Status

| Component | State | Proof |
| --- | --- | --- |
| Comparison harness (`parity/`) | done for the stages below | `parity/stage.sh <stage>`, `parity/ops.sh` |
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
| Surya 0.24.1 client (`surya`): prompts, requests and retries, image scaling, decoder of the compact format, parsers, merged cells, blank blocks, server start and reuse (vLLM, llama-server, llama-cli, mlx) | done; servers other than llama-server need a test with stand-ins | `parity/calls.sh surya`: 200000/200000 random calls equal; `parity/ops.sh lanczos`: 1500/1500 images equal; the requests, by the stages below |
| `vllm` | done with made-up answers | `parity/surya.sh vllm made-up`: 5/5 documents and 210/210 pages equal, tolerance 0; every question of the port was also asked by Python |
| `balanced` | done with made-up answers | `parity/surya.sh balanced made-up`: 5/5 documents and 210/210 pages equal (one in a process of its own, as in `no_ocr`), tolerance 0; the same questions |
| markdown2 2.5.6 with `tables` (`markdown`) | done | `parity/calls.sh markdown2`: 40000/40000 random texts equal |
| WebP encoding (Pillow defaults) | done | `parity/ops.sh webp`: 1000/1000 files byte-equal |
| The same with a real server: `balanced` with llama.cpp's answers | done | `parity/surya.sh balanced real`: 10/10, 5/5 documents and 210/210 pages equal (one in a process of its own), tolerance 0, when both sides get the same answers |
| Language model processors (table, table merge, form, complex region, image description, equation, handwriting, math block, section headers, page correction) and services (Gemini, Vertex, Claude, OpenAI, Azure, OpenRouter, Ollama) | done with made-up answers; no real service was used | `parity/llm.sh <service> <mode>`: a stand-in HTTP server answers both sides. Request bodies, schemas and headers come from the Python clients' real requests. `fast` with every service: 10/10 documents equal. `vllm` with Gemini, Vertex, Claude, OpenAI and OpenRouter: 210/210 pages equal; tolerance 0; the same questions |
| Debug processor | done | `parity/stage.sh debug`: 2/2 documents and 210/210 pages equal in `blocks.json` and page images; the drawn text differs, see below |
| Image files (`pictures`): PNG, JPEG, GIF, WebP, BMP, TIFF, ICO, PSD, JPEG 2000, AVIF in all of Pillow's colour modes; choice of the provider by content | done | `parity/images.sh`: 117/117 ordinary files equal at both resolutions; of 327 files in rare layouts 279 equal, 48 differ for the reasons in `parity/odd-images.known`; of 348 AVIF files (libavif's and AOM's public test files and 120 from Pillow) 340 equal, 8 broken ones differ for the reasons in `parity/avif.known`. `parity/files.sh $MARKER_RS_DATA/bench/images no_ocr fast` and `CORPORA=images parity/surya.sh balanced made-up`: 117/117 equal, tolerance 0 |
| DOCX, PPTX, XLSX, EPUB to HTML (`office`: mammoth, python-pptx, openpyxl, ebooklib with libxml2's HTML repair, and Marker's providers) | done | `parity/files.sh <folder> html`: 292/292 DOCX, 210/210 PPTX, 45/45 XLSX and 46/46 EPUB files from the test suites of mammoth, python-docx, python-pptx, ebooklib, pandoc and Tika and the IDPF samples; 500/500 workbooks of `parity/make_sheets.py` and 2000/2000 books of `parity/make_books.py` with broken HTML; tolerance 0, images compared by their pixels |
| HTML to PDF (WeasyPrint 63.1 with tinyhtml5, tinycss2, cssselect2, pydyf; `weasy`): HTML parser, styles, text shaping through Pango, layout, drawing, SVG, images, web fonts (WOFF, WOFF 2), links, bookmarks | done | `parity/files.sh <folder> dom layout pdf`: 720/720 real pages (package documentation), 1992/1992 pages of WeasyPrint's test suite (5 of them differ in `pdf`: attachments, see below), 292/292 DOCX, 210/210 PPTX, 45/45 XLSX files, 500/500 made-up workbooks, 2000/2000 made-up books and 38/38 pages with WOFF 2 fonts equal, tolerance 0. `parity/fonts.sh <folder>`: 1254067 glyphs in the embedded fonts have the same outlines, widths and characters |
| DOCX, PPTX, XLSX, HTML to the final outputs | done | `parity/files.sh <folder> no_ocr`: 292/292 DOCX, 210/210 PPTX, 45/45 XLSX, 720/720 HTML files equal in every output, tolerance 0. `fast`: 50/50 HTML files and 83/100 DOCX and PPTX files equal; the other 17 are blank, where Python crashes, see below |
| Table and OCR converters | done | `parity/stage.sh table`, `parity/stage.sh ocr` (`fast`), `parity/surya.sh table_balanced made-up`, `parity/surya.sh ocr_balanced made-up`: 5/5 documents and 210/210 pages equal in each, tolerance 0 |
| Command lines: Click's rules, messages and help pages, the options of all classes, `ConfigParser` | done | `parity/calls.sh command`: 4000/4000 random command lines and 12/12 help pages equal |
| `marker` and `marker_single`: files, folders, chunks of a batch, skipping, workers, skill, output files | done | `parity/commands.sh`: all 17 cases equal: every output file byte by byte, standard output, usage errors, exit codes |
| `repr(float)` and pydantic's floats | done | `parity/calls.sh floats`: 199952/199952 equal |
| `marker_server` and `marker_gui`: the HTTP interface and the web viewer | done | `parity/server.sh`: 80/80 answers equal |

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
- Picture blocks: the published detection model has no picture channel, so
  Python never produces them either.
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
- **A crashed worker** fails the file it had, and another takes its place.
  Python's pool waits forever.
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
- **One web page at a time.** Pango's font caches are not safe with several
  threads, so a process converts one HTML or office file to PDF at a time.
- **No warnings from WeasyPrint.** It logs CSS rules and addresses that it
  ignores. The port ignores the same ones silently.
- **Attachments of web pages** (`rel=attachment` with a `data:` address) are not
  put into the PDF. They have no effect on Marker's output.
- **Rare CSS that WeasyPrint fails on.** `[*|attribute]` selectors and an empty
  side in a grid template stop the conversion in Python and are ignored here.
- **SVG images** stop at 300 nested elements, about where Python reaches its
  recursion limit. Numbers after the end of a path end the drawing; Python
  never returns.
