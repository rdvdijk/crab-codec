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
import statistics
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
    text = documentation.PAGE.format(title=escape(title), source="", body=body)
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


def total_differences(files):
    """How the presets compare with FLAC in total."""
    total = {
        name: sum(int(file[name]) for file in files)
        for name in [BASELINE, *(f"crab {preset}" for preset in PRESETS)]
    }
    return [difference(total[f"crab {preset}"], total[BASELINE]) for preset in PRESETS]


def median_difference(files, name):
    return difference(statistics.median(int(file[name]) / int(file[BASELINE]) for file in files), 1)


def run_files(run, name):
    return [file for file in rows(run / "sizes.tsv") if file["set"] == name]


def run_differences(run, name):
    files = run_files(run, name)
    return total_differences(files) if files else [""] * len(PRESETS)


def latest_results(runs):
    concerts = json.loads((ROOT / "benchmarks/concerts/results.json").read_text())["sizes"]
    sets = [
        *((f"report.html?set={name}", shown, run_files(runs[0], name)) for name, shown in SETS.items()),
        (
            "independent/index.html",
            "Independent set",
            run_files(ROOT / "benchmarks/independent", "independent"),
        ),
        ("concerts/report.html", "Ten concerts", [concert["sizes"] for concert in concerts]),
    ]
    lines = [
        [
            f'<a href="benchmarks/{target}">{shown}</a>',
            *total_differences(files),
            median_difference(files, "crab normal"),
        ]
        for target, shown, files in sets
    ]
    return table(["Size compared with FLAC", *PRESETS, "Median, normal"], lines)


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
<li><a href="independent/index.html">The independent set</a>: 20 recordings by 20 artists that had no influence on CRAB, measured only at milestones (<a href="independent/sizes.tsv">data</a>)</li>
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


def independent_page():
    folder = "benchmarks/independent"
    files = rows(ROOT / folder / "sizes.tsv")
    codecs = [name for name in files[0] if name not in ("set", "group", "file", "seconds", "wav")]
    others = [name for name in codecs if name != BASELINE]
    about = {}
    with open(ROOT / "tools/corpus/manifest.tsv", encoding="utf-8") as manifest:
        for line in manifest:
            _, kind, licence, artist, _, _, path, url = line.rstrip("\n").split("\t")
            about[path] = (kind.replace("-", " "), licence, artist, url)

    def change(chosen, name):
        return difference(*(sum(int(file[codec]) for file in chosen) for codec in (name, BASELINE)))

    totals = []
    for name in others:
        smaller = sum(int(file[name]) < int(file[BASELINE]) for file in files)
        totals.append([escape(name), change(files, name), median_difference(files, name), str(smaller)])

    shown = [*(f"crab {preset}" for preset in PRESETS), "ofr 10", "mac extra high"]
    recordings = []
    for file in files:
        kind, licence, artist, url = about[f"independent/{file['group']}/{file['file']}"]
        item = url.removeprefix("https://archive.org/download/").split("/")[0]
        link = f'<a href="https://archive.org/details/{item}">{escape(artist)}</a>'
        minutes, seconds = divmod(round(float(file["seconds"])), 60)
        changes = [change([file], name) for name in shown]
        cells = [link, escape(kind), f"{minutes}:{seconds:02}", *changes, escape(licence.replace("Non-commercial trading", "Sharing"))]
        recordings.append((-int(file["crab normal"]) / int(file[BASELINE]), cells))
    recordings = [cells for _, cells in sorted(recordings, reverse=True)]

    length = sum(float(file["seconds"]) for file in files) / 60
    page(
        f"{folder}/index.html",
        "CRAB: the independent set",
        f"""<h1>The independent set</h1>
<p>{len(files)} recordings by {len(files)} artists, {length:.0f} minutes in total. They are in none of the other sets, and nothing in CRAB was chosen with them. They show what to expect for other music. To keep it that way, they are measured only at milestones.</p>
<h2>All codecs</h2>
<p>Size compared with <code>{BASELINE}</code>. Lower is smaller. <code>mac</code> is Monkey's Audio, and <code>ofr</code> is OptimFROG. Every file was decoded and compared with the original.</p>
{table(["Codec", "In total", "Median recording", f"Smaller than FLAC, of {len(files)}"], totals)}
<h2>All recordings</h2>
<p>From the largest gain with the preset <code>normal</code> to the smallest. The names lead to the recordings on archive.org. “Sharing” means that the artist allows fans to share the recording, but not to sell it.</p>
{table(["Recording", "Kind", "Length", *map(escape, shown), "Licence"], recordings)}
<h2>How they were chosen</h2>
<ul>
<li><strong>The live recordings by decade</strong> were drawn at random from the Live Music Archive: one from a soundboard and one from the audience for each decade.</li>
<li><strong>The others</strong> were chosen partly by hand, because many uploads with an open licence are really commercial albums or made by AI.</li>
<li><strong>Before anything was measured,</strong> an interview was left out, because it seemed to come from a lossy format. So there is no speech in this set.</li>
</ul>
<p>The sizes in bytes are in <a href="sizes.tsv">sizes.tsv</a>.</p>""",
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


def code_link(match):
    """The line numbers are only right for the commit that the site was made from."""
    commit = os.environ.get("GITHUB_SHA", "main")
    return f'<a href="{REPOSITORY}/blob/{commit}/{match[1]}">{match[2]}</a>' if REPOSITORY else match[2]


def copies():
    ignored = shutil.ignore_patterns("*.md")
    for folder in ["docs", "benchmarks"]:
        shutil.copytree(ROOT / folder, SITE / folder, ignore=ignored)
    for path in SITE.rglob("*.html"):
        back = back_link(path.relative_to(SITE).as_posix())
        text = path.read_text(encoding="utf-8").replace("SPEC.md", "SPEC.html")
        text = re.sub(r'<a href="\.\./(crates/[^"]+)">(.*?)</a>', code_link, text)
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
<li><a href="docs/implementation-guide.html">Implementation guide</a>: one frame on its way through the code of the encoder and the decoder</li>
<li><a href="benchmarks/index.html">Benchmark results</a></li>
<li><a href="SPEC.html">The file format</a> in full detail</li>
{source}
</ul>
<h2>Results</h2>
{latest_results(runs)}
<p>The first three columns compare the total size. The last one shows the file in the middle (for the concerts, a file is one track), which says more about ordinary music, because a few unusual recordings can change a total a lot. In the tuning set, three tracks of one album became 36 to 46% smaller: the album was amplified after it had its final number of bits, and CRAB can undo that.</p>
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
            file = file.partition("?")[0]
            to = (path.parent / file).resolve() if file else path
            if not to.is_file() or place and f'id="{place}"' not in pages.get(to, ""):
                sys.exit(f"{path.relative_to(SITE)} links to {target}, which does not exist")


def main():
    shutil.rmtree(SITE, ignore_errors=True)
    copies()
    runs = sorted((ROOT / "benchmarks/runs").iterdir(), reverse=True)
    runs_page(runs)
    independent_page()
    specification()
    home_page(runs)
    check_links()
    print(f"wrote {SITE.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
