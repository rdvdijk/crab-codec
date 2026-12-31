#!/usr/bin/env python3
"""Draws the figures for the documents in docs, and makes the web pages from their text.

    python3 tools/documentation/build.py            after a change to the text or the figures
    python3 tools/documentation/build.py --trace    after a change to the codec, about a minute

It also updates the line numbers in links to the code, and checks what the implementation guide says
about the code: the names, the excerpts and the numbers of the recorded frame.
"""

import html
import json
import re
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

sys.dont_write_bytecode = True

import figures  # noqa: E402
import guide  # noqa: E402
import guide_figures  # noqa: E402
import guide_record  # noqa: E402
import record  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
DOCS = ROOT / "docs"
TRACES = ROOT / "target/documentation"

PAGE = """<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width">
<title>{title}</title>
<!-- Made by tools/documentation/build.py from {source}. Do not edit. -->
<style>
:root {{ color-scheme: light dark; --page: light-dark(#fff, #121212); --ink: light-dark(#191919, #efefef);
  --dim: light-dark(#666, #a5a5a5); --line: light-dark(#ddd, #383838); --soft: light-dark(#f5f5f5, #1d1d1d);
  --general: light-dark(#1c7a5e, #37b28c); --crab: light-dark(#1f6fca, #4f9df2); }}
* {{ box-sizing: border-box; }}
html {{ scroll-padding-top: 16px; }}
body {{ margin: 0; background: var(--page); color: var(--ink); font: 17px/1.6 system-ui, -apple-system, "Segoe UI", sans-serif; }}
main {{ max-width: 800px; margin: 0 auto; padding: 40px 20px 80px; }}
h1 {{ font-size: 40px; line-height: 1.1; margin: 0 0 20px; }}
h2 {{ font-size: 28px; line-height: 1.2; margin: 72px 0 12px; padding-top: 20px; border-top: 1px solid var(--line); }}
h3 {{ font-size: 19px; margin: 32px 0 8px; }}
section.general, section.crab {{ border-left: 4px solid var(--c); padding-left: 18px; margin: 28px 0; }}
section.general {{ --c: var(--general); }} section.crab {{ --c: var(--crab); }}
section h3 {{ margin-top: 0; }}
.label {{ display: inline-block; background: var(--c); color: light-dark(#fff, #121212); border-radius: 5px; font-size: 13px; padding: 1px 8px; margin-right: 8px; vertical-align: 2px; }}
a {{ color: var(--crab); }}
figure {{ margin: 24px 0; }} figure svg {{ display: block; width: 100%; min-width: 560px; height: auto; }}
figcaption {{ color: var(--dim); font-size: 15px; margin-top: 8px; }}
.scroll {{ overflow-x: auto; }}
table {{ border-collapse: collapse; width: 100%; font-size: 15px; margin: 16px 0; }}
th, td {{ text-align: left; vertical-align: top; padding: 7px 10px 7px 0; border-bottom: 1px solid var(--line); }}
th {{ color: var(--dim); font-weight: 500; }} .right {{ text-align: right; }}
code {{ font: 0.88em ui-monospace, "Cascadia Code", Consolas, monospace; background: var(--soft); border-radius: 4px; padding: 1px 4px; }}
blockquote {{ margin: 20px 0 0; padding: 12px 16px; background: var(--soft); border-radius: 8px; font-size: 15px; }}
blockquote p {{ margin: 0 0 8px; }} blockquote p:last-child {{ margin: 0; }}
pre {{ background: var(--soft); border-radius: 8px; padding: 14px; overflow-x: auto; }} pre code {{ padding: 0; }}
</style>
<main>
{body}
</main>
</html>
"""


def anchor(heading):
    return re.sub(r"[^\w -]", "", heading.lower()).strip().replace(" ", "-")


def inline(text):
    codes = []

    def keep(match):
        codes.append(f"<code>{html.escape(match[1])}</code>")
        return f"\0{len(codes) - 1}\0"

    text = html.escape(re.sub(r"`([^`]+)`", keep, text), quote=False)
    text = re.sub(r"\[([^]]+)\]\(([^)]+)\)", r'<a href="\2">\1</a>', text)
    text = re.sub(r"\*\*(.+?)\*\*", r"<strong>\1</strong>", text)
    text = re.sub(r"(?<!\*)\*([^*]+)\*(?!\*)", r"<em>\1</em>", text)
    return re.sub(r"\0(\d+)\0", lambda match: codes[int(match[1])], text)


def table(rows):
    cells = [[cell.strip() for cell in row.strip("|").split("|")] for row in rows]
    right = [cell.endswith(":") for cell in cells[1]]
    lines = []
    for i, row in enumerate(cells[:1] + cells[2:]):
        if not any(row):
            continue
        tag = "td" if i else "th"
        shown = (
            f'<{tag}{" class=right" if r else ""}>{inline(cell)}</{tag}>'
            for cell, r in zip(row, right, strict=True)
        )
        lines.append(f"<tr>{''.join(shown)}</tr>")
    return f"<div class=scroll><table>{''.join(lines)}</table></div>"


def convert(text, drawn):
    """Handles only the parts of Markdown that the documents use."""
    out, section = [], False
    # Code can have empty lines, which are not the end of the block.
    for block in re.findall(r"^```.*?^```$|^(?!```)\S.*?(?=\n\s*\n|\Z)", text.strip(), re.M | re.S):
        lines = block.strip().splitlines()
        first = lines[0]
        if heading := re.fullmatch(r"(#+) (.+)", first):
            level, name = len(heading[1]), heading[2]
            if section:
                out.append("</section>")
            kind = re.match(r"(General|CRAB): (.+)", name)
            section = kind is not None
            shown = inline(name)
            if kind:
                out.append(f'<section class="{kind[1].lower()}">')
                shown = f"<span class=label>{kind[1]}</span>{inline(kind[2][0].upper() + kind[2][1:])}"
            out.append(f'<h{level} id="{anchor(name)}">{shown}</h{level}>')
        elif picture := re.fullmatch(r"!\[.+\]\(figures/(.+)\.svg\)", block):
            out.append(f"<figure><div class=scroll>{drawn[picture[1]]}</div></figure>")
        elif out and out[-1].endswith("</figure>") and re.match(r"\*[^*]", first):
            caption = f"<figcaption>{inline(first[1:-1])}</figcaption></figure>"
            out[-1] = out[-1].removesuffix("</figure>") + caption
        elif first.startswith("```"):
            out.append(f"<pre><code>{html.escape(chr(10).join(lines[1:-1]))}</code></pre>")
        elif first.startswith(">"):
            parts = "\n".join(line.removeprefix(">").strip() for line in lines).split("\n\n")
            out.append(f"<blockquote>{''.join(f'<p>{inline(part)}</p>' for part in parts)}</blockquote>")
        elif first.startswith("|"):
            out.append(table(lines))
        elif re.match(r"- |\d+\. ", first):
            tag = "ul" if first.startswith("-") else "ol"
            items = "".join(f"<li>{inline(re.sub(r'^(- |[0-9]+[.] )', '', line))}</li>" for line in lines)
            out.append(f"<{tag}>{items}</{tag}>")
        else:
            out.append(f"<p>{inline(' '.join(lines))}</p>")
    if section:
        out.append("</section>")
    return "\n".join(out)


def check(text, drawn):
    """Finds links to places and files that do not exist, and figures that the text does not show."""
    names = {anchor(name) for name in re.findall(r"^#+ (.+)$", text, re.M)}
    for target in re.findall(r"\]\(([^)]+)\)", text):
        path, _, place = target.partition("#")
        if path.startswith("http"):
            continue
        if path and not (DOCS / path).exists() or not path and place not in names:
            sys.exit(f"There is a link to {target}, which does not exist")
    for name in drawn:
        if f"figures/{name}.svg" not in text:
            sys.exit(f"The text does not show the figure {name}")


def make(name, text, drawn):
    for figure, svg in drawn.items():
        (DOCS / "figures" / f"{figure}.svg").write_text(svg)
    check(text, drawn)
    body = re.sub(r'href="([\w-]+)\.md', r'href="\1.html', convert(text, drawn))
    page = PAGE.format(title=text.splitlines()[0].lstrip("# "), source=f"{name}.md", body=body)
    (DOCS / f"{name}.html").write_text(page)


def trace(name, recorder, pool):
    path = TRACES / name
    if "--trace" in sys.argv or not path.exists():
        path.parent.mkdir(parents=True, exist_ok=True)
        recorded = pool.submit(recorder)
        return lambda: path.write_text(json.dumps(recorded.result())) and recorded.result()
    return lambda: json.loads(path.read_text())


def main():
    record.build()
    # Each recorder replaces parts of the reference decoder, so they need their own processes.
    with ProcessPoolExecutor(2) as pool:
        general = trace("trace.json", record.record, pool)
        frame = trace("guide.json", guide_record.record_guide, pool)
        general, frame = general(), frame()

    latest_run = max((ROOT / "benchmarks/runs").iterdir())
    name = "how-crab-works"
    make(name, (DOCS / f"{name}.md").read_text(), figures.draw_all(general, latest_run))

    name = "implementation-guide"
    path = DOCS / f"{name}.md"
    text = guide.update_lines(path.read_text())
    path.write_text(text)
    guide.check(text, frame)
    make(name, text, guide_figures.draw_all(frame))


if __name__ == "__main__":
    main()
