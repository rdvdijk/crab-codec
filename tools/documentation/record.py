#!/usr/bin/env python3
"""Records what CRAB does with a real recording, for the figures in docs/how-crab-works.md.

It encodes an excerpt with the real program, and follows the reference decoder step by step. This
takes about half a minute, so build.py keeps the result in target/documentation.
"""

import json
import math
import operator
import struct
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools/reference-decoder"))
sys.dont_write_bytecode = True

import crab_decode as crab  # noqa: E402

RECORDING = ROOT / "testdata/audio/violin-live-16bit.flac"
RATE = 44_100
START = RATE
"""The adaptive predictors are followed for less than a second, because Python is slow."""
LENGTH = 33_000


def run(*arguments, data=None):
    command = [ROOT / "target/release/crab", *arguments]
    return subprocess.run(command, input=data, stdout=subprocess.PIPE, check=True).stdout


def encode(samples, preset):
    raw = struct.pack(f"<{len(samples)}h", *samples)
    return run("encode", "-q", "--raw-format", f"{RATE},2,16", "-p", preset, "-", "-o", "-", data=raw)


def first_payload(file):
    """The header, and the payload and number of samples of the first frame."""
    header = crab.FileHeader(file)
    at = file.index(b"\xcb\xa7\x5dF")
    samples, size = struct.unpack("<II", file[at + 8 : at + 16])
    return header, file[at + 28 : at + 28 + size], samples


class CountingDecoder(crab.RangeDecoder):
    """Adds up how many bits the numbers take: the binary logarithm of how much the range shrinks."""

    def __init__(self, data):
        self.bits = 0.0
        self.last = 2**64 - 1
        super().__init__(data)

    def refill(self):
        self.bits += math.log2(self.last / self.range)
        super().refill()
        self.last = self.range


class WatchedResiduals(crab.Residuals):
    def read(self, coder):
        average = self.average
        self.split = crab.level_of((average[2] * 5 + average[1] * 3) // 8) // 4
        start = coder.bits
        residual = super().read(coder)
        self.bits = coder.bits - start
        return residual


def follow_group(steps):
    def decode_group(coder, changes, solvers, filters, limit, samples):
        count = len(changes)
        channels = [[0] * 32 for _ in range(count)]
        states = [
            (crab.FirstStage(solvers, True, limit), crab.Cascade(filters, True), WatchedResiduals())
            for _ in range(count)
        ]
        for _ in range(samples):
            for i, (first_stage, cascade, residuals) in enumerate(states):
                own, other = channels[i], channels[1 - i]
                first = first_stage.predict(own, other)
                second = cascade.predict(states[1 - i][1].left_over)
                prediction = crab.clamp((first + second + 255) >> 8, -limit, limit - 1)
                residual = residuals.read(coder)
                sample = prediction + residual
                own.append(sample)
                steps[i].append(
                    {
                        "sample": sample,
                        "solvers": [solver.prediction / 256 for solver in first_stage.solvers],
                        "first": first / 256,
                        "filters": [f.p / 256 for f in cascade.filters],
                        "mix": [f.m for f in cascade.filters],
                        "second": second / 256,
                        "prediction": prediction,
                        "residual": residual,
                        "split": residuals.split,
                        "bits": residuals.bits,
                    }
                )
                cascade.update(sample * 256 - first)
                first_stage.update(sample)
        return [channel[32:] for channel in channels]

    return decode_group


def follow_adaptive(samples):
    header, payload, count = first_payload(encode(samples, "normal"))
    steps = [[], []]
    crab.decode_group = follow_group(steps)
    crab.RangeDecoder = CountingDecoder
    decoded = crab.decode_payload(payload, header, count)
    assert [x for moment in zip(*decoded) for x in moment] == list(samples)
    return {"steps": steps, "bytes": len(payload)}


def follow_stored(samples):
    """The blocks of the first frame, and the coefficients of each."""
    header, payload, count = first_payload(encode(samples, "fast"))
    blocks = []
    read_coefficients = crab.read_coefficients
    decode_block = crab.decode_block

    def watch_block(coder, channels, averages, limit, length):
        blocks.append({"length": length, "predictions": []})
        decode_block(coder, channels, averages, limit, length)

    def watch_coefficients(coder, pair):
        shift, own, other = read_coefficients(coder, pair)
        count = sum(x != 0 for x in own + other)
        prediction = {"shift": shift, "own": own, "other": other, "count": count}
        blocks[-1]["predictions"].append(prediction)
        return shift, own, other

    crab.decode_block, crab.read_coefficients = watch_block, watch_coefficients
    crab.decode_payload(payload, header, count)
    return {"blocks": blocks, "bytes": len(payload), "samples": count}


def left_over(target, inputs):
    """The average size of the error of the best prediction with 0, 1, 2 and more of the inputs."""
    products = [[sum(map(operator.mul, a, b)) for b in inputs[: i + 1]] for i, a in enumerate(inputs)]
    with_target = [sum(map(operator.mul, a, target)) for a in inputs]
    sizes = [sum(map(abs, target)) / len(target)]
    for n in range(1, len(inputs) + 1):
        c = solve([row[:n] for row in products[:n]], with_target[:n])
        total = 0.0
        for t, y in enumerate(target):
            total += abs(y - round(sum(c[i] * inputs[i][t] for i in range(n))))
        sizes.append(total / len(target))
    return sizes


def solve(lower, target):
    n = len(target)
    m = [list(map(float, row)) + [0.0] * (n - len(row)) for row in lower]
    v = list(map(float, target))
    for k in range(n):
        m[k][k] = math.sqrt(m[k][k] - sum(x * x for x in m[k][:k]))
        for i in range(k + 1, n):
            m[i][k] = (m[i][k] - sum(map(operator.mul, m[i][:k], m[k][:k]))) / m[k][k]
        v[k] = (v[k] - sum(map(operator.mul, m[k][:k], v[:k]))) / m[k][k]
    for i in reversed(range(n)):
        v[i] = (v[i] - sum(m[j][i] * v[j] for j in range(i + 1, n))) / m[i][i]
    return v


def orders(samples):
    """How much is left over with 0 to 16 past samples, without and with the other channel."""
    left, right = samples[0::2], samples[1::2]
    times = range(START + 100, START + 8_292)
    past = lambda channel, back: [channel[t - back] for t in times]  # noqa: E731
    own = [past(right, back) for back in range(1, 17)]
    target = [right[t] for t in times]
    alone = left_over(target, own)
    mixed = []
    for i, column in enumerate(own):
        mixed.append(column)
        if i % 2 == 0:
            mixed.append(past(left, i // 2))
    return {"alone": alone, "both": left_over(target, mixed)}


def build():
    subprocess.run(["cargo", "build", "--release", "--quiet", "-p", "crab-cli"], cwd=ROOT, check=True)


def record():
    file = run("encode", "-q", RECORDING, "-o", "-")
    raw = run("decode", "-q", "--raw", "-", "-o", "-", data=file)
    samples = struct.unpack(f"<{len(raw) // 2}h", raw)
    excerpt = samples[2 * START : 2 * (START + LENGTH)]
    return {
        "samples": samples,
        "file_bytes": len(file),
        "orders": orders(samples),
        "adaptive": follow_adaptive(excerpt),
        "stored": follow_stored(samples),
    }


if __name__ == "__main__":
    build()
    target = ROOT / "target/documentation/trace.json"
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(json.dumps(record()))
