"""An OpenAI-compatible server for comparing how Python and the port use Surya.

    surya_server.py <port> <answers.sqlite> [upstream-url]

Answers are kept by what was asked: the prompt, the pixels and the settings.
With an upstream server, new questions go there, so that a second run gets the
answers of the first. Without one, answers are made up from the question; they
come in every form and with every defect that the client has to handle.
GET /questions gives what was asked since the last time, the pixels as a checksum.
"""

import base64
import hashlib
import io
import json
import math
import random
import sqlite3
import sys
import threading
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from PIL import Image

MODEL = "datalab-to/surya-ocr-2.5"
LABELS = ("Caption Footnote Equation-Block List-Group Page-Header Page-Footer Image Section-Header Table Text Text Text "
          "Complex-Block Code-Block Form Table-Of-Contents Figure Chemical-Block Diagram Bibliography Blank-Page Picture Odd").split()
WORDS = ("the of and <b>bold</b> <i>x</i> <math>x^2 + \\frac{a}{b}</math> results, 12.5 % (Fig. 3) naïve “quoted” &amp; &lt;tag&gt; "
         "日本語 Привет e.g. co- operation [1] <sup>2</sup> H<sub>2</sub>O https://example.org don’t").split(" ")
lock, asked_for = threading.Lock(), []


def words(rng, most=30):
    return " ".join(rng.choice(WORDS) for _ in range(rng.randint(1, most)))


def table(rng, compact):
    width, out = rng.randint(1, 5), "<table>" + rng.choice(["", "<thead>"])
    for row in range(rng.randint(1, 8)):
        out += "<tr>"
        for col in range(width):
            tag = "th" if row == 0 else "td"
            kind = rng.choice(["", "", "", "", ' colspan="2"', ' rowspan="2"', ' data-kind="parent" data-cs="2" data-rs="1"',
                               ' data-kind="ghost"', ' data-kind="ghost"'])
            out += f"<{tag}{kind}>{words(rng, 3) if rng.random() < 0.9 else ''}" + ("" if compact else f"</{tag}>")
        out += "" if compact else "</tr>"
        if row == 0 and "<thead>" in out:
            out += "</thead><tbody>"
    return out + ("</tbody>" if "<tbody>" in out else "") + "</table>"


def block(rng, label, compact):
    if label in ("Table", "Table-Of-Contents", "Form"):
        return table(rng, compact) if rng.random() < 0.9 else f"<p>{words(rng)}</p>"
    if label == "Equation-Block":
        return f'<p><math display="block">{rng.choice(["E = mc^2", "a &lt; b", "x_{1} = \\sum_i y_i", ""])}</math></p>'
    if label == "List-Group":
        return "<ul>" + "".join(f"<li>{words(rng, 8)}</li>" for _ in range(rng.randint(1, 5))) + "</ul>"
    if label == "Section-Header":
        return f"<h{rng.randint(1, 5)}>{words(rng, 6)}</h{rng.randint(1, 5)}>"
    if label == "Code-Block":
        return f"<pre><code>if x &lt; 1:\n    {words(rng, 5)}\n</code></pre>"
    if label in ("Image", "Figure", "Diagram"):
        return rng.choice(["", f'<img alt="{words(rng, 5)}"/>'])
    odd = ["<script>alert(1)</script>", '<a href="javascript:x()">link</a>', '<p onclick="x">handler</p>', "<br>", '<input type="checkbox" checked>']
    return "".join(f"<p>{words(rng)}</p>" for _ in range(rng.randint(1, 2))) + (rng.choice(odd) if rng.random() < 0.1 else "")


def boxes(rng):
    y = rng.randint(0, 100)
    while y < 950:
        x, height = rng.choice([50, 80, 520]), rng.randint(15, 220)
        yield x, y, x + rng.randint(100, 460), min(y + height, 1000)
        y += height + rng.randint(-5, 30)


def made_up(prompt, seed):
    """(text, finish_reason) or an HTTP status."""
    rng = random.Random(seed)
    luck = rng.random()
    if luck < 0.004:
        return 500
    if luck < 0.02:
        return words(rng) + " and again" * 80, "stop"
    if luck < 0.03:
        return "", "stop"
    end = rng.choice(["", "<|im_end|>", "\n"])
    if "layout" in prompt:
        out = [{"label": rng.choice(LABELS), "bbox": " ".join(map(str, b)), "count": rng.randint(0, 9) * 50} for b in boxes(rng)]
        text = json.dumps(out)
        return rng.choice([text, text, text, f"```json\n{text}\n```", text[:-9]]) + end, "stop"
    compact = rng.random() < 0.6
    if "block image" in prompt:
        text = block(rng, rng.choice(LABELS), compact)
        return (text if rng.random() < 0.9 else f"```html\n{text}\n```") + end, "stop" if luck < 0.97 else "length"
    text = ""
    for box in boxes(rng):
        label = rng.choice(LABELS)
        inner = block(rng, label, compact)
        if compact:
            text += f"<|{label}|>" + "".join(f"<|{v}|>" for v in box) + inner
        else:
            text += f'<div data-bbox="{" ".join(map(str, box))}" data-label="{label}">{inner}</div>\n'
    if luck > 0.95:
        return text[: int(len(text) * rng.random())], rng.choice(["stop", "length", None])
    return text + end, "stop"


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def reply(self, status, value):
        data = json.dumps(value).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        if self.path == "/questions":
            with lock:
                out = sorted(asked_for)
                asked_for.clear()
            return self.reply(200, out)
        self.reply(200, {"data": [{"id": MODEL}]} if self.path.endswith("/models") else {"status": "ok"})

    def do_POST(self):
        data = self.rfile.read(int(self.headers["Content-Length"]))
        body = json.loads(data)
        image, prompt = body["messages"][0]["content"]
        pixels = Image.open(io.BytesIO(base64.b64decode(image["image_url"]["url"].split(",", 1)[1])))
        rest = {k: v for k, v in sorted(body.items()) if k != "messages"}
        asked = json.dumps([prompt, pixels.size, pixels.mode, rest], sort_keys=True).encode()
        key = hashlib.sha256(asked + pixels.tobytes()).hexdigest()
        with lock:
            asked_for.append(f"{key} {json.dumps([prompt, pixels.size, rest], sort_keys=True)}")
            row = db.execute("select answer from answers where key = ?", (key,)).fetchone()
        if row:
            return self.reply(200, json.loads(row[0]))
        if upstream:
            request = urllib.request.Request(upstream + self.path, data, {"Content-Type": "application/json"})
            with urllib.request.urlopen(request, timeout=900) as got:
                answer = json.load(got)
        else:
            made = made_up(prompt["text"], key)
            if made == 500:  # the same for everyone, and not kept
                return self.reply(500, {"error": "made up"})
            chances = [{"token": "x", "logprob": math.log(random.Random(key + str(i)).random())} for i in range(5)]
            answer = {"id": key, "object": "chat.completion", "created": 0, "model": MODEL, "choices": [{
                "index": 0, "finish_reason": made[1], "message": {"role": "assistant", "content": made[0]},
                "logprobs": {"content": chances} if body.get("logprobs") else None,
            }], "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}}
        with lock:
            db.execute("insert or replace into answers values (?, ?)", (key, json.dumps(answer)))
            db.commit()
        self.reply(200, answer)


class Server(ThreadingHTTPServer):
    request_queue_size = 128
    daemon_threads = True


if __name__ == "__main__":
    upstream = sys.argv[3].rstrip("/") if len(sys.argv) > 3 else None
    db = sqlite3.connect(sys.argv[2], check_same_thread=False)
    db.execute("pragma journal_mode = wal")
    db.execute("pragma synchronous = off")
    db.execute("create table if not exists answers (key text primary key, answer text)")
    Server(("127.0.0.1", int(sys.argv[1])), Handler).serve_forever()
