"""Документы .docx и таблицы .xlsx по описанию: содержание пишет ИИ, файл собираем сами."""

from __future__ import annotations

import json
import re
import subprocess
import zipfile
from datetime import datetime
from pathlib import Path
from typing import Callable
from xml.sax.saxutils import escape

from .system import Fail, has

_CT = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
_REL = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
_PKG = "http://schemas.openxmlformats.org/package/2006"


def _documents() -> Path:
    path = Path.home() / "Documents"
    if has("xdg-user-dir"):
        out = subprocess.run(["xdg-user-dir", "DOCUMENTS"], capture_output=True, text=True).stdout.strip()
        if out and Path(out) != Path.home():
            path = Path(out)
    path.mkdir(parents=True, exist_ok=True)
    return path


def _target(title: str, ext: str) -> Path:
    name = re.sub(r"[^\w\s-]", "", title).strip()[:50] or "Документ"
    path = _documents() / f"{name}{ext}"
    return path if not path.exists() else path.with_name(f"{name} {datetime.now():%H-%M-%S}{ext}")


def _package(path: Path, main: str, kind: str, files: dict[str, str]) -> None:
    types = "".join(f'<Override PartName="/{p}" ContentType="{t}"/>' for p, t in _types(files).items())
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr(
            "[Content_Types].xml",
            f'{_CT}<Types xmlns="{_PKG}/content-types"><Default Extension="rels" '
            f'ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
            f'<Default Extension="xml" ContentType="application/xml"/>{types}</Types>',
        )
        z.writestr(
            "_rels/.rels",
            f'{_CT}<Relationships xmlns="{_PKG}/relationships"><Relationship Id="rId1" '
            f'Type="{_REL}/officeDocument" Target="{main}"/></Relationships>',
        )
        for name, body in files.items():
            z.writestr(name, _CT + body)


def _types(files: dict[str, str]) -> dict[str, str]:
    base = "application/vnd.openxmlformats-officedocument."
    known = {
        "word/document.xml": base + "wordprocessingml.document.main+xml",
        "word/styles.xml": base + "wordprocessingml.styles+xml",
        "xl/workbook.xml": base + "spreadsheetml.sheet.main+xml",
        "xl/worksheets/sheet1.xml": base + "spreadsheetml.worksheet+xml",
        "xl/styles.xml": base + "spreadsheetml.styles+xml",
    }
    return {f: known[f] for f in files if f in known}


# --- текст ------------------------------------------------------------------


def _runs(text: str) -> str:
    out = ""
    for part in re.split(r"(\*\*.+?\*\*)", text):
        bold = part.startswith("**") and part.endswith("**") and len(part) > 4
        if part:
            body = escape(part[2:-2] if bold else part)
            out += f'<w:r>{"<w:rPr><w:b/></w:rPr>" if bold else ""}<w:t xml:space="preserve">{body}</w:t></w:r>'
    return out


def write_docx(path: Path, markdown: str) -> None:
    """Понимает заголовки #, списки и **жирный** — ровно то, что просим у ИИ."""
    body = ""
    for line in markdown.splitlines():
        line = line.rstrip()
        if not line:
            continue
        if m := re.match(r"(#{1,3})\s+(.*)", line):
            body += f'<w:p><w:pPr><w:pStyle w:val="Heading{len(m[1])}"/></w:pPr>{_runs(m[2])}</w:p>'
        elif m := re.match(r"\s*(?:[-*•]|\d+[.)])\s+(.*)", line):
            mark = re.match(r"\s*(\d+[.)])", line)
            body += f'<w:p><w:pPr><w:ind w:left="567" w:hanging="283"/></w:pPr>{_runs((mark[1] if mark else "•") + " " + m[1])}</w:p>'
        else:
            body += f"<w:p>{_runs(line)}</w:p>"
    ns = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
    heads = "".join(
        f'<w:style w:type="paragraph" w:styleId="Heading{n}"><w:name w:val="heading {n}"/><w:basedOn w:val="Normal"/>'
        f'<w:pPr><w:keepNext/><w:spacing w:before="{240 - n * 20}" w:after="80"/><w:outlineLvl w:val="{n - 1}"/></w:pPr>'
        f'<w:rPr><w:b/><w:sz w:val="{size}"/></w:rPr></w:style>'
        for n, size in ((1, 36), (2, 30), (3, 26))
    )
    _package(path, "word/document.xml", "word", {
        "word/document.xml": f"<w:document {ns}><w:body>{body}</w:body></w:document>",
        "word/styles.xml": f'<w:styles {ns}><w:docDefaults><w:pPrDefault><w:pPr><w:spacing w:after="120" w:line="276" '
        f'w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" '
        f'w:styleId="Normal"><w:name w:val="Normal"/><w:rPr><w:sz w:val="24"/></w:rPr></w:style>{heads}</w:styles>',
        "word/_rels/document.xml.rels": f'<Relationships xmlns="{_PKG}/relationships"><Relationship Id="rId1" '
        f'Type="{_REL}/styles" Target="styles.xml"/></Relationships>',
    })


# --- таблица ----------------------------------------------------------------


def _column(n: int) -> str:
    name = ""
    while n >= 0:
        name = chr(65 + n % 26) + name
        n = n // 26 - 1
    return name


def write_xlsx(path: Path, rows: list[list]) -> None:
    widths = [min(60, max(len(str(r[c])) for r in rows if c < len(r)) + 3) for c in range(max(map(len, rows)))]
    body = ""
    for i, row in enumerate(rows, 1):
        cells = ""
        for j, value in enumerate(row):
            ref, style = f"{_column(j)}{i}", ' s="1"' if i == 1 else ""
            if isinstance(value, (int, float)) and not isinstance(value, bool):
                cells += f'<c r="{ref}"{style}><v>{value}</v></c>'
            elif isinstance(value, str) and value.startswith("="):
                cells += f'<c r="{ref}"{style}><f>{escape(value[1:])}</f></c>'
            else:
                cells += f'<c r="{ref}" t="inlineStr"{style}><is><t>{escape(str("" if value is None else value))}</t></is></c>'
        body += f'<row r="{i}">{cells}</row>'
    ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
    cols = "".join(f'<col min="{i}" max="{i}" width="{w}" customWidth="1"/>' for i, w in enumerate(widths, 1))
    _package(path, "xl/workbook.xml", "xl", {
        "xl/workbook.xml": f'<workbook xmlns="{ns}" xmlns:r="{_REL}"><sheets><sheet name="Лист1" sheetId="1" r:id="rId1"/></sheets></workbook>',
        "xl/worksheets/sheet1.xml": f'<worksheet xmlns="{ns}"><sheetViews><sheetView workbookViewId="0"><pane ySplit="1" '
        f'topLeftCell="A2" state="frozen"/></sheetView></sheetViews><cols>{cols}</cols><sheetData>{body}</sheetData></worksheet>',
        "xl/styles.xml": f'<styleSheet xmlns="{ns}"><fonts count="2"><font><sz val="11"/><name val="Calibri"/></font>'
        '<font><b/><sz val="11"/><name val="Calibri"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/>'
        '</fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border/></borders>'
        '<cellStyleXfs count="1"><xf/></cellStyleXfs><cellXfs count="2"><xf fontId="0"/><xf fontId="1" applyFont="1"/></cellXfs></styleSheet>',
        "xl/_rels/workbook.xml.rels": f'<Relationships xmlns="{_PKG}/relationships"><Relationship Id="rId1" '
        f'Type="{_REL}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="{_REL}/styles" Target="styles.xml"/></Relationships>',
    })


# --- запросы к ИИ -----------------------------------------------------------


def make_text(ask: Callable[..., str], topic: str) -> Path:
    text = ask(
        f"Составь документ: {topic}. Верни только текст документа на русском в Markdown: первая строка — заголовок "
        "с «# », дальше разделы «## », абзацы и списки. Без пояснений от себя.", max_tokens=3000, plain=True,
    )
    title = re.search(r"^#\s+(.+)$", text, re.M)
    path = _target(title[1] if title else topic, ".docx")
    write_docx(path, text)
    return path


def make_table(ask: Callable[..., str], topic: str) -> Path:
    text = ask(
        f'Составь таблицу: {topic}. Верни только JSON вида {{"title": "…", "rows": [["Заголовок 1", "Заголовок 2"], '
        '["значение", 10]]}. Числа — числами, итоги — формулами Excel вида "=SUM(B2:B9)".', max_tokens=3000, plain=True,
    )
    m = re.search(r"\{.*\}", text, re.S)
    try:
        data = json.loads(m[0]) if m else {}
        rows = [r for r in data["rows"] if isinstance(r, list) and r]
        if not rows:
            raise KeyError("rows")
    except (json.JSONDecodeError, KeyError, TypeError) as exc:
        raise Fail("ИИ вернул таблицу в непонятном виде. Попробуйте ещё раз или смените модель") from exc
    path = _target(str(data.get("title") or topic), ".xlsx")
    write_xlsx(path, rows)
    return path
