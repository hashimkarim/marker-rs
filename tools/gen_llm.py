"""Writes the prompts of Marker's language model processors, and the answer
schemas as each service's own client sends them.

    $MARKER_RS_DATA/envs/marker/bin/python tools/gen_llm.py
"""

import http.server
import importlib
import json
import os
import threading
from pathlib import Path

SOURCE = Path(__file__).parent.parent / "crates/marker/src"
PROMPTS = {
    "llm_table.LLMTableProcessor.table_rewriting_prompt": "table",
    "llm_table_merge.LLMTableMergeProcessor.table_merge_prompt": "table_merge",
    "llm_form.LLMFormProcessor.form_rewriting_prompt": "form",
    "llm_equation.LLMEquationProcessor.equation_latex_prompt": "equation",
    "llm_complex.LLMComplexRegionProcessor.complex_region_prompt": "complex_region",
    "llm_handwriting.LLMHandwritingProcessor.handwriting_generation_prompt": "handwriting",
    "llm_image_description.LLMImageDescriptionProcessor.image_description_prompt": "image_description",
    "llm_mathblock.LLMMathBlockProcessor.text_math_rewriting_prompt": "inline_math",
    "llm_sectionheader.LLMSectionHeaderProcessor.page_prompt": "section_headers",
    "llm_page_correction.LLMPageCorrectionProcessor.page_prompt": "page_correction",
}
SCHEMAS = [
    "llm_table.TableSchema", "llm_table_merge.MergeSchema", "llm_form.FormSchema", "llm_equation.EquationSchema",
    "llm_complex.ComplexSchema", "llm_handwriting.HandwritingSchema", "llm_image_description.ImageSchema",
    "llm_mathblock.LLMTextSchema", "llm_sectionheader.SectionHeaderSchema", "llm_page_correction.PageSchema",
]
bodies = []


class Recorder(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        bodies.append(json.loads(self.rfile.read(int(self.headers["Content-Length"]))))
        self.send_response(400)
        self.send_header("Content-Length", "2")
        self.end_headers()
        self.wfile.write(b"{}")


def named(path):
    module, *names = path.split(".")
    value = importlib.import_module(f"marker.processors.llm.{module}")
    for name in names:
        value = getattr(value, name)
    return value


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Recorder)
threading.Thread(target=server.serve_forever, daemon=True).start()
url = f"http://127.0.0.1:{server.server_port}"
os.environ.update(GOOGLE_GEMINI_BASE_URL=url, ANTHROPIC_BASE_URL=url)

from marker.services.claude import ClaudeService  # noqa: E402
from marker.services.gemini import GoogleGeminiService  # noqa: E402
from marker.services.ollama import OllamaService  # noqa: E402
from marker.services.openai import OpenAIService  # noqa: E402

services = {
    "gemini": (GoogleGeminiService({"gemini_api_key": "k"}), lambda b: b["generationConfig"]["responseSchema"]),
    "claude": (ClaudeService({"claude_api_key": "k"}), lambda b: b["output_config"]["format"]["schema"]),
    "openai": (OpenAIService({"openai_api_key": "k", "openai_base_url": url}),
               lambda b: b["response_format"]["json_schema"]),
    "ollama": (OllamaService({"ollama_base_url": url}), lambda b: b["format"]),
}
out = {}
for path in SCHEMAS:
    schema = named(path)
    for service, (ask, part) in services.items():
        ask("", None, None, schema)
        out.setdefault(schema.__name__, {})[service] = part(bodies.pop())
folder = SOURCE / "processors/llm/prompts"
folder.mkdir(parents=True, exist_ok=True)
for path, name in PROMPTS.items():
    (folder / f"{name}.txt").write_text(named(path))
(SOURCE / "services").mkdir(exist_ok=True)
lines = ",\n".join(f"{json.dumps(name)}: {json.dumps(forms)}" for name, forms in out.items())
(SOURCE / "services/schemas.json").write_text("{\n" + lines + "\n}\n")
