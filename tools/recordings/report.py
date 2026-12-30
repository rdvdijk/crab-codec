#!/usr/bin/env python3
"""Writes benchmarks/concerts/report.html from the results of measure.py in results.json."""

import json
import math
import re
from collections import Counter
from html import escape
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
FOLDER = ROOT / "benchmarks/concerts"
BASE = "flac -8 -e -p"
SHORT = {"Godspeed You! Black Emperor": "Godspeed You!"}
# Folder in corpus/concerts, which is also the name on archive.org: artist, show and source.
SHOWS = {
    "gd1977-05-08.shure57.stevenson.29303.flac16": ("Grateful Dead", "1977 Ithaca", "Cassette, hand-held microphones near the stage"),
    "gd85-06-30.oade-schoeps.sacks.25242.sbeok.flacf": ("Grateful Dead", "1985 Columbia", "Early digital tape (PCM-F1)"),
    "dbt2007-04-27.km184.flac16": ("Drive-By Truckers", "2007 Athens", "Digital recorder"),
    "dbt2023-04-01.m21.flac24": ("Drive-By Truckers", "2023 Athens", "Digital recorder, 32-bit, edited"),
    "billystrings2021-11-13.vwmule": ("Billy Strings", "2021 Washington", "Digital recorder"),
    "billystrings2022-10-31": ("Billy Strings", "2022 Asheville", "Digital recorder, from 24 to 16 bits"),
    "esmith2000-09-28": ("Elliott Smith", "2000 Nantes", "MiniDisc, which leaves out some sound"),
    "esmith2003-01-31.flac16": ("Elliott Smith", "2003 Los Angeles", "Unknown"),
    "gybe2001-09-28.flac16": ("Godspeed You! Black Emperor", "2001 Toronto", "DAT, from 48 to 44.1 kHz"),
    "gybe2019-08-10": ("Godspeed You! Black Emperor", "2019 Atlanta", "Digital recorder, made louder"),
}

data = json.loads((FOLDER / "results.json").read_text())
recordings = {r["file"]: r for r in data["recordings"]}
sizes = {r["file"]: r for r in data["sizes"]}
signal = {r["file"]: r for r in data["signal"]}
codecs = list(data["sizes"][0]["sizes"])
concerts = {show: [f for f, r in recordings.items() if r["concert"] == show] for show in SHOWS}
assert sum(map(len, concerts.values())) == len(recordings), "a concert is missing in SHOWS"


def name_of(show):
    artist, title, _ = SHOWS[show]
    return f"{SHORT.get(artist, artist)}, {title}"


def seconds(files):
    return sum(recordings[f]["samples"] / recordings[f]["rate"] for f in files)


def total(files, codec):
    return sum(sizes[f]["sizes"][codec] for f in files)


def change(files, codec, base=BASE):
    return 100 * (total(files, codec) / total(files, base) - 1)


def signed(value, digits=1):
    return f"{'−' if value < 0 else '+'}{abs(value):.{digits}f}%"


def mb(value):
    return f"{value / 1e6:,.0f} MB"


def clock(value):
    return f"{int(value) // 60}:{round(value) % 60:02d}"


def table(head, rows, style=lambda r, c: ""):
    out = ["<div class=scroll><table><thead><tr>", *(f"<th>{escape(h)}</th>" for h in head), "</tr></thead><tbody>"]
    for r, row in enumerate(rows):
        name = "crab" if str(row[0]).startswith("crab") else ""
        out.append("<tr>" + "".join(f"<td class='{name if c == 0 else ''}' style='{style(r, c)}'>{escape(str(cell))}</td>" for c, cell in enumerate(row)) + "</tr>")
    return "".join([*out, "</tbody></table></div>"])


def bars(items, text, width=700, left=230):
    """Items are (label, value, is_crab). Bars start at zero."""
    step, room = 28, 76
    low, high = min(0, *(v for _, v, _ in items)), max(0, *(v for _, v, _ in items))
    start, end = left + (room if low < 0 else 0), width - (room if high > 0 else 6)
    x = lambda v: start + (v - low) / (high - low) * (end - start)
    out = [f"<svg viewBox='0 0 {width} {len(items) * step}' role=img>"]
    for i, (label, value, crab) in enumerate(items):
        y, tip, zero = i * step + 6, x(value), x(0)
        way = -1 if value < 0 else 1
        r = min(4, abs(tip - zero))
        out.append(f"<g><title>{escape(label)}: {text(value)}</title><rect x=0 y={i * step} width={width} height={step} fill=transparent />"
            f"<text x=0 y={y + 13} class='{'crab' if crab else ''}'>{escape(label)}</text>"
            f"<path fill='var(--{'crab' if crab else 'other'})' d='M{zero} {y}H{tip - way * r}Q{tip} {y} {tip} {y + r}V{y + 16 - r}Q{tip} {y + 16} {tip - way * r} {y + 16}H{zero}Z'/>"
            f"<text x={tip + way * 6} y={y + 13} text-anchor={'end' if way < 0 else 'start'}>{text(value)}</text></g>")
    return "".join([*out, f"<line class=axis x1={x(0)} x2={x(0)} y1=0 y2={len(items) * step} /></svg>"])


def dots():
    """Every track as a dot, one row for each concert."""
    values = {f: change([f], "crab normal") for f in everything}
    low, high = 2 * math.floor(min(values.values()) / 2), max(0, 2 * math.ceil(max(values.values()) / 2))
    width, left, step = 760, 250, 40
    x = lambda v: left + (v - low) / (high - low) * (width - left - 20)
    height = step * len(concerts)
    out = [f"<svg viewBox='0 0 {width} {height + 24}' role=img>"]
    every = 2 if high - low <= 16 else 4
    for value in range(low, high + 1, every):
        out.append(f"<line class=grid x1={x(value)} x2={x(value)} y1=0 y2={height} /><text class=dim x={x(value)} y={height + 18} text-anchor=middle>{signed(value, 0) if value else '0%'}</text>")
    for row, (show, files) in enumerate(concerts.items()):
        middle = row * step + step / 2
        out.append(f"<text x=0 y={middle + 5}>{escape(name_of(show))}</text>")
        for n, file in enumerate(files):
            y = middle + (n % 5 - 2) * 4
            out.append(f"<circle cx={x(values[file]):.1f} cy={y} r=4.5 fill='var(--crab)' fill-opacity=.55 stroke='var(--surface)'><title>{escape(Path(file).stem)}: {signed(values[file], 2)}</title></circle>")
        value = change(files, "crab normal")
        out.append(f"<line x1={x(value)} x2={x(value)} y1={middle - 15} y2={middle + 15} stroke='var(--ink)' stroke-width=2><title>{escape(name_of(show))}, whole concert: {signed(value, 2)}</title></line>")
    return "".join([*out, "</svg>"])


def speeds(codec, threads, way):
    rows = [r for r in data["speed"] if r["threads"] == threads]
    return sum(r["seconds"] for r in rows) / sum(r["times"][codec][way] for r in rows)


everything = list(recordings)
original = sum(r["bytes"] for r in recordings.values())
used = {f["file"]: f for f in data["use"]["files"]}
used_bytes = sum(f["bytes"] for f in used.values())
encode_time, decode_time = (sum(r[way] for r in data["use"]["runs"]) for way in ("encode", "decode"))
threads = max(r["threads"] for r in data["speed"])
assert used.keys() == recordings.keys() and all(f["same_audio"] and f["same_tags"] and f["same_picture"] is not False for f in used.values())
assert all(s["matches_flac_md5"] for s in data["sizes"])


def tile(label, value, note):
    return f"<div class='card tile'>{label}<b>{value}</b><span class=sub>{note}</span></div>"


compared = [c for c in codecs if c != BASE]
changes = [[name_of(show), *(change(files, c) for c in compared)] for show, files in concerts.items()]
changes.append(["All concerts", *(change(everything, c) for c in compared)])


def shade(r, c):
    if c == 0:
        return ""
    value = changes[r][c]
    return f"background:color-mix(in srgb, var(--{'smaller' if value < 0 else 'larger'}) {min(1, abs(value) / 12) * 50:.0f}%, var(--surface))"


def level(files):
    """The average loudness of all channels."""
    power = sum(sum(c["rms"] ** 2 for c in signal[f]["channels"]) / len(signal[f]["channels"]) * recordings[f]["samples"] for f in files)
    return 10 * math.log10(power / sum(recordings[f]["samples"] for f in files))


properties = []
for show, files in concerts.items():
    first = recordings[files[0]]
    formats = {(recordings[f]["rate"], recordings[f]["bits"]) for f in files}
    assert len(formats) == 1, f"{show} has several formats"
    per_sample = 8 * total(files, BASE) / sum(recordings[f]["samples"] * recordings[f]["channels"] for f in files)
    properties.append([*SHOWS[show], len(files), f"{seconds(files) / 60:.0f} min", f"{first['rate'] / 1000:g} kHz, {first['bits']}-bit", f"{level(files):.0f} dB".replace("-", "−"), f"{per_sample:.1f} of {first['bits']}"])


def amplification(file):
    """In dB, if values are missing because a 16-bit track was made louder. Otherwise `None`."""
    # With 24 bits, values can also be missing because there are more of them than samples.
    if recordings[file]["bits"] != 16:
        return None
    parts = [c["quiet_used"] for c in signal[file]["channels"]]
    part = sum(parts) / len(parts)
    return -20 * math.log10(part) if part < 0.95 else None


notes = ""
for show, files in concerts.items():
    louder = [db for db in map(amplification, files) if db is not None]
    if louder:
        most = [db for db, times in Counter(round(db, 1) for db in louder).most_common() if times > 1]
        notes += f"<p><b>{escape(name_of(show))} was made louder after it had its final 16 bits.</b> In {len(louder)} of its {len(files)} tracks, many sample values never occur. That fits an amplification of {' or '.join(f'{db:.1f}' for db in sorted(most))} dB. CRAB finds such a factor and undoes it before it compresses, which explains much of the gain.</p>"
larger = [f for f in everything if change([f], "crab normal") >= 0]
best, worst = (pick(changes[:-1], key=lambda row: row[1 + compared.index("crab normal")]) for pick in (min, max))
at = 1 + compared.index("crab normal")
memory = {m["codec"]: m[str(threads)] for m in data["memory"] if m["bits"] == 16}
links = "".join(f"<li><a href='https://archive.org/details/{show}'>{escape(artist)}, {title}</a></li>" for show, (artist, title, _) in SHOWS.items())
fast = {r["clip"]: r["seconds"] / r["times"]["crab fast"][0] for r in data["speed"] if r["threads"] == 1}
slow = f"Encoding speed depends on the recording: on one thread, <code>crab fast</code> reached {min(fast.values()):.0f}× for the slowest concert and {max(fast.values()):.0f}× for the quickest."
artists = list(dict.fromkeys(artist for artist, _, _ in SHOWS.values()))

style = re.search(r"<style>.*?</style>", (ROOT / "tools/bench/src/report.html").read_text(), re.S)[0]
extra = """<style>
h2 { margin-bottom: 6px; } ul { margin: 0 0 12px; padding-left: 20px; max-width: 75ch; } li { margin-bottom: 6px; }
summary { cursor: pointer; } .card > svg { max-width: 780px; margin: 12px 0; }
.wrap td:nth-child(-n+3), .wrap th:nth-child(-n+3) { text-align: left; } .wrap td:nth-child(3) { white-space: normal; min-width: 170px; }
</style>"""

page = f"""<!DOCTYPE html>
<html lang=en><head><meta charset=utf-8><meta name=viewport content="width=device-width, initial-scale=1">
<title>CRAB on concert recordings</title>{style}{extra}</head><body><main>
<h1>CRAB on concert recordings</h1>
<p class=sub>{len(concerts)} concerts from the Live Music Archive, two each by {escape(', '.join(artists[:-1]))} and {escape(artists[-1])}: {len(everything)} FLAC files, {seconds(everything) / 3600:.1f} hours. Measured on {data['date']} with CRAB {data['version']} on an i7-12700H with {threads} threads.</p>
<div class=tiles>
{tile("Smaller than the best FLAC", signed(change(everything, 'crab normal')), "normal against flac -8 -e -p")}
{tile("Smaller than the downloads", signed(100 * (used_bytes / original - 1)), f"{mb(original)} became {mb(used_bytes)} with normal")}
{tile("Restored exactly", f"{len(used)} of {len(used)}", "files, with their tags")}
{tile("To convert everything", clock(encode_time) + " min", f"with normal, including the check of each file. Back to WAV: {clock(decode_time)} min")}
</div>
<section class=card><h2>Total size compared with the best FLAC</h2>
<p class=sub>All concerts, compared with <code>{BASE}</code>. Further to the left is smaller. Every codec got the same audio, and every result was decoded and checked.</p>
<div class=legend><span style="--c:var(--crab)">CRAB</span><span style="--c:var(--other)">Other codecs</span></div>
{bars(sorted(((c, change(everything, c), c.startswith('crab')) for c in compared), key=lambda i: i[1]), lambda v: signed(v, 2))}
<p class=note>The downloaded FLAC files together are {100 * (original / total(everything, BASE) - 1):.1f}% larger than <code>{BASE}</code>, including their tags.</p></section>
<section class=card><h2>Each track</h2>
<p class=sub>Size with <code>normal</code> compared with <code>{BASE}</code>. A dot is a track, and the line is the whole concert. Point at a dot for its name.</p>
{dots()}
<p>{f"{len(larger)} of the {len(everything)} tracks are not smaller than FLAC." if larger else f"All {len(everything)} tracks are smaller than FLAC."} The gain is largest for {escape(best[0])} ({signed(best[at])}) and smallest for {escape(worst[0])} ({signed(worst[at])}).</p>{notes}</section>
<section class=card><h2>Each concert</h2><p class=sub>Compared with <code>{BASE}</code>. Blue is smaller and red is larger.</p>
{table(["Concert", *compared], [[r[0], *(signed(v) for v in r[1:])] for r in changes], shade)}
<h2 style="margin-top:20px">The recordings</h2><p class=sub>All were made in the audience, as far as their notes say. The level is the average loudness, where 0 dB is the maximum. “Left by FLAC” is the average number of bits for each sample after compression.</p>
<div class=wrap>{table(["Artist", "Concert", "Recorded with", "Files", "Length", "Format", "Level", "Left by FLAC"], properties)}</div></section>
<section class=card><h2>Speed and memory</h2>
<p class=sub>Speeds are multiples of playing speed. One thread: 25 seconds of one track per concert. All threads: the same tracks, complete. CRAB runs without its check here, because the others do not check either. Memory is for one 16-bit track.</p>
{table(["Codec", "Encode, 1 thread", "Decode, 1 thread", f"Encode, {threads}", f"Decode, {threads}", f"Encode memory, {threads}", f"Decode memory, {threads}"], [[c, *(f"{speeds(c, t, w):,.0f}×" for t in (1, threads) for w in (0, 1)), *(f"{memory[c][w]:.0f} MiB" for w in (0, 1))] for c in codecs])}
</section>
<section class=card><h2>How this was measured</h2>
<p>For sizes, each file was decoded to WAV, encoded by every codec, decoded again and compared. For a realistic test, each concert was also converted with <code>crab encode -r</code> and <code>crab decode -r</code>. That audio was compared with the MD5 hash in the original FLAC file, so the check does not depend on CRAB, and the tags of both files were compared.</p>
<p>Speeds were measured one at a time on a laptop, with the best of up to three rounds, so they are approximate. {slow} Ten concerts by five artists show what to expect, but another selection would give other numbers.</p>
<p>To repeat it, download 10 GB and measure for about four hours:</p>
<pre>tools/corpus/fetch.sh concerts
cargo build --release
python3 tools/recordings/measure.py
python3 tools/recordings/report.py</pre>
<p>The recordings are not part of this project. The artists allow fans to share them, but not to sell them:</p>
<ul>{links}</ul>
<details><summary>All {len(everything)} files</summary>
{table(["File", "Length", "Download", *(c for c in codecs if c in (BASE, 'ofr 10') or c.startswith('crab')), "normal against FLAC"], [[Path(f).stem, clock(recordings[f]['samples'] / recordings[f]['rate']), *(f"{v / 1e6:.1f} MB" for v in [recordings[f]['bytes'], *(sizes[f]['sizes'][c] for c in codecs if c in (BASE, 'ofr 10') or c.startswith('crab'))]), signed(change([f], 'crab normal'), 2)] for f in everything])}
</details></section>
</main></body></html>
"""
(FOLDER / "report.html").write_text(page)
print("wrote", FOLDER / "report.html")
