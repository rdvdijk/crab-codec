"""Follows one complete frame through the codec, for docs/implementation-guide.md.

The reference decoder reads the frame of a real file, and has the same state as the encoder at every
sample. The symbols it reads are then encoded again, which has to give the same bytes. This takes
about two minutes, so build.py keeps the result in target/documentation.
"""

import math
import struct

import record

crab = record.crab

FRAME = 1
CHANNEL = 1
"""The sample that the guide follows. It is the last one of a block, so all solvers learn from it."""
AT = 50_047
BLOCK = 1024


class LoggingDecoder(crab.RangeDecoder):
    """Keeps the interval that every coded value took: its start, its size and the bits of the whole."""

    def __init__(self, data):
        super().__init__(data)
        self.log = []
        self.states = []

    def state(self):
        return {"offset": str(self.offset), "range": str(self.range), "read": self.at}

    def raw(self, count):
        self.states = [*self.states[-1:], self.state()]
        value = super().raw(count)
        self.log.append((value, 1, count))
        return value

    def symbol(self, a, limit_a, b, limit_b):
        self.tables = [list(a.numbers), list(b.numbers)]
        self.states = [self.state()]
        end = [round(x * 0.5) for x in crab.f32s(map(float.__add__, *self.tables))]
        symbol = super().symbol(a, limit_a, b, limit_b)
        self.ends = end
        start = end[symbol - 1] if symbol else 0
        self.log.append((start, end[symbol] - start, 15))
        return symbol


def cost(entry):
    return entry[2] - math.log2(entry[1])


class RangeEncoder:
    """The same as `RangeEncoder` in coder.rs."""

    def __init__(self, out):
        self.low, self.range, self.out = 0, 2**64 - 1, bytearray(out)

    def carry(self):
        if self.low >= 2**64:
            self.low -= 2**64
            at = len(self.out) - 1
            while self.out[at] == 255:
                self.out[at] = 0
                at -= 1
            self.out[at] += 1

    def code(self, start, size, bits):
        self.range >>= bits
        self.low += self.range * start
        self.carry()
        self.range *= size
        if self.range < 2**32:
            self.out += (self.low >> 32).to_bytes(4, "big")
            self.low = self.low % 2**32 << 32
            self.range <<= 32

    def finish(self):
        for count in range(1, 9):
            mask = (1 << (64 - 8 * count)) - 1
            value = (self.low + mask) & ~mask
            if value - self.low < self.range:
                self.low = value
                self.carry()
                return bytes(self.out + self.low.to_bytes(8, "big")[:count])


class Follower:
    def __init__(self):
        self.blocks = [[], []]
        self.totals = [dict.fromkeys(("sample", "long", "short", "first", "f1", "f2", "f3", "residual"), 0) for _ in range(2)]
        self.quotients = [0] * 16
        self.bits = {"quotient": 0.0, "low": 0.0, "large": 0.0}
        self.coefficients = []
        self.learned = []

    def decode_group(self, coder, changes, solvers, filters, limit, samples):
        self.kinds = [type(change).__name__ for change in changes]
        self.coder = coder
        channels = [[0] * 32 for _ in changes]
        states = [
            (crab.FirstStage(solvers, True, limit), crab.Cascade(filters, True), crab.Residuals())
            for _ in changes
        ]
        for t in range(samples):
            for i, (first_stage, cascade, residuals) in enumerate(states):
                own, other = channels[i], channels[1 - i]
                chosen = (t, i) == (AT, CHANNEL)
                other_error = states[1 - i][1].left_over
                first = first_stage.predict(own, other)
                second = cascade.predict(other_error)
                prediction = crab.clamp((first + second + 255) >> 8, -limit, limit - 1)
                if chosen:
                    self.before(first_stage, cascade, residuals, own, other, other_error, coder)
                logged = len(coder.log)
                average = residuals.average
                split = crab.level_of((average[2] * 5 + average[1] * 3) // 8) // 4
                residual = residuals.read(coder)
                sample = prediction + residual
                own.append(sample)
                if chosen:
                    self.example |= {
                        "second": second, "prediction": prediction, "residual": residual, "sample": sample,
                        "log": coder.log[logged:], "logged": logged, "ends": coder.ends, "tables": coder.tables,
                        "decoder": [*coder.states, coder.state()],
                    }
                self.count(i, sample, first, first_stage, cascade, residual, coder.log[logged:], split)
                cascade.update(sample * 256 - first)
                first_stage.update(sample)
                if chosen:
                    self.after(first_stage, cascade, residuals)
                if i == CHANNEL and (t + 1) % 128 == 0:
                    self.coefficients.append([solver.c[15::-1][:3] if solver.samples == 16 else solver.c[7::-1][:3] for solver in first_stage.solvers])
                    self.learned.append([f.m for f in cascade.filters])
        return [channel[32:] for channel in channels]

    def count(self, i, sample, first, first_stage, cascade, residual, log, split):
        totals, left = self.totals[i], sample * 256 - first
        long, short = first_stage.solvers
        f1, f2, f3 = cascade.filters
        values = {
            "sample": sample, "long": sample - long.prediction / 256, "short": sample - short.prediction / 256,
            "first": left / 256, "f1": (left - f1.p) / 256, "f2": (left - f1.p - f2.p) / 256,
            "f3": (left - f1.p - f2.p - f3.p) / 256, "residual": residual,
        }
        for name, value in values.items():
            totals[name] += abs(value)
        self.quotients[next(q for q in range(16) if log[0][0] < self.coder.ends[q])] += 1
        self.bits["quotient"] += cost(log[0])
        self.bits["low"] += cost(log[-1])
        self.bits["large"] += sum(map(cost, log[1:-1]))
        blocks = self.blocks[i]
        if not blocks or blocks[-1]["count"] == BLOCK:
            blocks.append({"count": 0, "sample": 0, "first": 0, "residual": 0, "bits": 0.0, "split": 0, "long": 0.0})
        block = blocks[-1]
        weights = [1 / solver.square**2 for solver in first_stage.solvers]
        for name, value in (
            ("count", 1), ("sample", abs(sample)), ("first", abs(left / 256)), ("residual", abs(residual)),
            ("bits", sum(map(cost, log))), ("split", split), ("long", weights[0] / sum(weights)),
        ):
            block[name] += value

    def before(self, first_stage, cascade, residuals, own, other, other_error, coder):
        self.example = {
            "own": own[-16:], "other": other[-8:], "other_error": other_error,
            "first": first_stage.prediction,
            "solvers": [
                {"samples": s.samples, "c": s.c, "prediction": s.prediction, "square": s.square}
                for s in first_stage.solvers
            ],
            "filters": [{"p": f.p, "m": f.m, "parts": [part.taps for part in f.parts]} for f in cascade.filters],
            "combined": cascade.combined,
            "weights": [list(part.w) for part in cascade.filters[0].parts],
            "history": list(cascade.filters[0].parts[0].h[1:]),
            "averages": list(residuals.average),
        }

    def after(self, first_stage, cascade, residuals):
        self.example["learned"] = {
            "left_over": cascade.left_over, "average": cascade.average,
            "mix": [f.m for f in cascade.filters], "steps": [f.step for f in cascade.filters],
            "squares": [f.square for f in cascade.filters],
            "powers": [[part.power for part in f.parts] for f in cascade.filters],
            "averages": list(residuals.average),
            "solvers": [
                {"c": s.c, "square": s.square, "s": s.s, "t": s.t, "e": s.e, "weights": s.weights}
                for s in first_stage.solvers
            ],
        }


def used_near_zero(samples):
    """What `UsedValues::find` compares: how many of the values up to the average size occur."""
    usual = sum(map(abs, samples)) // len(samples)
    center = range(max(-usual, min(samples)), min(usual, max(samples)) + 1)
    return usual, len(center), len(set(samples) & set(center))


def record_guide():
    file = record.run("encode", "-q", "-p", "normal", record.RECORDING, "-o", "-")
    header = crab.FileHeader(file)
    at = file.index(b"\xcb\xa7\x5dF")
    frames = []
    while file[at : at + 4] == b"\xcb\xa7\x5dF":
        number, samples, size, payload_crc, audio_crc = struct.unpack("<5I", file[at + 4 : at + 24])
        frames.append((number, samples, size, payload_crc, audio_crc, at))
        at += 28 + size
    _, samples, size, *_, start = frames[FRAME]
    payload = file[start + 28 : start + 28 + size]

    follower = Follower()
    crab.decode_group = follower.decode_group
    crab.RangeDecoder = LoggingDecoder
    decoded = crab.decode_payload(payload, header, samples)
    raw = record.run("decode", "-q", "--raw", "-", "-o", "-", data=file)
    begin = sum(frame[1] for frame in frames[:FRAME])
    expected = struct.unpack(f"<{2 * samples}h", raw[4 * begin : 4 * (begin + samples)])
    assert [x for moment in zip(*decoded) for x in moment] == list(expected)

    log = follower.coder.log
    settings = payload[: 2 + 1 + 3 * payload[2] + 1 + 6 * payload[3 + 3 * payload[2]] + 2]
    encoder = RangeEncoder(settings)
    example = follower.example
    steps = []
    for i, entry in enumerate(log):
        chosen = 0 <= i - example["logged"] < len(example["log"])
        if chosen:
            steps.append({"low": str(encoder.low), "range": str(encoder.range), "bytes": len(encoder.out)})
        encoder.code(*entry)
        if chosen:
            steps[-1] |= {"after_low": str(encoder.low), "after_range": str(encoder.range), "after_bytes": len(encoder.out)}
    assert encoder.finish() == payload, "encoding the same symbols gave a different frame"
    assert [state["range"] for state in example["decoder"]] == [*(step["range"] for step in steps), steps[-1]["after_range"]]
    example["coder"] = steps

    return {
        "file_bytes": len(file), "frames": [frame[:5] for frame in frames], "settings": settings.hex(),
        "footer_bytes": len(file) - at, "frames_start": frames[0][5],
        "samples": decoded, "kinds": follower.kinds, "blocks": follower.blocks,
        "totals": follower.totals, "quotients": follower.quotients, "bits": follower.bits,
        "coefficients": follower.coefficients, "mix": follower.learned, "example": example,
        "used": [used_near_zero(channel) for channel in decoded],
        "coded": len(log), "wav_bytes": len(record.run("decode", "-q", "-", "-o", "-", data=file)),
        "range_coded": {"bytes": size - len(settings), "read": follower.coder.at},
    }
