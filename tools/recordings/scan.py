#!/usr/bin/env python3
"""Encodes every FLAC file in a folder with CRAB, checks the result, and collects properties.

Usage: scan.py FOLDER [--workers N] [--limit FILES] [--disk GB] [--compare NAME]

The folder is only read, and may hold more audio than would fit on the disk again. The only audio
that is written are the .crab files of the recordings that are being measured. Each is deleted right
after that, and all of them together stay below the disk limit, 2 GB unless given.

Results go to target/scan/results.jsonl, with a number for each recording. Only names.json, in the
same folder, says which file that is. A scan that was stopped continues where it was.

With --compare, a finished scan is repeated with the current program. That is much quicker, because
only the preset `fast` is used for recordings where nothing changes. Results go to NAME.jsonl.
"""

import argparse
import hashlib
import json
import os
import random
import re
import shutil
import signal
import struct
import subprocess
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "target/scan"
WORK = OUT / "work"
CRAB = OUT / "crab"
SIGNAL = OUT / "signal"
PRESETS = ["fast", "normal"]
FRAME = bytes([0xCB, 0xA7, 0x5D]) + b"F"
KEEP_FREE = 20e9

sys.path.insert(0, str(ROOT / "tools/reference-decoder"))
import crab_decode as crab  # noqa: E402

stopping = threading.Event()


class Disk:
    """Lets a recording start only if its files surely fit within the limit."""

    def __init__(self, limit):
        self.limit = limit
        self.reserved = 0
        self.most = 0
        self.changed = threading.Condition()

    def reserve(self, size):
        if shutil.disk_usage(OUT).free < KEEP_FREE:
            stopping.set()
            raise RuntimeError("less than 20 GB of disk space is free")
        with self.changed:
            # A recording that needs more than the limit has to run alone.
            while self.reserved and self.reserved + size > self.limit:
                self.changed.wait()
            self.reserved += size

    def look(self):
        used = 0
        for file in WORK.iterdir():
            try:
                used += file.stat().st_size
            except FileNotFoundError:
                continue
        with self.changed:
            self.most = max(self.most, used)

    def release(self, size):
        with self.changed:
            self.reserved -= size
            self.changed.notify_all()


def run(command):
    result = subprocess.run(command, capture_output=True, stdin=subprocess.DEVNULL)
    if result.returncode != 0:
        # The message of the program contains the file name.
        raise RuntimeError(f"{Path(command[0]).name} failed with exit code {result.returncode}")
    return result.stdout


def count_bytes(command):
    process = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL)
    size = 0
    while chunk := process.stdout.read(1 << 20):
        size += len(chunk)
    if process.wait() != 0:
        raise RuntimeError(f"{command[0]} failed")
    return size


def facts(path):
    with open(path, "rb") as file:
        start = file.read(42)
    if start[:4] != b"fLaC":
        raise RuntimeError("not a FLAC file")
    packed = int.from_bytes(start[18:26], "big")
    return {
        "rate": packed >> 44,
        "channels": (packed >> 41 & 7) + 1,
        "bits": (packed >> 36 & 31) + 1,
        "samples": packed & (1 << 36) - 1,
        "md5": start[26:42].hex(),
    }


def signal_of(path, info):
    decode = ["flac", "-d", "-s", "-c", "--force-raw-format", "--endian=little", "--sign=signed", path]
    decoder = subprocess.Popen(decode, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL)
    measured = subprocess.run([SIGNAL, str(info["bits"]), str(info["channels"])], stdin=decoder.stdout, capture_output=True)
    decoder.stdout.close()
    if decoder.wait() != 0 or measured.returncode != 0:
        raise RuntimeError("the signal could not be measured")
    return json.loads(measured.stdout)


def frames_of(path, info):
    """What the encoder chose for each frame of a file with the preset `fast`."""
    data = path.read_bytes()
    result = {"count": 0, "types": {}, "unused_bits": {}, "kinds": {}, "gains": {}}

    def add(table, key):
        result[table][str(key)] = result[table].get(str(key), 0) + 1

    at = data.find(FRAME)
    while 0 <= at <= len(data) - 24:
        size = struct.unpack_from("<I", data, at + 12)[0]
        payload = data[at + 24 : at + 24 + size]
        result["count"] += 1
        add("types", payload[0])
        if payload[0] == 3:
            add("unused_bits", payload[1])
            kinds = payload[2 : 2 + info["channels"]]
            for kind in kinds:
                add("kinds", kind)
            # Used values would come first, and take long to read.
            if 2 in kinds and 1 not in kinds:
                coder = crab.AnsDecoder(crab.Reader(payload[2 + info["channels"] :]), 1)
                for _ in range(kinds.count(2)):
                    gain = crab.Amplification(coder, 1 << (info["bits"] - payload[1] - 1))
                    size_of_float = "f32" if gain.single else "f64"
                    scale = "reduced" if gain.scale < 1 else "full"
                    add("gains", f"{gain.factor * gain.scale:.4f} {size_of_float} {scale} {gain.rounding}")
        at = data.find(FRAME, at + 24 + size)
    return result


def scan(number, path, disk, program, before=None):
    info = facts(path)
    size = path.stat().st_size
    result = {"number": number, "bytes": size, **info, "sizes": {}, "exact": {}}
    # Room for a file that is a little larger than the FLAC file.
    reserved = size * 1.2 + 1e6
    disk.reserve(reserved)
    output = WORK / f"{number}.crab"
    try:
        for preset in PRESETS:
            if before and preset != "fast" and is_plain(result, before):
                result["sizes"][f"crab {preset}"] = before["sizes"][f"crab {preset}"]
                continue
            run([program, "encode", "-q", "-f", "--no-verify", "--threads", "1", "-p", preset, path, "-o", output])
            result["sizes"][f"crab {preset}"] = output.stat().st_size
            shown = run([program, "info", "--md5", "--threads", "1", output]).decode()
            result["exact"][preset] = re.search(r"MD5\s+(\w+)", shown)[1] == info["md5"]
            if preset == "fast":
                result["frames"] = frames_of(output, info)
            disk.look()
            output.unlink()
    finally:
        for left in WORK.glob(f"*{number}.*"):
            if re.search(rf"(^|\D){number}\.crab", left.name):
                left.unlink(missing_ok=True)
        disk.release(reserved)
    if before:
        result["sizes"]["flac -8"] = before["sizes"]["flac -8"]
        return result
    result["sizes"]["flac -8"] = count_bytes(["flac", "-8", "-s", "-c", "--no-padding", path])
    result["signal"] = signal_of(path, info)
    return result


def is_plain(result, before):
    """Whether no version changed a channel before predicting it, so that nothing can differ."""
    kinds = {*result["frames"]["kinds"], *before["frames"]["kinds"]}
    return kinds <= {"0"} and result["sizes"]["crab fast"] == before["sizes"]["crab fast"]


def group_of(path, folder):
    """The same for all recordings of one show, without telling which one it is."""
    dates = re.findall(r"(?:19|20)\d\d-\d\d-\d\d", str(path.relative_to(folder)))
    return hashlib.sha256((dates[-1] if dates else str(path)).encode()).hexdigest()[:12]


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--workers", type=int, default=max(1, os.cpu_count() - 6))
    parser.add_argument("--limit", type=int)
    parser.add_argument("--disk", type=float, default=2)
    parser.add_argument("--compare", metavar="NAME")
    args = parser.parse_args()

    # Files that a killed scan left behind.
    shutil.rmtree(WORK, ignore_errors=True)
    WORK.mkdir(parents=True)
    # Building the project during a long scan must not change what is measured.
    program = OUT / f"crab-{args.compare}" if args.compare else CRAB
    if not program.exists():
        shutil.copy2(ROOT / "target/release/crab", program)
    run(["rustc", "--edition", "2024", "-O", "-o", str(SIGNAL), str(ROOT / "tools/recordings/signal.rs")])

    names = OUT / "names.json"
    if names.exists():
        files = json.loads(names.read_text())
    else:
        paths = sorted(args.folder.rglob("*.flac"))
        # Any part of the scan is then a fair sample.
        random.Random(1).shuffle(paths)
        files = [{"path": str(p), "show": group_of(p, args.folder)} for p in paths]
        names.write_text(json.dumps(files, indent=1))
    results = OUT / "results.jsonl"
    before = {}
    if args.compare:
        before = {line["number"]: line for line in map(json.loads, results.read_text().splitlines())}
        results = OUT / f"{args.compare}.jsonl"
    done = set()
    if results.exists():
        done = {json.loads(line)["number"] for line in results.read_text().splitlines()}
    todo = [n for n in range(len(files)) if n not in done][: args.limit]
    seconds = {}
    with ThreadPoolExecutor(32) as pool:
        for n, info in zip(todo, pool.map(lambda n: facts(files[n]["path"]), todo), strict=True):
            seconds[n] = info["samples"] / info["rate"]
    total = sum(seconds.values())
    print(f"{len(done)} done, {len(todo)} to do, {total / 3600:.1f} hours of audio", flush=True)

    for name in (signal.SIGINT, signal.SIGTERM):
        signal.signal(name, lambda *_: stopping.set())
    os.nice(10)
    disk = Disk(args.disk * 1e9)
    lock = threading.Lock()
    started = shown = time.time()
    finished, finished_seconds = 0, 0.0

    def job(number):
        nonlocal shown, finished, finished_seconds
        if stopping.is_set():
            return
        try:
            result = scan(number, Path(files[number]["path"]), disk, program, before.get(number))
        except Exception as error:
            # Ctrl+C also stops the programs that are running.
            if stopping.is_set():
                return
            result = {"number": number, "error": f"{type(error).__name__}: {error}"}
        result["show"] = files[number]["show"]
        with lock:
            with open(results, "a") as file:
                file.write(json.dumps(result) + "\n")
            finished += 1
            finished_seconds += seconds[number]
            if "error" in result or not all(result["exact"].values()):
                print(f"PROBLEM with number {number}: {result.get('error', 'not exact')}", flush=True)
            now = time.time()
            if now - shown > 60 or finished == len(todo):
                shown = now
                left = (now - started) * (total / finished_seconds - 1)
                end = time.strftime("%H:%M", time.localtime(now + left))
                print(
                    f"{time.strftime('%H:%M')} {finished}/{len(todo)}, {100 * finished_seconds / total:.1f}% of the audio, "
                    f"ready around {end}, at most {disk.most / 1e6:.0f} MB of files",
                    flush=True,
                )

    with ThreadPoolExecutor(args.workers) as pool:
        list(pool.map(job, todo))
    shutil.rmtree(WORK)
    print("stopped" if stopping.is_set() else "finished", flush=True)


if __name__ == "__main__":
    main()
