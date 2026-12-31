# CRAB implementation guide

This guide follows one frame of audio through the code of CRAB. For every step it shows which function does the work, what goes in, what comes out, and why the step can always be undone. At the end you should be able to read the source code without getting lost, and to explain why the decoder gets back exactly the same samples.

The first part follows the frame through the **encoder** with the preset **`normal`**. The second part follows it back through the **decoder**. The preset `fast` will come later. The preset `max` does the same as `normal`, with more solvers and longer filters, and frames of 4 seconds.

[How CRAB works](how-crab-works.md) explains the ideas for readers who are new to them. This guide assumes that you know them. [SPEC.md](../SPEC.md) has the exact rules of the format, and is right if the documents differ.

## The example

All numbers in this guide are real. They come from the violin recording `testdata/audio/violin-live-16bit.flac`: five seconds of 16-bit stereo at 44.1 kHz, by Yael Bat-Shimon and Ariel Burger ([CC BY 3.0](https://creativecommons.org/licenses/by/3.0/)). With `normal` it becomes a file of 418,169 bytes with three frames.

We follow the second frame, from 2 to 4 seconds, in the middle of the music:

- **In:** 88,200 samples for each of the two channels, 352,800 bytes.
- **Out:** a payload of 163,583 bytes, which is 46.4% of that.

Inside the frame, we look closely at one sample: number 50,047 of the right channel, counted from 0. Its value is -529. It ends a block of 128 samples, so that every part of the codec has something to do.

The numbers were recorded with the reference decoder, which is a separate program in Python. It has the same state as the encoder and the decoder in Rust at every sample, as the chapter [Why this is lossless](#why-this-is-lossless) explains. To be sure, the recorded symbols were encoded again, and gave the same 163,583 bytes.

## The encoder

The encoder goes from the samples to the file. It has eleven steps, numbered E1 to E11:

![The path of a frame through the encoder, with the function that does each step](figures/guide-route.svg)

*Steps E5 to E10 run 176,400 times for this frame, once for each sample of each channel.*

Each step starts with a table like this:

| | |
|---|---|
| Function | where to find it in the code |
| In | what it gets |
| Out | what it returns |
| State | what it remembers for the next sample or the next call, if anything |
| Specification | the section of SPEC.md with the exact rules |

Three words come back in every chapter. A **prediction** is a guess of the next sample, which is the same in the encoder and the decoder. The **residual** is the real sample minus that guess. The **quotient** is what is left of the residual once its lowest bits are split off ([step E8](#step-e8-choose-probabilities)). It tells roughly how large the residual is.

Four units are used throughout the code:

| Unit | Used for |
|---|---|
| 1 | samples and residuals, always whole numbers (`i32`) |
| 1/256 | predictions, so that they can be more precise than a sample (`i64` or `f32`) |
| 1/65,536 | average sizes of residuals (`u64`) |
| 1/32,768 | probabilities of the quotients (`f32`, rounded to `u16`) |

## Step E1: fill a frame

| | |
|---|---|
| Function | [`Encoder::write`](../crates/crab-codec/src/encoder.rs#L142), then [`Encoder::start_frame`](../crates/crab-codec/src/encoder.rs#L232) |
| In | `samples`, interleaved, in pieces of any size |
| Out | a job for the thread pool, for each full frame |
| State | the frame that is being filled, and the hash of all audio so far |
| Specification | section [2.3](../SPEC.md#23-frames) |

Before the first frame, [`Encoder::with_options`](../crates/crab-codec/src/encoder.rs#L90) has already written the start of the file: a line of readable text, the file header and the metadata, such as tags. In our file, that takes 4,339 bytes. The length and the compression are not always known yet, so the line of text can still change at the end ([step E11](#step-e11-finish-the-frame)).

The command line program reads pieces of a WAV or FLAC file with [`AudioReader::read`](../crates/crab-cli/src/input.rs#L79), and gives them to `Encoder::write`. This first checks that every sample fits in the bit depth. Then it packs the samples into the buffer `pending`, as whole bytes with the lowest byte first ([`Packing::pack`](../crates/crab-codec/src/packed.rs#L30)). A 16-bit sample takes 2 bytes there, instead of the 4 of an `i32`. This matters because many frames can wait at the same time.

Samples stay interleaved in this form: left, right, left, right. The samples of all channels at one time together are called a **moment**. Here a moment takes 4 bytes.

A frame is full after 2 seconds, as [`Settings::frame_seconds`](../crates/crab-codec/src/settings.rs#L109) says for `normal`. The last frame of a file is usually shorter.

![Samples fill a buffer, frames are encoded on several threads, and written in order](figures/guide-stream.svg)

*Encoding a frame needs nothing from other frames, so each can go to another processor core.*

`start_frame` adds the packed bytes to the BLAKE3 hash of the file, and gives the frame to the pool. The hash has to see the frames in order, so it runs outside of the pool. From here on, everything happens on one thread, in [`encode_frame`](../crates/crab-codec/src/frame.rs#L25).

**Undo:** packing changes only how the samples are stored. [`Packing::unpack`](../crates/crab-codec/src/packed.rs#L35) gives the same numbers back, in [step D9](#step-d9-check-and-return-the-audio).

## Step E2: look for easy frames

| | |
|---|---|
| Function | [`encode_frame`](../crates/crab-codec/src/frame.rs#L25) |
| In | `data`, the packed samples; `packing`, the number of channels and bits; `settings`, those of the preset |
| Out | the payload of the frame (`Vec<u8>`) |
| Specification | section [3](../SPEC.md#3-frame-payload) |

This function decides which of the kinds of frames to use. The first byte of the payload says which one it was:

![Which questions the encoder asks about a frame, and which kind of frame follows](figures/guide-choices.svg)

*The questions of steps E2 and E3. The figure leaves out `STORED`, which takes the place of `ADAPTIVE` in the preset `fast`.*

First it compares every moment with the first one. If all are the same, as in digital silence, one value for each channel is enough:

```rust
let mut moments = data.chunks_exact(packing.moment_bytes());
let first = moments.next().expect("frames are not empty");
if moments.all(|moment| moment == first) {
    …
}
```

Otherwise it does steps E3 to E10, and compares the size of the result with that of the samples. The result is complete at this point, including the last bytes of the range coder ([step E11](#step-e11-finish-the-frame)):

```rust
let changes = find_changes(data, packing, settings);
let compressed = encode(data, &changes, settings);
if compressed.len() <= data.len() {
    return compressed;
}
```

If the result is larger, the samples are stored as they are, in a `VERBATIM` frame. Noise at full volume ends up there. So a payload is at most 1 byte larger than its audio, or 1 + 3 bytes for each channel in a tiny constant frame ([`max_frame_bytes`](../crates/crab-codec/src/frame.rs#L150)).

**In our frame:** the second moment already differs from the first, and 163,583 is less than 352,800. The frame becomes `ADAPTIVE`.

**Undo:** the first byte tells the decoder which kind it is ([step D4](#step-d4-read-the-settings-and-make-windows)). `CONSTANT` and `VERBATIM` frames contain the samples themselves.

## Step E3: find changes

| | |
|---|---|
| Function | [`find_changes`](../crates/crab-codec/src/candidates.rs#L11) |
| In | `data`, `packing` and `settings`, the same as in step E2 |
| Out | the [`Changes`](../crates/crab-codec/src/changes.rs#L59): `unused_bits`, and a [`Numbering`](../crates/crab-codec/src/changes.rs#L18) for each channel |
| Specification | section [5](../SPEC.md#5-changed-channels) for the changes, [8](../SPEC.md#8-notes-for-encoders) for finding them |

Some audio does not use all the values that it could. Then the samples can be made smaller before they are predicted. This function looks for four such cases:

- **Unused bits.** Sometimes the lowest bits of all samples are 0, for example in 16-bit audio in a 24-bit file. A bitwise OR of all samples shows how many. It usually stops after a few samples, at the first odd one.
- **Copied channel.** If a channel is the same as the one before it, nothing more is stored for it.
- **Skipped values.** [`UsedValues::find`](../crates/crab-codec/src/sparse.rs#L35) counts which values between minus and plus the average size occur. If more than 5% of them never do, it becomes a candidate to number only the used values. This also needs more samples than there are values between the lowest and the highest one, because otherwise values are skipped by chance.
- **Amplification.** [`find`](../crates/crab-codec/src/amplified.rs#L293) looks for a factor that explains gaps at regular distances. The samples are then divided by that factor.

The gaps can also be chance, so the function doesn't trust these signs blindly. It makes a list of candidates, and [`choose`](../crates/crab-codec/src/candidates.rs#L75) encodes about a quarter of the frame with each of them, with one solver and no filters. The smallest wins. If every channel was certainly amplified, there is nothing to compare. The first candidate leaves the values as they are, unless it is certain that a channel was amplified.

**In our frame:** the samples use all their bits, and the channels differ. Of the values near zero, 5,236 of 5,237 occur in the left channel, and all 4,737 in the right one. Nothing is found, so both channels are `DENSE`: they stay as they are.

**Undo:** three of the four changes have an exact opposite. Shifting back, copying a channel and looking up a used value give the same sample. Multiplying by a factor may not, because the program that amplified the audio may have rounded in another way. So [`Changes::write_corrections`](../crates/crab-codec/src/changes.rs#L124) stores the difference wherever it isn't 0. Finding a wrong factor costs space, but never changes a sample. The decoder does all of this in [step D8](#step-d8-undo-the-changes).

## Step E4: write the settings and make windows

| | |
|---|---|
| Function | [`Audio::encode_adaptive`](../crates/crab-codec/src/frame.rs#L107) |
| In | `self`, with the packed samples and the `Changes`; `settings`, those of the solvers and filters |
| Out | the payload (`Vec<u8>`) |
| State | a [`RangeEncoder`](../crates/crab-codec/src/coder.rs#L32) for the whole frame, and a [`State`](../crates/crab-codec/src/adaptive.rs#L17) for each channel |
| Specification | sections [3](../SPEC.md#3-frame-payload) and [6](../SPEC.md#6-samples) |

The payload starts with what the decoder has to know before the first sample:

![The 30 bytes at the start of the payload](figures/guide-settings.svg)

*The start of the payload of our frame, in hexadecimal. Numbers of two bytes have the lowest byte first, so `00 02` is 512.*

These are the settings of `normal`. The decoder doesn't know presets, it just does what these bytes say:

| Predictor | Inputs from the channel | Inputs from the other one | Learning |
|---|---:|---:|---|
| Solver A | 16 | 8 | every 128 samples, old blocks lose 1/16 of their weight |
| Solver B | 8 | 4 | every 128 samples, old blocks lose 1/4 of their weight |
| Filter 1 | 512 | 128 | every sample, rate 5,500 / 65,536 |
| Filter 2 | 256 | 32 | every sample, rate 5,500 / 65,536 |
| Filter 3 | 16 | 0 | every sample, rate 2,949 / 65,536 |

If a channel has skipped values or was amplified, the used values or the factor come next. [`Changes::write_numberings`](../crates/crab-codec/src/changes.rs#L82) sends them through the range coder. Our frame has none.

Then the function goes over the channels in pairs ([`Changes::pairs`](../crates/crab-codec/src/changes.rs#L93)). Stereo is one pair. In mono, or for the last channel of an odd number, there is no `other`. The solvers and filters then use only the inputs from the channel itself. Each pair starts with fresh states from [`states`](../crates/crab-codec/src/adaptive.rs#L19), so nothing depends on earlier frames. This is what makes it possible to decode a frame on its own.

Within a pair, the samples are unpacked in windows of 4,096, so this step never needs the whole frame as `i32`:

```rust
for start in (0..samples).step_by(adaptive::WINDOW) {
    windows.advance();
    let data = &self.data[start * self.changes.packing.moment_bytes()..];
    self.changes.apply(pair, data, &mut windows);
    simd::run(CodeWindows {
        coder: &mut coder,
        windows: &mut windows.channels,
        states: &mut states,
        limit,
    });
    self.changes
        .write_corrections(&mut coder, &mut corrections, pair, &windows, data);
}
```

The last call writes the corrections of [step E3](#step-e3-find-changes) after each window, for amplified channels only.

![The windows of a channel, and one of them in detail. It starts with the last 33 samples of the one before it](figures/guide-window.svg)

*Our sample is in the thirteenth of the 22 windows.*

[`Changes::apply`](../crates/crab-codec/src/changes.rs#L155) makes the changes of step E3 while it unpacks. [`run`](../crates/crab-codec/src/simd.rs#L19) then picks the version of the code that suits the processor. All versions give the same result.

**Undo:** the decoder reads the same settings, and makes the same solvers, filters and windows ([step D4](#step-d4-read-the-settings-and-make-windows)).

## The loop over the samples

| | |
|---|---|
| Function | [`CodeWindows::run`](../crates/crab-codec/src/adaptive.rs#L41) |
| In | `windows`, one for each channel of the pair; `states`; `coder`; `limit`, which is 32,768 for 16-bit samples; and `kernels`, the versions of the long sums for this processor |
| Out | nothing: the bits go to the coder, and the states have learned |
| Specification | section [6](../SPEC.md#6-samples) |

This loop is the heart of CRAB. Steps E5 to E10 are all inside it. Without the details, it is short:

```rust
let prediction = predictor.predict(own, other, other_error, at, limit);
// Rounded up, because the residual model expects as many errors of -1 as of 0.
let rounded = (prediction + (1 << PREDICTION_BITS) - 1) >> PREDICTION_BITS;
let prediction = rounded.clamp(-limit, limit - 1) as i32;
let residual = residuals.code(coder, own[at].wrapping_sub(prediction));
// Damaged input can give impossible samples, which must not overflow later sums.
let sample = i64::from(prediction.wrapping_add(residual));
own[at] = sample.clamp(-limit, limit - 1) as i32;
predictor.update(kernels, own, other, at);
```

The decoder runs exactly this code too. That is why it adds the residual to the prediction and stores the sample. In the encoder, this changes nothing: [step E1](#step-e1-fill-a-frame) refused samples outside of the bit depth, so the limits never cut anything off.

The channels take turns:

![The order in which the samples of two channels are coded, and what the newest one can use](figures/guide-order.svg)

*The second channel of a pair is always one step ahead: it knows what the first one does at the same moment.*

`at` is the place of the sample in the window, not in the frame. The first new sample is at 33, after the old ones. Our sample is at 33 + 50,047 - 12 × 4,096 = 928.

Here `own` is the channel that is being predicted, and `other` the other one. `other_error` is what the solvers of the other channel left over of its latest sample. For the right channel, that is the sample at the same moment. For the left channel, it is the one before.

This is everything that happens to our sample:

![The numbers of one sample, from the known past to the bits, and back to the predictors](figures/guide-one-sample.svg)

*The next chapters explain these numbers one by one.*

## Step E5: predict with solvers

| | |
|---|---|
| Function | [`LeastSquares::predict`](../crates/crab-codec/src/least_squares.rs#L100) |
| In | `own` and `other`, the windows of both channels; `at`, the place of the sample; `limit`, now in units of 1/256 |
| Out | the first prediction, in units of 1/256 (`i64`) |
| State | the coefficients, and how well each solver did lately |
| Specification | section [6.1](../SPEC.md#61-least-squares-prediction) |

The windows also hold samples that the decoder doesn't know yet. So the function first cuts them off:

```rust
let other = other.map(|other| &other[..at + self.ahead]);
let own = &own[..at];
```

`ahead` is 1 for the right channel, which can use the left sample of the same moment, and 0 for the left one.

A solver multiplies each past sample by a coefficient, and adds up the results. For solver A that is 16 samples of the channel itself, and 8 of the other one:

```rust
let mut sum = dot(&self.for_own, &own[own.len() - OWN..]);
if let Some(other) = other {
    sum += dot(&self.for_other, &other[other.len() - OTHER..]);
}
sum >> (COEFFICIENT_BITS - PREDICTION_BITS)
```

![The coefficients of solver A for past samples of both channels](figures/guide-coefficients.svg)

*The coefficients at our sample. The large ones, 2.44 for the last sample and -1.87 for the one before it, continue the wave roughly in its present direction.*

**The arithmetic is exact.** Coefficients are whole numbers in units of 1/16,777,216 (2^24). All products and the sum fit in 64 bits, and the shift at the end always rounds down. No computer can get another result.

**Two solvers are averaged.** Each keeps a running average of its squared errors, and counts for more when that is small:

```rust
let weight = 1.0 / (record.square * record.square);
sum += weight * record.prediction as f64;
weights += weight;
```

**For our sample:** solver A predicts -586.54 and solver B -583.78. Solver A did slightly better lately, and gets 57.2% of the weight. The first prediction is -585.36.

The real sample is -529, so this is wrong by 56.36. The filters have to find out why.

**Undo:** there is nothing to undo. The decoder makes the same prediction, from the same samples ([step D5](#step-d5-predict)).

## Step E6: predict with filters

| | |
|---|---|
| Function | [`Cascade::predict`](../crates/crab-codec/src/predictor.rs#L85) |
| In | `other_error`, the latest error of the solvers of the other channel |
| Out | how much the solvers will probably miss, in units of 1/256 (`i64`) |
| State | the weights and latest inputs of three filters, and how much each counts |
| Specification | section [6.3](../SPEC.md#63-cascade-of-adaptive-filters) |

The filters don't look at samples. They look at what the solvers left over, and search for a pattern in that. Their inputs reach much further back: 512 samples are 11.6 ms, long enough for a complete period of a low tone. The number of inputs of a filter is called its number of **taps**.

![Each filter predicts what is left after the one before it, and its error goes to the next one](figures/guide-cascade.svg)

*The three filters at our sample, in steps of a 16-bit sample. The numbers are rounded, so a sum can seem to be 0.01 off.*

The filters form a chain. The first one predicts what the solvers leave over. The second one predicts what the first one leaves over, and so on. For the prediction, their guesses are added up, each times its share in the **mix**:

```rust
for (filter, mix) in self.filters.iter_mut().zip(&self.mix) {
    filter.predict(other_error);
    self.combined += filter.prediction() * mix;
}
self.combined as i64
```

**For our sample:** 23.74 × 0.953 + 18.57 × 0.924 + 6.18 × 0.655 = 43.83.

[`Filter::predict`](../crates/crab-codec/src/filter.rs#L56) has very little to do. The long sum over all weights was already made while the filter learned from the sample before this one ([step E10](#step-e10-learn)). Only the newest input of the other channel is still missing, and is added here.

![The 512 and 128 weights of the first filter, which are largest for the newest inputs](figures/guide-weights.svg)

*The weights of filter 1 at our sample, on the same scale. The filter learned them during the 50,047 samples before. The peaks come back every 88 or 89 inputs, which is the period of a tone of about 500 Hz.*

**Rounding.** The filters calculate with 32-bit floating-point numbers, but every input and every prediction is a whole number in units of 1/256: `sum.trunc()`. If a filter goes wild after a loud click, a prediction of more than 2^32 is replaced by 0.

**Undo:** here too, the decoder does the same ([step D5](#step-d5-predict)).

## Step E7: round and subtract

| | |
|---|---|
| Function | [`CodeWindows::run`](../crates/crab-codec/src/adaptive.rs#L41) |
| In | the sum of both predictions, and the real sample |
| Out | the residual (`i32`) |
| Specification | section [6](../SPEC.md#6-samples) |

**For our sample:** the sum is -585.36 + 43.83 = -541.53. It is rounded up to a whole number, -541, and limited to the values that a sample can have. Then:

```
residual = sample - prediction = -529 - (-541) = 12
```

Inside the loop, this subtraction is the only place where the real sample decides what is written for it. Step E10 uses the sample too, but only for the predictions of later ones.

The rounding happens **before** the subtraction. So the prediction can be anything, but the residual is always the exact difference of two whole numbers.

**Why round up?** The next step gives the residuals 0 and -1 the numbers 0 and 1, so both are equally cheap as soon as at least one low bit is split off. Rounding up shifts the errors by half a step, which makes them equally likely too.

The average size of what is left shows what each part contributes:

![The average size of what is left after each step for the right channel](figures/guide-stages.svg)

*For all 88,200 samples of the right channel. The first bar is cut off: it should be more than 30 times as long.*

- **The solvers** do most of the work: from 2,369 to 57.0. Together they are better than each alone, with 59.6 and 58.7.
- **The filters** take off another 40%. Filter 1 reaches 38.1, filter 2 reaches 34.7 and filter 3 reaches 34.2.
- **The mix** makes almost no difference in this frame. The residual is 34.1 in the right channel, where simply adding the filters gives 34.2. In the left channel it is even slightly worse: 36.8 instead of 36.7. It is meant for moments when a filter is on the wrong track.

Making a residual half as large saves about one bit. From 2,369 to 34.1 is a factor of about 70, so more than 6 bits for each sample.

**Undo:** the decoder rounds the same sum in the same way, and adds the residual instead of subtracting ([step D7](#step-d7-restore-the-sample-and-learn)).

## Step E8: choose probabilities

| | |
|---|---|
| Function | [`ResidualModel::code`](../crates/crab-codec/src/residual.rs#L45) |
| In | `coder`, and `value`, the residual |
| Out | the same residual (`i32`), after its bits went to the coder |
| State | 4 averages of recent sizes, and 386 tables of probabilities |
| Specification | sections [6.4](../SPEC.md#64-residuals) and [4.4](../SPEC.md#44-reading-one-of-16-symbols) |

A residual of 12 has to be written in few bits. That takes four small steps.

**Number it.** [`to_number`](../crates/crab-codec/src/coder.rs#L133) puts the residuals in order of their size, so that there is no sign any more. The residual 12 gets the number 24.

**Split it.** The quotient holds the interesting part, how large the residual is. The low bits are nearly random, so they are only copied.

![The residual becomes a number without a sign, and its bits are split in two parts](figures/guide-split.svg)

*Where the split comes depends on the recent residuals, not on this one, so the decoder knows it too.*

The model keeps four running averages of the size of the residuals: over roughly 4, 16, 64 and 512 samples. Before our sample they are 13.43, 16.08, 19.02 and 20.63. The split uses the two in the middle:

```rust
let [fastest, fast, slow, slowest] = self.averages;
let split = log2_quarters((slow * 5 + fast * 3) / 8) / 4;
```

[`log2_quarters`](../crates/crab-codec/src/residual.rs#L100) is a quick logarithm for whole numbers. It gives about 4 × log2(average + 1/4), and never less than 0. The result counts in quarter steps: 4 more means that the average is twice as large. Divided by 4 and rounded down, it says how often the average can be halved before it gets below 1.

It is not exactly a logarithm, because the four steps between two powers of two are equally large. Between 16 and 32, for example, the result goes up at 20, 24, 28 and 32:

| Average + 1/4 | from 8 | 10 | 12 | 14 | 16 | 20 | 24 | 28 | 32 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `log2_quarters` | 12 | 13 | 14 | 15 | 16 | 17 | 18 | 19 | 20 |

**For our sample:** the average is (19.02 × 5 + 16.08 × 3) / 8 = 17.9. `log2_quarters` gives 16, so 4 bits are split off, and 24 = 1 × 16 + 8.

**Choose two tables.** Each table has the probabilities of the 16 possible quotients. One table is not enough: a quotient of 1 means something else after a quiet moment than after a loud one. So there are 192 tables in each of two groups:

```rust
let contexts = [
    level(fast, 4, 2, LEVELS as u32) * 8 + level(slowest, 2, 2, 8),
    level(slow, 4, 2, LEVELS as u32) * 8 + level(fastest, 1, 3, 8),
];
```

The function `level` says how large an average is compared with the split, in the same quarter steps. For a `split` of 4, which stands for an average of 16:

```
q      = log2_quarters(average) - 4 × split          (0 at 16, 4 at 32)
level  = (q + 4 × offset) × steps / 4                (from 0 to count - 1)
```

The numbers in the call are `steps`, `offset` and `count`. For our sample:

| Average over | Value | `q` | Call | Level |
|---:|---:|---:|---|---:|
| 16 samples | 16.08 | 0 | `level(fast, 4, 2, 24)` | 8 |
| 512 samples | 20.63 | 1 | `level(slowest, 2, 2, 8)` | 4 |
| 64 samples | 19.02 | 0 | `level(slow, 4, 2, 24)` | 8 |
| 4 samples | 13.43 | -2 | `level(fastest, 1, 3, 8)` | 2 |

So the first table is number 8 × 8 + 4 = 68, and the second one is number 8 × 8 + 2 = 66.

**Take their average.** [`code`](../crates/crab-codec/src/choice.rs#L97) in `choice.rs` averages both tables, and gives the result to the coder:

![The probabilities of the 16 quotients in both tables, and their average](figures/guide-tables.svg)

*The tables at our sample. The code stores where each quotient ends on the line, so `ends[0]` is 8,958 and `ends[1]` is 16,460.*

**Then the tables learn.** Both used tables move a small step towards the quotient that really occurred. That step is about 1/62 at first, and becomes smaller each time that the table is used, down to about 1/702.

**The averages follow too**, after the low bits have been written. `size` is the number without its lowest bit, which is 12 for our sample:

```
average = average + (size - average) / N          (N is 4, 16, 64 or 512)
```

At the start of a frame, `N` is limited to about the number of samples so far, so the averages quickly get useful values.

Two details keep this safe and quick:

- **No probability is ever 0.** Every quotient keeps at least 1 part of the 32,768, so each residual can be written, however unlikely.
- **Tables don't start empty.** [`Learner::expecting`](../crates/crab-codec/src/choice.rs#L67) fills them with a sensible guess, as if they had already seen 60 quotients.

The quotient 15 stands for "15 or more", and is followed by a second symbol from two tables of its own, and if needed by the number of extra bits and the bits themselves. In our frame this happened for only 186 of the 176,400 samples.

**Undo:** [`from_number`](../crates/crab-codec/src/coder.rs#L138) is the exact opposite of `to_number`, and quotient × 16 + low bits gives the number back. No information is lost. The decoder does this in [step D6](#step-d6-read-the-residual).

## Step E9: write bits

| | |
|---|---|
| Function | [`RangeEncoder::symbol`](../crates/crab-codec/src/coder.rs#L121) and [`RangeEncoder::raw`](../crates/crab-codec/src/coder.rs#L112) |
| In | `symbol`, the quotient, with `ends`, the averaged table; then `value`, the low bits, with `count`, how many there are |
| Out | now and then 4 bytes of the payload |
| State | `low` and `range`, both 64 bits |
| Specification | section [4](../SPEC.md#4-range-decoder) for the decoder, [8](../SPEC.md#8-notes-for-encoders) for the encoder |

This step happens inside [step E8](#step-e8-choose-probabilities). `ResidualModel::code` calls the coder itself, in this order: the quotient is written, the two tables learn, the low bits are written, and the averages follow.

A range coder writes the whole frame as one enormous number. It keeps track of an interval in which that number will be: it starts at `low` and is `range` wide. Every symbol cuts the interval down to the part that belongs to it:

```rust
let (start, end) = interval(symbol, ends);
self.range >>= SYMBOL_BITS;
self.advance(self.range * start);
self.range *= end - start;
self.renormalize();
```

![The range of the coder becomes the part that belongs to the symbol, and then the part of the low bits](figures/guide-interval.svg)

*Our sample makes the range about 70 times as small.*

A likely symbol has a large part, so the range hardly shrinks. An unlikely one makes it much smaller. The cost in bits is the number of times that the range is halved:

- **Quotient 1** has 7,502 of the 32,768 parts, which costs 2.13 bits.
- **The low bits** `1000` have one of 16 equal parts, which costs exactly 4 bits.

**For our sample:** that is 6.13 bits together, instead of 16. A sample doesn't need a whole number of bits, which is the advantage over codes with fixed lengths.

**When bytes come out.** As soon as `range` is smaller than 2^32, the highest 32 bits of `low` are written, and both numbers move up by 32 bits ([`RangeEncoder::renormalize`](../crates/crab-codec/src/coder.rs#L86)). Our sample didn't cause that: 93,342 bytes were written before it, and still 93,342 after it.

**The carry.** Later additions to `low` can still overflow into bytes that were already written. [`RangeEncoder::propagate_carry`](../crates/crab-codec/src/coder.rs#L77) then adds 1 to the last byte, and to the one before it if that overflows as well. The payload is still in memory, so this is possible.

**Undo:** the decoder has the same table ([step D6](#step-d6-read-the-residual)). It looks in which part the number lies, finds the symbol, and cuts its own range in the same way. Every part is at least 1 wide, and they never overlap. So there is always exactly one answer.

## Step E10: learn

| | |
|---|---|
| Function | [`Predictor::update`](../crates/crab-codec/src/predictor.rs#L54) |
| In | `kernels`; `own`, which now includes the real sample; `other`; and `at` |
| Out | nothing |
| State | everything that steps E5 and E6 use |
| Specification | sections [6.1](../SPEC.md#61-least-squares-prediction), [6.2](../SPEC.md#62-updating-the-coefficients) and [6.3](../SPEC.md#63-cascade-of-adaptive-filters) |

Now that the sample is known, all predictors find out how wrong they were. Nothing of what they learn is stored in the file. The decoder learns the same from the same sample.

```rust
let sample = i64::from(own[at]) << PREDICTION_BITS;
self.first_error = (sample - self.first_prediction) as f32;
self.cascade.update(kernels, self.first_error);
self.first.update(own, other, at);
```

### The mix

[`Cascade::update_mix`](../crates/crab-codec/src/predictor.rs#L105) looks at how wrong the weighted sum of the filters was. If a filter pointed in the right direction, its share goes up a little, and otherwise down.

**For our sample:** all three filters predicted more than 0, and the total was still too low. So all shares went up: to 0.957, 0.926 and 0.656.

```
power = average error² + sum of the squares of the three predictions
share = share + error / 64 × prediction / power          (always from 0 to 2)
```

`error` is what the solvers left over minus the weighted sum: 56.36 - 43.83 = 12.53 for our sample. This is not the 7.88 at the end of the chain, where the predictions count in full. `average error` follows the size of `error`, for 1/512 at a time. Because of it, the shares hardly move as long as the predictions are small compared with the errors.

### The filters

[`Filter::update`](../crates/crab-codec/src/filter.rs#L74) gives every weight a small push. This is the method of normalised least mean squares (NLMS):

```
step   = rate × error / (65,536 × number of taps + sum of squared inputs)
weight = weight + step × input          (all three from the same prediction)
```

A weight with a large input changes the most, because it had the largest influence on the error. Dividing by the sum of squares makes the filter learn equally fast in loud and quiet music. The error is limited to 4 times its usual size first, so that one click can't undo what was learned:

```rust
let error = input - self.prediction;
let step = self.step;
let mut power = self.least_power + self.own.power;
if let Some(other) = &mut self.other {
    power += other.power;
    other.adapt(kernels, step);
}
// A few very large errors would undo much of what the filter has learned.
let limit = LARGEST_ERROR * self.square.sqrt();
self.square += (error * error + LEAST_SQUARE - self.square) * SQUARE_RATE;
self.step = self.rate * error.clamp(-limit, limit) / power as f32;
self.own.adapt(kernels, step);
self.own.push(input);
error
```

The function returns its error, which is the input of the next filter. For our sample the numbers 56.36, 32.62 and 14.05 go into the three filters.

**Learning is one sample late.** The excerpt calculates a new `self.step`, but `adapt` gets the old `step`, from the sample before. That step belongs to the inputs of that sample, so [`Kernels::adapt`](../crates/crab-codec/src/simd.rs#L35) combines it with those, and not with the newest ones:

![What happens in the filter just after our sample, with the old step, the old inputs and the sum for the next sample](figures/guide-delay.svg)

*The step of our own sample waits, and is used after the next one.*

In the same pass over memory, `adapt` multiplies each new weight by the input that it will meet at the next sample, two places further. The sum of those products is the next prediction. Only the newest input is missing, and `push` adds that one. Without the delay, the processor would have to wait for the error before it could start on this long sum.

With 944 weights for each sample, this is the hottest loop of the program. It has a version written by hand for processors with AVX2.

### The solvers

[`LeastSquares::update`](../crates/crab-codec/src/least_squares.rs#L128) does two things. After every sample, it updates how well each solver did, which decides the weights in [step E5](#step-e5-predict-with-solvers):

```rust
record.square += (error * error + LEAST - record.square) * RATE;
```

`RATE` is 1/64, so this is an average over roughly the last 64 samples.

After each 128 samples, it also calculates new coefficients. At the start of a frame it also does so after 16, 32 and 64 samples, because the first coefficients are all 0. Counted from 1, our sample is number 50,048, which is 391 × 128. So it is time again.

**First, sums of products.** The best coefficients follow from how each pair of inputs moves together. For solver A, there are 24 inputs, and the target: the sample that should have been predicted.

![The sums of products of solver A, as a triangle of 24 inputs, with the row for the target below it](figures/guide-matrix.svg)

*The sums of solver A just after our sample. Neighbouring samples are very alike, so the squares near the edge have the strongest colours.*

[`Products::add_up`](../crates/crab-codec/src/least_squares.rs#L365) calculates them for the last 128 samples, with whole numbers. Almost all sums follow from a neighbour, because the same products occur again one sample later:

![The sum for two inputs one sample further back differs in only two products](figures/guide-shift.svg)

*Only the last row and column of each part need a complete sum. See [`multiply`](../crates/crab-codec/src/least_squares.rs#L390).*

**Then the memory.** [`age`](../crates/crab-codec/src/least_squares.rs#L414) makes the old sums a bit smaller, and adds those of the new block:

```rust
let new = *sum * kept + *block as f64 * weight;
```

`kept` is 15/16 for solver A and 3/4 for solver B, so solver A remembers more. `weight` is smaller for a block that was hard to predict:

```rust
let average = schedule.errors / time.len() as f64;
let weight = 1.0 / (average + LEAST_ERROR).sqrt();
```

`average` is the average squared error of the first prediction in this block, and `LEAST_ERROR` is the square of one sample step. Without this weight, the coefficients would mostly follow the few blocks with the largest errors.

**Finally, new coefficients.** The question is: which 24 coefficients would have given the smallest squared errors over the recent past, with old blocks counting for less? The sums contain all that is needed to answer it. They form 24 equations with 24 unknowns, and [`Equations::solve`](../crates/crab-codec/src/least_squares.rs#L465) solves them.

It uses a standard method, the Cholesky decomposition. You can treat it as a black box here, with three details that matter for CRAB:

- Before solving, a small number is added to the sum of each input with itself. This keeps the equations solvable when inputs are silent or exactly alike.
- The results are cut off to whole numbers in units of 2^-24. These are the coefficients for the next 128 samples.
- If there is still no solution, the old coefficients stay.

**Undo:** there is nothing to undo. The decoder learns the same ([step D7](#step-d7-restore-the-sample-and-learn)).

## Step E11: finish the frame

| | |
|---|---|
| Function | [`RangeEncoder::finish`](../crates/crab-codec/src/coder.rs#L47), then [`FrameHeader::new`](../crates/crab-codec/src/container.rs#L204) and [`Encoder::write_frame`](../crates/crab-codec/src/encoder.rs#L268) |
| In | the last state of the coder; then `number`, `samples`, `payload` and `audio_checksum` |
| Out | 28 bytes of header, and the payload |
| Specification | sections [2.3](../SPEC.md#23-frames) and [2.4](../SPEC.md#24-footer) for the file, [8](../SPEC.md#8-notes-for-encoders) for `finish` |

After the last sample, `finish` writes just enough bytes to land inside the final interval. The decoder acts as if zeros follow.

The job in the pool then calculates two checksums. The finished frame waits in a queue. As soon as that is full, `start_frame` calls `write_frame`, which waits for the oldest frame and writes it. So frames always come in the right order. Without a pool, everything happens on the same thread, and each frame is written at once.

This comes before the payload:

| Bytes | Field | Our frame |
|---:|---|---|
| 4 | marker | `CB A7 5D 46` |
| 4 | number of the frame, counted from 0 | 1 |
| 4 | samples for each channel | 88,200 |
| 4 | size of the payload | 163,583 |
| 4 | CRC-32 of the payload | finds damage before decoding |
| 4 | CRC-32 of the packed samples | shows a mistake in the decoded samples |
| 4 | checksum of this header | finds a damaged header |

At the end of the audio, [`Encoder::write_rest`](../crates/crab-codec/src/encoder.rs#L202) encodes what is left as a last, shorter frame, and writes all frames that are still in the queue. Then it writes the footer, with the size of each frame and the BLAKE3 hash of all audio.

Now the length and the compression are known. If the output can go back to its start, as a file can, [`Encoder::finish_with_summary`](../crates/crab-codec/src/encoder.rs#L187) writes the line of text there once more, now complete. It keeps the same size, so nothing else moves.

**Undo:** the decoder finds the frame by its header ([step D2](#step-d2-find-the-frame)), and adds the zeros that `finish` left out ([step D8](#step-d8-undo-the-changes)).

## The whole frame

These are the 163,583 bytes of our frame:

| Part | Size | Share |
|---|---:|---:|
| Settings | 30 bytes | 0.02% |
| Quotients | 64,500 bytes | 39.4% |
| Low bits | 98,994 bytes | 60.5% |
| Extra for quotients of 15 or more | 57 bytes | 0.03% |

The sizes are rounded, because a value rarely takes a whole number of bits. The largest part is the low bits, which are practically noise. Only better predictions can make that part smaller.

![The size of the samples, the residual and the bits per sample during the two seconds of the frame](figures/guide-timeline.svg)

*The right channel, for each 1,024 samples. The frame starts loud, and with everything still to learn.*

The frame starts without any knowledge, and pays for that. The first 1,024 samples take 9.3 bits each, and the next 1,024 take 8.4, while both are equally loud. So learning costs almost 1 bit for each sample at first. The rest of the difference with the average of 7.4 is probably mostly there because the music starts loud.

This is the price of frames that can be decoded on their own, and the reason that they are not much shorter than two seconds.

In total, 352,992 values went to the range coder: a quotient and low bits for each of the 176,400 samples, and a few extra.

## The decoder

The decoder goes the other way: from the file back to the samples. It has nine steps of its own, numbered D1 to D9:

![The path of a frame through the decoder, with the function that does each step](figures/guide-decoder-route.svg)

*Steps D5 to D7 run 176,400 times for this frame, as steps E5 to E10 did in the encoder. Step D8 comes after each window, so 22 times.*

Two things are different from the encoder:

- **It decides nothing.** There are no candidates to compare. Everything that the encoder chose is in the file.
- **It trusts nothing.** A file can be damaged, or made to cause trouble. So every number from the file is checked, or limited to what is possible.

The loop in the middle is the same code as in the encoder. This part explains only what is different there.

## Step D1: open the file

| | |
|---|---|
| Function | [`Decoder::open`](../crates/crab-codec/src/decoder.rs#L105) |
| In | `input`, something that can be read, such as a file; `pool`, the threads to use, if any |
| Out | a [`Decoder`](../crates/crab-codec/src/decoder.rs#L29), which knows the audio format and the metadata |
| State | the place in the file, the next sample to return, and the hash of the audio so far |
| Specification | sections [2.1](../SPEC.md#21-summary-and-file-header) and [2.2](../SPEC.md#22-metadata-blocks) |

`crab decode` opens the file, and calls this function through [`Decoder::with_pool`](../crates/crab-codec/src/decoder.rs#L101). This is what it finds in our file:

![The parts of the file, and the parts of our frame in it](figures/guide-decoder-file.svg)

*The upper bar is drawn to scale. The lower one is not: the frame header and the settings would be invisible.*

The first 128 bytes are the line of text for people, which the decoder skips. [`FileHeader::parse_start`](../crates/crab-codec/src/container.rs#L64) then reads the 24 bytes after it: the type and number of bits of the samples, the channels and their speakers, the sample rate, and the number of samples in a full frame. The version comes first, because another version may have other fields. After that comes the checksum, and only then the rest.

[`Source::read_metadata`](../crates/crab-codec/src/container.rs#L424) reads the tags and other blocks. The `Decoder` remembers if any of it was damaged, and can still decode the audio. `crab decode` does stop in that case when it makes a WAV file, because the damaged block could be the one that restores the original WAV file. It continues only if that block is there and intact.

The command line program also needs the length of the audio, for the progress display and the header of the WAV file. [`Decoder::total_samples`](../crates/crab-codec/src/decoder.rs#L346) looks for it in the footer at the end of the file, and then goes back.

## Step D2: find the frame

| | |
|---|---|
| Function | [`Source::next_item`](../crates/crab-codec/src/container.rs#L466) |
| In | `file`, the file header |
| Out | an [`Item`](../crates/crab-codec/src/container.rs#L336): a frame header with its payload, the footer, or the end of the file |
| State | the place in the file |
| Specification | sections [2.3](../SPEC.md#23-frames) and [2.5](../SPEC.md#25-damaged-files) |

[`FrameHeader::parse`](../crates/crab-codec/src/container.rs#L225) reads 28 bytes. It accepts them only if the marker and the checksum of the header are right, and the sizes are possible. Then the payload is read, and compared with its own CRC-32:

```rust
if bytes.len() == total
    && checksums.of(bytes, offset, FrameHeader::BYTES) == header.payload_checksum
{
    let payload = bytes[FrameHeader::BYTES..].to_vec();
    self.consume(total);
    return Ok(Item::Frame(header, payload));
}
```

If there is no frame here, but the footer, the audio ends normally, and `next_item` returns the footer. If anything is wrong, [`Source::find_marker`](../crates/crab-codec/src/container.rs#L501) searches for the next `CB A7 5D`, starting one byte further. This is what the marker is for: after damage, the decoder can find the next frame without knowing where it starts.

**In our frame:** the header is at byte 172,569, directly after the first frame. It says that this is frame 1, with 88,200 samples for each channel and a payload of 163,583 bytes. Both checksums are right.

## Step D3: give the frame to a thread

| | |
|---|---|
| Function | [`Decoder::read_ahead`](../crates/crab-codec/src/decoder.rs#L230) |
| In | nothing: it uses the state of the `Decoder` |
| Out | nothing: the jobs are in the queue `parts` |
| State | `parts`, the frames that are being decoded or wait to be returned |
| Specification | section [2.3](../SPEC.md#23-frames) |

A frame needs nothing from other frames, so several can be decoded at the same time. This function reads frames from the file until enough of them are in the queue, which is one and a half for each thread:

![Frames are read ahead, decoded on several threads, and returned in order](figures/guide-decoder-stream.svg)

*The mirror image of step E1. The order is restored by `OrderedResults`, which always gives the oldest frame first.*

The frame number tells where the frame belongs. All frames have the same length, except the last one:

```rust
let first = u64::from(header.number) * u64::from(self.header.frame_length);
let end = first + u64::from(header.samples);
```

Our frame starts at sample 1 × 88,200, which is at 2 seconds. This works even if the frame before it is missing. If a damaged file has the same frame twice, the second one waits, and is only decoded if the first one turns out to be invalid. Without a pool, the queue holds one frame, and everything happens on one thread.

## Step D4: read the settings and make windows

| | |
|---|---|
| Function | [`decode_frame`](../crates/crab-codec/src/frame.rs#L158), then [`decode_adaptive`](../crates/crab-codec/src/frame.rs#L261) |
| In | `payload`; `out`, an empty buffer for the packed samples; `packing`, the number of channels and bits; `samples`, the number for each channel |
| Out | `Some(())` with the samples in `out`, or `None` if the payload is invalid |
| State | a [`RangeDecoder`](../crates/crab-codec/src/coder.rs#L163) for the whole frame, and a [`State`](../crates/crab-codec/src/adaptive.rs#L17) for each channel |
| Specification | sections [3](../SPEC.md#3-frame-payload) and [4](../SPEC.md#4-range-decoder) |

The first byte says which kind of frame it is. Three kinds are not our subject here: `CONSTANT` repeats one moment, `VERBATIM` copies the samples, and `STORED` belongs to the preset `fast`. Ours is 1, `ADAPTIVE`.

The next 29 bytes are the settings from [step E4](#step-e4-write-the-settings-and-make-windows): two solvers, three filters, and two channels that are `DENSE`. The decoder makes exactly those solvers and filters. It doesn't have to know that this is called `normal`.

[`RangeDecoder::new`](../crates/crab-codec/src/coder.rs#L173) gets the other 163,553 bytes, and reads the first 8 of them as one large number, the `offset`. If any channel had skipped values or was amplified, [`read_numberings`](../crates/crab-codec/src/changes.rs#L220) would now read the used values or the factor.

As in step E4, the channels are decoded in pairs, and stereo is one pair. Each pair gets fresh solvers, filters and tables (`states`) and empty `windows`. A pair is decoded up to the end of the frame before the next one starts. This happens in pieces of 4,096 samples for each channel:

```rust
for part in out.chunks_mut(adaptive::WINDOW * packing.moment_bytes()) {
    windows.advance_empty(part.len() / packing.moment_bytes());
    simd::run(CodeWindows {
        coder: &mut coder,
        windows: &mut windows.channels,
        states: &mut states,
        limit,
    });
    changes.undo(&mut coder, &mut corrections, pair, &windows, part);
    …
}
```

The part that is left out stops if the decoder has read more than 8 bytes past the end of the payload. An intact frame never needs more than that ([step D8](#step-d8-undo-the-changes)). Otherwise, a tiny damaged frame could claim a lot of audio, and keep the decoder busy for a long time.

Compare this with the excerpt in step E4. The encoder fills each window with samples, and then calls `CodeWindows`. The decoder makes a window with zeros ([`Windows::advance_empty`](../crates/crab-codec/src/changes.rs#L259)), calls the same `CodeWindows`, and finds the samples in it afterwards:

![The windows of the encoder and the decoder just before our sample](figures/guide-decoder-windows.svg)

*The samples around ours, just before it is decoded. The decoder has the same past, and zeros for everything that it doesn't know yet.*

This figure also shows why [step E5](#step-e5-predict-with-solvers) cuts the windows off: at `at` for the right channel, and one later for the left one, which is already known there. A prediction that used one sample more would see a real value in the encoder, and a 0 in the decoder.

## The loop, seen from the decoder

| | |
|---|---|
| Function | [`CodeWindows::run`](../crates/crab-codec/src/adaptive.rs#L41) |
| In | the same as in the encoder, but `windows` has zeros in place of the new samples, and `coder` is a `RangeDecoder` |
| Out | nothing: the samples are now in `windows` |
| Specification | section [6](../SPEC.md#6-samples) |

These are the same lines as in [the encoder](#the-loop-over-the-samples), without the comments and the rounding:

```rust
let prediction = predictor.predict(own, other, other_error, at, limit);
…
let residual = residuals.code(coder, own[at].wrapping_sub(prediction));
…
let sample = i64::from(prediction.wrapping_add(residual));
own[at] = sample.clamp(-limit, limit - 1) as i32;
predictor.update(kernels, own, other, at);
```

Only the second line does something else, because `coder` is of another type. In the encoder, it writes the residual and returns it. In the decoder, it reads the residual and returns that.

![The numbers of our sample in the decoder, from the payload to the restored sample](figures/guide-decoder-sample.svg)

*Our sample in the decoder. Only the green boxes run other code than in the encoder.*

## Step D5: predict

| | |
|---|---|
| Function | [`Predictor::predict`](../crates/crab-codec/src/predictor.rs#L40) |
| In | `own`, `other`, `other_error`, `at` and `limit`, the same as in the encoder |
| Out | the prediction, in units of 1/256 (`i64`) |
| State | that of steps E5 and E6 |
| Specification | sections [6.1](../SPEC.md#61-least-squares-prediction) and [6.3](../SPEC.md#63-cascade-of-adaptive-filters) |

This is [step E5](#step-e5-predict-with-solvers) and [step E6](#step-e6-predict-with-filters) again. The decoder restored the 50,047 samples before ours, and its solvers and filters learned from each of them. So it has the same coefficients, weights and shares as the encoder had.

**For our sample:** the results are the same too, -585.36 from the solvers and 43.83 from the filters. `CodeWindows::run` then rounds the sum up to -541, as in [step E7](#step-e7-round-and-subtract).

This is also why decoding can't be much faster than encoding. All the work of predicting and learning has to be done again.

## Step D6: read the residual

| | |
|---|---|
| Function | [`ResidualModel::code`](../crates/crab-codec/src/residual.rs#L45), which calls [`RangeDecoder::symbol`](../crates/crab-codec/src/coder.rs#L245) and [`RangeDecoder::raw`](../crates/crab-codec/src/coder.rs#L235) |
| In | `coder`; and `value`, which the decoder ignores |
| Out | the residual (`i32`) |
| State | the averages and tables of step E8; in the coder, `offset` and `range`, both 64 bits |
| Specification | sections [6.4](../SPEC.md#64-residuals), [4.2](../SPEC.md#42-reading-raw-bits) and [4.4](../SPEC.md#44-reading-one-of-16-symbols) |

First the model chooses a split and two tables. It has the same four averages as the encoder: 13.43, 16.08, 19.02 and 20.63. So it also splits after 4 bits, and takes tables 68 and 66. Only then does it ask the coder which quotient comes next.

**What the decoder keeps.** The encoder had `low` and `range`: where the interval starts, and how wide it is. The decoder has the same `range`. In place of `low`, it has `offset`, which tells how far the number in the file lies from the start of the interval. So it doesn't need to know `low` itself.

**Reading the quotient.** The decoder looks in which part of the table the number lies:

```rust
self.range >>= SYMBOL_BITS;
// Only damaged input can exceed the range.
let value = (self.offset / self.range).min((1 << SYMBOL_BITS) - 1) as u16;
let symbol: u16 = ends.iter().map(|&end| u16::from(end <= value)).sum();
```

`value` is a place on the line of 32,768 parts. The quotient is the number of ends that are at or before that place. The code compares all 16 of them. That is faster than a search, because the processor doesn't have to guess where a search will stop.

![The place of the number in the file on the line of the table, and then in the part of the low bits](figures/guide-decoder-symbol.svg)

*The same bars as in step E9, now read instead of written.*

**For our sample:** `value` is 12,782. Only the first end, 8,958, is before that, because the second one is 16,460. So the quotient is 1.

Then the decoder makes its interval smaller in the same way as the encoder did:

```rust
let (start, end) = interval(symbol, ends);
self.offset -= self.range * start;
self.range *= end - start;
self.renormalize();
```

The encoder added `range × start` to `low`, and the decoder subtracts it from `offset`. Now the two tables learn that the quotient was 1, as they did in the encoder.

**Reading the low bits.** `raw` does the same with 16 equal parts. The number in the file lies in part 8, so the low bits are 8. The number of the residual is then 1 × 16 + 8 = 24, and [`from_number`](../crates/crab-codec/src/coder.rs#L138) makes that the residual 12.

**A quotient of 15** means "15 or more". Then the decoder first reads a second symbol from two other tables, and if needed the number of extra bits and the bits themselves, as in [step E8](#step-e8-choose-probabilities). In this frame, that happens 186 times.

**The averages follow at the end.** The four averages move towards the size 12, with the formula of step E8. Without this, the decoder would choose another split or other tables than the encoder at the next samples.

**When bytes go in.** As soon as `range` is smaller than 2^32, the decoder moves both numbers up by 32 bits, and puts the next 4 bytes of the payload in the empty place in `offset` ([`RangeDecoder::renormalize`](../crates/crab-codec/src/coder.rs#L209)). Its `range` is always the same as that of the encoder, so this happens at exactly the same samples. The decoder is always 8 bytes ahead: at our sample it has read 93,320 bytes, and the encoder had written 93,312 after the settings.

**What about the input `value`?** This is not the `value` in the excerpt above. The window has a 0 where our sample will be, so the loop calls this function with 0 - (-541) = 541. That number has no meaning. It is passed on to the coder, which ignores it: the parameter has no name in `RangeDecoder`, so the code can't use it by accident.

## Step D7: restore the sample and learn

| | |
|---|---|
| Function | [`CodeWindows::run`](../crates/crab-codec/src/adaptive.rs#L41), which calls [`Predictor::update`](../crates/crab-codec/src/predictor.rs#L54) |
| In | the prediction and the residual |
| Out | the sample, in its place in the window |
| State | everything that steps E5 and E6 use |
| Specification | sections [6](../SPEC.md#6-samples), [6.1](../SPEC.md#61-least-squares-prediction), [6.2](../SPEC.md#62-updating-the-coefficients) and [6.3](../SPEC.md#63-cascade-of-adaptive-filters) |

**For our sample:**

```
sample = prediction + residual = -541 + 12 = -529
```

This is the exact opposite of the subtraction in [step E7](#step-e7-round-and-subtract), and gives the sample that we started with. It is limited to the possible values, which only matters for damaged input.

The sample goes into the window, in the place of the 0. Then `Predictor::update` does [step E10](#step-e10-learn): the shares, the 944 weights and the 24 + 12 coefficients change in exactly the same way as in the encoder. The coefficients are included because our sample ends a block of 128. Now both are ready for the next sample.

Everything depends on what came before. If one sample were wrong, all later predictions in this frame would be wrong too. That is one reason to keep frames short, and why each has its own checksums.

## Step D8: undo the changes

| | |
|---|---|
| Function | [`Changes::undo`](../crates/crab-codec/src/changes.rs#L171), then [`Changes::copy_channels`](../crates/crab-codec/src/changes.rs#L100) and [`RangeDecoder::finish`](../crates/crab-codec/src/coder.rs#L192) |
| In | `coder`; `corrections`, how each amplified channel is corrected; `pair`, the channels; `windows`, with the decoded numbers |
| Out | `out`, the packed samples of this window |
| Specification | sections [3](../SPEC.md#3-frame-payload), [4](../SPEC.md#4-range-decoder) and [5](../SPEC.md#5-changed-channels) |

`undo` runs after each window, not once at the end. The corrections of a window come directly after its samples in the payload, so they have to be read before the next window. It does the opposite of [step E3](#step-e3-find-changes):

| Channel | How a decoded number becomes a sample |
|---|---|
| `DENSE` | it is the sample |
| `SPARSE` | look up the used value with this number |
| `AMPLIFIED` | multiply by the factor, and add the correction that follows in the payload |
| `COPIED` | copy the channel before it, once the whole frame is decoded |

Then the unused bits are added again as zeros, with a shift. The samples are packed into `out`, first those of the left channel and then those of the right one. Each goes to its own place, so that left and right alternate in `out`.

At the end of the frame, `finish` checks that the whole payload was used. The encoder leaves out zeros at the end, so the decoder may read up to 8 bytes too many.

**In our frame:** both channels are `DENSE` and there are no unused bits, so the samples are only packed. The decoder read 163,560 bytes, 7 more than there were. So the encoder had left out 7 zeros.

## Step D9: check and return the audio

| | |
|---|---|
| Function | [`Decoder::read`](../crates/crab-codec/src/decoder.rs#L176), which calls [`Decoder::accept`](../crates/crab-codec/src/decoder.rs#L295) |
| In | nothing: it uses the state of the `Decoder` |
| Out | a [`Block`](../crates/crab-codec/src/decoder.rs#L16) with interleaved samples (`Vec<i32>`) and their position, or `None` at the end |
| State | the next sample to return, and the hash of the audio so far |
| Specification | sections [2.3](../SPEC.md#23-frames) and [2.4](../SPEC.md#24-footer) |

The thread that decoded the frame first compares the packed samples with the CRC-32 from the frame header:

```rust
let valid = decoded.is_some()
    && (cfg!(fuzzing)
        || crc32fast::hash(&data) == header.audio_checksum);
```

This is the check of the decoder itself. The checksum of the payload showed that the bytes are right. This one shows that the calculations gave the same samples as in the encoder, for example on another processor. The fuzzer skips it, because its damaged frames would otherwise all be refused here.

`read` then takes the oldest frame from the queue. It compares its position with the end of the previous one, so that missing audio is noticed. If a frame in a damaged file starts too early, the part that was already returned is cut off. `accept` adds the packed samples to the BLAKE3 hash, unpacks them, and returns them.

After the last frame comes the footer. It has the number of samples and the hash of all audio, and both must be right. The hash can only be compared if no audio was skipped:

```rust
if let Some(hasher) = &self.hasher
    && hasher.finish() != footer.hash
{
    return Err(Error::HashMismatch);
}
```

**Writing the result.** `crab decode` calls [`write_wav`](../crates/crab-codec/src/wav.rs#L342). If the original was a WAV file, that file is restored byte for byte, including everything around the audio, and compared with its own hash. Our recording was a FLAC file, so it becomes a new WAV file: a header of 44 bytes and 882,000 bytes of audio.

### If something is damaged

Each part of the file has its own check, except the line of text, which is only for people. So the decoder can tell what is wrong and continue with the rest. Section [2.5](../SPEC.md#25-damaged-files) of the specification has the rules.

| Check | Covers | If it fails |
|---|---|---|
| checksum of the file header | format and frame length | the copy in the footer can be used |
| checksum of a metadata block | tags, pictures and so on | that block is left out |
| checksum of the frame header | position and sizes | search for the next marker |
| CRC-32 of the payload | the compressed frame | search for the next marker |
| CRC-32 of the samples | the result of decoding | the frame is left out, as when its payload can't be decoded |
| checksum of the footer | length, hash and frame sizes | the file counts as incomplete |
| last 8 bytes: size of the footer and `BARC` | finding the footer from the end | an error, but no audio is lost |
| BLAKE3 hash | all audio in the file | the audio is not what was encoded |

If a frame is missing, `read` returns `DamagedAudio`, an [`Error`](../crates/crab-codec/src/error.rs#L6), with the first missing position and the first one after the damage. The next call continues with the audio after the damage. So a damaged spot costs at most the frames that it touches, here 2 seconds each. `crab decode` stops at the first problem, unless it gets the option `--salvage`. Then it writes everything that is intact, with silence in place of what is missing.

## Why this is lossless

Both parts use rounded predictions, floating-point numbers and guesses. Still, every sample comes back exactly. This is the reasoning, with the place in the code for each part. It is about `ADAPTIVE` frames, because `CONSTANT` and `VERBATIM` frames contain the samples themselves.

![Encoder and decoder run the same loop with the same state, and differ only in one step](figures/guide-mirror.svg)

*Both sides at our sample.*

**1. A wrong prediction does no harm.** The file has `sample - prediction`, and the decoder calculates `prediction + residual`. For whole numbers, that is always the sample again, however bad the prediction is. A bad prediction only costs more bits. The decoder also limits the result to the values that the bit depth allows. That changes nothing, because [step E1](#step-e1-fill-a-frame) refuses all other samples, and the changes of [step E3](#step-e3-find-changes) keep them within the limits. For amplified channels, even a limited number would do no harm: the encoder calculates the corrections afterwards, from the numbers that the decoder will have.

**2. Both sides make the same prediction.** This is the hardest requirement. It holds step by step:

- At the start of a frame, both sides have the same state: the settings from the payload, and starting values that are part of the format. The coefficients and weights start at 0, the shares in the mix at 1, the averages of the errors at small fixed values, and the tables with a guess.
- If the state is the same before a sample, then the prediction and the tables are the same. So the decoder reads the right residual (see point 6), and gets the right sample.
- Both sides learn from that same sample, so the state is the same before the next one.

So if it goes right for one sample, it goes right for the next one, up to the end of the frame.

**3. Predictions use only what the decoder knows.** In the encoder, the window also holds the real sample and those after it. A predictor that looked at them would work perfectly in the encoder, and fail in the decoder. This is where a bug could really break CRAB, so look closely at the three inputs:

- **Samples:** `LeastSquares::predict` first cuts the windows to `own[..at]` and `other[..at + self.ahead]`. Here `ahead` is 1 only for the second channel of a pair, because the first one is decoded just before it.
- **Errors of the other channel:** `other_error` belongs to the latest sample of the other channel that was already coded. Again, that is the same moment for the second channel, and the moment before for the first one.
- **Split and tables:** `ResidualModel::code` does have the residual, but chooses both from the averages before it looks at it.

**4. It is the same code.** The trait [`Coder`](../crates/crab-codec/src/coder.rs#L13) has the same functions for encoding and decoding. The encoder writes the value that it is given. The decoder ignores that value, and returns the one that it reads. So `CodeWindows::run`, `ResidualModel::code` and all predictors exist only once. A change to them always changes both sides. Only the long sums have several versions, for different processors (see point 5).

**5. The same calculations on every computer.** Floating-point numbers are rounded, but the IEEE 754 standard says exactly how for `+`, `-`, `×`, `÷` and the square root. CRAB uses only those, together with cutting off the fraction and converting between types of numbers, which are just as strictly defined (a number that is too large for a whole number type becomes the largest one that fits), always in a fixed order. This holds for the filters, the solvers, the probability tables, and undoing an amplification. Three things need extra care:

- **Fused multiply-add** rounds differently and isn't available everywhere, so CRAB avoids it.
- **Vectors** change the order of a sum. That is why the 16 separate sums in `Kernels::adapt` are part of the format. A processor with short vectors gets the same result as one with long vectors.
- **Tiny numbers** are replaced by 0 on some processors, if a program asks for that. The calculations are designed so that this doesn't change the result. For example, `age` itself replaces sums below 2^-63 by 0.

**6. The coder loses nothing.** Each residual becomes a quotient and low bits, and back. Each of them has its own part of the range, never empty and never shared, so the decoder can always tell which one it was. It also always finds the number in the right part. Each new interval lies inside the one before it, and `finish` chooses a number inside the last interval, so that number lies in all of them. The bytes that `finish` leaves out are zeros, which the decoder adds again.

**7. The changes of step E3 can be undone,** with corrections where that would not be exact.

### And if there is a bug?

Reasoning is good, but checking is better:

- **While encoding:** after writing a file, `crab encode` reads it back, decodes it, and compares it with the hash of the original audio ([`encode_file`](../crates/crab-cli/src/convert.rs#L33)). The file only gets its final name if that succeeds. This check is part of the command line program, not of the library. It is skipped with `--no-verify`, and when the output goes to a pipe, which can't be read back. It uses the same code on the same computer, so it can't find differences between computers. The last two points below are there for that.
- **While decoding:** the CRC-32 of every frame and the BLAKE3 hash of the whole file are compared with the decoded samples.
- **In the tests:** `all_processors_give_the_same_frame` compares the versions for different processors, and the fuzzer sends random audio through the encoder and back.
- **With a second program:** the reference decoder was written from the specification, in another language, and gives the same samples.

## Functions in this guide

| Step | Function | In one line |
|---|---|---|
| E1 | [`Encoder::write`](../crates/crab-codec/src/encoder.rs#L142) | samples to packed frames |
| E1 | [`Encoder::start_frame`](../crates/crab-codec/src/encoder.rs#L232) | packed frame to a job in the pool |
| E2 | [`encode_frame`](../crates/crab-codec/src/frame.rs#L25) | packed frame to payload |
| E3 | [`find_changes`](../crates/crab-codec/src/candidates.rs#L11) | packed frame to `Changes` |
| E4 | [`Audio::encode_adaptive`](../crates/crab-codec/src/frame.rs#L107) | packed frame and `Changes` to payload |
| E4 | [`Changes::apply`](../crates/crab-codec/src/changes.rs#L155) | packed samples to numbers in a window |
| E5–E10 | [`CodeWindows::run`](../crates/crab-codec/src/adaptive.rs#L41) | one window to bits |
| E5–E6 | [`Predictor::predict`](../crates/crab-codec/src/predictor.rs#L40) | past samples to a prediction |
| E5 | [`LeastSquares::predict`](../crates/crab-codec/src/least_squares.rs#L100) | past samples to the first prediction |
| E6 | [`Cascade::predict`](../crates/crab-codec/src/predictor.rs#L85) | past errors to the second prediction |
| E8 | [`ResidualModel::code`](../crates/crab-codec/src/residual.rs#L45) | residual to quotient and low bits |
| E8 | [`code`](../crates/crab-codec/src/choice.rs#L97) | quotient to a part of the range |
| E9 | [`RangeEncoder::symbol`](../crates/crab-codec/src/coder.rs#L121) | part of the range to bytes |
| E9 | [`RangeEncoder::raw`](../crates/crab-codec/src/coder.rs#L112) | low bits to bytes |
| E10 | [`Predictor::update`](../crates/crab-codec/src/predictor.rs#L54) | real sample to new state |
| E10 | [`Filter::update`](../crates/crab-codec/src/filter.rs#L74) | error to new weights |
| E10 | [`LeastSquares::update`](../crates/crab-codec/src/least_squares.rs#L128) | block of samples to new coefficients |
| E11 | [`RangeEncoder::finish`](../crates/crab-codec/src/coder.rs#L47) | last bytes of the payload |
| E11 | [`FrameHeader::new`](../crates/crab-codec/src/container.rs#L204) | payload to header with checksums |
| E11 | [`Encoder::write_frame`](../crates/crab-codec/src/encoder.rs#L268) | finished frames to the file, in order |
| D1 | [`Decoder::open`](../crates/crab-codec/src/decoder.rs#L105) | start of the file to format and metadata |
| D2 | [`Source::next_item`](../crates/crab-codec/src/container.rs#L466) | bytes of the file to a frame |
| D3 | [`Decoder::read_ahead`](../crates/crab-codec/src/decoder.rs#L230) | frames to jobs in the pool |
| D4 | [`decode_frame`](../crates/crab-codec/src/frame.rs#L158) | payload to packed samples |
| D4 | [`decode_adaptive`](../crates/crab-codec/src/frame.rs#L261) | settings and range-coded data to packed samples |
| D5–D7 | [`CodeWindows::run`](../crates/crab-codec/src/adaptive.rs#L41) | bits to one window |
| D5 | [`Predictor::predict`](../crates/crab-codec/src/predictor.rs#L40) | past samples to a prediction |
| D6 | [`ResidualModel::code`](../crates/crab-codec/src/residual.rs#L45) | quotient and low bits to a residual |
| D6 | [`RangeDecoder::symbol`](../crates/crab-codec/src/coder.rs#L245) | place in the range to a quotient |
| D6 | [`RangeDecoder::raw`](../crates/crab-codec/src/coder.rs#L235) | place in the range to low bits |
| D7 | [`Predictor::update`](../crates/crab-codec/src/predictor.rs#L54) | restored sample to new state |
| D8 | [`Changes::undo`](../crates/crab-codec/src/changes.rs#L171) | numbers in a window to packed samples |
| D8 | [`Changes::copy_channels`](../crates/crab-codec/src/changes.rs#L100) | copied channels to packed samples |
| D8 | [`RangeDecoder::finish`](../crates/crab-codec/src/coder.rs#L192) | whether the payload was used completely |
| D9 | [`Decoder::read`](../crates/crab-codec/src/decoder.rs#L176) | finished frames to samples in order |
| D9 | [`Decoder::accept`](../crates/crab-codec/src/decoder.rs#L295) | packed samples to a `Block`, and to the hash |

## Keeping this guide up to date

`python3 tools/documentation/build.py` makes the web page and the figures. It also finds the line of every function that the guide links to, and stops if a function, an excerpt or an important number no longer matches the code. After a change to the codec, add `--trace` to record the frame again, which takes about a minute.
