#!/usr/bin/env python3
"""A decoder that follows SPEC.md literally, to check that the document is complete.

It is thousands of times slower than the real one, and stops at the first sign of damage. It needs
only Python 3.10 or later.

Usage: crab_decode.py input.crab [output]

The output is the original file, if the input has what is needed to restore it. Otherwise it has the
samples in the form that the hash covers: interleaved, signed, little-endian.
"""

import math
import struct
import sys
import zlib
from array import array


class Invalid(Exception):
    pass


def require(condition, message):
    if not condition:
        raise Invalid(message)


def int64(x):
    """The specification promises that these values fit in 64 bits, whatever the file contains."""
    assert -(2**63) <= x < 2**63, "SPEC.md is wrong about the size of a value"
    return x


def wrap(x, bits):
    x &= (1 << bits) - 1
    return x - (1 << bits) if x >> (bits - 1) else x


def clamp(x, low, high):
    return max(low, min(x, high))


def f32s(numbers):
    """Rounds numbers to 32 bits.

    Python calculates with 64 bits. Rounding the result of one +, -, * or / of 32-bit numbers
    afterwards gives the same as an operation in 32 bits.
    """
    return array("f", numbers)


def f32(x):
    return f32s((x,))[0]


def floor_log2(x):
    return x.bit_length() - 1


def unsigned(data):
    return int.from_bytes(data, "little")


# Section 2


class Reader:
    def __init__(self, data):
        self.data = data
        self.at = 0

    def take(self, count):
        require(self.at + count <= len(self.data), "the data is too short")
        taken = self.data[self.at : self.at + count]
        self.at += count
        return taken

    def number(self, size):
        return unsigned(self.take(size))

    def checked(self, size):
        """Fields that end with a checksum."""
        fields = self.take(size - 4)
        require(self.number(4) == zlib.crc32(fields), "a checksum is wrong")
        return Reader(fields)


class FileHeader:
    def __init__(self, data):
        self.bytes = data[128:152]
        require(self.bytes[:4] == b"CRAB", "not a CRAB file")
        require(self.bytes[4] == 8, "unknown format version")
        fields = Reader(self.bytes).checked(24)
        fields.take(5)
        require(fields.number(1) == 0, "unknown sample type")
        self.bits = fields.number(1)
        self.channels = fields.number(1)
        self.sample_rate = fields.number(4)
        self.channel_mask = fields.number(4)
        self.frame_length = fields.number(4)
        self.sample_bytes = (self.bits + 7) // 8
        require(8 <= self.bits <= 24, "unsupported bit depth")
        require(1 <= self.channels <= 8, "unsupported number of channels")
        require(1 <= self.sample_rate <= 768_000, "unsupported sample rate")
        require(1 <= self.frame_length <= 4_194_304, "invalid frame length")


def read_original_file_block(reader):
    """Skips the metadata, except for the first block of kind 4."""
    original = None
    while True:
        fields = reader.checked(17)
        require(fields.take(4) == b"\xcb\xa7\x5dM", "a metadata block has no marker")
        kind, size, checksum = fields.number(1), fields.number(4), fields.number(4)
        if kind == 0:
            require(size == 0 and checksum == 0, "invalid end of metadata")
            return original
        data = reader.take(size)
        require(zlib.crc32(data) == checksum, "a metadata block is damaged")
        if kind == 4 and original is None:
            original = data


def decode_file(data):
    """Returns the file header, the bytes that the hash covers and the original file or None."""
    header = FileHeader(data)
    reader = Reader(data)
    reader.take(152)
    original = read_original_file_block(reader)

    audio = bytearray()
    total = 0
    frame_sizes = []
    while reader.data[reader.at : reader.at + 4] == b"\xcb\xa7\x5dF":
        fields = reader.checked(28)
        fields.take(4)
        require(fields.number(4) == len(frame_sizes), "a frame is missing")
        samples, size, checksum = fields.number(4), fields.number(4), fields.number(4)
        audio_checksum = fields.number(4)
        require(1 <= samples <= header.frame_length, "invalid number of samples")
        require(total % header.frame_length == 0, "a frame is too short")
        largest = 1 + header.channels * max(3, samples * header.sample_bytes)
        require(size <= largest, "a frame is too large")
        payload = reader.take(size)
        require(zlib.crc32(payload) == checksum, "a frame is damaged")
        channels = decode_payload(payload, header, samples)
        start = len(audio)
        for moment in zip(*channels, strict=True):
            for sample in moment:
                audio += sample.to_bytes(header.sample_bytes, "little", signed=True)
        require(zlib.crc32(audio[start:]) == audio_checksum, "the audio of a frame is wrong")
        total += samples
        frame_sizes.append(28 + size)

    start = reader.at
    count = unsigned(data[start + 68 : start + 72])
    footer = reader.checked(76 + 4 * count)
    require(footer.take(4) == b"\xcb\xa7\x5dE", "the footer is missing")
    require(footer.take(24) == header.bytes, "the copy of the file header differs")
    require(footer.number(8) == total, "the number of samples is wrong")
    require(footer.take(32) == blake3(bytes(audio)), "the hash is wrong")
    require(footer.number(4) == len(frame_sizes), "the number of frames is wrong")
    require([footer.number(4) for _ in range(count)] == frame_sizes, "a frame size is wrong")
    require(reader.number(4) == 84 + 4 * count, "the size of the footer is wrong")
    require(reader.take(4) == b"BARC", "the end marker is missing")
    if original is not None:
        original = restore(original, header, audio)
    return header, bytes(audio), original


# Section 3


def decode_payload(payload, header, samples):
    reader = Reader(payload)
    kind = reader.number(1)
    low, high = -(1 << (header.bits - 1)), (1 << (header.bits - 1)) - 1

    def plain(size):
        value = int.from_bytes(reader.take(size), "little", signed=True)
        require(low <= value <= high, "a sample does not fit")
        return value

    if kind == 0:
        size = header.sample_bytes
        result = [[plain(size) for _ in range(samples)] for _ in range(header.channels)]
    if kind == 2:
        result = [[plain(3)] * samples for _ in range(header.channels)]
    if kind in (0, 2):
        require(reader.at == len(payload), "there is data after the last sample")
        return result
    require(kind in (1, 3), "unknown frame type")

    unused = reader.number(1)
    require(unused < header.bits, "too many unused bits")
    limit = 1 << (header.bits - unused - 1)
    if kind == 3:
        result = decode_stored(reader, header.channels, limit, samples)
    else:
        result = decode_adaptive(reader, header.channels, limit, samples)
    return [[sample << unused for sample in channel] for channel in result]


def read_kinds(reader, channels):
    kinds = [reader.number(1) for _ in range(channels)]
    require(all(kind <= 3 for kind in kinds), "unknown kind of channel")
    require(kinds[0] != 3, "there is no channel to copy")
    return kinds


def channel_pairs(kinds):
    coded = [channel for channel, kind in enumerate(kinds) if kind != 3]
    return [coded[i : i + 2] for i in range(0, len(coded), 2)]


def copy_channels(kinds, result):
    for channel, kind in enumerate(kinds):
        if kind == 3:
            result[channel] = result[channel - 1]
    return result


def read_change(coder, kind, limit, samples):
    if kind in (0, 3):
        return Unchanged()
    if kind == 1:
        return UsedValues(coder, limit, samples)
    return Amplification(coder, limit)


def decode_adaptive(reader, channel_count, limit, samples):
    solvers = []
    solver_count = reader.number(1)
    require(1 <= solver_count <= 4, "invalid number of solvers")
    for _ in range(solver_count):
        taken, block, memory = reader.number(1), reader.number(1), reader.number(1)
        require(taken in (8, 16, 32), "invalid number of samples for a solver")
        require(block in (16, 32, 64, 128), "invalid block length")
        require(1 <= memory <= 14 - floor_log2(block), "invalid memory")
        solvers.append((taken, block, memory))
    filters = []
    filter_count = reader.number(1)
    require(filter_count <= 8, "too many filters")
    for _ in range(filter_count):
        taps, other_taps, rate = reader.number(2), reader.number(2), reader.number(2)
        require(taps >= 16 and taps % 16 == other_taps % 16 == 0, "invalid number of taps")
        filters.append((taps, other_taps, rate))
    require(sum(taps + other for taps, other, _ in filters) <= 4096, "too many taps")
    kinds = read_kinds(reader, channel_count)

    coder = RangeDecoder(reader.data[reader.at :])
    changes = [read_change(coder, kind, limit, samples) for kind in kinds]
    result = [None] * channel_count
    for pair in channel_pairs(kinds):
        pair_changes = [changes[channel] for channel in pair]
        decoded = decode_group(coder, pair_changes, solvers, filters, limit, samples)
        for channel, decoded_channel in zip(pair, decoded):
            result[channel] = decoded_channel
    coder.finish()
    return copy_channels(kinds, result)


# Section 4


class RangeDecoder:
    def __init__(self, data):
        self.data = data
        self.at = 0
        self.range = 2**64 - 1
        self.offset = self.word() << 32 | self.word()

    def word(self):
        taken = self.data[self.at : self.at + 4]
        self.at += 4
        return int.from_bytes(taken.ljust(4, b"\0"), "big")

    def finish(self):
        missing = self.at - len(self.data)
        require(0 <= missing <= 8, "the range-coded data has the wrong size")

    def refill(self):
        if self.range < 2**32:
            self.range <<= 32
            self.offset = (self.offset << 32 | self.word()) % 2**64

    def bit(self, one):
        bound = (self.range >> 16) * one
        if self.offset < bound:
            bit = 1
            self.range = bound
        else:
            bit = 0
            self.offset -= bound
            self.range -= bound
        self.refill()
        return bit

    def raw(self, count):
        assert count <= 31, "SPEC.md is wrong about the number of raw bits"
        self.range >>= count
        value = min(self.offset // self.range, (1 << count) - 1)
        self.offset -= value * self.range
        self.refill()
        return value

    def symbol(self, a, limit_a, b, limit_b):
        end = [round(x * 0.5) for x in f32s(map(float.__add__, a.numbers, b.numbers))]
        self.range >>= 15
        value = min(self.offset // self.range, 32_767)
        symbol = next(i for i in range(16) if value < end[i])
        start = end[symbol - 1] if symbol > 0 else 0
        assert start < end[symbol] and end[15] == 32_768, "SPEC.md is wrong about the tables"
        self.offset -= self.range * start
        self.range *= end[symbol] - start
        self.refill()
        a.update(symbol, limit_a)
        b.update(symbol, limit_b)
        return symbol


class Table:
    def __init__(self, level=None):
        self.numbers = f32s(2048 * (i + 1) for i in range(16))
        self.n = 0
        if level is not None:
            self.n = 60
            mean = f32(f32(f32((1 << (level // 4)) * (4.5 + level % 4)) / 16) * 1.75)
            factor = f32(mean / f32(mean + 1))
            larger = 1.0
            for i in range(16):
                larger = f32(larger * factor) if i < 15 else 0.0
                self.numbers[i] = f32(f32(f32(1 - larger) * 32_736) + 2 * (i + 1))

    def update(self, symbol, limit):
        rate = f32(10 / (10 * self.n + 16))
        targets = [2 * (i + 1) if i < symbol else 32_768 - 2 * (15 - i) for i in range(16)]
        distances = f32s(t - x for t, x in zip(targets, self.numbers, strict=True))
        changes = f32s(distance * rate for distance in distances)
        self.numbers = f32s(map(float.__add__, self.numbers, changes))
        self.n = min(self.n + 1, limit)


class Model:
    __slots__ = ("p", "n")

    def __init__(self):
        self.p = 2**21
        self.n = 0

    def probability(self):
        return clamp(self.p >> 6, 24, 65_512)

    def update(self, bit):
        target = 2**22 - 1 if bit else 0
        rate = 655_360 // (10 * self.n + 16)
        self.p += ((target - self.p) * rate) >> 16
        self.n = min(self.n + 1, 250)

    def read(self, coder):
        bit = coder.bit(self.probability())
        self.update(bit)
        return bit


# Section 5


class Unchanged:
    def undo(self, coder, numbers):
        return numbers


class UsedValues:
    def __init__(self, coder, limit, samples):
        first = coder.raw(24) - limit
        last = coder.raw(24) - limit
        require(first <= last < limit and last - first < samples, "invalid range of used values")
        models = [Model() for _ in range(4096)]
        history = 0
        self.values = []
        for value in range(first, last + 1):
            used = models[history].read(coder)
            history = (history * 2 + used) % 4096
            if used:
                self.values.append(value)
        require(self.values, "no value is used")
        self.negative = sum(value < 0 for value in self.values)

    def undo(self, coder, numbers):
        last = len(self.values) - 1
        return [self.values[clamp(x + self.negative, 0, last)] for x in numbers]


class Amplification:
    def __init__(self, coder, limit):
        method = coder.raw(4)
        require(method < 12, "unknown method of amplification")
        self.single = method % 2 == 1
        self.rounding = method // 4
        bits = coder.raw(16) << 48
        bits |= coder.raw(24) << 24
        bits |= coder.raw(24)
        self.factor = struct.unpack("<d", bits.to_bytes(8, "little"))[0]
        offset = coder.raw(16) << 16
        offset |= coder.raw(16)
        self.offset = struct.unpack("<f", offset.to_bytes(4, "little"))[0]
        require(1 < self.factor <= 65_536, "invalid gain")
        require(abs(self.offset) <= self.factor, "invalid offset")
        self.limit = limit
        self.scale = (limit - method // 2 % 2) / limit
        self.any = Model()
        self.needed = [[Model() for _ in range(16)] for _ in range(13)]
        self.negative = Model()
        self.longer = [Model() for _ in range(24)]

    def undo(self, coder, numbers):
        any_corrections = self.any.read(coder)
        samples = []
        for number in numbers:
            value, fraction = self.amplify(number)
            if any_corrections:
                value += self.read_correction(coder, number, fraction)
            samples.append(clamp(value, -self.limit, self.limit - 1))
        return samples

    def amplify(self, number):
        if self.single:
            exact = f32(f32(number * f32(self.factor)) * f32(self.scale))
        else:
            exact = number * self.factor * self.scale
        exact += self.offset
        size = (abs(exact), abs(exact) + 0.5, exact)[self.rounding]
        value = math.floor(size)
        fraction = min(math.trunc((size - value) * 16), 15)
        return -value if self.rounding != 2 and exact < 0 else value, fraction

    def read_correction(self, coder, number, fraction):
        if not self.needed[abs(number).bit_length() // 2][fraction].read(coder):
            return 0
        negative = self.negative.read(coder)
        bits = 0
        while bits < 24 and self.longer[bits].read(coder):
            bits += 1
        size = 1 << bits | coder.raw(bits)
        return -size if negative else size


# Section 6


def decode_group(coder, changes, solvers, filters, limit, samples):
    """Decodes one or two channels that belong together."""
    count = len(changes)
    result = [[] for _ in range(count)]
    # Zeros in front stand for the samples before the start.
    channels = [[0] * 32 for _ in range(count)]
    states = [
        (FirstStage(solvers, count == 2, limit), Cascade(filters, count == 2), Residuals())
        for _ in range(count)
    ]
    for t in range(samples):
        for i, (first_stage, cascade, residuals) in enumerate(states):
            own = channels[i]
            # The first channel is one sample ahead when the second one is decoded.
            other = channels[1 - i] if count == 2 else None
            other_left_over = states[1 - i][1].left_over if count == 2 else None
            first = first_stage.predict(own, other)
            prediction = (int64(first + cascade.predict(other_left_over)) + 255) >> 8
            prediction = clamp(prediction, -limit, limit - 1)
            residual = residuals.read(coder)
            sample = clamp(wrap(prediction + residual, 32), -limit, limit - 1)
            own.append(sample)
            cascade.update(sample * 256 - first)
            first_stage.update(sample)
        if (t + 1) % 4096 == 0 or t + 1 == samples:
            for change, channel, samples_of_channel in zip(changes, channels, result):
                new = channel[32 + len(samples_of_channel) :]
                samples_of_channel += change.undo(coder, new)
    return result


class FirstStage:
    def __init__(self, solvers, has_other, limit):
        self.solvers = [Solver(*solver, has_other, limit) for solver in solvers]
        self.limit = limit
        self.prediction = 0

    def predict(self, own, other):
        predictions = [solver.predict(own, other) for solver in self.solvers]
        self.prediction = predictions[0] if len(predictions) == 1 else self.average()
        return self.prediction

    def average(self):
        total = weights = 0.0
        for solver in self.solvers:
            weight = 1 / (solver.square * solver.square)
            total += weight * float(solver.prediction)
            weights += weight
        return clamp(math.trunc(total / weights), -self.limit * 256, self.limit * 256)

    def update(self, sample):
        first_error = float(sample * 256 - self.prediction)
        for solver in self.solvers:
            error = float(sample * 256 - solver.prediction)
            solver.square += (error * error + 4096 - solver.square) * (1 / 64)
            solver.update(sample, first_error)


class Solver:
    def __init__(self, samples, block_length, memory, has_other, limit):
        self.samples = samples
        self.block_length = block_length
        self.memory = memory
        self.square = 65_536.0
        self.prediction = 0
        self.n = samples + samples // 2 if has_other else samples
        self.limit = limit
        self.c = [0] * self.n
        self.s = [[0.0] * self.n for _ in range(self.n)]
        self.t = [0.0] * self.n
        self.e = 0.0
        self.weights = 0.0
        self.errors = 0.0
        self.block = []
        self.count = 0

    def predict(self, own, other):
        self.z = own[-self.samples :]
        if other is not None:
            self.z += other[-(self.samples // 2) :]
        total = int64(sum(c * z for c, z in zip(self.c, self.z, strict=True)))
        self.prediction = clamp(total >> 16, -self.limit * 256, self.limit * 256)
        return self.prediction

    def update(self, y, first_error):
        self.block.append((self.z, y))
        self.errors += first_error * first_error
        self.count += 1
        if self.count in (16, 32, 64) or self.count % self.block_length == 0:
            self.add_block()
            solution = self.solve()
            if solution is not None:
                self.c = solution
            self.block = []
            self.errors = 0.0

    def add_block(self):
        kept = 1 - 2**-self.memory
        weight = 1 / math.sqrt(self.errors / len(self.block) + 65_536)
        self.weights = self.weights * kept + weight

        def age(x, products):
            x = x * kept + float(int64(sum(products))) * weight
            return 0.0 if abs(x) < 2**-63 else x

        columns = list(zip(*(z for z, _ in self.block), strict=True))
        targets = [y for _, y in self.block]
        for i in range(self.n):
            for j in range(i + 1):
                products = map(int.__mul__, columns[i], columns[j])
                self.s[i][j] = age(self.s[i][j], products)
            self.t[i] = age(self.t[i], map(int.__mul__, columns[i], targets))
        self.e = age(self.e, (y * y for y in targets))

    def solve(self):
        # Python's own floating-point numbers have 64 bits.
        n = self.n
        m = [list(row) for row in self.s]
        v = list(self.t)
        largest = max(self.e, *(m[i][i] for i in range(n)))
        extra = 512 * (self.weights * 2**-self.memory) + largest * 2**-20
        for i in range(n):
            m[i][i] += extra

        inverse = [0.0] * n
        for k in range(n):
            if m[k][k] <= 0:
                return None
            inverse[k] = 1 / math.sqrt(m[k][k])
            for i in range(k + 1, n):
                m[i][k] *= inverse[k]
            v[k] *= inverse[k]
            for i in range(k + 1, n):
                for j in range(k + 1, i + 1):
                    m[i][j] -= m[i][k] * m[j][k]
                v[i] -= v[k] * m[i][k]

        c = [0] * n
        for i in reversed(range(n)):
            x = v[i] * inverse[i]
            c[i] = clamp(math.trunc(x * 2**24), -(2**31), 2**31 - 1)
            for j in range(i):
                v[j] -= x * m[i][j]
        return c


class Cascade:
    def __init__(self, filters, has_other):
        self.filters = [
            Filter([taps, other_taps] if has_other and other_taps > 0 else [taps], rate)
            for taps, other_taps, rate in filters
        ]
        self.average = 1.0
        self.left_over = 0.0
        self.combined = 0.0

    def predict(self, other_left_over):
        self.combined = 0.0
        for f in self.filters:
            f.predict(other_left_over)
            self.combined = f32(self.combined + f32(f.p * f.m))
        return math.trunc(self.combined)

    def update(self, difference):
        actual = f32(difference)
        self.left_over = actual
        self.update_mix(f32(actual - self.combined))
        value = actual
        for f in self.filters:
            value = f.update(value)

    def update_mix(self, error):
        change = f32(f32(abs(error) - self.average) * (1 / 512))
        self.average = max(f32(self.average + change), 1.0)
        total = f32(self.average * self.average)
        for f in self.filters:
            total = f32(total + f32(f.p * f.p))
        change = f32(f32(error * (1 / 64)) / total)
        for f in self.filters:
            f.m = min(max(f32(f.m + f32(change * f.p)), 0.0), 2.0)


class Filter:
    def __init__(self, taps, rate):
        self.parts = [Part(count) for count in taps]
        self.extra = 65_536 * sum(taps)
        self.rate = rate / 65_536
        self.square = 4096.0
        self.step = 0.0
        self.p = 0.0
        self.m = 1.0

    def predict(self, other_left_over):
        y = self.parts[0].x
        if len(self.parts) == 2:
            self.parts[1].add(other_left_over)
            y = f32(y + self.parts[1].x)
        self.p = float(math.trunc(y)) if abs(y) <= 2**32 else 0.0

    def update(self, value):
        """Returns the error, which is the input of the next filter."""
        error = f32(value - self.p)
        old_step = self.step
        total = self.extra + self.parts[0].power
        if len(self.parts) == 2:
            total += self.parts[1].power
        limit = f32(4 * f32(math.sqrt(self.square)))
        change = f32(f32(f32(error * error) + 4096) - self.square)
        self.square = f32(self.square + f32(change * (1 / 512)))
        limited = min(max(error, -limit), limit)
        self.step = f32(f32(self.rate * limited) / f32(total))
        for part in self.parts:
            part.learn(old_step)
        self.parts[0].add(value)
        return error


class Part:
    def __init__(self, taps):
        self.taps = taps
        self.w = f32s([0.0] * taps)
        self.h = [0.0] * (taps + 1)
        self.power = 0.0
        self.x = 0.0

    def add(self, value):
        self.h = self.h[1:] + [value]
        self.power = max(self.power + (value * value - self.h[0] * self.h[0]), 0.0)
        self.x = f32(self.x + f32(self.w[-1] * value))

    def learn(self, step):
        changes = f32s(step * h for h in self.h[:-1])
        self.w = f32s(map(float.__add__, self.w, changes))
        products = f32s(map(float.__mul__, self.w, self.h[2:] + [0.0]))
        s = [0.0] * 16
        for i in range(0, self.taps, 16):
            s = f32s(map(float.__add__, s, products[i : i + 16]))
        for size in (8, 4, 2, 1):
            s = f32s(s[j] + s[j + size] for j in range(size))
        self.x = s[0]


def level_of(x):
    y = x + 16_384
    e = floor_log2(y)
    return max(4 * e + (y >> (e - 2)) % 4 - 64, 0)


class Residuals:
    def __init__(self):
        self.quotient_a = [Table(c // 8) for c in range(192)]
        self.quotient_b = [Table(c // 8) for c in range(192)]
        self.large_a = Table()
        self.large_b = Table()
        self.average = [0] * 4
        self.count = 0

    def read(self, coder):
        average = self.average
        split = level_of((average[2] * 5 + average[1] * 3) // 8) // 4

        def position(x, steps, offset, highest):
            distance = max(level_of(x) + 4 * offset - 4 * split, 0)
            return min(distance * steps // 4, highest)

        a = position(average[1], 4, 2, 23) * 8 + position(average[3], 2, 2, 7)
        b = position(average[2], 4, 2, 23) * 8 + position(average[0], 1, 3, 7)

        quotient = coder.symbol(self.quotient_a[a], 700, self.quotient_b[b], 700)
        if quotient == 15:
            more = coder.symbol(self.large_a, 30, self.large_b, 250)
            quotient += more
            if more == 15:
                quotient = 30 + coder.raw(coder.raw(5))

        number = ((quotient << split) + coder.raw(split)) % 2**32
        magnitude = number >> 1
        residual = magnitude if number % 2 == 0 else -1 - magnitude

        self.count += 1
        for i in range(4):
            s = min((2, 4, 6, 9)[i], floor_log2(self.count))
            average[i] += -(average[i] >> s) + ((magnitude * 65_536) >> s)
        return residual


# Section 7


OWN_SIZES = (
    572, 644, 597, 501, 407, 347, 275, 245, 237, 192, 187, 190, 163, 171, 144, 155,
    157, 131, 123, 119, 100, 102, 86, 78, 74, 65, 63, 57, 48, 53, 40, 20,
)
OTHER_SIZES = (
    134, 185, 238, 243, 218, 229, 241, 204, 166, 191, 187, 145, 111, 94, 81, 53,
)
# fmt: off
ENDS = (
    (32249, 32746, 32755, 32756, 32757, 32758, 32759, 32760, 32761, 32762, 32763, 32764, 32765, 32766, 32767, 32768),
    (17734, 18065, 18070, 18154, 18155, 18212, 18213, 18214, 18272, 18330, 18331, 18332, 18390, 18447, 18505, 32768),
    (32249, 32746, 32755, 32756, 32757, 32758, 32759, 32760, 32761, 32762, 32763, 32764, 32765, 32766, 32767, 32768),
    (31286, 32688, 32752, 32756, 32757, 32758, 32759, 32760, 32761, 32762, 32763, 32764, 32765, 32766, 32767, 32768),
    (31286, 32688, 32752, 32756, 32757, 32758, 32759, 32760, 32761, 32762, 32763, 32764, 32765, 32766, 32767, 32768),
    (31286, 32688, 32752, 32756, 32757, 32758, 32759, 32760, 32761, 32762, 32763, 32764, 32765, 32766, 32767, 32768),
    (30380, 32582, 32743, 32755, 32757, 32758, 32759, 32760, 32761, 32762, 32763, 32764, 32765, 32766, 32767, 32768),
    (30380, 32582, 32743, 32755, 32757, 32758, 32759, 32760, 32761, 32762, 32763, 32764, 32765, 32766, 32767, 32768),
    (30380, 32582, 32743, 32755, 32757, 32758, 32759, 32760, 32761, 32762, 32763, 32764, 32765, 32766, 32767, 32768),
    (29524, 32436, 32724, 32753, 32757, 32758, 32759, 32760, 32761, 32762, 32763, 32764, 32765, 32766, 32767, 32768),
    (29524, 32436, 32724, 32753, 32757, 32758, 32759, 32760, 32761, 32762, 32763, 32764, 32765, 32766, 32767, 32768),
    (29524, 32436, 32724, 32753, 32757, 32758, 32759, 32760, 32761, 32762, 32763, 32764, 32765, 32766, 32767, 32768),
    (28327, 32156, 32674, 32745, 32756, 32758, 32759, 32760, 32761, 32762, 32763, 32764, 32765, 32766, 32767, 32768),
    (28238, 32055, 32572, 32745, 32756, 32758, 32759, 32760, 32761, 32762, 32763, 32764, 32765, 32766, 32767, 32768),
    (28327, 32156, 32674, 32745, 32756, 32758, 32759, 32760, 32761, 32762, 32763, 32764, 32765, 32766, 32767, 32768),
    (26874, 31699, 32566, 32722, 32751, 32757, 32759, 32760, 32761, 32762, 32763, 32764, 32765, 32766, 32767, 32768),
    (26790, 31702, 32566, 32722, 32751, 32757, 32759, 32760, 32761, 32762, 32763, 32764, 32765, 32766, 32767, 32768),
    (26874, 31699, 32566, 32722, 32751, 32757, 32759, 32760, 32761, 32762, 32763, 32764, 32765, 32766, 32767, 32768),
    (25564, 31176, 32409, 32680, 32740, 32754, 32758, 32760, 32761, 32762, 32763, 32764, 32765, 32766, 32767, 32768),
    (25483, 31181, 32410, 32680, 32740, 32754, 32758, 32760, 32761, 32762, 32763, 32764, 32765, 32766, 32767, 32768),
    (25564, 31176, 32409, 32680, 32740, 32754, 32758, 32760, 32761, 32762, 32763, 32764, 32765, 32766, 32767, 32768),
    (24375, 30611, 32207, 32616, 32721, 32749, 32757, 32759, 32761, 32762, 32763, 32764, 32765, 32766, 32767, 32768),
    (24375, 30611, 32207, 32616, 32721, 32749, 32757, 32759, 32761, 32762, 32763, 32764, 32765, 32766, 32767, 32768),
    (24375, 30611, 32207, 32616, 32721, 32749, 32757, 32759, 32761, 32762, 32763, 32764, 32765, 32766, 32767, 32768),
    (22785, 29720, 31832, 32475, 32671, 32732, 32751, 32758, 32760, 32762, 32763, 32764, 32765, 32766, 32767, 32768),
    (22642, 29637, 31735, 32477, 32672, 32732, 32751, 32758, 32760, 32762, 32763, 32764, 32765, 32766, 32767, 32768),
    (22785, 29720, 31832, 32475, 32671, 32732, 32751, 32758, 32760, 32762, 32763, 32764, 32765, 32766, 32767, 32768),
    (20962, 28509, 31227, 32206, 32559, 32687, 32733, 32751, 32758, 32761, 32763, 32764, 32765, 32766, 32767, 32768),
    (20831, 28433, 31134, 32209, 32560, 32687, 32733, 32751, 32758, 32761, 32763, 32764, 32765, 32766, 32767, 32768),
    (20962, 28509, 31227, 32206, 32559, 32687, 32733, 32751, 32758, 32761, 32763, 32764, 32765, 32766, 32767, 32768),
    (19410, 27318, 30540, 31854, 32389, 32608, 32698, 32735, 32751, 32758, 32761, 32763, 32765, 32766, 32767, 32768),
    (19349, 27232, 30444, 31857, 32391, 32609, 32698, 32735, 32751, 32758, 32761, 32763, 32765, 32766, 32767, 32768),
    (19410, 27318, 30540, 31854, 32389, 32608, 32698, 32735, 32751, 32758, 32761, 32763, 32765, 32766, 32767, 32768),
    (18071, 26172, 29805, 31433, 32164, 32492, 32640, 32707, 32737, 32751, 32758, 32762, 32764, 32766, 32767, 32768),
    (17958, 26111, 29721, 31442, 32168, 32494, 32641, 32707, 32737, 32751, 32758, 32762, 32764, 32766, 32767, 32768),
    (18071, 26172, 29805, 31433, 32164, 32492, 32640, 32707, 32737, 32751, 32758, 32762, 32764, 32766, 32767, 32768),
    (15596, 23716, 27731, 30198, 31386, 32118, 32531, 32646, 32704, 32734, 32749, 32757, 32761, 32764, 32766, 32768),
    (16274, 24515, 28584, 30619, 31637, 32147, 32402, 32530, 32595, 32730, 32747, 32756, 32761, 32764, 32766, 32768),
    (16377, 24566, 28661, 30709, 31734, 32246, 32503, 32632, 32697, 32730, 32747, 32756, 32761, 32764, 32766, 32768),
    (9751, 17810, 22642, 27021, 29095, 30690, 31527, 32110, 32254, 32548, 32654, 32752, 32758, 32762, 32765, 32768),
    (12731, 20860, 25532, 28523, 30295, 31491, 31918, 32439, 32546, 32689, 32722, 32741, 32752, 32759, 32763, 32768),
    (14557, 22645, 27139, 29636, 31024, 31795, 32224, 32463, 32596, 32670, 32712, 32736, 32749, 32757, 32762, 32768),
    (7560, 14821, 19996, 24449, 27283, 29620, 30882, 31952, 32256, 32519, 32560, 32697, 32702, 32762, 32765, 32768),
    (8468, 15271, 20616, 25050, 27554, 29906, 30971, 31989, 32315, 32603, 32639, 32670, 32696, 32761, 32764, 32768),
    (13102, 20963, 25681, 28511, 30210, 31230, 31842, 32210, 32431, 32564, 32644, 32693, 32722, 32740, 32752, 32768),
    (6867, 13398, 18371, 23144, 25912, 28845, 30032, 31439, 31940, 32467, 32598, 32697, 32739, 32752, 32764, 32768),
    (7031, 13931, 19121, 23997, 26870, 29500, 30631, 31808, 32175, 32572, 32660, 32721, 32740, 32753, 32760, 32768),
    (11892, 19332, 24168, 27383, 29301, 30522, 31299, 31896, 32211, 32412, 32540, 32622, 32675, 32709, 32730, 32768),
    (9034, 16810, 22734, 26823, 29414, 30972, 31840, 32316, 32543, 32655, 32708, 32735, 32747, 32754, 32758, 32768),
    (9206, 17243, 23414, 27589, 30106, 31482, 32172, 32499, 32644, 32709, 32736, 32749, 32755, 32759, 32762, 32768),
    (8098, 15334, 21162, 25342, 28143, 29864, 30906, 31539, 31910, 32150, 32303, 32415, 32489, 32542, 32580, 32768),
    (7465, 14200, 19770, 24051, 27159, 29289, 30689, 31557, 32078, 32390, 32558, 32649, 32702, 32729, 32743, 32768),
    (7578, 14511, 20296, 24735, 27878, 29944, 31203, 31935, 32332, 32542, 32650, 32704, 32731, 32746, 32754, 32768),
    (6706, 12872, 18027, 22354, 25627, 27999, 29579, 30557, 31220, 31659, 31940, 32151, 32278, 32378, 32452, 32768),
    (6385, 12291, 17465, 21682, 24973, 27476, 29226, 30471, 31306, 31864, 32218, 32435, 32564, 32646, 32692, 32768),
    (6458, 12498, 17811, 22193, 25603, 28104, 29840, 30992, 31719, 32163, 32422, 32572, 32656, 32703, 32729, 32768),
    (5631, 10989, 15676, 19707, 23095, 25706, 27600, 28991, 29988, 30665, 31176, 31563, 31831, 32017, 32166, 32768),
    (5530, 10771, 15502, 19568, 22876, 25534, 27563, 29119, 30254, 31056, 31627, 32013, 32280, 32451, 32561, 32768),
    (5592, 10925, 15767, 19968, 23420, 26156, 28230, 29741, 30792, 31507, 31977, 32280, 32470, 32588, 32657, 32768),
    (4904, 9559, 13906, 17722, 20981, 23703, 25872, 27540, 28789, 29741, 30431, 30965, 31358, 31664, 31874, 32768),
)
# fmt: on


class AnsDecoder:
    """One run. The input is shared by all runs of a frame."""

    def __init__(self, reader, lanes):
        self.reader = reader
        self.lane = 0
        self.states = []
        for _ in range(lanes):
            high = reader.number(4)
            self.states.append(high << 32 | reader.number(4))

    def set_state(self, state):
        if state < 2**32:
            state = state << 32 | self.reader.number(4)
        assert state < 2**64, "SPEC.md is wrong about the size of the state"
        self.states[self.lane] = state

    def interval(self, bits, start, size):
        state = self.states[self.lane]
        self.set_state((state >> bits) * size + state % 2**bits - start)

    def bit(self, one):
        bit = 1 if self.states[self.lane] % 2**16 < one else 0
        self.interval(16, *((0, one) if bit else (one, 2**16 - one)))
        return bit

    def raw(self, count):
        assert count <= 31, "SPEC.md is wrong about the number of raw bits"
        state = self.states[self.lane]
        self.set_state(state >> count)
        return state % 2**count

    def symbol(self, end):
        value = self.states[self.lane] % 2**15
        symbol = next(i for i in range(16) if value < end[i])
        start = end[symbol - 1] if symbol > 0 else 0
        self.interval(15, start, end[symbol] - start)
        return symbol

    def finish(self):
        require(all(state == 2**32 for state in self.states), "a run ends in the wrong state")


def decode_stored(reader, channel_count, limit, samples):
    kinds = read_kinds(reader, channel_count)
    changes = [Unchanged()] * channel_count
    if any(kind in (1, 2) for kind in kinds):
        coder = AnsDecoder(reader, 1)
        changes = [read_change(coder, kind, limit, samples) for kind in kinds]
        coder.finish()
    result = [[] for _ in range(channel_count)]
    for pair in channel_pairs(kinds):
        count = len(pair)
        channels = [[0] * 32 for _ in range(count)]
        averages = [Averages() for _ in range(count)]
        for start in range(0, samples, 16_384):
            coder = AnsDecoder(reader, count)
            length = min(samples - start, 16_384)
            for block in read_blocks(coder, 16_384, length):
                decode_block(coder, channels, averages, limit, block)
            for lane, (i, channel) in enumerate(zip(pair, channels)):
                coder.lane = lane
                result[i] += changes[i].undo(coder, channel[32 + start :])
            coder.finish()
    require(reader.at == len(reader.data), "there is data after the last run")
    return copy_channels(kinds, result)


def read_blocks(coder, size, left):
    half = size // 2
    if size > 1024:
        if left <= half:
            return read_blocks(coder, half, left)
        if coder.raw(1) == 1:
            return read_blocks(coder, half, half) + read_blocks(coder, half, left - half)
    return [min(size, left)]


def decode_block(coder, channels, averages, limit, length):
    pair = len(channels) == 2
    predictions = []
    for i in range(len(channels)):
        coder.lane = i
        predictions.append(read_coefficients(coder, pair))
    for _ in range(length):
        for i, (shift, own_weights, other_weights) in enumerate(predictions):
            coder.lane = i
            own = channels[i]
            total = sum(map(int.__mul__, own_weights, reversed(own[-32:])))
            if pair:
                # The first channel is one sample ahead when the second one is decoded.
                total += sum(map(int.__mul__, other_weights, reversed(channels[1 - i][-16:])))
            total = int64(total + (1 << shift) - 1)
            if limit > 32_768:
                prediction = clamp(total >> shift, -(2**23), 2**23)
            else:
                prediction = wrap(total, 32) >> shift
            left_over = averages[i].read(coder)
            own.append(clamp(wrap(prediction + left_over, 32), -limit, limit - 1))


def read_coefficients(coder, pair):
    """Returns the shift, and the coefficients for both channels with the newest sample first."""
    shift = coder.raw(4)
    count = coder.raw(6)
    require(count <= (48 if pair else 32), "too many coefficients")
    own, other = [0] * 32, [0] * 16
    ratio = 256
    for i in reversed(range(count)):
        if not pair:
            weights, sizes, back = own, OWN_SIZES, i
        elif i % 3 == 1:
            weights, sizes, back = other, OTHER_SIZES, i // 3
        else:
            weights, sizes, back = own, OWN_SIZES, i - (i + 2) // 3
        expected = (sizes[back] * ratio) << shift
        weights[back] = read_number(coder, expected, expected)
        seen = (abs(weights[back]) << 16) // (sizes[back] << shift)
        ratio = max(ratio - ratio // 8 + min(seen, 2560) // 8, 32)
    return shift, own, other


def read_number(coder, fast, slow):
    scaled = (fast * 3 + slow * 5) // 8 + 4096
    e = floor_log2(scaled)
    split = max(e - 16, 0)
    level = (e - split - 12) * 4 + (scaled >> (e - 2)) % 4
    trend = (4 * (fast + 4096) >= 3 * (slow + 4096)) + (2 * (fast + 4096) >= 3 * (slow + 4096))
    quotient = coder.symbol(ENDS[level * 3 + trend])
    if quotient == 15:
        quotient += coder.raw(coder.raw(5))
    number = ((quotient << split) + coder.raw(split)) % 2**32
    return number >> 1 if number % 2 == 0 else -1 - (number >> 1)


class Averages:
    def __init__(self):
        self.fast = self.slow = self.count = 0

    def read(self, coder):
        value = read_number(coder, self.fast, self.slow)
        magnitude = (value if value >= 0 else -1 - value) << 16
        self.count += 1
        s = min(floor_log2(self.count), 3)
        self.fast += -(self.fast >> s) + (magnitude >> s)
        s = min(floor_log2(self.count), 6)
        self.slow += -(self.slow >> s) + (magnitude >> s)
        return value


# Section 9


def restore(block, header, audio):
    reader = Reader(block)
    require(reader.number(1) == 1, "unknown type of original file")
    size = reader.number(1)
    require(header.sample_bytes <= size <= 4, "invalid size of the original samples")
    expected = reader.take(32)
    before, after = reader.number(4), reader.number(4)
    storage = reader.number(1)
    if storage == 0:
        parts = reader.take(before + after)
    else:
        require(storage == 1 and before + after <= 1_048_576, "invalid original file")
        parts = decompress(block[43:], before + after)

    file = bytearray(parts[:before])
    for i in range(0, len(audio), header.sample_bytes):
        sample = int.from_bytes(audio[i : i + header.sample_bytes], "little", signed=True)
        sample <<= 8 * size - header.bits
        if size == 1:
            file.append(sample + 128)
        else:
            file += sample.to_bytes(size, "little", signed=True)
    file += parts[before:]
    require(blake3(bytes(file)) == expected, "the restored file is wrong")
    return bytes(file)


def decompress(data, count):
    coder = RangeDecoder(data)
    models = {}
    previous = 0
    result = bytearray()
    for _ in range(count):
        node = 1
        for _ in range(8):
            model = models.setdefault(previous * 256 + node, Model())
            node = node * 2 + model.read(coder)
        previous = node - 256
        result.append(previous)
    coder.finish()
    return bytes(result)


# BLAKE3, after https://github.com/BLAKE3-team/BLAKE3-specs

BLAKE3_START = (
    0x6A09E667, 0xBB67AE85, 0x3C6EF372, 0xA54FF53A, 0x510E527F, 0x9B05688C, 0x1F83D9AB, 0x5BE0CD19,
)  # fmt: skip
BLAKE3_ORDER = (2, 6, 3, 10, 7, 0, 4, 13, 1, 11, 12, 5, 9, 14, 15, 8)
CHUNK_START, CHUNK_END, PARENT, ROOT = 1, 2, 4, 8


def blake3_compress(chain, block, counter, flags):
    m = [unsigned(block.ljust(64, b"\0")[i : i + 4]) for i in range(0, 64, 4)]
    v = [*chain, *BLAKE3_START[:4], counter % 2**32, counter >> 32, len(block), flags]

    def mix(a, b, c, d, x, y):
        for word, first, second in ((x, 16, 12), (y, 8, 7)):
            v[a] = (v[a] + v[b] + word) % 2**32
            v[d] ^= v[a]
            v[d] = (v[d] >> first | v[d] << (32 - first)) % 2**32
            v[c] = (v[c] + v[d]) % 2**32
            v[b] ^= v[c]
            v[b] = (v[b] >> second | v[b] << (32 - second)) % 2**32

    for _ in range(7):
        for i in range(4):
            mix(i, 4 + i, 8 + i, 12 + i, m[2 * i], m[2 * i + 1])
        for i in range(4):
            mix(i, 4 + (i + 1) % 4, 8 + (i + 2) % 4, 12 + (i + 3) % 4, m[8 + 2 * i], m[9 + 2 * i])
        m = [m[i] for i in BLAKE3_ORDER]
    return [v[i] ^ v[i + 8] for i in range(8)]


def blake3(data):
    def tree(start, end, root):
        """The chaining value of the chunks in data[start:end]."""
        size = end - start
        if size <= 1024:
            chain = BLAKE3_START
            blocks = range(start, max(end, start + 1), 64)
            for at in blocks:
                flags = (CHUNK_START if at == start else 0) | (
                    CHUNK_END | root if at == blocks[-1] else 0
                )
                chain = blake3_compress(chain, data[at : min(at + 64, end)], start // 1024, flags)
            return chain
        left = 1024 << floor_log2((size - 1) // 1024)
        children = tree(start, start + left, 0) + tree(start + left, end, 0)
        block = b"".join(word.to_bytes(4, "little") for word in children)
        return blake3_compress(BLAKE3_START, block, 0, PARENT | root)

    return b"".join(word.to_bytes(4, "little") for word in tree(0, len(data), ROOT))


def main():
    if len(sys.argv) not in (2, 3):
        sys.exit(__doc__)
    with open(sys.argv[1], "rb") as file:
        data = file.read()
    try:
        header, audio, original = decode_file(data)
    except Invalid as error:
        sys.exit(f"{sys.argv[1]}: {error}")
    samples = len(audio) // header.sample_bytes // header.channels
    print(
        f"{sys.argv[1]}: ok, {samples} samples, {header.channels} channels, "
        f"{header.bits} bits, {header.sample_rate} Hz"
        + ("" if original is None else f", original file of {len(original)} bytes restored")
    )
    if len(sys.argv) == 3:
        with open(sys.argv[2], "wb") as file:
            file.write(audio if original is None else original)


if __name__ == "__main__":
    main()
