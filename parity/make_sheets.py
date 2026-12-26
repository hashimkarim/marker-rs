"""Write Excel files with values and formats of every kind.

  python parity/make_sheets.py <output-dir> [count]
"""
import random
import sys
import zipfile
from pathlib import Path

FORMATS = [
    "General", "0.00", "yyyy-mm-dd", "d/m/yy h:mm", "[h]:mm:ss", "mm:ss", "[mm]:ss.0", "h:mm AM/PM", "[$-409]d mmm yyyy",
    '"day" 0', "0.00%", "# ?/?", "[Red]0", "[Red]yyyy", "_-* #,##0", "ss", "[ss]", "s.000", '0 "h"', "\\d0", "@", "", "[hh]",
]
NUMBERS = [
    "0", "1", "-1", "0.5", "1.5", "59", "60", "61", "0.1", "45000", "45000.123456", "0.999999", "1e10", "1E+20", "1e-7",
    "123456789012345678", "0.30000000000000004", "2958465", "2958466", "-5.25", "1.0", "100.10", "3.0E2", "12345.678901",
]
OTHERS = [
    ("s", "0"), ("s", "1"), ("s", "2"), ("b", "0"), ("b", "1"), ("e", "#DIV/0!"), ("str", "plain"), ("str", "&lt;b&gt; &amp;"),
    ("d", "2024-01-02T03:04:05"), ("d", "2024-01-02"), ("d", "12:30:00"), ("d", "2024-01-02T03:04:05Z"),
]
FORMULAS = ["A1+1", "SUM(A1:B2)", "$A$1&amp;\"x A1\"", "Sheet1!A1*B$2", "IF(A1&gt;2,\"A1\",$B3)", "LOG10(A1)", "'a A1'!C3"]
MAIN = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
KIND = "application/vnd.openxmlformats-officedocument.spreadsheetml"


def cell(rng, ref, shared):
    style = f' s="{rng.randrange(len(FORMATS) + 40)}"' if rng.random() < 0.7 else ""
    choice = rng.random()
    if choice < 0.5:
        return f'<c r="{ref}"{style}><v>{rng.choice(NUMBERS)}</v></c>'
    if choice < 0.7:
        kind, value = rng.choice(OTHERS)
        return f'<c r="{ref}"{style} t="{kind}"><v>{value}</v></c>'
    if choice < 0.75:
        return f'<c r="{ref}"{style}/>'
    if choice < 0.8:
        return f'<c r="{ref}" t="inlineStr"><is><t xml:space="preserve"> in </t><r><t>rich</t></r></is></c>'
    if choice < 0.9 or not shared:
        if rng.random() < 0.4:
            shared.append(len(shared))
            return f'<c r="{ref}"><f t="shared" ref="A1:Z99" si="{shared[-1]}">{rng.choice(FORMULAS)}</f><v>1</v></c>'
        return f'<c r="{ref}"{style}><f>{rng.choice(FORMULAS)}</f><v>7</v></c>'
    return f'<c r="{ref}"><f t="shared" si="{rng.choice(shared)}"/><v>2</v></c>'


def sheet(rng):
    shared, rows = [], []
    for row in sorted(rng.sample(range(1, 14), rng.randrange(0, 9))):
        columns = sorted(rng.sample("ABCDEFGH", rng.randrange(0, 7)))
        rows.append(f'<row r="{row}">{"".join(cell(rng, f"{c}{row}", shared) for c in columns)}</row>')
    merged = ""
    if rng.random() < 0.6:
        areas = rng.sample(["A1:B2", "C1:C4", "D3:F3", "E5:F8", "A9:A9", "G1:H13"], rng.randrange(1, 4))
        merged = "<mergeCells>" + "".join(f'<mergeCell ref="{a}"/>' for a in areas) + "</mergeCells>"
    return f'<worksheet xmlns="{MAIN}"><sheetData>{"".join(rows)}</sheetData>{merged}</worksheet>'


def write(path, rng):
    names = [n for n in ("Sheet1", "a &amp; b", "sheet1", "数") if rng.random() < 0.6] or ["Sheet1"]
    formats = "".join(
        f'<numFmt numFmtId="{164 + i}" formatCode="{f.replace(chr(34), "&quot;")}"/>' for i, f in enumerate(FORMATS)
    )
    ids = [164 + i for i in range(len(FORMATS))] + list(range(10, 50))
    font = '<fonts count="1"><font/></fonts><fills count="1"><fill><patternFill/></fill></fills><borders count="1"><border/></borders>'
    styles = "".join(f'<xf numFmtId="{i}" fontId="0" fillId="0" borderId="0"/>' for i in ids)
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as book:
        parts = "".join(
            f'<Override PartName="/xl/{part}.xml" ContentType="{KIND}.{kind}+xml"/>'
            for part, kind in [("workbook", "sheet.main"), ("sharedStrings", "sharedStrings"), ("styles", "styles")]
        )
        book.writestr("[Content_Types].xml", (
            '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
            f'<Default Extension="xml" ContentType="application/xml"/>{parts}</Types>'
        ))
        mac = f'<workbookPr date1904="{rng.choice(["1", "0", "true"])}"/>' if rng.random() < 0.3 else ""
        sheets = "".join(f'<sheet name="{n}" sheetId="{i + 1}" r:id="r{i}"/>' for i, n in enumerate(names))
        book.writestr("xl/workbook.xml", f'<workbook xmlns="{MAIN}" xmlns:r="{R}">{mac}<sheets>{sheets}</sheets></workbook>')
        book.writestr("xl/_rels/workbook.xml.rels", (
            '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
            + "".join(f'<Relationship Id="r{i}" Type="{R}/worksheet" Target="sheet{i}.xml"/>' for i in range(len(names)))
            + "</Relationships>"
        ))
        book.writestr("xl/sharedStrings.xml", (
            f'<sst xmlns="{MAIN}"><si><t> one </t></si><si><r><t>t</t></r><r><t>wo</t></r></si><si><t>a\nb_x005F_</t></si></sst>'
        ))
        book.writestr("xl/styles.xml", (
            f'<styleSheet xmlns="{MAIN}"><numFmts>{formats}</numFmts>{font}<cellXfs>{styles}</cellXfs></styleSheet>'
        ))
        for i in range(len(names)):
            book.writestr(f"xl/sheet{i}.xml", sheet(rng))


def main():
    folder, count = Path(sys.argv[1]), int(sys.argv[2]) if len(sys.argv) > 2 else 500
    folder.mkdir(parents=True, exist_ok=True)
    for i in range(count):
        write(folder / f"{i:04}.xlsx", random.Random(i))


if __name__ == "__main__":
    main()
