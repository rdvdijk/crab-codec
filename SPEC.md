# The CRAB format

**CRAB: Completely Reversible Audio Bitstream** stores integer audio without loss. This document describes everything that is needed to write a decoder. Files use the extension `.crab`.

**Status:** version 8 of an experimental format, which can change at any time. No release of CRAB is planned, so no version is final. Versions 1 to 7 were used earlier in development. A decoder for one of them cannot read the others. Section 2.6 has the rules for later versions.

[tools/reference-decoder/crab_decode.py](tools/reference-decoder/crab_decode.py) is a slow decoder that follows this document step by step. The files in [testdata/reference](testdata/reference) are for testing other decoders.

## 1. Conventions

- Sizes are in bytes of 8 bits. Integers in the file are little-endian. `u8`, `u16`, `u32` and `u64` are unsigned.
- Ranges such as `0..n` include the start and leave out the end.
- Unless stated otherwise, **numbers are integers** and results are exact. Signed integers of 64 bits are large enough, except for the unsigned states of the decoders in sections 4 and 7.1.
- **Floating-point numbers** are used only in sections 4.4, 5.2 and 6.1 to 6.4, as described in section 1.1.
- `a >> n` divides by 2^n and rounds down, also for negative numbers. `a << n` multiplies by 2^n.
- `a / b` rounds towards zero.
- `min`, `max` and `abs` have their usual meaning. `clamp(x, low, high)` is `max(low, min(x, high))`.
- `floor_log2(x)` is the position of the highest 1 bit of `x`, so `floor_log2(1)` is 0.
- `wrap32(x)` keeps the lowest 32 bits of `x` and reads them as a signed two's complement number.
- **Checksums** are CRC-32 as in gzip and PNG: polynomial 0x04C11DB7, reflected, with initial value and final XOR 0xFFFFFFFF. The checksum of the ASCII text `123456789` is 0xCBF43926.

### 1.1 Floating-point numbers

`f32` and `f64` are the 32-bit and 64-bit binary formats of IEEE 754. Every decoder must get exactly the same results, so each operation has to be done as written:

- The operations are `+`, `-`, `*`, `/` and `sqrt`. Each one rounds its result to the nearest number of its format, and to the one with an even last bit if two are equally near.
- **The order of operations matters.** `a + b + c` means `(a + b) + c`, and `a * b / c` means `(a * b) / c`. A sum over a list starts with 0 and adds the elements in order.
- An operation must not be combined with the next one. In particular, fused multiply-add gives other results. Compilers must not be allowed to reorder or combine operations, as with `-ffast-math`.
- An operation on two `f32` numbers gives an `f32`. `f32(x)` and `f64(x)` convert a number, and round like the operations.
- `trunc(x)` removes the fraction. `abs`, `min` and `max` are exact.

Some programs make the processor replace numbers that are too small for the normal range by 0. The calculations are designed so that this does not change the decoded audio.

## 2. Structure of a file

```text
summary | file header | metadata blocks | end of metadata | frames | footer
```

There are no gaps between the parts. Data after the footer is not part of the file and is ignored.

A **sample** is one number for one channel. "Samples per channel" counts moments in time.

### 2.1 Summary and file header

The first 128 bytes are the **summary**: a line of ASCII text for people, who can read it with `head -n 1` for example. It starts with `CRAB` and a space, and ends with spaces and one newline (byte 0x0A). In between, only the characters 0x20 to 0x7E are allowed. Programs can recognize a file by its first 5 bytes.

The rest of the text has no fixed form, and nothing in it is needed to decode the file. Decoders ignore it, also if it is wrong or damaged. Section 8 describes what the current encoder writes.

The **file header** comes directly after it, 128 bytes from the start of the file. The offsets here count from the start of the header:

| Offset | Type | Contents |
| ---: | --- | --- |
| 0 | 4 bytes | `CRAB` in ASCII |
| 4 | `u8` | Format version: 8. Development versions used 0 to 7 |
| 5 | `u8` | Sample type: 0 for signed integers. Other values are reserved |
| 6 | `u8` | Bits per sample, 8 to 24 |
| 7 | `u8` | Channels, 1 to 8 |
| 8 | `u32` | Sample rate in Hz, 1 to 768,000 |
| 12 | `u32` | Channel mask: the speakers of the channels, as in `dwChannelMask` of a WAV file. 0 if unknown |
| 16 | `u32` | Frame length: samples per channel in each frame, 1 to 4,194,304 |
| 20 | `u32` | Checksum of bytes 0 to 19 |

A decoder checks the first 4 bytes of the header, then the version, then the checksum, because other versions may have a different layout. It refuses files with an unknown version, a reserved sample type or a value out of range.

The channel mask is information only. It does not have to match the number of channels.

### 2.2 Metadata blocks

Any number of blocks can follow. Each has this header, followed by its data:

| Offset | Type | Contents |
| ---: | --- | --- |
| 0 | 4 bytes | Marker: CB A7 5D 4D (hexadecimal) |
| 4 | `u8` | Kind |
| 5 | `u32` | Size of the data |
| 9 | `u32` | Checksum of the data |
| 13 | `u32` | Checksum of bytes 0 to 12 |

Kind 0 ends the metadata. Its size and data checksum are 0. The first frame, or the footer if there is no audio, comes directly after it.

| Kind | Contents |
| ---: | --- |
| 1 | Tags: the data of a FLAC `VORBIS_COMMENT` block, without the 4-byte header that FLAC puts before it. At most one block |
| 2 | Picture: the data of a FLAC `PICTURE` block, likewise |
| 3 | Cue sheet: the data of a FLAC `CUESHEET` block, likewise |
| 4 | Original file: what is needed to restore the file that was encoded (section 9). At most one block |
| 5 | Padding: room for later changes. The contents are ignored |

FLAC's blocks are described in [RFC 9639](https://www.rfc-editor.org/rfc/rfc9639), sections 8.6 to 8.8. Integers inside them have the byte order that FLAC uses. If a kind that may occur once occurs more often, the first block counts.

All other kinds are reserved for later additions to this document. Decoders skip kinds that they do not know. Block 4 should come first. A program can then change the tags in the file itself without touching that block, so an interruption cannot damage it. New kinds do not change the format version, because they do not affect the audio. A program that changes metadata keeps the blocks that it does not know.

### 2.3 Frames

Each frame has this header, followed by its payload (section 3):

| Offset | Type | Contents |
| ---: | --- | --- |
| 0 | 4 bytes | Marker: CB A7 5D 46 (hexadecimal) |
| 4 | `u32` | Frame number, counting from 0 |
| 8 | `u32` | Samples per channel in this frame, from 1 to the frame length |
| 12 | `u32` | Size of the payload |
| 16 | `u32` | Checksum of the payload |
| 20 | `u32` | Checksum of the audio in this frame |
| 24 | `u32` | Checksum of bytes 0 to 23 |

- The frame with number `n` starts at sample `n * frame length` of each channel.
- Every frame except the last one has exactly the frame length.
- The payload is at most `1 + channels * max(3, samples * sample bytes)` bytes. `sample bytes` is the number of bits per sample divided by 8, rounded up. A frame header that claims more is invalid.
- **The checksum of the audio** covers the decoded samples, in the same form as the hash in section 2.4. It finds decoders that calculate differently, also when only a part of a file is decoded.
- Frames do not depend on each other, so they can be decoded in any order and at the same time.

### 2.4 Footer

| Offset | Type | Contents |
| ---: | --- | --- |
| 0 | 4 bytes | Marker: CB A7 5D 45 (hexadecimal) |
| 4 | 24 bytes | Copy of the file header |
| 28 | `u64` | Samples per channel in the whole file |
| 36 | 32 bytes | BLAKE3 hash of the audio |
| 68 | `u32` | Number of frames, `n` |
| 72 | `n` × `u32` | Size of each frame, including its header |
| 72 + 4n | `u32` | Checksum of all bytes before this one |
| 76 + 4n | `u32` | Size of the footer: 84 + 4n |
| 80 + 4n | 4 bytes | `BARC` in ASCII |

- The number of frames is the number of samples per channel divided by the frame length, rounded up. It is at most 536,870,912.
- **The hash** covers all samples in order of time, and for each moment in order of channel. Each sample is a signed little-endian integer of `sample bytes` bytes, also at 8 bits.
- **Seeking:** the last 8 bytes of the file give the start of the footer. If they do not, because of data after the footer or damage, search for the footer from the start of the file. The frame sizes then give the start of each frame, counted back from the footer.

### 2.5 Damaged files

A decoder must report damage. It should still decode the frames that are intact:

- **Frame with a wrong checksum of its header or payload:** its samples are missing. Search for the next marker, starting one byte after the last one, and accept only a frame or footer whose checksums are right.
- **Frame with invalid contents or a wrong checksum of the audio,** while its other checksums are right: its samples are missing. Continue directly after it.
- **Missing audio:** compare the position of each frame with the end of the previous one, and the footer's number of samples with the end of the last one.
- **Frame that starts before the end of the previous one:** ignore the part that was already decoded.
- **Metadata block with a wrong data checksum:** skip only that block. If its header is wrong, search for the next marker, starting one byte after the last position. Continue there if it starts a metadata block, a frame or a footer whose checksum of the header is right. For a footer, it is enough that its copy of the file header is right.
- **Footer missing:** the file is incomplete. Its frames can still be found by reading from the start.
- **Size of the footer or `BARC` wrong or missing,** while the checksum of the footer is right: no audio is lost, but the end of the file is damaged.
- **File header damaged:** use the copy in the footer. If the last 8 bytes of the file do not lead to a valid footer, search for one from the start of the file.
- **Hash that does not match** although no frame was reported: the audio is not what was encoded.

### 2.6 Later versions

These rules would apply from a first release, which is not planned. Until then, every change to the format gets a new version, and decoders only read their own:

- **The version changes** if a decoder for the previous version could not decode the audio of every new file, for example because of a new type of frame. Every decoder must also read all released versions before its own.
- **An encoder writes the lowest version** that has everything the file uses.
- **The version does not change** for a new kind of metadata, which older decoders skip, or for a sample type, a number of bits or a number of channels that section 2.1 does not allow yet. Older decoders refuse those files because of the value itself.
- The summary, and the first 5 bytes of the file header after it, keep their size and meaning in all versions.

## 3. Frame payload

The first byte is the type of the frame:

| Type | Name | Contents after the first byte |
| ---: | --- | --- |
| 0 | Verbatim | All samples of the first channel, then of the second, and so on, as signed integers of `sample bytes` bytes |
| 1 | Adaptive | See below |
| 2 | Constant | One signed 3-byte integer for each channel. All its samples in this frame have that value |
| 3 | Stored | See section 7 |

Other types are invalid. So is a payload that is too short or too long, or a verbatim or constant sample that does not fit in the bits per sample. Section 4 says how long range-coded data can be.

**Adaptive** frames predict each sample with coefficients that the decoder calculates from earlier samples. **Stored** frames contain the coefficients, which makes decoding much faster but usually takes more space.

An adaptive payload continues with these fields:

| Type | Contents |
| --- | --- |
| `u8` | Unused bits `u`: the lowest `u` bits of every sample are 0. Less than the bits per sample |
| `u8` | Number of solvers, 1 to 4 |
| 3 × `u8` for each solver | Samples: 8, 16 or 32. Then the block length: 16, 32, 64 or 128. Then the memory: at least 1, and at most 14 - `floor_log2(block length)` |
| `u8` | Number of filters, at most 8 |
| 3 × `u16` for each filter | Taps: a multiple of 16, at least 16. Then the taps for the other channel: a multiple of 16, or 0. Then the learning rate |
| `u8` for each channel | How its samples were changed: 0 if they were not, 1 if they are renumbered (section 5.1), 2 if an amplification was undone (section 5.2), 3 if the channel is a copy (section 5.3). Not 3 for the first channel |
| Remaining bytes | Range-coded data |

All taps of all filters together are at most 4,096. This includes the taps for the other channel, also if there is no other channel. Values outside these limits make the frame invalid.

Let `limit = 1 << (bits per sample - u - 1)`. The range-coded data contains:

1. For each renumbered or amplified channel, in order: its used values (section 5.1) or its gain (section 5.2).
2. For each pair of channels: its samples (section 6), in windows of 4,096 moments. The last window has what is left. After each window follow its corrections (section 5.2) for each channel of the pair where an amplification was undone, in order.

The pairs are the first two channels that are not copies, then the next two, and so on. If their number is odd, the last one is coded alone.

The same range decoder reads all of this without interruption. The models start anew for every channel, but not for every window.

Decoded numbers are in `-limit..limit`. For a changed channel, replace each number by its value (section 5). Predictions continue to use the numbers. Then shift every sample left by `u`.

## 4. Range decoder

The state is `offset` and `range`, both unsigned 64-bit integers.

**Start:** `range = 2^64 - 1`. `offset` is the first 8 bytes of the range-coded data, read as a **big-endian** integer.

Whenever more bytes are needed than there are, the missing ones are 0. At the end, at most 8 bytes may have been missing, and no bytes may be left that were not read. Otherwise, the data is invalid. A decoder can stop as soon as more than 8 are missing.

**After every operation**, if `range < 2^32`: multiply `range` by 2^32, and set `offset` to `(offset * 2^32 + w) mod 2^64`, where `w` is the next 4 bytes as a big-endian integer.

### 4.1 Reading a bit with a probability

`one` is the probability of a 1, in units of 1/65536:

```text
bound = (range >> 16) * one
if offset < bound:
    bit = 1
    range = bound
else:
    bit = 0
    offset = offset - bound
    range = range - bound
```

### 4.2 Reading raw bits

`raw(count)` reads an unsigned number of `count` bits, at most 31:

```text
range = range >> count
value = min(offset / range, (1 << count) - 1)
offset = offset - value * range
```

### 4.3 Adaptive probabilities

A model has a value `p`, which starts at 2^21, and a count `n`, which starts at 0. To read a bit with one model, use `one = probability(p)`, then update the model with the bit:

```text
probability(p) = clamp(p >> 6, 24, 65512)

update(bit):
    target = 2^22 - 1 if bit is 1, otherwise 0
    rate = 655360 / (10 * n + 16)
    p = p + (((target - p) * rate) >> 16)
    n = min(n + 1, 250)
```

### 4.4 Reading one of 16 symbols

This uses two tables, `a` and `b`. Each has 16 `f32` numbers and a count `n`. At the start, number `i` is `2048 * (i + 1)`, and `n` is 0, unless stated otherwise. The numbers are the probability of each symbol together with all symbols before it, in units of 1/32768.

`round(x)` is the integer nearest to `x`, and the even one if two are equally near.

```text
for i in 0..16:
    end[i] = round((a[i] + b[i]) * 0.5)          (f32)

range = range >> 15
value = min(offset / range, 32767)
symbol = the first i for which value < end[i]
start = end[symbol - 1], or 0 if symbol is 0
offset = offset - range * start
range = range * (end[symbol] - start)
```

Then update both tables with the symbol. Each use of this section gives a `limit` for each table:

```text
rate = 10 / (10 * n + 16)                        (f32)
for i in 0..16:
    target = 2 * (i + 1) if i < symbol, otherwise 32768 - 2 * (15 - i)
    a[i] = a[i] + (target - a[i]) * rate         (f32)
n = min(n + 1, limit)
```

`end[15]` is always 32,768, and every symbol always has a probability above 0.

## 5. Changed channels

### 5.1 Used values

A renumbered channel uses only some of the possible sample values. The set is coded like this:

```text
first = raw(24) - limit
last = raw(24) - limit
history = 0
for value from first to last, including last:
    used = bit read with model[history]
    history = (history * 2 + used) mod 4096
```

There are 4,096 models, one for each `history`. The frame is invalid if:

- `last` is not less than `limit`, or is less than `first`
- `last - first` is not less than the samples per channel in this frame
- no value is used

Let `values` be the used values in ascending order, counted from 0, and `negative` the number of them below 0. The number `x` stands for `values[clamp(x + negative, 0, length of values - 1)]`.

### 5.2 Amplification

If audio was made louder after it had its final number of bits, some sample values never occur. The numbers in such a channel are the samples from before, and the decoder amplifies them again. The gain is coded like this:

```text
method = raw(4)
high = raw(16)
middle = raw(24)
low = raw(24)
offset_high = raw(16)
offset_low = raw(16)
```

`factor` is the `f64` with the bits `high << 48 | middle << 24 | low`, and `offset` is the `f32` with the bits `offset_high << 16 | offset_low`. The frame is invalid if any of these is not true:

- `method` is at most 11
- `factor` is more than 1 and at most 65,536
- `abs(offset)` is at most `factor`

The method says how the program that amplified the audio did its calculations:

| Part of `method` | Meaning |
| --- | --- |
| Bit 0 | `single`: 1 for `f32`, 0 for `f64` |
| Bit 1 | `reduced`: 1 if `scale = f64(limit - 1) / f64(limit)`, 0 if `scale = 1` |
| `method >> 2` | Rounding: 0 towards zero, 1 to the nearest, 2 down |

To amplify a number `x`, calculate with `f64`, except where `f32` is written. `floor(a)` rounds down to an integer:

```text
if single: exact = f64(f32(x) * f32(factor) * f32(scale))
otherwise: exact = f64(x) * factor * scale
exact = exact + f64(offset)

size = abs(exact)          if rounding is 0
       abs(exact) + 0.5    if rounding is 1
       exact               if rounding is 2
value = floor(size)
fraction = min(trunc((size - f64(value)) * 16), 15)
if rounding is not 2 and exact < 0: value = -value
```

**Corrections** follow after each window of an adaptive frame, and after the samples of each part of a stored frame. They start with a bit read with the model `any`. If it is 0, all corrections in this window are 0. Otherwise read one for each number `x`, in order:

```text
level = 0 if x is 0, otherwise (floor_log2(abs(x)) + 1) >> 1
if bit read with needed[level][fraction] is 0: correction = 0
otherwise:
    negative = bit read with the model negative
    bits = 0
    while bits < 24 and bit read with longer[bits] is 1: bits = bits + 1
    size = (1 << bits) + raw(bits)
    correction = -size if negative is 1, otherwise size
```

`raw(0)` is 0 and reads nothing. The models are `any`, `negative`, 13 × 16 models `needed` and 24 models `longer`. Each amplified channel has its own, and keeps them for the whole frame. All are as in section 4.3.

The value of the number is `clamp(value + correction, -limit, limit - 1)`.

### 5.3 Copies

All samples of a copy are the same as those of the channel before it, which can be a copy too. Nothing else is stored for it.

## 6. Samples

For each moment `t`, decode one sample of the first channel of the pair, then one of the second. Each channel has its own predictor and residual model. For each sample:

1. Predict it (sections 6.1 to 6.3).
2. Read the residual (section 6.4).
3. Calculate the sample.
4. Update the cascade (section 6.3) and the solvers (sections 6.1 and 6.2).

With `first` from section 6.1 and `cascade` from section 6.3:

```text
prediction = clamp((first + cascade + 255) >> 8, -limit, limit - 1)
sample = clamp(wrap32(prediction + residual), -limit, limit - 1)
```

The prediction is rounded up. In this section, "sample" always means the number before the changes at the end of section 3. Samples before the start of the frame are 0.

### 6.1 Least squares prediction

Each channel has all solvers that the frame lists. They work side by side, and each one makes its own prediction. A solver with `samples` samples has a list of **inputs** `z[0]`, `z[1]`, … for every moment `t`, oldest first:

- The first `samples` inputs are the samples of this channel at `t - samples` to `t - 1`.
- Then follow `samples / 2` samples of the other channel of the pair. For the first channel, the last one is at `t - 1`. For the second channel, it is at `t`, because the current sample of the first channel is already known.

A channel that is coded alone has only the first `samples` inputs. `N` is the number of inputs.

There is one coefficient `c[i]` for each input. All start at 0. Predictions are in units of 1/256 of a sample step:

```text
prediction = clamp(sum(c[i] * z[i]) >> 16, -limit * 256, limit * 256)
```

If the frame has one solver, `first` is its prediction. Otherwise, it is an average, in which solvers that did well lately count for more. Each solver has an `f64` number `square`, which starts at 65536. These calculations use `f64`:

```text
weight = 1 / (square * square) for each solver
total = sum(weight * f64(prediction) over all solvers) / sum(weight over all solvers)
first = clamp(trunc(total), -limit * 256, limit * 256)
```

Once the sample is known, update the `square` of each solver:

```text
error = f64(sample * 256 - prediction)
square = square + (error * error + 4096 - square) * (1 / 64)
```

### 6.2 Updating the coefficients

The coefficients of a solver change after samples 16, 32 and 64 of the frame, counting from 1, and after every multiple of its block length. A **block** is the samples since the previous change.

Blocks that were hard to predict count for less. The `weight` of a block follows from the errors of `first` (section 6.1), which is the prediction of all solvers together. These numbers and the sums below are `f64`:

```text
errors = sum(f64(sample * 256 - first) * f64(sample * 256 - first) over all samples in the block)
weight = 1 / sqrt(errors / (number of samples in the block) + 65536)
kept = 1 - 2^-memory
weights = weights * kept + weight
```

`weights` belongs to the solver and starts at 0.

There is a sum `S[i][j]` for each pair of inputs, a sum `T[i]` for each input, and one sum `E`. All start at 0. At each change, first update every sum `X` with the block, where `y` is the sample at `t`. The sum of the products is a 64-bit integer:

```text
X = X * kept + f64(sum of the products over all t in the block) * weight
if abs(X) < 2^-63: X = 0
```

The products are `z[i] * z[j]` for `S[i][j]`, `z[i] * y` for `T[i]`, and `y * y` for `E`.

Then solve for the new coefficients. All numbers here are `f64`, except the coefficients `c`, which are integers. If the calculation **fails**, all coefficients keep their old values.

```text
M[i][j] = S[i][j] for all i and all j <= i
v[i] = T[i] for all i
largest = max(E, M[0][0], M[1][1], …, M[N-1][N-1])
extra = 512 * (weights * 2^-memory) + largest * 2^-20
for i in 0..N:
    M[i][i] = M[i][i] + extra

for k in 0..N:
    if M[k][k] <= 0: fail
    inverse[k] = 1 / sqrt(M[k][k])
    for i in k+1..N:
        M[i][k] = M[i][k] * inverse[k]
    v[k] = v[k] * inverse[k]
    for i in k+1..N:
        for j in k+1..i+1:
            M[i][j] = M[i][j] - M[i][k] * M[j][k]
        v[i] = v[i] - v[k] * M[i][k]

for i from N - 1 down to 0:
    x = v[i] * inverse[i]
    c[i] = clamp(trunc(x * 2^24), -2^31, 2^31 - 1)
    for j in 0..i:
        v[j] = v[j] - x * M[i][j]
```

### 6.3 Cascade of adaptive filters

All numbers in this section are `f32`, except `power`, which is `f64`. The filters are used in the order in which the frame lists them. Each filter has one or two **parts**. The first part has `taps` taps, and its inputs come from this channel. If the channel is part of a pair and the filter has taps for the other channel, there is a second part with that number of taps. Each part has:

- `w[0]` to `w[taps - 1]`, its weights, which start at 0
- `h[0]` to `h[taps]`, its latest inputs, oldest first, which start at 0. There is one more input than there are weights
- `power`, the sum of the squares of `h[1]` to `h[taps]`, which starts at 0
- `x`, the sum of the weights times the inputs, which starts at 0

Each filter also has:

- `square`, the average of its squared errors, which starts at 4096
- `step`, which starts at 0
- `p`, its prediction, which starts at 0. It is always a whole number
- `m`, its share in the mix, which starts at 1

Each channel also has `average`, which starts at 1, and `left_over`, which starts at 0.

**Adding an input** to a part works like this:

```text
remove h[0], and add input at the end of h
power = max(power + (f64(input) * f64(input) - f64(h[0]) * f64(h[0])), 0)
x = x + w[taps - 1] * input
```

**Prediction**, in units of 1/256 of a sample step. First add `left_over` of the other channel to the second part of each filter that has one. For the first channel of a pair this is from the previous moment, and for the second channel from the current one. Then predict. The result `cascade` is an integer:

```text
for each filter:
    y = x of the first part
    if there is a second part:
        y = y + x of the second part
    p = trunc(y) if abs(y) <= 2^32, otherwise 0
combined = sum(p * m over all filters)
cascade = trunc(combined)
```

**Update**, once the sample is known:

```text
actual = f32(sample * 256 - first)
left_over = actual
```

First update the mix, with the predictions `p` that were used for this sample:

```text
error = actual - combined
average = max(average + (abs(error) - average) * (1 / 512), 1)
total = average * average
for each filter:
    total = total + p * p
change = error * (1 / 64) / total
for each filter:
    m = min(max(m + change * p, 0), 2)
```

Then update the filters in order. The first one has `actual` as its input. The input of every other filter is the `error` of the one before it.

```text
error = input - p
limit = 4 * sqrt(square)
square = square + (error * error + 4096 - square) * (1 / 512)
limited = min(max(error, -limit), limit)
old_step = step
total = 65536 * (taps of all parts together) + power of the first part       (f64)
if there is a second part:
    total = total + power of the second part
step = (rate / 65536) * limited / f32(total)

for each part:
    for i in 0..taps:
        w[i] = w[i] + old_step * h[i]
    for j in 0..16:
        s[j] = sum(w[i] * h[i + 2] for all i with i mod 16 = j, but not for i = taps - 1)
    for size in 8, 4, 2, 1:
        for j in 0..size:
            s[j] = s[j] + s[j + size]
    x = s[0]
add input to the first part
```

After this, the sum `x` of the second part still lacks its newest input, which is added at the next prediction.

- **The weights learn one sample late.** `old_step` comes from the error of the sample before this one, and `h[0]` to `h[taps - 1]` are the inputs that led to that error. This allows a decoder to work on several steps at the same time.
- Sudden loud sounds and high learning rates can make `x` far too large. The limit keeps all numbers finite.
- `power` has to be calculated as written. Adding up all squares again could give another result.

### 6.4 Residuals

Each channel has these models and numbers:

- `quotient_a` and `quotient_b`: 192 tables each (section 4.4), which do not start with the usual numbers
- `large_a` and `large_b`: one table each
- `average[0]` to `average[3]`, which start at 0. They follow the magnitudes, in units of 1/65536
- `count`, which starts at 0

Tables `c` of `quotient_a` and `quotient_b` start with `n = 60` and these `f32` numbers. They make each symbol less likely than the one before it by the same factor:

```text
level = c / 8                                    (integer)
mean = f32(1 << (level / 4)) * (4.5 + f32(level mod 4)) / 16 * 1.75
factor = mean / (mean + 1)
larger = 1
for i in 0..16:
    larger = larger * factor if i < 15, otherwise 0
    number i = (1 - larger) * 32736 + 2 * (i + 1)
```

```text
level_of(x):
    y = x + 16384
    e = floor_log2(y)
    return max(4 * e + ((y >> (e - 2)) mod 4) - 64, 0)

position(x, steps, offset, highest):
    distance = max(level_of(x) + 4 * offset - 4 * split, 0)
    return min((distance * steps) / 4, highest)
```

**1. Choose the split and the tables:**

```text
split = level_of((average[2] * 5 + average[1] * 3) / 8) / 4
a = position(average[1], 4, 2, 23) * 8 + position(average[3], 2, 2, 7)
b = position(average[2], 4, 2, 23) * 8 + position(average[0], 1, 3, 7)
```

**2. Read the quotient:**

```text
quotient = symbol read with quotient_a[a] and quotient_b[b], with limit 700 for both
if quotient is 15:
    more = symbol read with large_a and large_b, with limits 30 and 250
    quotient = 15 + more
    if more is 15:
        size = raw(5)
        quotient = 30 + raw(size)
```

**3. Add the low bits.** The lowest bit of the whole number is the sign:

```text
number = ((quotient << split) + raw(split)) mod 2^32
magnitude = number >> 1
residual = magnitude if number is even, otherwise -1 - magnitude
```

**4. Update the averages:**

```text
count = count + 1
for i in 0..4:
    s = min((2, 4, 6, 9)[i], floor_log2(count))
    average[i] = average[i] - (average[i] >> s) + ((magnitude * 65536) >> s)
```

## 7. Stored coefficients

After the type, a stored payload continues with these fields:

| Type | Contents |
| --- | --- |
| `u8` | Unused bits `u`, as in section 3 |
| `u8` for each channel | How its samples were changed, as in section 3 |
| Remaining bytes | Runs |

A **run** is data that is decoded as in section 7.1. The runs follow each other directly:

1. If any channel is renumbered or amplified: one run with one lane. For each of these channels, in order, it has the used values (section 5.1) or the gain (section 5.2).
2. For each pair of channels: one run for every **part**. Parts are 16,384 samples long, and the last one has what is left. The number of lanes is the number of channels that are coded together, 1 or 2. After all blocks of the part, the same run has the corrections for each channel of the pair where an amplification was undone, in order (section 5.2). Those of the first channel are read with lane 0, and those of the second with lane 1.

The payload ends with the last run. More data makes the frame invalid. `limit`, the pairs and the last steps are as in section 3.

### 7.1 Decoding a run

This is an asymmetric numeral system. Each lane has a `state`, an unsigned 64-bit integer. **Start:** for each lane, read two `u32`: first the highest 32 bits of its state, then the lowest.

Every operation uses the state of the current lane:

```text
bits from the state, and the rest:
    raw(count):                         count is at most 31
        value = state mod 2^count
        state = state >> count

    bit with probability one:           in units of 1/65536
        value = state mod 65536
        if value < one:
            bit = 1
            state = (state >> 16) * one + value
        else:
            bit = 0
            state = (state >> 16) * (65536 - one) + value - one

    symbol with a row of end[0] to end[15]:
        value = state mod 32768
        symbol = the first i for which value < end[i]
        start = end[symbol - 1], or 0 if symbol is 0
        state = (state >> 15) * (end[symbol] - start) + value - start
```

**After every operation**, if `state < 2^32`: `state = state * 2^32 + w`, where `w` is the next `u32` of the payload. The lanes share the payload, and each one takes the next word when it needs one.

At the end of a run, every state must be exactly 2^32. If it is not, or if the payload was too short, the frame is invalid.

### 7.2 Blocks

A part is divided into blocks. Lane 0 reads the division with `blocks(16384, samples in the part)`, which gives the lengths of the blocks:

```text
blocks(size, left):
    half = size / 2
    if size > 1024:
        if left <= half:
            return blocks(half, left)
        if raw(1) is 1:
            return blocks(half, half), then blocks(half, left - half)
    return min(size, left)
```

Then follow the blocks. For each block, read the coefficients of the first channel with lane 0, then those of the second channel with lane 1 (section 7.4). After that come its samples (section 7.5).

### 7.3 Numbers

Coefficients and residuals are read in the same way. `fast` and `slow` say how large the number is expected to be, in units of 1/65536:

```text
scaled = (fast * 3 + slow * 5) / 8 + 4096
e = floor_log2(scaled)
split = max(e - 16, 0)
level = (e - split - 12) * 4 + ((scaled >> (e - 2)) mod 4)
trend = 0
if 4 * (fast + 4096) >= 3 * (slow + 4096): trend = trend + 1
if 2 * (fast + 4096) >= 3 * (slow + 4096): trend = trend + 1

quotient = symbol read with row level * 3 + trend of the table in section 7.6
if quotient is 15:
    size = raw(5)
    quotient = 15 + raw(size)
number = ((quotient << split) + raw(split)) mod 2^32
result = number >> 1 if number is even, otherwise -1 - (number >> 1)
```

### 7.4 Coefficients

Each channel has 32 coefficients `own` for its own samples. If it is part of a pair, it also has 16 coefficients `other` for the other channel. Those that are not in the file are 0.

```text
shift = raw(4)
count = raw(6)
ratio = 256
for i from count - 1 down to 0:
    if the channel is coded alone:  c = own[i],               size = own_size[i]
    else if i mod 3 is 1:           c = other[i / 3],         size = other_size[i / 3]
    else:                           c = own[i - (i + 2) / 3], size = own_size[i - (i + 2) / 3]
    expected = (size * ratio) << shift
    c = number read with fast = expected and slow = expected
    seen = (abs(c) << 16) / (size << shift)
    ratio = max(ratio - ratio / 8 + min(seen, 2560) / 8, 32)
```

The frame is invalid if `count` is more than 48, or more than 32 for a channel that is coded alone.

`own_size` for index 0 to 31, and `other_size` for index 0 to 15:

```text
 572  644  597  501  407  347  275  245  237  192  187  190  163  171  144  155
 157  131  123  119  100  102   86   78   74   65   63   57   48   53   40   20

 134  185  238  243  218  229  241  204  166  191  187  145  111   94   81   53
```

### 7.5 Samples

For each moment `t` in the block, decode the sample of the first channel with lane 0, then the one of the second channel with lane 1:

```text
sum = own[0] * (sample of this channel at t - 1) + own[1] * (at t - 2) + … + own[31] * (at t - 32)
```

If the channel is part of a pair, add `other[0]` to `other[15]` times 16 samples of the other channel, also newest first. For the first channel, `other[0]` belongs to the sample at `t - 1`. For the second channel, it belongs to the one at `t`, which is already known. Samples before the start of the frame are 0. Samples from earlier blocks and parts are used as usual.

```text
sum = sum + (1 << shift) - 1
if limit > 32768: prediction = clamp(sum >> shift, -2^23, 2^23)
otherwise:        prediction = wrap32(sum) >> shift
residual = number read with fast and slow
sample = clamp(wrap32(prediction + residual), -limit, limit - 1)
```

Each channel has its own `fast`, `slow` and `count`, which start at 0 in every frame and continue through all its blocks and parts. Update them after each sample:

```text
magnitude = residual if residual >= 0, otherwise -1 - residual
count = count + 1
s = min(floor_log2(count), 3)
fast = fast - (fast >> s) + ((magnitude * 65536) >> s)
s = min(floor_log2(count), 6)
slow = slow - (slow >> s) + ((magnitude * 65536) >> s)
```

### 7.6 Probabilities

Each row has `end[0]` to `end[15]`: the probability of each symbol together with all symbols before it, in units of 1/32768. The numbers were measured on recordings. The first row is number 0.

```text
32249 32746 32755 32756 32757 32758 32759 32760 32761 32762 32763 32764 32765 32766 32767 32768
17734 18065 18070 18154 18155 18212 18213 18214 18272 18330 18331 18332 18390 18447 18505 32768
32249 32746 32755 32756 32757 32758 32759 32760 32761 32762 32763 32764 32765 32766 32767 32768
31286 32688 32752 32756 32757 32758 32759 32760 32761 32762 32763 32764 32765 32766 32767 32768
31286 32688 32752 32756 32757 32758 32759 32760 32761 32762 32763 32764 32765 32766 32767 32768
31286 32688 32752 32756 32757 32758 32759 32760 32761 32762 32763 32764 32765 32766 32767 32768
30380 32582 32743 32755 32757 32758 32759 32760 32761 32762 32763 32764 32765 32766 32767 32768
30380 32582 32743 32755 32757 32758 32759 32760 32761 32762 32763 32764 32765 32766 32767 32768
30380 32582 32743 32755 32757 32758 32759 32760 32761 32762 32763 32764 32765 32766 32767 32768
29524 32436 32724 32753 32757 32758 32759 32760 32761 32762 32763 32764 32765 32766 32767 32768
29524 32436 32724 32753 32757 32758 32759 32760 32761 32762 32763 32764 32765 32766 32767 32768
29524 32436 32724 32753 32757 32758 32759 32760 32761 32762 32763 32764 32765 32766 32767 32768
28327 32156 32674 32745 32756 32758 32759 32760 32761 32762 32763 32764 32765 32766 32767 32768
28238 32055 32572 32745 32756 32758 32759 32760 32761 32762 32763 32764 32765 32766 32767 32768
28327 32156 32674 32745 32756 32758 32759 32760 32761 32762 32763 32764 32765 32766 32767 32768
26874 31699 32566 32722 32751 32757 32759 32760 32761 32762 32763 32764 32765 32766 32767 32768
26790 31702 32566 32722 32751 32757 32759 32760 32761 32762 32763 32764 32765 32766 32767 32768
26874 31699 32566 32722 32751 32757 32759 32760 32761 32762 32763 32764 32765 32766 32767 32768
25564 31176 32409 32680 32740 32754 32758 32760 32761 32762 32763 32764 32765 32766 32767 32768
25483 31181 32410 32680 32740 32754 32758 32760 32761 32762 32763 32764 32765 32766 32767 32768
25564 31176 32409 32680 32740 32754 32758 32760 32761 32762 32763 32764 32765 32766 32767 32768
24375 30611 32207 32616 32721 32749 32757 32759 32761 32762 32763 32764 32765 32766 32767 32768
24375 30611 32207 32616 32721 32749 32757 32759 32761 32762 32763 32764 32765 32766 32767 32768
24375 30611 32207 32616 32721 32749 32757 32759 32761 32762 32763 32764 32765 32766 32767 32768
22785 29720 31832 32475 32671 32732 32751 32758 32760 32762 32763 32764 32765 32766 32767 32768
22642 29637 31735 32477 32672 32732 32751 32758 32760 32762 32763 32764 32765 32766 32767 32768
22785 29720 31832 32475 32671 32732 32751 32758 32760 32762 32763 32764 32765 32766 32767 32768
20962 28509 31227 32206 32559 32687 32733 32751 32758 32761 32763 32764 32765 32766 32767 32768
20831 28433 31134 32209 32560 32687 32733 32751 32758 32761 32763 32764 32765 32766 32767 32768
20962 28509 31227 32206 32559 32687 32733 32751 32758 32761 32763 32764 32765 32766 32767 32768
19410 27318 30540 31854 32389 32608 32698 32735 32751 32758 32761 32763 32765 32766 32767 32768
19349 27232 30444 31857 32391 32609 32698 32735 32751 32758 32761 32763 32765 32766 32767 32768
19410 27318 30540 31854 32389 32608 32698 32735 32751 32758 32761 32763 32765 32766 32767 32768
18071 26172 29805 31433 32164 32492 32640 32707 32737 32751 32758 32762 32764 32766 32767 32768
17958 26111 29721 31442 32168 32494 32641 32707 32737 32751 32758 32762 32764 32766 32767 32768
18071 26172 29805 31433 32164 32492 32640 32707 32737 32751 32758 32762 32764 32766 32767 32768
15596 23716 27731 30198 31386 32118 32531 32646 32704 32734 32749 32757 32761 32764 32766 32768
16274 24515 28584 30619 31637 32147 32402 32530 32595 32730 32747 32756 32761 32764 32766 32768
16377 24566 28661 30709 31734 32246 32503 32632 32697 32730 32747 32756 32761 32764 32766 32768
 9751 17810 22642 27021 29095 30690 31527 32110 32254 32548 32654 32752 32758 32762 32765 32768
12731 20860 25532 28523 30295 31491 31918 32439 32546 32689 32722 32741 32752 32759 32763 32768
14557 22645 27139 29636 31024 31795 32224 32463 32596 32670 32712 32736 32749 32757 32762 32768
 7560 14821 19996 24449 27283 29620 30882 31952 32256 32519 32560 32697 32702 32762 32765 32768
 8468 15271 20616 25050 27554 29906 30971 31989 32315 32603 32639 32670 32696 32761 32764 32768
13102 20963 25681 28511 30210 31230 31842 32210 32431 32564 32644 32693 32722 32740 32752 32768
 6867 13398 18371 23144 25912 28845 30032 31439 31940 32467 32598 32697 32739 32752 32764 32768
 7031 13931 19121 23997 26870 29500 30631 31808 32175 32572 32660 32721 32740 32753 32760 32768
11892 19332 24168 27383 29301 30522 31299 31896 32211 32412 32540 32622 32675 32709 32730 32768
 9034 16810 22734 26823 29414 30972 31840 32316 32543 32655 32708 32735 32747 32754 32758 32768
 9206 17243 23414 27589 30106 31482 32172 32499 32644 32709 32736 32749 32755 32759 32762 32768
 8098 15334 21162 25342 28143 29864 30906 31539 31910 32150 32303 32415 32489 32542 32580 32768
 7465 14200 19770 24051 27159 29289 30689 31557 32078 32390 32558 32649 32702 32729 32743 32768
 7578 14511 20296 24735 27878 29944 31203 31935 32332 32542 32650 32704 32731 32746 32754 32768
 6706 12872 18027 22354 25627 27999 29579 30557 31220 31659 31940 32151 32278 32378 32452 32768
 6385 12291 17465 21682 24973 27476 29226 30471 31306 31864 32218 32435 32564 32646 32692 32768
 6458 12498 17811 22193 25603 28104 29840 30992 31719 32163 32422 32572 32656 32703 32729 32768
 5631 10989 15676 19707 23095 25706 27600 28991 29988 30665 31176 31563 31831 32017 32166 32768
 5530 10771 15502 19568 22876 25534 27563 29119 30254 31056 31627 32013 32280 32451 32561 32768
 5592 10925 15767 19968 23420 26156 28230 29741 30792 31507 31977 32280 32470 32588 32657 32768
 4904  9559 13906 17722 20981 23703 25872 27540 28789 29741 30431 30965 31358 31664 31874 32768
```

## 8. Notes for encoders

An encoder may make any choice that a decoder can follow. This section describes the current one.

- **Summary:** `CRAB`, the format version and the version of the program, the preset, the audio format, the length, and the size of all frames compared with the audio. For example:
  `CRAB 8 (0.8.0) | normal | 44100 Hz, 16 bits, 2 channels | 0m10s, 441000 samples | 50.0%, 706 kbit/s`
  What is not known, or does not fit, is left out. The size is only known after the audio, so it is missing if the encoder cannot go back to the start of its output. Text from tags does not belong in the summary: tags can change later, and can contain codes that do something to a terminal.
- **Frame length:** 2 seconds, or 4 seconds for the preset `max`, but at least 16,384 samples per channel.
- **Frame type:** constant if possible. Verbatim if that is smaller. Otherwise stored for the preset `fast`, and adaptive for the others.
- **Unused bits:** the largest number that fits all samples of the frame.
- **Solvers and filters** for each preset. Solvers are written as samples/block/memory, and filters as taps + taps for the other channel:

| Preset | Solvers | Filters |
| --- | --- | --- |
| `normal` | 16/128/4, 8/128/2 | 512 + 128, 256 + 32, 16 |
| `max` | 32/128/6, 16/128/4, 16/128/2, 8/32/2 | 1,024 + 256, 512 + 32, 256 + 32, 32 + 16, 16 |

- **Learning rates:** for `normal`, 5,500 for the two longest filters and 2,949 for the last. For `max`, 3,671 for the two longest, 5,506 for the third and 4,128 for the last two.
- **Stored coefficients:** calculated with least squares from the sums of products over each block. One solution shows how much every number of coefficients would leave over. Together with the estimated size of the coefficients, this gives the number of coefficients, the shift and the division into blocks. The number of coefficients is a multiple of 4, and the shift is 4 to 14.
- **Amplification:** the spacing of the sample values shows as a peak in the spectrum of a histogram of the quiet ones. A peak can stand for two different factors, one above and one below 2. A factor counts if it saves at least about 0.1 bits per sample. If one saves over 0.8 bits more than the other, only that one is tried. The small factor is not even calculated if the large one saves clearly more than the small one could. A factor is **certain** if the corrections take less than 0.05 bits per sample and it explains all unused values.
- **Renumbering:** tried if there are more samples in the frame than values between the lowest and highest one, and fewer than 95% of the values that are no louder than the average magnitude are used.
- **Choice:** if there is something to try, a part of the frame is coded in each way, also without changes, and the smallest result shows which way to use. That part is every fourth piece of 4,096 samples per channel, or the whole frame if it has fewer than 16 pieces. The size of the samples is scaled up, and the description of the changes is counted in full. For adaptive frames, this comparison uses only the first solver and no filters. A certain factor is also used in the version without changes. If all channels have one, nothing is compared.

The range encoder must produce data from which the decoder in section 4 reads the intended values. Of the last 8 bytes that the decoder reads, those at the end that are 0 can be left out.

The encoder for section 7.1 does the steps of a run in reverse. It starts with the state 2^32 and the last number, and writes the words from back to front.

## 9. Original file

A metadata block of kind 4 makes it possible to restore the encoded file byte for byte. It holds everything in that file outside the audio:

| Offset | Type | Contents |
| ---: | --- | --- |
| 0 | `u8` | File type: 1 for WAV. Other values are reserved |
| 1 | `u8` | Bytes per sample in the original file, `n`: 1 to 4 |
| 2 | 32 bytes | BLAKE3 hash of the whole original file |
| 34 | `u32` | Size of the part before the audio |
| 38 | `u32` | Size of the part after the audio |
| 42 | `u8` | 0 if the two parts are stored as they are, 1 if they are compressed. Other values are reserved |
| 43 | Rest | Both parts, one directly after the other |

The original file is the part before the audio, then the audio, then the part after it. The result is only right if its hash matches.

**Audio in a WAV file:** all samples in order of time, and for each moment in order of channel. Shift each sample left by `8 * n - bits per sample`. If `n` is 1, add 128. Store the result as a little-endian integer of `n` bytes, in two's complement if it is negative. The block is invalid if `n` is less than the number of bits per sample divided by 8.

**Compressed parts** are read with the range decoder of section 4, which starts anew at offset 43. Each byte is read as 8 bits, highest first. There are 65,536 models, and `previous` starts at 0:

```text
node = 1
repeat 8 times:
    node = node * 2 + bit read with model[previous * 256 + node]
byte = node - 256
previous = byte
```

The two parts together are at most 1,048,576 bytes if they are compressed. A block that claims more is invalid. So is one whose compressed data has the wrong length, as described in section 4.
