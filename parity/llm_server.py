"""A stand-in for every language model service that Marker can use.

    llm_server.py <port>

It speaks the interfaces of Gemini, Vertex AI, Claude, OpenAI, Azure,
OpenRouter and Ollama. Answers are made up from the question, so that the same
question gets the same answer, or the same row of failures, from every client.
GET /questions gives what was asked since the last time, with images as
checksums of their pixels, and forgets it.
"""

import base64
import hashlib
import io
import json
import random
import re
import sys
import threading
import time
from collections import Counter
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs

from PIL import Image

WORDS = "the of <b>bold</b> <i>x</i> <math>x^2 + \\frac{a}{b}</math> 12.5 % (Fig. 3) naïve “quoted” &amp; 日本語 H<sub>2</sub>O don’t".split(" ")
HEADERS = ("authorization", "x-goog-api-key", "x-goog-user-project", "x-vertex-ai-llm-request-type", "x-server-timeout",
           "x-api-key", "anthropic-version", "api-key", "x-title", "http-referer", "openai-organization", "openai-project",
           "content-type", "metadata-flavor")
lock, asked = threading.Lock(), []


def words(rng, most=12):
    return " ".join(rng.choice(WORDS) for _ in range(rng.randint(1, most)))


def table(rng, most=6):
    width, rows = rng.randint(1, 4), []
    for i in range(rng.randint(1, most)):
        tag = "th" if i == 0 else "td"
        span = lambda: rng.choice(["", "", "", "", "", ' colspan="2"', " rowspan='2'", ' colspan="0"', ' rowspan="90"'])
        rows.append("<tr>" + "".join(f"<{tag}{span()}>{words(rng, 3)}</{tag}>" for _ in range(width)) + "</tr>")
    body = "".join(rows)
    return f"<table>{rng.choice([body, f'<tbody>{body}</tbody>'])}</table>"


def edited(rng, html):
    """The text with some words changed."""
    return re.sub(r"\b[a-z]{4,}\b(?![^<]*>)", lambda m: m[0].upper() if rng.random() < 0.2 else m[0], html)


def fenced(rng, text, language):
    return rng.choice([text, text, f"```{language}\n{text}\n```", f"```\n{text}\n```", f"\n{text}\n"])


def markdown(rng):
    parts = [f"{'#' * rng.randint(1, 6)} {words(rng, 5)}", words(rng), f"- {words(rng)}\n- {words(rng)}", f"1. {words(rng)}",
             f"| **a** | b |\n| --- | :-: |\n| {words(rng, 2)} | 2 |", "```\ncode < 1\n```", "[link](http://a.b/c_d_e) *i* **b** `c`"]
    return "\n\n".join(rng.sample(parts, rng.randint(1, 5)))


def blocks(rng, prompt, with_type):
    found = json.loads(prompt.rsplit("```json\n", 1)[1].split("\n```")[0])
    out = []
    for block in rng.sample(found, rng.randint(0, len(found))):
        html = edited(rng, block["html"])
        if not with_type or "<h" in html:
            html = re.sub(r"(</?h)\d", lambda m, level=rng.randint(1, 6): m[1] + str(level), html)
            html = html if "<h" in html or rng.random() < 0.3 else f"<h{rng.randint(1, 6)}>{html}</h{rng.randint(1, 6)}>"
        out.append({"id": block["id"], "html": html, **({"block_type": rng.choice(["Text", ""])} if with_type else {})})
        if rng.random() < 0.03:
            out[-1]["id"] = rng.choice(["/page/0/Text/99999", "/page/77/Text/1", "/page/0/Odd/1", "x", " page/0/Text/1 ", "/page/0/Text/-1"])
    return found, out


def answer(prompt, schema, rng, turn):
    """The fields of an answer."""
    luck, fine = rng.random(), rng.choice(["No corrections needed.", "no corrections needed", "No corrections needed"])
    fields = set(schema["properties"])
    old = prompt.rsplit("```html\n", 1)[-1].rsplit("\n```", 1)[0] if "```html\n" in prompt else ""
    if "score" in fields:
        html = fine if luck < 0.2 else rng.choice([old, edited(rng, old), edited(rng, old), table(rng), words(rng), "<table></table>"])
        html = html if html is fine else fenced(rng, html, "html")
        return {"comparison": words(rng), "corrected_html": html, "analysis": words(rng), "score": rng.randint(1, 5)}
    if "merge" in fields:
        return {"table1_description": "a", "table2_description": "b", "explanation": words(rng),
                "merge": "true" if luck < 0.8 else "false", "direction": rng.choice(["bottom", "bottom", "right"])}
    if "corrected_equation" in fields:
        new = [f'<math display="block">{words(rng, 3)}</math>', edited(rng, old), old + "<math>x</math>", "<math>x", "", old * 2]
        return {"analysis": words(rng), "corrected_equation": fine if luck < 0.2 else rng.choice(new)}
    if "corrected_markdown" in fields:
        return {"corrected_markdown": "No corrections needed" if luck < 0.2 else fenced(rng, markdown(rng), "markdown")}
    if "markdown" in fields:
        return {"markdown": fenced(rng, markdown(rng), "markdown") if luck < 0.95 else ""}
    if "image_description" in fields:
        return {"image_description": words(rng, 40) if luck < 0.95 else "short"}
    if "correction_type" in fields:
        with_type = "User Prompt" in prompt
        found, new = blocks(rng, prompt, with_type)
        kind = "no_corrections" if luck < 0.15 else "corrections_needed"
        if with_type and luck >= 0.15:
            kind = "rewrite" if luck < 0.6 else rng.choice(["reorder", "reorder_first", "odd"])
            if kind.startswith("reorder"):
                new = [{"id": b["id"], "html": "", "block_type": ""} for b in rng.sample(found, len(found))]
                new = new[: rng.choice([None, None, None, -1])]
                kind = kind if turn == 1 else "reorder"  # Marker would never stop asking
        return {"analysis": words(rng), "correction_type": kind, "blocks": new}
    if "comparison" in fields:
        new = [edited(rng, old), old, "<p>x</p>", table(rng), old + table(rng)]
        return {"comparison": words(rng), "corrected_html": fine if luck < 0.2 else fenced(rng, rng.choice(new), "html")}
    new = [edited(rng, old), edited(rng, old), old, "", "<b>x</b>", f"<p>{old}</p>"]
    return {"analysis": words(rng), "corrected_html": fine if luck < 0.2 else rng.choice(new)}


def picture(data, pad=""):
    image = Image.open(io.BytesIO(base64.b64decode(data.translate(str.maketrans("-_", "+/")) + pad)))
    return f"{image.format} {image.size} {hashlib.sha256(image.convert('RGB').tobytes()).hexdigest()}"


def replace_images(value):
    """The question without its image data."""
    if isinstance(value, list):
        return [replace_images(v) for v in value]
    if not isinstance(value, dict):
        return value
    out = {}
    for key, v in value.items():
        if key == "data" and isinstance(v, str):
            v = picture(v)
        elif key == "url" and v.startswith("data:"):
            head, data = v.split(",", 1)
            v = f"{head} {picture(data)}"
        elif key == "images":
            v = [picture(d) for d in v]
        else:
            v = replace_images(v)
        out[key] = v
    return out


def prompt_of(body):
    if "prompt" in body:
        return body["prompt"]
    parts = body["contents"][0]["parts"] if "contents" in body else body["messages"][0]["content"]
    return parts[-1]["text"]


def schema_of(body):
    if "contents" in body:
        return body["generationConfig"]["responseSchema"]
    if "output_config" in body:
        return body["output_config"]["format"]["schema"]
    return body["format"] if "format" in body else body["response_format"]["json_schema"]["schema"]


def wrap(path, text, rng, size):
    """The answer as the service sends it."""
    tokens = [rng.randint(1, 5000), rng.randint(1, 900)]
    if ":generateContent" in path:
        return {"candidates": [{"content": {"parts": [{"text": text}], "role": "model"}, "finishReason": "STOP"}],
                "usageMetadata": {"promptTokenCount": tokens[0], "candidatesTokenCount": tokens[1], "totalTokenCount": sum(tokens)}}
    if path.endswith("/v1/messages"):
        content = [{"type": "text", "text": text}] if size != 1 else []
        return {"id": "m", "type": "message", "role": "assistant", "model": "c", "content": content, "stop_reason": "end_turn",
                "stop_sequence": None, "usage": {"input_tokens": tokens[0], "output_tokens": tokens[1]}}
    if path.endswith("/api/generate"):
        return {"model": "m", "response": text, "done": True, "prompt_eval_count": tokens[0], "eval_count": tokens[1]}
    message = {"role": "assistant", "content": text, "refusal": None}
    return {"id": "x", "object": "chat.completion", "created": 0, "model": "m",
            "choices": [{"index": 0, "finish_reason": "stop" if size != 1 else "length", "message": message, "logprobs": None}],
            "usage": {"prompt_tokens": tokens[0], "completion_tokens": tokens[1], "total_tokens": sum(tokens)}}


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def reply(self, status, value, headers=()):
        data = value if isinstance(value, bytes) else json.dumps(value).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        for name, v in headers:
            self.send_header(name, v)
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        if self.path == "/questions":
            with lock:
                out = sorted(asked)
                asked.clear()
            return self.reply(200, out)
        if "computeMetadata" in self.path:
            return self.reply(200, {"access_token": "machine", "expires_in": 3600, "token_type": "Bearer"}, [("Metadata-Flavor", "Google")])
        self.reply(200, {"status": "ok"})

    def do_POST(self):
        data = self.rfile.read(int(self.headers["Content-Length"]))
        if self.path == "/token":
            form = {k: v[0] for k, v in parse_qs(data.decode()).items()}
            if "assertion" in form:  # the head and the claims without the time; openssl checks the rest
                parts = [json.loads(base64.urlsafe_b64decode(p + "==")) for p in form["assertion"].split(".")[:2]]
                parts[1] = {k: v for k, v in parts[1].items() if k not in ("iat", "exp")} | {"lasts": parts[1]["exp"] - parts[1]["iat"]}
                form["assertion"] = parts
            token = hashlib.sha256(json.dumps(form, sort_keys=True).encode()).hexdigest()
            return self.reply(200, {"access_token": token, "expires_in": 3600, "token_type": "Bearer"})
        body = json.loads(data)
        shown = replace_images(body)
        headers = {k: v for k in HEADERS if (v := self.headers.get(k))}
        question = json.dumps([self.path, headers, shown], sort_keys=True, ensure_ascii=False)
        with lock:
            asked.append(question)
            turn = Counter(asked)[question]
        # Another temperature must not change the made-up answer.
        content = [shown.get(k) for k in ("contents", "messages", "prompt", "images")]
        seed = hashlib.sha256(json.dumps([self.path, content]).encode()).hexdigest()
        rng = random.Random(seed)
        fate, size = rng.random(), rng.randint(0, 40)
        failures = rng.randint(1, 9)
        now = [("retry-after-ms", "5")]
        if fate < 0.04 and turn <= failures:
            status = rng.choice([429, 429, 503, 500, 408])
            details = [{"@type": "type.googleapis.com/google.rpc.RetryInfo", "retryDelay": "0.01s"}]
            return self.reply(status, {"error": {"code": status, "message": "made up", "status": "X", "details": details}}, now)
        if fate < 0.05:
            return self.reply(rng.choice([400, 401, 404]), {"error": {"code": 400, "message": "made up", "status": "X"}})
        if fate < 0.055 and turn == 1:
            time.sleep(18)  # longer than the timeout of the tests
        text = json.dumps(answer(prompt_of(body), schema_of(body), rng, turn), ensure_ascii=rng.random() < 0.5)
        if fate > 0.98:
            temperature = body.get("generationConfig", {}).get("temperature")
            if temperature != 0.2 or rng.random() < 0.5:
                text = rng.choice([text[:-3], "", '{"other": 1}', "null", "[]"])
        self.reply(200, wrap(self.path.split("?")[0], text, rng, size))


class Server(ThreadingHTTPServer):
    request_queue_size = 128
    daemon_threads = True


if __name__ == "__main__":
    Server(("127.0.0.1", int(sys.argv[1])), Handler).serve_forever()
