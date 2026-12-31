#!/usr/bin/env python3
"""Measures the concerts benchmark: a folder with one folder of FLAC files for each concert.

Usage: measure.py [use|sizes|speed|memory|signal]... [--only-crab] [--folder FOLDER]

Download the concerts first, with tools/corpus/fetch.sh concerts. They are only read. Results go to
target/recordings/<step>.json. Once all steps are there, they are combined in
benchmarks/concerts/results.json for report.py. Do not use the computer during the step `speed`.
Needs flac, metaflac, wavpack, rustc, and the programs of tools/codecs.
"""

import argparse
import hashlib
import json
import os
import shutil
import struct
import subprocess
import time
from concurrent.futures import ProcessPoolExecutor, as_completed
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
WORK = ROOT / "target/recordings"
CRAB = ROOT / "target/release/crab"
BIN = ROOT / "tools/codecs/bin"
THREADS = os.cpu_count()
WORKERS = max(1, THREADS - 4)
SIGNAL = WORK / "signal"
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
    folder, file, decoded, encoded = job
    info = facts(folder / file)
    crab = encoded / Path(file).with_suffix(".crab")
    same_picture = None
    if has_picture(folder / file):
        picture = crab.with_suffix(".picture")
        run([str(CRAB), "tag", str(crab), "--export-picture", str(picture)])
        same_picture = picture.read_bytes() == run(["metaflac", "--export-picture-to=-", str(folder / file)])
    return {
        "file": file,
        "bytes": crab.stat().st_size,
        "same_audio": md5(decoded / Path(file).with_suffix(".wav")) == info["md5"],
        "same_tags": text("metaflac", "--export-tags-to=-", folder / file) == text(CRAB, "tag", crab, "--export-tags", "-"),
        "same_picture": same_picture,
    }


def use(folder, items):
    """What a user would do: convert each concert with one command, and back.

    The result is deleted after each concert, because all of them together take over 20 GB."""
    result = {"runs": [], "files": []}
    encoded, decoded = WORK / "encoded", WORK / "decoded"
    for concert in sorted({item["concert"] for item in items}):
        for path in [encoded, decoded]:
            shutil.rmtree(path, ignore_errors=True)
            path.mkdir(parents=True)
        times = {
            "encode": timed([str(CRAB), "encode", "-r", str(folder / concert), "-o", str(encoded / concert)]),
            "decode": timed([str(CRAB), "decode", "-r", str(encoded / concert), "-o", str(decoded / concert)]),
        }
        result["runs"].append({"concert": concert, **times})
        print(concert, times, flush=True)
        jobs = [(folder, item["file"], decoded, encoded) for item in items if item["concert"] == concert]
        with ProcessPoolExecutor(WORKERS) as pool:
            result["files"] += pool.map(check_use, jobs)
    shutil.rmtree(decoded)
    shutil.rmtree(encoded)
    return result


def size_of(job):
    folder, item, number, known = job
    work = WORK / f"size-{number}"
    work.mkdir(parents=True, exist_ok=True)
    wav, back = work / "in.wav", work / "back.wav"
    prepare(folder / item["file"], item, wav)
    expected = md5(wav)
    result = {"file": item["file"], "wav": wav.stat().st_size, "matches_flac_md5": expected == item["md5"], "sizes": {}}
    for name, extension, encoder, decoder in CODECS:
        if name in known:
            result["sizes"][name] = known[name]
            continue
        output = work / f"out.{extension}"
        run(encoder, wav, output)
        run(decoder, output, back)
        if md5(back) != expected:
            raise RuntimeError(f"{name} is not lossless on {item['file']}")
        result["sizes"][name] = output.stat().st_size
        output.unlink()
        back.unlink()
    shutil.rmtree(work)
    return result


def forget_crab():
    """Keeps the sizes of the other codecs, for when only CRAB has changed."""
    rows = json.loads((WORK / "sizes.json").read_text())
    others = {
        row["file"]: {name: size for name, size in row["sizes"].items() if not name.startswith("crab")}
        for row in rows
    }
    (WORK / "others.json").write_text(json.dumps(others))
    (WORK / "sizes.jsonl").unlink(missing_ok=True)


def sizes(folder, items):
    """Continues where an interrupted run stopped. Delete sizes.jsonl and others.json to measure
    everything again."""
    others = WORK / "others.json"
    others = json.loads(others.read_text()) if others.exists() else {}
    log = WORK / "sizes.jsonl"
    done = [json.loads(line) for line in log.read_text().splitlines()] if log.exists() else []
    known = {row["file"] for row in done}
    # Starting with the largest files keeps all cores busy until the end.
    order = sorted((item for item in items if item["file"] not in known), key=lambda item: -item["bytes"])
    total = sum(item["bytes"] for item in order)
    start, ready = time.time(), 0
    with ProcessPoolExecutor(WORKERS) as pool:
        jobs = {pool.submit(size_of, (folder, item, n, others.get(item["file"], {}))): item for n, item in enumerate(order)}
        for job in as_completed(jobs):
            done.append(job.result())
            with open(log, "a") as file:
                file.write(json.dumps(done[-1]) + "\n")
            ready += jobs[job]["bytes"]
            end = time.strftime("%H:%M", time.localtime(start + (time.time() - start) * total / ready))
            print(f"{time.strftime('%H:%M')} {len(done)}/{len(items)}, {100 * ready / total:.0f}%, ready around {end}", flush=True)
    return done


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


def signal_of(job):
    folder, item = job
    raw = ["flac", "-d", "-s", "-c", "--force-raw-format", "--endian=little", "--sign=signed", str(folder / item["file"])]
    decoder = subprocess.Popen(raw, stdout=subprocess.PIPE)
    result = subprocess.run([str(SIGNAL), str(item["bits"]), str(item["channels"])], stdin=decoder.stdout, capture_output=True, check=True)
    decoder.stdout.close()
    if decoder.wait() != 0:
        raise RuntimeError(f"cannot decode {item['file']}")
    # The other properties are for scan.py, and would make the results several times larger.
    channels = [{key: channel[key] for key in ("rms", "quiet_used")} for channel in json.loads(result.stdout)["channels"]]
    return {"file": item["file"], "channels": channels}


def signal(folder, items):
    run(["rustc", "--edition", "2024", "-O", "-o", str(SIGNAL), str(ROOT / "tools/recordings/signal.rs")])
    with ProcessPoolExecutor(WORKERS) as pool:
        return list(pool.map(signal_of, [(folder, item) for item in items]))


def combine(steps):
    parts = {name: WORK / f"{name}.json" for name in ["recordings", *steps]}
    missing = [name for name, path in parts.items() if not path.exists()]
    if missing:
        print("still to measure:", *missing)
        return
    data = {"date": time.strftime("%Y-%m-%d"), "version": text(CRAB, "--version").split()[1]}
    data |= {name: json.loads(path.read_text()) for name, path in parts.items()}
    files = {item["file"] for item in data["recordings"]}
    for name in ["sizes", "signal"]:
        if {row["file"] for row in data[name]} != files:
            raise SystemExit(f"{name} was measured with other files")
    (ROOT / "benchmarks/concerts/results.json").write_text(json.dumps(data, indent=1) + "\n")


def main():
    steps = {"use": use, "sizes": sizes, "speed": speed, "memory": memory, "signal": signal}
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("steps", nargs="*", metavar="STEP", help=", ".join(steps))
    parser.add_argument("--folder", type=Path, default=ROOT / "corpus/concerts")
    parser.add_argument("--only-crab", action="store_true", help="measure sizes again, but keep those of the other codecs")
    args = parser.parse_args()
    if unknown := set(args.steps) - set(steps):
        parser.error(f"unknown step: {', '.join(unknown)}")
    folder = args.folder.resolve()
    items = recordings(folder)
    if not items:
        parser.error(f"no FLAC files in {folder}")
    WORK.mkdir(parents=True, exist_ok=True)
    (WORK / "recordings.json").write_text(json.dumps(items, indent=1))
    if args.only_crab:
        forget_crab()
    for name in args.steps or steps:
        start = time.time()
        print(time.strftime("%H:%M:%S"), "starting", name, flush=True)
        (WORK / f"{name}.json").write_text(json.dumps(steps[name](folder, items), indent=1))
        print(time.strftime("%H:%M:%S"), f"{name} took {time.time() - start:.0f} s", flush=True)
    combine(steps)


if __name__ == "__main__":
    main()
