#!/usr/bin/env python3
"""A decoder that follows SPEC.md literally, to check that the document is complete.

It is thousands of times slower than the real one, and stops at the first sign of damage. It needs
only Python 3.10 or later.

Usage: crab_decode.py input.crab [output]

The output is the original file, if the input has what is needed to restore it. Otherwise it has the
samples in the form that the hash covers: interleaved, signed, little-endian.
"""

import math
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
        require(data[:4] == b"CRAB", "not a CRAB file")
        require(data[4] == 2, "unknown format version")
        fields = Reader(data).checked(24)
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
        fields = reader.checked(13)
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
    reader.take(24)
    original = read_original_file_block(reader)

    audio = bytearray()
    total = 0
    frame_sizes = []
    while reader.data[reader.at : reader.at + 4] == b"\xcb\xa7\x5dF":
        fields = reader.checked(24)
        fields.take(4)
        require(fields.number(4) == len(frame_sizes), "a frame is missing")
        samples, size, checksum = fields.number(4), fields.number(4), fields.number(4)
        require(1 <= samples <= header.frame_length, "invalid number of samples")
        require(total % header.frame_length == 0, "a frame is too short")
        largest = 1 + header.channels * max(3, samples * header.sample_bytes)
        require(size <= largest, "a frame is too large")
        payload = reader.take(size)
        require(zlib.crc32(payload) == checksum, "a frame is damaged")
        channels = decode_payload(payload, header, samples)
        for moment in zip(*channels, strict=True):
            for sample in moment:
                audio += sample.to_bytes(header.sample_bytes, "little", signed=True)
        total += samples
        frame_sizes.append(24 + size)

    start = reader.at
    count = unsigned(data[start + 68 : start + 72])
    footer = reader.checked(76 + 4 * count)
    require(footer.take(4) == b"\xcb\xa7\x5dE", "the footer is missing")
    require(footer.take(24) == data[:24], "the copy of the file header differs")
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
        return [[plain(size) for _ in range(samples)] for _ in range(header.channels)]
    if kind == 2:
        return [[plain(3)] * samples for _ in range(header.channels)]
    require(kind == 1, "unknown frame type")

    unused = reader.number(1)
    require(unused < header.bits, "too many unused bits")
    filters = []
    filter_count = reader.number(1)
    require(filter_count <= 8, "too many filters")
    for _ in range(filter_count):
        taps, rate = reader.number(2), reader.number(2)
        require(taps >= 16 and taps % 16 == 0, "invalid number of taps")
        filters.append((taps, rate))
    require(sum(taps for taps, _ in filters) <= 4096, "too many taps")
    flags = [reader.number(1) for _ in range(header.channels)]
    require(all(flag <= 1 for flag in flags), "unknown kind of channel")

    limit = 1 << (header.bits - unused - 1)
    coder = RangeDecoder(payload[reader.at :])
    used = [read_used_values(coder, limit, samples) if flag else None for flag in flags]
    result = []
    for i in range(0, header.channels, 2):
        channels = min(header.channels - i, 2)
        result += decode_group(coder, channels, filters, limit, samples)
    for i, values in enumerate(used):
        if values is not None:
            negative = sum(value < 0 for value in values)
            last = len(values) - 1
            result[i] = [values[clamp(x + negative, 0, last)] for x in result[i]]
    return [[sample << unused for sample in channel] for channel in result]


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
    def __init__(self):
        self.numbers = f32s(2048 * (i + 1) for i in range(16))
        self.n = 0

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


def read_used_values(coder, limit, samples):
    first = coder.raw(24) - limit
    last = coder.raw(24) - limit
    require(first <= last < limit and last - first < samples, "invalid range of used values")
    models = [Model() for _ in range(4096)]
    history = 0
    values = []
    for value in range(first, last + 1):
        used = models[history].read(coder)
        history = (history * 2 + used) % 4096
        if used:
            values.append(value)
    require(values, "no value is used")
    return values


# Section 6


def decode_group(coder, count, filters, limit, samples):
    """Decodes one or two channels that belong together."""
    # Zeros in front stand for the samples before the start.
    channels = [[0] * 16 for _ in range(count)]
    states = [
        (LeastSquares(count == 2, limit), Cascade(filters), Residuals())
        for _ in range(count)
    ]
    for _ in range(samples):
        for i, (least_squares, cascade, residuals) in enumerate(states):
            own = channels[i]
            inputs = own[-16:]
            if count == 2:
                # The first channel is one sample ahead when the second one is decoded.
                inputs += channels[1 - i][-8:]
            first = least_squares.predict(inputs)
            prediction = (int64(first + cascade.predict()) + 255) >> 8
            prediction = clamp(prediction, -limit, limit - 1)
            residual = residuals.read(coder)
            sample = clamp(wrap(prediction + residual, 32), -limit, limit - 1)
            own.append(sample)
            cascade.update(sample * 256 - first)
            least_squares.update(inputs, sample)
    return [channel[16:] for channel in channels]


class LeastSquares:
    def __init__(self, has_other, limit):
        self.n = 24 if has_other else 16
        self.limit = limit
        self.c = [0] * self.n
        self.s = [[0] * self.n for _ in range(self.n)]
        self.t = [0] * self.n
        self.e = 0
        self.block = []
        self.count = 0

    def predict(self, z):
        total = int64(sum(c * z for c, z in zip(self.c, z, strict=True)))
        return clamp(total >> 16, -self.limit * 256, self.limit * 256)

    def update(self, z, y):
        self.block.append((z, y))
        self.count += 1
        if self.count in (16, 32, 64) or self.count % 128 == 0:
            self.add_block()
            solution = self.solve()
            if solution is not None:
                self.c = solution
            self.block = []

    def add_block(self):
        def age(x, products):
            return int64(x - (x >> 3) + sum(products))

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
        m = [[float(x) for x in row] for row in self.s]
        v = [float(x) for x in self.t]
        largest = max(float(self.e), *(m[i][i] for i in range(n)))
        extra = 512 + largest * 2**-20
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
    def __init__(self, filters):
        self.filters = [Filter(taps, rate) for taps, rate in filters]
        self.average = 1.0
        self.combined = 0.0

    def predict(self):
        self.combined = 0.0
        for f in self.filters:
            self.combined = f32(self.combined + f32(f.p * f.m))
        return math.trunc(self.combined)

    def update(self, difference):
        actual = f32(difference)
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
        change = f32(f32(error * (1 / 256)) / total)
        for f in self.filters:
            f.m = min(max(f32(f.m + f32(change * f.p)), 0.0), 2.0)


class Filter:
    def __init__(self, taps, rate):
        self.taps = taps
        self.rate = rate / 65_536
        self.w = f32s([0.0] * taps)
        self.h = [0.0] * (taps + 1)
        self.power = 0.0
        self.step = 0.0
        self.p = 0.0
        self.m = 1.0

    def update(self, value):
        """Returns the error, which is the input of the next filter."""
        error = f32(value - self.p)
        old_step = self.step
        divisor = f32(self.power + 65_536 * self.taps)
        self.step = f32(f32(self.rate * error) / divisor)

        changes = f32s(old_step * h for h in self.h[:-1])
        self.w = f32s(map(float.__add__, self.w, changes))

        self.power = max(self.power + (value * value - self.h[1] * self.h[1]), 0.0)
        self.h = self.h[1:] + [value]

        products = f32s(map(float.__mul__, self.w, self.h[1:]))
        products[-1] = 0.0
        s = [0.0] * 16
        for i in range(0, self.taps, 16):
            s = f32s(map(float.__add__, s, products[i : i + 16]))
        for size in (8, 4, 2, 1):
            s = f32s(s[j] + s[j + size] for j in range(size))
        x = f32(s[0] + f32(self.w[-1] * value))
        self.p = float(math.trunc(x)) if abs(x) <= 2**32 else 0.0
        return error


def level_of(x):
    y = x + 16_384
    e = floor_log2(y)
    return max(4 * e + (y >> (e - 2)) % 4 - 64, 0)


class Residuals:
    def __init__(self):
        self.quotient_a = [Table() for _ in range(192)]
        self.quotient_b = [Table() for _ in range(192)]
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


# Section 8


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
        require(storage == 1 and before + after <= 67_108_864, "invalid original file")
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
