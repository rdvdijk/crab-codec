#!/usr/bin/env python3
"""Tests CRAB on a folder with recordings, one folder of FLAC files for each concert.

Usage: measure.py FOLDER [use|sizes|speed|memory|signal]...

The folder is only read. Results go to target/recordings/<step>.json, for report.py.
Needs flac, metaflac, wavpack, ffmpeg, and the programs of tools/codecs.
"""

import array
import cmath
import hashlib
import json
import math
import os
import shutil
import struct
import subprocess
import sys
import time
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
WORK = ROOT / "target/recordings"
CRAB = ROOT / "target/release/crab"
BIN = ROOT / "tools/codecs/bin"
THREADS = os.cpu_count()
# Each one may hold two copies of a long recording in memory.
WORKERS = min(12, THREADS)
PRESETS = ["fast", "normal", "max"]
CLIP_SECONDS = 25
REPEATS = 3

# Name, extension, encoder and decoder. {t} is the number of threads.
CODECS = [
    ("flac -8 -e -p", "flac", "flac -8 -e -p -j{t} -s -f -o {o} {i}", "flac -d -s -f -o {o} {i}"),
    ("flac -8", "flac", "flac -8 -j{t} -s -f -o {o} {i}", "flac -d -s -f -o {o} {i}"),
    ("wavpack -hh -x3", "wv", "wavpack -hh -x3 --threads={w} -q -y {i} -o {o}", "wvunpack --threads={w} -q -y {i} -o {o}"),
    ("mac normal", "ape", f"{BIN}/mac {{i}} {{o}} -c2000 -threads={{t}}", f"{BIN}/mac {{i}} {{o}} -d -threads={{t}}"),
    ("mac extra high", "ape", f"{BIN}/mac {{i}} {{o}} -c4000 -threads={{t}}", f"{BIN}/mac {{i}} {{o}} -d -threads={{t}}"),
    ("ofr 2", "ofr", f"{BIN}/ofr --encode --preset 2 {{i}} --output {{o}}", f"{BIN}/ofr --decode {{i}} --output {{o}}"),
    ("ofr 10", "ofr", f"{BIN}/ofr --encode --preset 10 {{i}} --output {{o}}", f"{BIN}/ofr --decode {{i}} --output {{o}}"),
    *(
        (f"crab {p}", "crab", f"{CRAB} encode -q -f --no-verify --threads {{t}} -p {p} {{i}} -o {{o}}", f"{CRAB} decode -q -f --threads {{t}} {{i}} -o {{o}}")
        for p in PRESETS
    ),
]


def run(command, i=None, o=None, threads=1):
    if isinstance(command, str):
        values = {"i": i, "o": o, "t": threads, "w": min(threads, 12)}
        command = [part.format(**values) for part in command.split()]
    result = subprocess.run(command, capture_output=True, stdin=subprocess.DEVNULL)
    if result.returncode != 0:
        raise RuntimeError(f"{command}: {result.stderr.decode(errors='replace')[-500:]}")
    return result.stdout


def text(*command):
    return run(list(map(str, command))).decode(errors="replace")


def facts(path):
    keys = ["sample-rate", "channels", "bps", "total-samples", "md5sum"]
    values = text("metaflac", *(f"--show-{key}" for key in keys), path).split()
    rate, channels, bits, samples = map(int, values[:4])
    return {"rate": rate, "channels": channels, "bits": bits, "samples": samples, "md5": values[4]}


def pcm(path):
    """The position and size of the audio in a WAV file."""
    with open(path, "rb") as file:
        file.seek(12)
        while header := file.read(8):
            name, size = struct.unpack("<4sI", header)
            if name == b"data":
                return file.tell(), size
            file.seek(size + size % 2, 1)
    raise RuntimeError(f"no audio in {path}")


def md5(path):
    """FLAC files contain the same hash, so this does not depend on CRAB or on decoding again."""
    start, left = pcm(path)
    result = hashlib.md5()
    with open(path, "rb") as file:
        file.seek(start)
        while left > 0:
            chunk = file.read(min(left, 1 << 20))
            if not chunk:
                break
            result.update(chunk)
            left -= len(chunk)
    return result.hexdigest()


def prepare(path, info, output, seconds=None):
    """A WAV file with the shortest possible header, so that every codec gets the same input."""
    run(["flac", "-d", "-s", "-f", "-o", str(output) + ".full", str(path)])
    start, size = pcm(str(output) + ".full")
    moment = info["channels"] * info["bits"] // 8
    if seconds:
        wanted = min(size, seconds * info["rate"] * moment)
        start += (size - wanted) // 2 // moment * moment
        size = wanted
    header = struct.pack("<4sI4s4sIHHIIHH4sI", b"RIFF", 36 + size, b"WAVE", b"fmt ", 16, 1, info["channels"], info["rate"], info["rate"] * moment, moment, info["bits"], b"data", size)
    with open(str(output) + ".full", "rb") as source, open(output, "wb") as target:
        source.seek(start)
        target.write(header)
        while size > 0:
            chunk = source.read(min(size, 1 << 20))
            target.write(chunk)
            size -= len(chunk)
    os.remove(str(output) + ".full")


def timed(*args, **kwargs):
    start = time.perf_counter()
    run(*args, **kwargs)
    return time.perf_counter() - start


def recordings(folder):
    result = []
    for path in sorted(folder.rglob("*.flac")):
        name = path.relative_to(folder)
        result.append({"concert": name.parts[0], "file": str(name), "bytes": path.stat().st_size, **facts(path)})
    return result


def has_picture(path):
    return "METADATA" in text("metaflac", "--list", "--block-type=PICTURE", path)


def check_use(job):
    folder, file, preset, decoded, encoded = job
    info = facts(folder / file)
    crab = encoded / Path(file).with_suffix(".crab")
    same_picture = None
    if has_picture(folder / file):
        picture = crab.with_suffix(".picture")
        run([str(CRAB), "tag", str(crab), "--export-picture", str(picture)])
        same_picture = picture.read_bytes() == run(["metaflac", "--export-picture-to=-", str(folder / file)])
    return {
        "file": file,
        "preset": preset,
        "bytes": crab.stat().st_size,
        "same_audio": md5(decoded / Path(file).with_suffix(".wav")) == info["md5"],
        "same_tags": text("metaflac", "--export-tags-to=-", folder / file) == text(CRAB, "tag", crab, "--export-tags", "-"),
        "same_picture": same_picture,
    }


def use(folder, _):
    """What a user would do: convert the whole folder with one command, and back."""
    result = {"runs": [], "files": []}
    for preset in PRESETS:
        encoded, decoded = WORK / f"crab-{preset}", WORK / "decoded"
        for path in [encoded, decoded]:
            shutil.rmtree(path, ignore_errors=True)
            path.mkdir(parents=True)
        times = {
            "encode": timed([str(CRAB), "encode", "-r", str(folder), "-p", preset, "-o", str(encoded)]),
            "decode": timed([str(CRAB), "decode", "-r", str(encoded), "-o", str(decoded)]),
        }
        result["runs"].append({"preset": preset, **times})
        print(preset, times, flush=True)
        jobs = [(folder, str(p.relative_to(folder)), preset, decoded, encoded) for p in sorted(folder.rglob("*.flac"))]
        with ProcessPoolExecutor(WORKERS) as pool:
            result["files"] += pool.map(check_use, jobs)
        shutil.rmtree(decoded)
        shutil.rmtree(encoded)
    return result


def size_of(job):
    folder, item, number = job
    work = WORK / f"size-{number}"
    work.mkdir(parents=True, exist_ok=True)
    wav, back = work / "in.wav", work / "back.wav"
    prepare(folder / item["file"], item, wav)
    expected = md5(wav)
    result = {"file": item["file"], "wav": wav.stat().st_size, "matches_flac_md5": expected == item["md5"], "sizes": {}}
    for name, extension, encoder, decoder in CODECS:
        output = work / f"out.{extension}"
        run(encoder, wav, output)
        run(decoder, output, back)
        if md5(back) != expected:
            raise RuntimeError(f"{name} is not lossless on {item['file']}")
        result["sizes"][name] = output.stat().st_size
        output.unlink()
        back.unlink()
    shutil.rmtree(work)
    print("measured", item["file"], flush=True)
    return result


def sizes(folder, items):
    # Starting with the largest files keeps all cores busy until the end.
    order = sorted(items, key=lambda item: -item["bytes"])
    with ProcessPoolExecutor(WORKERS) as pool:
        return list(pool.map(size_of, [(folder, item, n) for n, item in enumerate(order)]))


def typical(items):
    """For each concert, the file with the middle length."""
    concerts = {}
    for item in items:
        concerts.setdefault(item["concert"], []).append(item)
    return [sorted(c, key=lambda i: i["samples"])[len(c) // 2] for c in concerts.values()]


def speed(folder, items):
    work = WORK / "speed"
    work.mkdir(parents=True, exist_ok=True)
    result = []
    for threads, seconds in [(1, CLIP_SECONDS), (THREADS, None)]:
        clips = []
        for n, item in enumerate(typical(items)):
            clip = work / f"{threads}-{n}.wav"
            prepare(folder / item["file"], item, clip, seconds)
            clips.append(clip)
            length = item["samples"] / item["rate"]
            clip_seconds = min(length, seconds or length)
            result.append({"clip": item["file"], "threads": threads, "seconds": clip_seconds, "times": {}})
        rows = result[-len(clips):]
        for name, extension, encoder, decoder in CODECS:
            started = time.perf_counter()
            for _ in range(REPEATS):
                for clip, row in zip(clips, rows, strict=True):
                    output, back = work / f"out.{extension}", work / "back.wav"
                    now = [timed(encoder, clip, output, threads), timed(decoder, output, back, threads)]
                    before = row["times"].get(name, now)
                    row["times"][name] = [min(a, b) for a, b in zip(now, before, strict=True)]
                    output.unlink()
                    back.unlink()
                if time.perf_counter() - started > 60:
                    break
            total = sum(row["seconds"] for row in rows)
            print(threads, name, [round(total / sum(r["times"][name][w] for r in rows)) for w in (0, 1)], flush=True)
    shutil.rmtree(work)
    return result


def peak(command, i, o, threads):
    values = {"i": i, "o": o, "t": threads, "w": min(threads, 12)}
    process = subprocess.Popen([p.format(**values) for p in command.split()], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    # The highest use that the system reports at the end includes this script, from before it started
    # the program.
    highest = 0
    while process.poll() is None:
        try:
            status = Path(f"/proc/{process.pid}/status").read_text()
        except (FileNotFoundError, ProcessLookupError):
            continue
        for line in status.splitlines():
            if line.startswith("VmHWM"):
                highest = max(highest, int(line.split()[1]))
        time.sleep(0.002)
    if process.returncode != 0:
        raise RuntimeError(command)
    return highest / 1024


def memory(folder, items):
    work = WORK / "memory"
    work.mkdir(parents=True, exist_ok=True)
    result = []
    for item in [next(i for i in typical(items) if i["bits"] == bits) for bits in sorted({i["bits"] for i in items})]:
        wav = work / "in.wav"
        prepare(folder / item["file"], item, wav)
        for name, extension, encoder, decoder in CODECS:
            row = {"file": item["file"], "bits": item["bits"], "codec": name}
            for threads in (1, THREADS):
                output = work / f"out.{extension}"
                back = work / "back.wav"
                row[str(threads)] = [peak(encoder, wav, output, threads), peak(decoder, output, back, threads)]
                back.unlink()
                output.unlink()
            result.append(row)
            print(row, flush=True)
    shutil.rmtree(work)
    return result


def fft(values):
    n = len(values)
    if n == 1:
        return values
    even, odd = fft(values[::2]), fft(values[1::2])
    turned = [cmath.rect(1, -2 * math.pi * k / n) * odd[k] for k in range(n // 2)]
    return [a + b for a, b in zip(even, turned, strict=True)] + [a - b for a, b in zip(even, turned, strict=True)]


def signal_of(job):
    """Properties of the audio that may explain the sizes. Levels are relative to full scale."""
    folder, item, number = job
    raw = run(["ffmpeg", "-v", "error", "-i", str(folder / item["file"]), "-map", "0:a", "-f", "s32le", "-"])
    samples = array.array("i", raw)
    del raw
    unused = 0
    combined = 0
    for value in samples:
        combined |= value
    while combined and not combined >> unused & 1:
        unused += 1
    left, right = samples[::2], samples[1::2]
    full = float(1 << 31)
    count = len(left)
    ll = sum(v * v for v in left) / count
    rr = sum(v * v for v in right) / count
    lr = sum(a * b for a, b in zip(left, right, strict=True)) / count
    size, windows = 2048, 150
    shape = [0.5 - 0.5 * math.cos(2 * math.pi * k / size) for k in range(size)]
    power = [0.0] * (size // 2)
    for w in range(windows):
        start = (count - size) * w // windows
        values = [complex(left[start + k] / full * shape[k]) for k in range(size)]
        for k, value in enumerate(fft(values)[: size // 2]):
            power[k] += abs(value) ** 2
    bands = {}
    for k, value in enumerate(power):
        band = int(k * item["rate"] / size // 500)
        bands.setdefault(band, []).append(value / windows / size**2)
    return {
        "file": item["file"],
        "used_bits": 32 - unused,
        "peak": max(max(samples), -min(samples)) / full,
        "rms": math.sqrt((ll + rr) / 2) / full,
        "correlation": lr / math.sqrt(ll * rr) if ll and rr else 1.0,
        "same_channels": left == right,
        "clipped": sum(1 for v in samples if v >= full - (1 << unused) or v == -(1 << 31)) / len(samples),
        # In steps of 500 Hz.
        "spectrum": [sum(v) / len(v) for _, v in sorted(bands.items())],
    }


def signal(folder, items):
    order = sorted(items, key=lambda item: -item["bytes"])
    with ProcessPoolExecutor(3) as pool:
        return list(pool.map(signal_of, [(folder, item, n) for n, item in enumerate(order)]))


def main():
    folder = Path(sys.argv[1]).resolve()
    steps = {"use": use, "sizes": sizes, "speed": speed, "memory": memory, "signal": signal}
    items = recordings(folder)
    WORK.mkdir(parents=True, exist_ok=True)
    (WORK / "recordings.json").write_text(json.dumps(items, indent=1))
    for name in sys.argv[2:] or steps:
        start = time.time()
        print(time.strftime("%H:%M:%S"), "starting", name, flush=True)
        (WORK / f"{name}.json").write_text(json.dumps(steps[name](folder, items), indent=1))
        print(time.strftime("%H:%M:%S"), f"{name} took {time.time() - start:.0f} s", flush=True)


if __name__ == "__main__":
    main()
