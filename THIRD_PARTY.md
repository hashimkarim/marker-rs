# Work of others in this repository

marker-rs is under the Apache License 2.0 ([LICENSE](LICENSE)). It is a port:
much of its code follows the source of other projects, and a few files are
copies. The texts of their licences are in [licenses](licenses), one file per
package, made by `tools/gen_licenses.py`.

The module for EPUB books was written from
[docs/epub-behaviour.md](docs/epub-behaviour.md) by an author who had not seen
EbookLib, which Marker uses and which is under the AGPL-3.0.

## Ported code

| Package | Version | Licence | Where |
| --- | --- | --- | --- |
| marker-pdf | 2.2.1 | Apache-2.0 | `crates/marker`, `crates/cli`, `crates/office`, `crates/imgops/src/ink.rs` |
| indra-ocr | 1.3.1 | Apache-2.0 | `crates/indra` |
| surya-ocr | 0.24.1 | Apache-2.0 | `crates/surya` |
| PaddleX | 3.8.0 | Apache-2.0 | `crates/formulas` |
| pdftext | 0.7.1 | Apache-2.0 | `crates/pdftext` |
| pypdfium2 | 5.10.1 | Apache-2.0 or BSD-3-Clause | `crates/pdfium` |
| WeasyPrint | 63.1 | BSD-3-Clause | `crates/weasy` |
| tinycss2 | 1.5.1 | BSD-3-Clause | `crates/weasy/src/css` |
| cssselect2 | 0.10.1 | BSD-3-Clause | `crates/weasy/src/css/select.rs` |
| pydyf | 0.13.0 | BSD-3-Clause | `crates/weasy/src/pdf` |
| tinyhtml5 | 2.1.0 | MIT | `crates/weasy/src/dom.rs` |
| webencodings | 0.6.1 | BSD-3-Clause | `crates/weasy` |
| Pyphen | 0.19.0 | GPL-2.0-or-later, LGPL-2.1-or-later or MPL-1.1; used under the MPL-1.1 | `crates/weasy/src/text/hyphenate.rs` |
| mammoth | 1.13.1 | BSD-2-Clause | `crates/office/src/docx` |
| python-pptx | 1.0.2 | MIT | `crates/office/src/pptx.rs` |
| openpyxl | 3.1.5 | MIT | `crates/office/src/xlsx` |
| libxml2 | 2.14 | MIT | `crates/office/src/epub/html.rs` |
| Beautiful Soup | 4.15.0 | MIT | `crates/soup` |
| CPython | 3.12 | PSF-2.0 | `crates/soup/src/parser.rs`, `crates/soup/src/entities.rs`, `crates/pyext`, `crates/xml`, `crates/office/src/archive.rs`, `crates/weasy/src/url.rs` |
| markdownify | 1.2.4 | MIT | `crates/marker/src/renderers/markdownify.rs` |
| markdown2 | 2.5.6 | MIT | `crates/markdown` |
| ftfy | 6.3.1 | Apache-2.0 | `crates/ftfy` |
| OpenCV | 5.1.0.95 (Python package) | Apache-2.0 | `crates/imgops` |
| Pillow, with libjpeg-turbo, libtiff, libavif and libyuv | 13.0.0 | MIT-CMU; IJG, BSD-3-Clause, libtiff, BSD-2-Clause | `crates/imgops`, `crates/pictures` |
| NumPy | 2.5.5 | BSD-3-Clause | `crates/pyext`, `crates/indra` |
| scikit-learn | 1.10.0 | BSD-3-Clause | `crates/marker` (k-means) |
| RapidFuzz | 3.14.7 | MIT | `crates/marker` (similarity of texts) |
| filetype | 1.2.0 | MIT | `crates/pictures/src/kind.rs` |
| Click | 8.5.1 | BSD-3-Clause | `crates/cli/src/click.rs` |
| pydantic, pydantic-settings | 2.14.4, 2.16.4 | MIT | `crates/cli/src/fields.rs`, `crates/pyext` |
| python-dotenv | 1.2.5 | BSD-3-Clause | `crates/pyext/src/env.rs` |
| huggingface_hub | 1.33.0 | Apache-2.0 | `crates/marker` (downloads) |
| google-genai, google-auth | 2.34.0, 2.63.7 | Apache-2.0 | `crates/marker/src/services` |
| anthropic | 0.125.0 | MIT | `crates/marker/src/services` |
| openai | 2.54.0 | Apache-2.0 | `crates/marker/src/services` |

`crates/formulas` was written from PaddleX's `inference/models/formula_recognition`
and layout models, and from the inputs and outputs of the ONNX files. MinerU's
code, which uses the same reader and is under a licence of its own, was not read
for it.

"Ported" is meant widely here: some of these files only give the same results
and were written from documentation, tests and behaviour. The notices are kept
for all of them.

## Bundled files

| Files | From | Licence |
| --- | --- | --- |
| `crates/marker/src/processors/llm/prompts/*.txt`, `crates/marker/src/services/schemas.json`, `crates/cli/src/classes.json`, `crates/cli/src/SKILL.md`, `crates/cli/src/web/viewer.html`, `openapi.json` | marker-pdf 2.2.1 | Apache-2.0 |
| `crates/cli/src/web/docs.html`, `redoc.html` | FastAPI 0.168.5 | MIT |
| `crates/weasy/data/html5_ua.css` | WeasyPrint 63.1 | BSD-3-Clause |
| `crates/weasy/data/hyphenation.zip` | Pyphen 0.19.0, from LibreOffice's dictionaries | see below |
| `crates/ftfy/src/data.rs`, `crates/soup/src/entities.rs`, `crates/pyext/src/unicode_data.rs`, `crates/office/src/docx/dingbats.rs` (generated) | ftfy, CPython, mammoth | as above |

### Hyphenation patterns

Every file has a licence of its own. These are in the program, with notices in
[licenses/hyphenation.txt](licenses/hyphenation.txt):

| Language | Licence |
| --- | --- |
| English (`en_US`, `en_GB`) | free to copy and change with the notice |
| Spanish (`es`), Ligurian (`lij_IT`) | MIT |
| Dutch (`nl_NL`) | BSD-3-Clause or CC-BY-3.0 |
| Hungarian (`hu_HU`), Portuguese of Brazil (`pt_BR`), Swedish (`sv`) | MPL-1.1, chosen from several |
| Albanian (`sq_AL`) | MPL-2.0 |

The files under the MPL stay under it: whoever changes them has to publish the
changes. Their source is the file itself.

Pyphen has 42 more that are left out: German (`de_AT`, `de_CH`, `de_DE`),
French, Italian, Danish, Greek, Croatian, Estonian, Polish, Serbian (two),
Slovenian, Latvian, Belarusian, Indonesian, Afrikaans, Zulu, Assamese, Kannada,
Odia, Punjabi and Telugu are under the LGPL (some also under the GPL or
CC-BY-SA); Bulgarian, Czech, Catalan, Esperanto, Galician, Marathi, Norwegian (two),
Portuguese of Portugal, Romanian and Ukrainian under the GPL; Icelandic under CC-BY-SA;
Lithuanian, Mongolian and Thai under the LaTeX Project Public License; Basque,
Russian, Sanskrit and Slovak name no licence for their patterns.

The effect: in a web page with `hyphens: auto` or in a book in one of these
languages, long words are not broken at the ends of lines, so lines and pages
can end elsewhere than with Python. Whoever has the files can set
`MARKER_HYPHENATION_DIR` to a folder with them (`hyph_de_DE.dic` and so on, as
Pyphen and LibreOffice name them), and the output is Python's again. The parity
scripts do so.

## Rust crates in the programs

`Cargo.lock` has the versions. [licenses/rust-crates.txt](licenses/rust-crates.txt)
lists each with its licence and has the texts, for all systems, not only the
one that a program is built for. None needs a copyleft licence (`r-efi` offers
LGPL-2.1 as one of three):
they are under MIT, Apache-2.0, BSD, ISC, Zlib, IJG, 0BSD, CC0, Unicode-3.0,
Unlicense and CDLA-Permissive-2.0 (the certificates of `webpki-roots`). The list
also has the texts of the C libraries in the crates, such as libwebp's licence
(BSD-3-Clause) and its `PATENTS` file.

## Not in the repository, loaded when the programs run

- PDFium (BSD-3-Clause and others) and ONNX Runtime (MIT).
- On Windows, Microsoft's Visual C++ runtime (`msvcp140.dll`, `msvcp140_1.dll`,
  `vcruntime140.dll`, `vcruntime140_1.dll`), which ONNX Runtime needs. The
  package has them from Visual Studio, whose licence allows passing them on with
  a program ("Distributable Code").
- Pango, HarfBuzz and Fontconfig of the system, only for HTML and office files.
  Pango is under the LGPL-2.0-or-later, which allows any program to load it.
- The models: Indra's are under the licence at the end of
  [licenses/indra_ocr-1.3.1.txt](licenses/indra_ocr-1.3.1.txt), Surya's under
  that of its publisher. The port downloads them from the same places as Python.
- For `--read_formulas`, two models under the Apache License 2.0, from Hugging
  Face: PaddlePaddle's PP-DocLayoutV4 (`PaddlePaddle/PP-DocLayoutV4_onnx`), and
  its PP-FormulaNet plus-M in the smaller form of `opendatalab/MinerU-4.5_models_onnx`.
