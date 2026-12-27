"""Random calls of Marker's string functions, for `parity calls`.

One JSON object per line: the function's name, its arguments, and what Python
returned, or null if it raised. `calls.py <group>` writes one group;
`calls.py --list` names them.
"""

import html
import json
import random
import sys

CASES = 20000
rng = random.Random(7)


count = 0


def emit(name, args, function):
    global count
    count += 1
    try:
        out = function(*args)
    except Exception:
        out = None
    print(json.dumps({"fn": name, "args": args, "out": out}))


TAGS = (
    "p div span b i em strong u s del sub sup a br hr img li ul ol table tbody thead tr td th "
    "pre code kbd math chem h1 h2 h3 h6 blockquote dl dt dd caption figcaption video source q "
    "title textarea script style template rt rp article section samp list tfoot input meta h12x"
).split()
ATTRS = [
    "", "", "", "", " class='has-continuation' block-type='Text'", " class='has-continuation' block-type='ListGroup'",
    " class='page' data-page-id='3'", " display=\"block\"", " display='inline'", " href='http://a.b/c_d?x=1&amp;y=2'",
    " href=x title='t \"q\"'", " src=a.png alt='An \"alt\"'", " colspan=2", " rowspan='2'", " colspan='3' rowspan=2",
    " id='page-0-1'", " start='4'", " start=x", " class='  a  b '", " B=1 a=2 a=3", " x='1'y=\"2\"", " a='un", " a = 'b' c",
    " a= 'x", " /", " disabled", " a=b/", " charset=latin1", " src='v.mp4' poster=p.png", " =x", " a\"b=c", " x=&lt;&copy;&notit;&#x41;",
]
TEXTS = [
    "a", "word", " ", "\n", "  \n ", "two words", "*", "_x_", "$5", "`", "``", "[l](u)", "&amp;", "&lt;", "&", "&x", "&copy",
    "&copy;", "&foo;", "&#65;", "&#65", "&#x41;", "&#xZ;", "&#12a;", "&#0;", "&#150;", "&notin;", "&ampx;", "&amp-", "&;", "<", ">",
    "< b", "</", "</ x>", "</>", "<!-- c -->", "<!---->", "<!--x--!>", "<!-->", "<!--", "<!x>", "<![CDATA[ d ]]>", "<![CDATA[",
    "<![if]>", "<!DOCTYPE html>", "<?pi x?>", "<?", "é", "—", "co-\n", "word-", "wo-", "\u00a0", "\t", "\r\n", "|", "\\", "1. x", "- y",
    "\x07", "日本", "²", "\u2009", "\n\n\n", "\n \n \n \n", "<br/>", "<br>", "</br>", "<p/>", "<b", "<b a='", "e", "x" * 7, "&#x110000;",
]


def markup():
    out, open_tags = [], []
    for _ in range(rng.randint(1, 14)):
        r = rng.random()
        if r < 0.4:
            tag = rng.choice(TAGS)
            out.append(f"<{tag}{rng.choice(ATTRS)}>")
            open_tags.append(tag)
        elif r < 0.6 and open_tags:
            out.append(f"</{open_tags.pop()}>")
        elif r < 0.63:
            out.append(f"</{rng.choice(TAGS)}>")
        else:
            out.append(rng.choice(TEXTS))
    if rng.random() < 0.8:
        out += [f"</{t}>" for t in reversed(open_tags)]
    return "".join(out)


def table():
    """A table close to what models write, with uneven rows and spans."""
    rows = []
    for _ in range(rng.randint(1, 5)):
        cells = []
        for _ in range(rng.randint(0, 5)):
            tag = rng.choice(["td", "td", "th"])
            span = "".join(
                f" {a}={rng.choice([1, 2, 3, 9])}" for a in ("colspan", "rowspan") if rng.random() < 0.15
            )
            text = "".join(rng.choice(TEXTS[:20] + ["<br>", "<b>x</b>", "<math>x^2</math>"]) for _ in range(rng.randint(0, 3)))
            cells.append(f"<{tag}{span}>{text}</{tag}>")
        rows.append(f"<tr>{''.join(cells)}</tr>")
    head = rng.choice(["", "<thead><tr><th>h</th></tr></thead>"])
    return f"{rng.choice(['', 'x'])}<table>{head}<tbody>{''.join(rows)}</tbody></table>"


def group_soup():
    from bs4 import BeautifulSoup

    for _ in range(CASES):
        text = markup()
        emit("normalize", [text], lambda s: str(BeautifulSoup(s, "html.parser")))
        emit("get_text", [text], lambda s: BeautifulSoup(s, "html.parser").get_text(separator=" ", strip=True))
    for _ in range(CASES):
        emit("unescape", ["".join(rng.choice(TEXTS) for _ in range(rng.randint(1, 5)))], html.unescape)


def group_markdown():
    from marker.renderers.markdown import Markdownify, MarkdownRenderer, cleanup_text

    def converter(paginate, tables):
        renderer = MarkdownRenderer({"paginate_output": paginate, "html_tables_in_markdown": tables})
        return renderer.md_cls

    assert Markdownify
    converters = {(p, t): converter(p, t) for p in (False, True) for t in (False, True)}
    for i in range(CASES * 2):
        text = markup() if i % 2 else table()
        paginate, tables = rng.random() < 0.3, rng.random() < 0.2
        emit("markdown", [text, paginate, tables], lambda s, p, t: converters[p, t].convert(s))
    for _ in range(CASES):
        emit("cleanup", ["".join(rng.choice(TEXTS) for _ in range(rng.randint(1, 9)))], cleanup_text)


def group_ftfy():
    from ftfy import fix_text
    from ftfy.badness import MOJIBAKE_CATEGORIES
    from ftfy.chardata import CHARMAP_ENCODINGS, LIGATURES

    words = "déjà vu, à la mode – “quoted” it’s 日本語 Привет 𝒥ohn €5 naïve ﬁne × ² ½ ... &EACUTE; &amp; <b> été às àquele".split()
    odd = "".join(c for v in MOJIBAKE_CATEGORIES.values() for c in v) + "".join(map(chr, LIGATURES)) + "ＡＢｱ\u3000\x1a\x1b\u2028\x85\ufeff?"
    for i in range(CASES):
        text = " ".join(rng.choice(words) for _ in range(rng.randint(1, 5)))
        for _ in range(rng.randint(0, 2)):
            encoded = text.encode("utf-8")
            if rng.random() < 0.2:
                encoded = encoded.replace(b"\xa0", b" ")
            text = encoded.decode(rng.choice(CHARMAP_ENCODINGS), errors="replace")
        if i % 2:
            chars = list(text)
            for _ in range(rng.randint(1, 4)):
                chars.insert(rng.randint(0, len(chars)), rng.choice(odd))
            text = "".join(chars)
        if i % 5 == 0:
            text = "".join(rng.choice(odd + "ab \n") for _ in range(rng.randint(1, 12)))
        emit("fix_text", [text], fix_text)
        lossy = bytes(rng.choice([0x61, 0xC0, 0x80, 0xED, 0xA0, 0xB0, 0xC3, 0xA9, 10]) for _ in range(rng.randint(1, 9)))
        emit("fix_text", [lossy.decode("latin-1")], fix_text)


def group_blocks():
    """Functions of the builders and processors."""
    from marker.builders.line import has_non_latin_script, score_text_garble
    from marker.builders.ocr import OcrBuilder
    from marker.processors.equation import EquationProcessor
    from marker.processors.sectionheader import SectionHeaderProcessor
    from rapidfuzz import fuzz

    ocr, equation, headings = OcrBuilder(None), EquationProcessor(None), SectionHeaderProcessor()
    maths = ["<math>", '<math display="block">', "<math display='inline'>", "</math>", "<p>", "</p>", "\\n", "<br>", "x^2",
             "&amp;", "&lt;", "&alpha;", "a", " ", "\n", "<b>", "</b>", "é", "“", "ﬁ", " data-bbox='1'>", "<p data-label=x data-bbox=\"1 2\">"]
    words = ["the", "4HE", "diFFerent", "Z Item", "\nZ Item", "a;b", "x1y2z", "bcdfghj", "Ã©", "\x03", "\ue001", "\ufffd", "word", "Text.",
             "日本語の文章", "Привет", "αβγ", "2nd", "£5", "it's", "e.g.", "rhythms", "h2ello", "a<b"]
    for i in range(CASES):
        text = "".join(rng.choice(maths) for _ in range(rng.randint(1, 9)))
        emit("fix_latex", [text], equation.fix_latex)
        emit("clean_html", [markup() + rng.choice(maths) * (i % 40)], ocr.clean_html)
        text = " ".join(rng.choice(words[:1] * 30 + words) for _ in range(rng.randint(1, 40)))
        emit("garble", [text], score_text_garble)
        emit("non_latin", [text], has_non_latin_script)
        a = "".join(rng.choice("abc 日") for _ in range(rng.randint(0, 30)))
        b = "".join(c for c in a if rng.random() < 0.95) + rng.choice(["", "", "a", "xx"])
        emit("ratio", [a, b], fuzz.ratio)
    for i in range(CASES // 5):
        sizes = [rng.uniform(5, 40) for _ in range(rng.randint(1, 8))]
        noise = rng.choice([0, 0, 1e-9, 1e-6, 0.01, 2])
        heights = [rng.choice(sizes) + rng.uniform(0, noise) for _ in range(rng.randint(1, 600 if i % 10 == 0 else 60))]
        emit("headings", [heights], headings.bucket_headings)


def group_surya():
    """Surya's parsers."""
    import dataclasses

    from surya.inference.compact import decode
    from surya.inference.merged_cells import convert_merged_cells
    from surya.inference.parsers import clean_block_html, parse_full_page_html, parse_layout, sanitize_ocr_html
    from surya.inference.util import detect_repeat_token
    from surya.recognition import _detect_repeat_loop

    from surya_server import made_up

    bits = ["<td>", "</td>", "<tr>", "</tr>", "<th colspan=2>", "</th>", "<table>", "</table>", "<thead>", "</thead>", "<tbody>", "</tbody>",
            "<div>", "</div>", "<p>", "</p>", "<br>", "<|Text|><|1|><|2|><|3|><|004|>", "<|box|><|1|><|2|><|3|><|4|>", "<|Page-Header|><|1|><|2|>", "<|",
            "<tr class='a\"b' data-kind=x checked>", "<img alt=\"a\" border=0/>", "<TD data-kind='parent' data-cs=2>", "<td data-kind=\"ghost\">", "text", " ", "\n",
            "<math>", "</math>", "<|im_end|>", "<script src=x>", "</script >", "<style>", "</style>", " onload=\"x\"", " on_a='<b>'", " href=javascript:x", " src=\" data : text/html,1\"",
            "<a", ">", "<object>", "</OBJECT\n>", "```html\n", "\n```", '<div data-bbox="1 2 3 4" data-label="Text">', "<div data-bbox='1 2 x 4' data-label=Text>", "<", "é", "\x1f"]
    places = ['"1 2 3 4"', '"<|1|><|22|><|3|><|4|>"', '"1,2, 3 4"', "[1, 2.5, 3, 4]", '["1", 2, 3, 4]', '"1 2 3"', "null", '"a b c d"', "7", "{}", '[null, 1, 2, 3]', '["x", null, 1, 2]', '"1_0 2 3 4e1"']

    def layout(text):
        try:
            return [[b.label, list(b.bbox), b.count] for b in parse_layout(text)]
        except Exception:
            return None

    def page(text):
        return [[b.label, list(b.bbox), b.html, b.truncated] for b in parse_full_page_html(text)]

    assert dataclasses
    for i in range(CASES):
        text = "".join(rng.choice(bits) for _ in range(rng.randint(1, 14)))
        emit("sanitize", [text], sanitize_ocr_html)
        emit("decode", [text], decode)
        emit("merged_cells", [text], convert_merged_cells)
        emit("clean_block", [text], clean_block_html)
        emit("full_page", [text], page)
        made = made_up(rng.choice(["layout", "block image", "page"]), i)
        text = made[0] if made != 500 else ""
        emit("clean_block", [text], clean_block_html)
        emit("full_page", [text], page)
        emit("layout", [text], layout)
        entry = ", ".join(f'"{k}": {v}' for k, v in (("label", rng.choice(['"Text"', "null", "3", "true"])), ("bbox", rng.choice(places)),
                          ("count", rng.choice(["50", '"50"', "null", "-3", "2.7", '"x"', "true", "[]"]))) if rng.random() < 0.95)
        emit("layout", [rng.choice(["", "text ", "```json\n"]) + "[{" + entry + "}, {\"bbox\": \"1 2 3 4\"}]" + rng.choice(["", "\n```", "x"])], layout)
        text = "".join(rng.choice("ab ") for _ in range(rng.randint(0, 5))) + "".join(rng.choice("ab") for _ in range(rng.randint(1, 60))) * rng.randint(1, 18)
        emit("loop", [text], _detect_repeat_loop)
        assert _detect_repeat_loop(text) == detect_repeat_token(text)


MARKDOWN = [
    "word", "two words", " ", "  ", "\n", "\n", "\n", "\n\n", "\n\n", "  \n", "\t", "    ", "a", "é", "日本", "x_y", "f(x)", "3 < 4", "a > b", "&", "&amp;", "&x",
    "*", "**", "***", "_", "__", "___", "*em*", "**strong**", "_em_", "***both***", "`code`", "``a`b``", "`", "`a|b`", "\\*", "\\_", "\\", "\\\\", "\\<b>", "\\|", "\\`",
    "\n# ", "\n## Title ##\n", "\nTitle\n===\n", "\nTitle\n---\n", "\n-\n", "\n---\n", "\n* * *\n", "\n- ", "\n* ", "\n+ ", "\n1. ", "\n2. ", "\n  - ", "\n    - ", "\n    1. ",
    "\n- a\n- b\n", "\n1. a\n2. b\n", "\n- a\n\n- b\n", "\n- a\n    - b\n        - c\n- d\n\n", "\n3. x\n\n   more\n4. y\n", "\n- a\n1. b\n",
    "\n> ", "\n> quote\n> more\n", "\n>> deep\n", "\n    code <b>\n", "\n```\ncode\n```\n", "[text](http://a.b/c_d)", "[text](<u v> \"title\")", "[a](b 'c*d')", "[x][id]", "[id][]", "[id]",
    "\n[id]: http://e.f/*g*?a=1&b=2 \"T\"\n", "\n[ID]: <u>\n", "![alt *x*](i.png)", "![a][id]", "[![i](j)](k)", "[a [b] c](d(e)f)", "](", "[", "]", "(", ")", "![", "<http://a.b/c_d*e>", "<me@example.com>",
    "<b>", "</b>", "<i>x</i>", "<sup>2</sup>", "<br>", "<br/>", "\n<div>\n", "\n</div>\n", "\n<p>para</p>\n", "\n<table><tr><td>*x*</td></tr></table>\n", "\n<hr>\n", "\n\n<hr />\n\n", "\n<span>\n*a*\n</span>\n",
    "\n<!-- c -->\n", "\n\n  <!-- *é* -->  \n\n", "<!-- in -->", "<math>x_1 * y_2</math>", '\n<math display="block">\\frac{a}{b}</math>\n', "<a href='u_v_w'>", "</a>", "<?pi?>", "\n<pre>\n*x*\n</pre>\n", "\n</div>", "<", ">", "|",
    "\n| a | b |\n|---|:-:|\n| 1 | *2* |\n", "\na | b\n--|--:\n1 | 2 | 3\nx |\n", "\n| **Labels** | **Values** |\n| --- | --- |\n| `a|b` | c \\| d |\n", "\n|a|\n|-|\n", "\n| h |\n| --- | --- |\n| x |\n",
    "1.", "2.", "-", "+", "#", "=", "!", ".", "\u00a0", "\x0b", "\u2028", "\r\n", "“q”", "$x$", "{", "}", "'", '"',
]


def group_markdown2():
    import markdown2

    state = [0]

    def random():
        state[0] = (state[0] * 1103515245 + 12345) % (1 << 31)
        return state[0] % 100 / 100

    encode = markdown2.Markdown._encode_email_address

    def seeded(self, address):
        state[0] = 1
        return encode(self, address)

    markdown2.random, markdown2.Markdown._encode_email_address = random, seeded

    def convert(text):
        md = markdown2.Markdown(extras=["tables"])
        # A mark hidden in the text of an image stays hidden in Python
        return str(md._unescape_special_chars(md.convert(text)))

    for _ in range(CASES * 2):
        text = "".join(rng.choice(MARKDOWN) for _ in range(rng.randint(1, rng.choice([4, 10, 25]))))
        emit("markdown2", [text], convert)


def group_floats():
    """Floats as `repr` and as pydantic write them, with many ties."""
    import struct

    from pydantic_core import to_json

    for _ in range(CASES * 5):
        r = rng.random()
        if r < 0.5:
            x = struct.unpack("f", struct.pack("f", rng.uniform(0, 10 ** rng.randint(-6, 6))))[0] * rng.choice([1, 0.75, 0.5, 72 / 96])
        elif r < 0.6:
            x = round(rng.uniform(-1000, 1000), rng.randint(0, 6))
        elif r < 0.7:
            x = float(rng.randint(0, 10 ** rng.randint(1, 20)))
        else:
            x = struct.unpack("d", struct.pack("Q", rng.getrandbits(64)))[0]
        if x == x and abs(x) != float("inf"):
            emit("repr", [struct.unpack("Q", struct.pack("d", x))[0]], lambda _: repr(x))
            emit("to_json", [struct.unpack("Q", struct.pack("d", x))[0]], lambda _: to_json(x).decode())


def group_command():
    """Command lines, as Click and `ConfigParser` read them."""
    import os
    import tempfile

    import click
    from marker.config.crawler import crawler
    from marker.config.parser import ConfigParser
    from marker.scripts.convert import convert_cli
    from marker.scripts.convert_single import convert_single_cli

    commands = {c.name: c for c in (convert_cli, convert_single_cli)}
    own = {name: list(c.params) for name, c in commands.items()}
    files = []
    for value in ({"mode": "fast", "output_format": "json", "x": 1}, {"use_llm": True, "page_range": [1, 2], "timeout": 1.5}, [1]):
        files.append(os.path.join(tempfile.gettempdir(), f"command-config-{len(files)}.json"))
        with open(files[-1], "w") as f:
            json.dump(value, f)

    def run(name, args):
        command = commands[name]
        command.params = list(own[name])
        shown = "marker" if name == convert_cli.name else "marker_single"
        try:
            with command.make_context(shown, list(args)) as ctx:
                values = dict(ctx.params)
        except click.exceptions.Exit:
            return "exit"
        except click.UsageError as e:
            usage = f"{e.ctx.get_usage()}\nTry '{e.ctx.command_path} --help' for help.\n\n" if e.ctx else ""
            return {"error": f"{usage}Error: {e.format_message()}"}
        argument = values.pop("fpath" if shown == "marker_single" else "in_folder")
        parser = ConfigParser(values)
        return {"argument": argument, "values": values, "config": parser.generate_config_dict(), "service": parser.get_llm_service()}

    def help_page(name, columns):
        os.environ["COLUMNS"] = str(columns)
        command = commands[name]
        command.params = list(own[name])
        try:
            click.Command.parse_args  # the page needs the options that parsing adds
            command.make_context("marker" if name == convert_cli.name else "marker_single", ["x"])
            context = click.Context(command, info_name="marker" if name == convert_cli.name else "marker_single")
            return command.get_help(context) + "\n"
        finally:
            del os.environ["COLUMNS"]

    for name in commands:
        for columns in (30, 52, 61, 79, 80, 200):
            emit("help", [name, columns], help_page)

    settings = [(c, a) for group in crawler.class_config_map.values() for c, m in group.items() for a in m["config"]]
    words = ["a.pdf", "-", "x y", "", "1", "-1", "0", "3", "true", "no", "1.5", "1e3", " 7 ", "1_0", "1__0", "nope", "é", "it's", "0-3,7", "2,1", "4-2",
             "a.b.C", "fast", "json", "auto", "vllm", "chunks", *files]
    plain = [o for name in commands for p in own[name] for o in p.opts if o.startswith("-") and o != "--version"]
    for _ in range(CASES // 5):
        name, args = rng.choice(list(commands)), []
        for _ in range(rng.randint(0, 5)):
            r = rng.random()
            if r < 0.15:
                args.append(rng.choice(words))
                continue
            cls, attr = rng.choice(settings)
            option = rng.choice(plain) if r < 0.6 else f"--{attr}" if r < 0.8 else f"--{cls}_{attr}"
            if rng.random() < 0.03:
                option = option[:-1] + rng.choice("xy_")
            param = next((p for p in own[name] if option in p.opts), None)
            if rng.random() < 0.1:
                args.append(f"{option}={rng.choice(words)}")
            elif param is not None and param.is_flag:
                args.append(option)
            else:
                good = {"--mode": ["fast", "auto", "vllm"], "--output_format": ["json", "html"], "--config_json": files, "--page_range": ["0-3,7", "2,1"]}
                args += [option, rng.choice(good.get(option, words) if rng.random() < 0.8 else words)] if rng.random() < 0.9 else [option]
        emit("command", [name, args], run)


GROUPS = {n.removeprefix("group_"): f for n, f in list(globals().items()) if n.startswith("group_")}

if __name__ == "__main__":
    if sys.argv[1] == "--list":
        print(*GROUPS)
    else:
        GROUPS[sys.argv[1]]()
        print(f"cases: {count}", file=sys.stderr)
