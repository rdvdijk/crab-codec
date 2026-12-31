"""Keeps docs/implementation-guide.md in line with the code."""

import math
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CODE = ROOT / "crates"
LINK = re.compile(r"\[`([\w:]+)`\]\(\.\./crates/([\w/.-]+)(?:#L\d+)?\)")


def line_of(name, file):
    """The line that defines a function, method, type or constant, such as `Filter::update`."""
    text = (CODE / file).read_text()
    *owner, item = name.split("::")
    parts = [text]
    if owner:
        blocks = re.findall(r"^(?:impl|pub trait)\b.*?^}", text, re.M | re.S)
        parts = [b for b in blocks if re.search(rf"\b{owner[-1]}\b", b[: b.index("{\n")].split(" for ")[-1])]
    for part in parts:
        if found := re.search(rf"\b(?:fn|struct|enum|trait|const|type) {item}\b", part):
            return text.count("\n", 0, text.index(part) + found.start()) + 1
    sys.exit(f"{file} has no {name}")


def update_lines(text):
    return LINK.sub(lambda m: f"[`{m[1]}`](../crates/{m[2]}#L{line_of(m[1], m[2])})", text)


def check(text, trace):
    flat = lambda code: "\n".join(line.strip() for line in code.strip().splitlines())  # noqa: E731
    code = [flat(path.read_text()) for path in CODE.rglob("*.rs")]
    for excerpt in re.findall(r"^```rust\n(.*?)^```", text, re.M | re.S):
        for part in re.split(r"^\s*…\s*$", excerpt, flags=re.M):
            if not any(flat(part) in file for file in code):
                sys.exit(f"This is not in the code any more:\n{part}")
    for fact in facts(trace):
        if fact not in text:
            sys.exit(f"The guide should mention {fact}, according to the recorded frame")


def facts(trace):
    """Numbers that the text mentions, which change with the codec."""
    e, count = trace["example"], len(trace["samples"][0])
    frame = trace["frames"][1]
    learned, symbol = e["learned"], e["log"][0]
    right = trace["totals"][1]
    share = [1 / solver["square"] ** 2 for solver in e["solvers"]]
    yield from (f"{number:,}" for number in (trace["file_bytes"], frame[2], sum(trace["quotients"][15:])))
    yield from (f"{number:.2f}" for number in (
        e["solvers"][0]["prediction"] / 256, e["solvers"][1]["prediction"] / 256, e["first"] / 256,
        e["second"] / 256, (e["first"] + e["second"]) / 256, learned["left_over"] / 256,
        15 - math.log2(symbol[1]), *(f["p"] / 256 for f in e["filters"]),
        *(average / 65_536 for average in e["averages"]),
    ))
    yield from (f"{number:.3f}" for number in (*(f["m"] for f in e["filters"]), *learned["mix"]))
    yield f"{share[0] / sum(share):.1%}"
    yield from (f"{e[name]}" for name in ("prediction", "residual", "sample"))
    yield from (f"{symbol[0]:,}", f"{symbol[1]:,}", f"{trace['coded']:,}")
    yield from (f"{right[name] / count:.1f}" for name in ("long", "short", "first", "f1", "f2", "f3", "residual"))
    decoder, coded = e["decoder"], trace["range_coded"]
    yield f"`value` is {int(decoder[0]['offset']) // (int(decoder[0]['range']) >> 15):,}"
    yield f"it has read {decoder[0]['read']:,} bytes, and the encoder had written {decoder[0]['read'] - 8:,} after"
    yield f"read {coded['read']:,} bytes, {coded['read'] - coded['bytes']} more than"
    yield f"the other {coded['bytes']:,} bytes"
    yield f"at byte {trace['frames_start'] + 28 + trace['frames'][0][2]:,}"
    yield f"a header of 44 bytes and {trace['wav_bytes'] - 44:,} bytes of audio"
    blocks = [block["bits"] / block["count"] for block in trace["blocks"][1][:2]]
    yield f"take {blocks[0]:.1f} bits each, and the next 1,024 take {blocks[1]:.1f}"
    left = trace["totals"][0]
    yield f"{left['residual'] / count:.1f} instead of {left['f3'] / count:.1f}"
    yield f"{trace['frames_start']:,} bytes"
    yield from (f"{trace['bits'][name] / 8:,.0f} bytes" for name in ("quotient", "low", "large"))
