#!/usr/bin/env python3
"""Divides the scanned recordings into a half for tuning and a half that is kept aside.

Usage: split.py

Writes target/scan/split.json, with the numbers of the recordings in each half. All recordings of
one show are in the same half, because they contain the same music. Settings are chosen with the
first half only, so that the second one can show whether they are also better for other recordings.
"""

import json
from pathlib import Path

OUT = Path(__file__).resolve().parents[2] / "target/scan"


def main():
    halves = {"tuning": [], "kept-aside": []}
    files = json.loads((OUT / "names.json").read_text())
    for number, file in enumerate(files):
        # The name of a show is a hash, so this is a fair choice that never changes.
        half = "tuning" if int(file["show"], 16) % 2 == 0 else "kept-aside"
        halves[half].append(number)
    (OUT / "split.json").write_text(json.dumps(halves))
    for half, numbers in halves.items():
        shows = {files[number]["show"] for number in numbers}
        print(f"{half}: {len(numbers)} recordings of {len(shows)} shows")


if __name__ == "__main__":
    main()
