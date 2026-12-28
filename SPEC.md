# The CRAB format

**CRAB: Completely Reversible Audio Bitstream** stores integer audio without loss. This document describes everything that is needed to write a decoder. Files use the extension `.crab`.

**Status:** version 3, not final yet. It becomes final with the first release of CRAB. Versions 1 and 2 were used during development and were never released. A decoder for one version cannot read the others.

[tools/reference-decoder/crab_decode.py](tools/reference-decoder/crab_decode.py) is a slow decoder that follows this document step by step. The files in [testdata/reference](testdata/reference) are for testing other decoders.

## 1. Conventions

- Sizes are in bytes of 8 bits. Integers in the file are little-endian. `u8`, `u16`, `u32` and `u64` are unsigned.
- Ranges such as `0..n` include the start and leave out the end.
- Unless stated otherwise, **numbers are integers** and results are exact. Signed integers of 64 bits are large enough, except for the unsigned state of the range decoder (section 4).
- **Floating-point numbers** are used only in sections 4.4 and 6.1 to 6.4, as described in section 1.1.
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
file header | metadata blocks | end of metadata | frames | footer
```

There are no gaps between the parts. Data after the footer is not part of the file and is ignored.

A **sample** is one number for one channel. "Samples per channel" counts moments in time.

### 2.1 File header

| Offset | Type | Contents |
| ---: | --- | --- |
| 0 | 4 bytes | `CRAB` in ASCII |
| 4 | `u8` | Format version: 3. Development versions used 0 to 2 |
| 5 | `u8` | Sample type: 0 for signed integers. Other values are reserved |
| 6 | `u8` | Bits per sample, 8 to 24 |
| 7 | `u8` | Channels, 1 to 8 |
| 8 | `u32` | Sample rate in Hz, 1 to 768,000 |
| 12 | `u32` | Channel mask: the speakers of the channels, as in `dwChannelMask` of a WAV file. 0 if unknown |
| 16 | `u32` | Frame length: samples per channel in each frame, 1 to 4,194,304 |
| 20 | `u32` | Checksum of bytes 0 to 19 |

A decoder checks the first 4 bytes, then the version, then the checksum, because other versions may have a different layout. It refuses files with an unknown version, a reserved sample type or a value out of range.

The channel mask is information only. It does not have to match the number of channels.

### 2.2 Metadata blocks

Any number of blocks can follow. Each has this header, followed by its data:

| Offset | Type | Contents |
| ---: | --- | --- |
| 0 | `u8` | Kind |
| 1 | `u32` | Size of the data |
| 5 | `u32` | Checksum of the data |
| 9 | `u32` | Checksum of bytes 0 to 8 |

Kind 0 ends the metadata. Its size and data checksum are 0. The first frame, or the footer if there is no audio, comes directly after it.

| Kind | Contents |
| ---: | --- |
| 1 | Tags: the data of a FLAC `VORBIS_COMMENT` block, without the 4-byte header that FLAC puts before it. At most one block |
| 2 | Picture: the data of a FLAC `PICTURE` block, likewise |
| 3 | Cue sheet: the data of a FLAC `CUESHEET` block, likewise |
| 4 | Original file: what is needed to restore the file that was encoded (section 8). At most one block |
| 5 | Padding: room for later changes. The contents are ignored |

FLAC's blocks are described in [RFC 9639](https://www.rfc-editor.org/rfc/rfc9639), sections 8.6 to 8.8. Integers inside them have the byte order that FLAC uses. If a kind that may occur once occurs more often, the first block counts.

All other kinds are reserved for later additions to this document. Decoders skip kinds that they do not know. New kinds do not change the format version, because they do not affect the audio. A program that changes metadata keeps the blocks that it does not know.

### 2.3 Frames

Each frame has this header, followed by its payload (section 3):

| Offset | Type | Contents |
| ---: | --- | --- |
| 0 | 4 bytes | Marker: CB A7 5D 46 (hexadecimal) |
| 4 | `u32` | Frame number, counting from 0 |
| 8 | `u32` | Samples per channel in this frame, from 1 to the frame length |
| 12 | `u32` | Size of the payload |
| 16 | `u32` | Checksum of the payload |
| 20 | `u32` | Checksum of bytes 0 to 19 |

- The frame with number `n` starts at sample `n * frame length` of each channel.
- Every frame except the last one has exactly the frame length.
- The payload is at most `1 + channels * max(3, samples * sample bytes)` bytes. `sample bytes` is the number of bits per sample divided by 8, rounded up. A frame header that claims more is invalid.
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
- **Seeking:** the last 8 bytes of the file give the start of the footer. The frame sizes then give the start of each frame, counted back from the footer.

### 2.5 Damaged files

A decoder must report damage. It should still decode the frames that are intact:

- **Frame with a wrong checksum or invalid contents:** its samples are missing. Search for the next marker, starting one byte after the last one, and accept only a frame or footer whose checksums are right.
- **Missing audio:** compare the position of each frame with the end of the previous one, and the footer's number of samples with the end of the last one.
- **Frame that starts before the end of the previous one:** ignore the part that was already decoded.
- **Metadata block with a wrong data checksum:** skip only that block. If its header is wrong, search for the first frame.
- **Footer missing:** the file is incomplete. Its frames can still be found by reading from the start.
- **File header damaged:** use the copy in the footer.
- **Hash that does not match** although no frame was reported: the audio is not what was encoded.

## 3. Frame payload

The first byte is the type of the frame:

| Type | Name | Contents after the first byte |
| ---: | --- | --- |
| 0 | Verbatim | All samples of the first channel, then of the second, and so on, as signed integers of `sample bytes` bytes |
| 1 | Compressed | See below |
| 2 | Constant | One signed 3-byte integer for each channel. All its samples in this frame have that value |

Other types are invalid. So is a payload that is too short, or a verbatim or constant sample that does not fit in the bits per sample. Bytes after the end of the contents are ignored.

A compressed payload continues with these fields:

| Type | Contents |
| --- | --- |
| `u8` | Unused bits `u`: the lowest `u` bits of every sample are 0. Less than the bits per sample |
| `u8` | Number of solvers, 1 to 4 |
| 3 × `u8` for each solver | Samples: 8, 16 or 32. Then the block length: 16, 32, 64 or 128. Then the memory: at least 1, and at most 14 - `floor_log2(block length)` |
| `u8` | Number of filters, at most 8 |
| 3 × `u16` for each filter | Taps: a multiple of 16, at least 16. Then the taps for the other channel: a multiple of 16, or 0. Then the learning rate |
| `u8` for each channel | 1 if the channel is renumbered, otherwise 0 |
| Remaining bytes | Range-coded data |

All taps of all filters together are at most 4,096. This includes the taps for the other channel, also if there is no other channel. Values outside these limits make the frame invalid.

Let `limit = 1 << (bits per sample - u - 1)`. The range-coded data contains:

1. For each renumbered channel, in order: its used values (section 5).
2. For each pair of channels (0 and 1, then 2 and 3, and so on): its samples (section 6). With an odd number of channels, the last one is coded alone.

The same range decoder reads all of this without interruption. The models start anew for every channel.

Decoded numbers are in `-limit..limit`. For a renumbered channel, replace each number by its value (section 5). Then shift every sample left by `u`.

## 4. Range decoder

The state is `offset` and `range`, both unsigned 64-bit integers.

**Start:** `range = 2^64 - 1`. `offset` is the first 8 bytes of the range-coded data, read as a **big-endian** integer.

Whenever more bytes are needed than there are, the missing ones are 0.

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

## 5. Used values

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

The prediction is rounded up. In this section, "sample" always means the number before the steps at the end of section 3. Samples before the start of the frame are 0.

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

There is a sum `S[i][j]` for each pair of inputs, a sum `T[i]` for each input, and one sum `E`. All are integers and start at 0. At each change, first update every sum `X` with the block, where `y` is the sample at `t`:

```text
X = X - (X >> memory) + (sum of the products over all t in the block)
```

The products are `z[i] * z[j]` for `S[i][j]`, `z[i] * y` for `T[i]`, and `y * y` for `E`.

Then solve for the new coefficients. All numbers here are `f64`, except the coefficients `c`, which are integers. If the calculation **fails**, all coefficients keep their old values.

```text
M[i][j] = f64(S[i][j]) for all i and all j <= i
v[i] = f64(T[i]) for all i
largest = max(f64(E), M[0][0], M[1][1], …, M[N-1][N-1])
extra = 512 + largest * 2^-20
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
old_step = step
total = 65536 * (taps of all parts together) + power of the first part       (f64)
if there is a second part:
    total = total + power of the second part
step = (rate / 65536) * error / f32(total)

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

## 7. Notes for encoders

An encoder may make any choice that a decoder can follow. This section describes the current one.

- **Frame length:** 2 seconds, but at least 16,384 samples per channel.
- **Frame type:** constant if possible. Verbatim if that is smaller than compressed.
- **Unused bits:** the largest number that fits all samples of the frame.
- **Solvers and filters** for each preset. Solvers are written as samples/block/memory, and filters as taps + taps for the other channel:

| Preset | Solvers | Filters |
| --- | --- | --- |
| `fast` | 16/128/3 | 32, 16 |
| `normal` | 16/128/3 | 256, 32, 16 |
| `max` | 32/128/6, 16/128/4, 16/128/2, 8/32/2 | 1,024 + 256, 512 + 32, 128, 32, 16 |

- **Learning rates:** 2,949 for 16 and 32 taps, 3,933 for 128 and 256 taps, and 2,622 for 512 and 1,024 taps.
- **Renumbering:** tried if fewer than 95% of the values that are no louder than the average magnitude are used, and kept if the frame gets smaller.

The range encoder must produce data from which the decoder in section 4 reads the intended values. Bytes at the end that are 0 can be left out.

## 8. Original file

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

The two parts together are at most 67,108,864 bytes if they are compressed. A block that claims more is invalid.
