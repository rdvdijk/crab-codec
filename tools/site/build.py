#!/usr/bin/env python3
"""Puts the documentation, the specification and all benchmark results together as a website.

    python3 tools/site/build.py    writes target/site

GitHub Actions publishes it. It only uses files that are in the repository, and nothing is measured.
"""

import csv
import json
import os
import re
import shutil
import sys
from html import escape
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SITE = ROOT / "target/site"
BASELINE = "flac -8 -e -p"
PRESETS = ["fast", "normal", "max"]
SETS = {"tuning": "Tuning set", "heldout": "Held-out set"}

sys.dont_write_bytecode = True
sys.path.insert(0, str(ROOT / "tools/documentation"))

import build as documentation  # noqa: E402

# Only known on GitHub.
REPOSITORY = None
if "GITHUB_REPOSITORY" in os.environ:
    server = os.environ.get("GITHUB_SERVER_URL", "https://github.com")
    REPOSITORY = f"{server}/{os.environ['GITHUB_REPOSITORY']}"


def back_link(path):
    return f'<p><a href="{"../" * str(path).count("/")}index.html">CRAB</a></p>'


def page(path, title, body):
    if path != "index.html":
        body = f"{back_link(path)}\n{body}"
    text = documentation.PAGE.format(title=escape(title), body=body)
    text = re.sub(r"<!-- Made by .* -->\n", "", text)
    (SITE / path).write_text(text, encoding="utf-8")


def rows(path):
    with open(path, encoding="utf-8", newline="") as file:
        return list(csv.DictReader(file, delimiter="\t"))


def table(head, lines):
    def row(tag, cells):
        shown = (
            f"<{tag}{' class=right' if i else ''}>{cell}</{tag}>" for i, cell in enumerate(cells)
        )
        return f"<tr>{''.join(shown)}</tr>"

    body = "".join(row("td", line) for line in lines)
    return f"<div class=scroll><table>{row('th', head)}{body}</table></div>"


def difference(size, baseline):
    return f"{100 * (size / baseline - 1):+.2f}%".replace("-", "−")


def run_differences(run, name):
    """How the presets compare with FLAC in total, where this run measured them."""
    files = [file for file in rows(run / "sizes.tsv") if file["set"] == name]
    if not files:
        return [""] * len(PRESETS)
    total = {
        name: sum(int(file[name]) for file in files)
        for name in [BASELINE, *(f"crab {preset}" for preset in PRESETS)]
    }
    return [difference(total[f"crab {preset}"], total[BASELINE]) for preset in PRESETS]


def concert_differences():
    recordings = json.loads((ROOT / "benchmarks/concerts/results.json").read_text())["sizes"]
    total = {
        name: sum(recording["sizes"][name] for recording in recordings)
        for name in [BASELINE, *(f"crab {preset}" for preset in PRESETS)]
    }
    return [difference(total[f"crab {preset}"], total[BASELINE]) for preset in PRESETS]


def latest_results(runs):
    lines = [[SETS[name], *run_differences(runs[0], name)] for name in SETS]
    lines.append(["Ten concerts", *concert_differences()])
    return table(["Size compared with FLAC", *PRESETS], lines)


def runs_page(runs):
    lines = []
    for run in runs:
        about = {row["key"]: row["value"] for row in rows(run / "run.tsv")}
        links = ", ".join(
            f'<a href="runs/{run.name}/{file}.tsv">{file}</a>' for file in ["sizes", "codecs", "run"]
        )
        cells = [cell for name in SETS for cell in run_differences(run, name)]
        lines.append([escape(about["date"]), *cells, links])
    head = ["Date", *(f"{preset}, {name}" for name in ["tuning", "held-out"] for preset in PRESETS)]
    page(
        "benchmarks/index.html",
        "CRAB: benchmark results",
        f"""<h1>Benchmark results</h1>
<ul>
<li><a href="report.html">CRAB compared with other lossless codecs</a>: size, speed and memory use on two sets of openly licensed recordings</li>
<li><a href="concerts/report.html">Ten public concerts</a>: complete live recordings from archive.org (<a href="concerts/results.json">data</a>)</li>
</ul>
<h2>All runs</h2>
<p>Total size compared with <code>{BASELINE}</code>, during the development of CRAB. Settings were chosen with the tuning set only. The held-out set shows whether they also work for other music, but it is not fully independent: recordings in it led to a feature of CRAB.</p>
{table([*head, "Data"], lines)}
<h2>Before CRAB</h2>
<p>These were measured before the codec was built:</p>
<ul>
<li>Other codecs: <a href="baseline/sizes.tsv">sizes</a>, <a href="baseline/codecs.tsv">codecs</a></li>
<li>A prototype: <a href="prototype/quick.tsv">quick set</a>, <a href="prototype/tuning.tsv">tuning set</a>, <a href="prototype/heldout.tsv">held-out set</a></li>
</ul>""",
    )


def specification():
    text = (ROOT / "SPEC.md").read_text(encoding="utf-8")

    def link(match):
        shown, target = match[1], match[2]
        if target.startswith(("http", "#")):
            return match[0]
        return f"[{shown}]({REPOSITORY}/blob/main/{target})" if REPOSITORY else shown

    text = re.sub(r"\[([^]]+)\]\(([^)]+)\)", link, text)
    title = text.splitlines()[0].lstrip("# ")
    page("SPEC.html", title, documentation.convert(text, {}))


def copies():
    ignored = shutil.ignore_patterns("*.md")
    for folder in ["docs", "benchmarks"]:
        shutil.copytree(ROOT / folder, SITE / folder, ignore=ignored)
    for path in SITE.rglob("*.html"):
        back = back_link(path.relative_to(SITE).as_posix())
        text = path.read_text(encoding="utf-8").replace("SPEC.md", "SPEC.html")
        assert text.count("<main>") == 1, path
        path.write_text(text.replace("<main>", f"<main>\n{back}"), encoding="utf-8")


def home_page(runs):
    source = f'<li><a href="{REPOSITORY}">Source code</a></li>' if REPOSITORY else ""
    page(
        "index.html",
        "CRAB: Completely Reversible Audio Bitstream",
        f"""<h1>CRAB</h1>
<p><strong>CRAB: Completely Reversible Audio Bitstream</strong> is an experimental lossless audio codec, written in Rust. It makes smaller files than FLAC, and takes more work to decode.</p>
<blockquote><p><strong>This is an experiment, and it is fully vibe-coded with Claude Opus 5.6.</strong></p><p>An AI model wrote all of the code, the tests, the file format and the documentation, including this site. CRAB will not be released, the format can change at any time, and no audio player supports it. Do not use it for the only copy of audio that you want to keep.</p></blockquote>
<ul>
<li><a href="docs/how-crab-works.html">How CRAB works</a>, step by step, with diagrams, for readers who are new to it</li>
<li><a href="benchmarks/index.html">Benchmark results</a></li>
<li><a href="SPEC.html">The file format</a> in full detail</li>
{source}
</ul>
<h2>Results</h2>
{latest_results(runs)}
<p>The baseline is <code>{BASELINE}</code>, which makes nearly the smallest files that FLAC can. With the more common <code>flac -8</code>, files are only about 0.1% larger, and encoding is about 25 times as fast. The reports also compare speed and memory use, and other codecs.</p>""",
    )


def check_links():
    """Stops if a page links to a file or place on this site that does not exist."""
    pages = {path: path.read_text(encoding="utf-8") for path in SITE.rglob("*.html")}
    for path, text in pages.items():
        for target in re.findall(r'<a [^>]*?href="([^"]+)"', text):
            file, _, place = target.partition("#")
            if file.startswith(("http:", "https:")):
                continue
            to = (path.parent / file).resolve() if file else path
            if not to.is_file() or place and f'id="{place}"' not in pages.get(to, ""):
                sys.exit(f"{path.relative_to(SITE)} links to {target}, which does not exist")


def main():
    shutil.rmtree(SITE, ignore_errors=True)
    copies()
    runs = sorted((ROOT / "benchmarks/runs").iterdir(), reverse=True)
    runs_page(runs)
    specification()
    home_page(runs)
    check_links()
    print(f"wrote {SITE.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
