# How CRAB works

CRAB makes audio files smaller without losing anything. After decoding, every single number of the recording is the same as before. This document explains how that is possible, one step at a time. You need to know a little about digital audio, but nothing about compression.

The short version:

1. Sound changes gradually, so the recent past says a lot about what comes next. CRAB **predicts** each number from the ones before it.
2. The prediction is never perfect, so CRAB stores the **error**: the difference between the prediction and the real number.
3. Errors are much smaller than the original numbers. **Entropy coding** writes small, common numbers in few bits.
4. The decoder makes exactly the same predictions, adds the errors, and has the original recording back.

![The steps of the encoder, and the same steps back for the decoder](figures/pipeline.svg)

*The encoder and the decoder do the same steps in opposite order. The prediction in the middle is identical in both.*

## About this document

Every chapter has two kinds of sections:

- **General** explains an idea that many audio codecs use. It stays true when CRAB changes.
- **CRAB** describes the choices that CRAB makes. Check these sections after a change to the codec. [What to update](#what-to-update) lists the source files that belong to each chapter.

Most CRAB sections end with a comparison. **Similar** names other codecs that do the same, and **Different** says where they don't. **Unique** marks the few things that we have not found in any other lossless audio codec.

The chapters follow the audio through the encoder:

- [Digital audio](#digital-audio): how sound becomes numbers
- [Frames](#frames): cutting the audio into pieces
- [Prediction](#prediction): guessing each sample from the past
- [Adaptive prediction](#adaptive-prediction): how `normal` and `max` keep learning
- [Stored coefficients](#stored-coefficients): how `fast` does it
- [Entropy coding](#entropy-coding): writing the errors in few bits
- [The file](#the-file): where everything goes
- [Many cores](#many-cores): doing more at the same time
- [Presets](#presets): size against speed
- [CRAB and other codecs](#crab-and-other-codecs): what is new and what is not

New terms are in **bold** where they are explained. The [glossary](#glossary) lists them all.

Most figures show a real recording: five seconds of a live violin concert, `testdata/audio/violin-live-16bit.flac`, by Yael Bat-Shimon and Ariel Burger ([CC BY 3.0](https://creativecommons.org/licenses/by/3.0/)). The numbers in those figures are what CRAB really calculates for it. Another recording gives other numbers. The captions say which figures are only a sketch.

This document explains the ideas. [SPEC.md](../SPEC.md) has the exact rules, and is right if the two differ.

## Digital audio

### General: from sound to numbers

Sound is air that vibrates. A microphone turns the vibration into an electrical signal, a wave that goes up and down. To store it, a computer measures the height of the wave many thousands of times per second. Each measurement is a **sample**: one whole number.

![A smooth sound wave with evenly spaced dots that mark the samples](figures/samples.svg)

*One millisecond of the recording. The grey line is the sound wave, drawn through the samples, and each blue dot is a sample. Only the dots are stored.*

These terms describe a digital recording:

- **Sample rate:** the number of samples per second. A CD has 44,100 per second, written as 44.1 kHz.
- **Bit:** the smallest piece of information, a 0 or a 1. Eight bits are a **byte**.
- **Bits per sample**, or **bit depth:** how precisely each sample is measured. With 16 bits there are 65,536 possible values, from -32,768 to 32,767. With 24 bits there are almost 17 million.
- **Channel:** one of the signals that play at the same time. Stereo has two, left and right.
- **Bitrate:** the number of bits for each second of audio. A CD has 44,100 × 16 × 2, which is about 1,411 kilobits per second (kbit/s).

A **WAV** file stores all samples one after the other, without compression. Its bitrate is the same for silence and for a full orchestra.

### General: lossy and lossless

A **codec** is a program that encodes audio into a smaller form, and decodes it again. The part that makes the file is the **encoder**, and the part that reads it is the **decoder**. There are two kinds:

- A **lossy** codec, such as MP3 or AAC, throws away details that people hardly hear. The files are very small, but the original is gone.
- A **lossless** codec, such as FLAC or CRAB, keeps everything. It only finds a shorter way to write down the same numbers. Files usually end up at 40 to 70% of the original size.

For a lossless codec, the bitrate says nothing about the quality, because the quality is always that of the original. It only says how hard the recording was to compress. Quiet and simple music gets a low bitrate, and loud or noisy music a high one.

### CRAB: what it accepts

- Whole-number samples of 8 to 24 bits, and 1 to 8 channels.
- WAV files are restored byte for byte, including everything in the file that is not audio.
- FLAC files are accepted as input. The audio and the tags are kept, but the FLAC file itself can't be restored.

The violin recording needs 882,000 bytes without compression, 470,511 bytes as the FLAC file in this project, and 418,169 bytes with CRAB's normal preset.

> **Similar:** WavPack, Monkey's Audio, OptimFROG and Sac also restore a WAV file byte for byte. FLAC does so with the option `--keep-foreign-metadata`.
>
> **Different:** some codecs accept more. FLAC, WavPack, Monkey's Audio and OptimFROG support 32-bit samples, and CRAB doesn't yet.

## Frames

### General: cutting the audio into pieces

Most codecs cut the audio into pieces and compress each one on its own. Such a piece is a **frame**. This has three advantages:

- **Seeking:** a player can start in the middle of a song. It only needs to decode the frame at that position.
- **Damage stays local:** if a few bytes of the file are damaged, only that frame is lost.
- **Parallel work:** different processor cores can work on different frames at the same time. A **core** is a part of the processor that runs a program on its own, and most computers have several.

There is a price. At the start of a frame, the codec knows nothing about the audio yet, so the first predictions are poor. Short frames cost more space for that reason. Long frames take more memory, and seeking is slower.

### CRAB: frames of two or four seconds

![Five seconds of audio, cut into frames that each go to another processor core](figures/frames.svg)

*With frames of two seconds, the recording gets three frames. The last one is shorter.*

- A frame has **2 seconds** of audio, or **4 seconds** with the preset `max`, but at least 16,384 samples per channel. That is long for a codec: FLAC frames usually have about 0.1 seconds. CRAB learns while it works, so it needs the length to make learning worthwhile. The long filters of `max` learn most slowly, so they gain most from longer frames.
- Frames don't depend on each other in any way. Both encoding and decoding use all cores of the computer.
- All frames have the same length, except the last one.

Before the real work starts, the encoder looks for five special cases:

- **Constant frame:** every channel has one single value for the whole frame, such as digital silence. Only that value is stored.
- **Unused bits:** some recordings claim 24 bits, but the lowest 8 are always zero. CRAB removes bits that are zero in the whole frame, and the decoder puts them back.
- **Unused values:** in some recordings, certain values never occur. CRAB can store a list of the values that do occur and number those from low to high. The numbers are smaller, and closer together.
- **Amplification:** a list is often too long, especially for 24-bit audio. But if a recording was made louder afterwards, the values follow a simple rule: with a factor of 3.16, they are about 3.16 apart. CRAB finds the factor and stores the samples from before, which are smaller. The decoder makes them louder again, in exactly the way the original program did. Where the result still differs, such as at peaks that were cut off, CRAB stores a correction.
- **Copies:** in a mono recording that was stored as stereo, both channels are the same. CRAB stores such a channel only once.

For unused values and amplification, the encoder often can't know in advance what gives the smallest file. It then compresses a quarter of the frame in each way, also without changes, and uses the way that seems to give the smallest result. The slower presets compare with a simple version of their method, which takes less time. If nearly all samples fit one factor, and it explains all unused values, there is no doubt, and the encoder skips the comparison.

If nothing helps, as with pure noise, the samples are stored as they are. This is a **verbatim** frame. It makes sure that a frame never gets much larger than the original audio.

> **Similar:** all of these codecs cut the audio into pieces. FLAC also has constant and verbatim frames, and removes unused bits. Sac also renumbers unused values. FLAC can store the difference between two channels, which takes almost no space if they are equal.
>
> **Different:** the length. FLAC usually takes about 0.1 seconds and WavPack about 0.5. Monkey's Audio goes up to about 27 seconds. FLAC has nothing for unused values or amplification. In our test with an amplified concert, none of the other codecs came close to the size that CRAB reaches by undoing it.

## Prediction

### General: guess first, then store the error

Look at the wave in the [first figure](#general-from-sound-to-numbers). If you cover the last dot, you can guess quite well where it must be. That guess is a **prediction**, and the part of a codec that makes it is the **predictor**.

The difference between the real sample and the prediction is the **prediction error**. It is also called the **residual**, which means "what is left over":

```text
encoder:   error  = sample - prediction
decoder:   sample = error + prediction
```

This works only if both sides make *exactly* the same prediction. So the predictor may use only what the decoder already has: the samples before this one. And both must do the calculation in exactly the same way, to the last digit.

![A stretch of audio, and below it what is left after the prediction](figures/prediction.svg)

*Ten milliseconds of the right channel. The errors are so small that they look like a flat line on the same scale. They are not zero, and they must all be stored.*

Nothing has been compressed yet: there are as many errors as there were samples. But small numbers can be written in fewer bits, as the chapter about [entropy coding](#entropy-coding) explains.

### General: linear prediction

The simplest prediction is "the same as the previous sample". A better one also looks at the direction: if the wave has just gone up by 100, it probably goes up again. That can be written as:

```text
prediction = 2 × previous sample - 1 × the one before that
```

This is **linear prediction**: multiply some past samples by fixed numbers, and add the results. The fixed numbers are the **coefficients**, here 2 and -1. The number of coefficients is the **order** of the predictor. With more coefficients, a predictor can follow more complicated sounds, such as several instruments together.

A **filter** is the general name for this kind of calculation, where each output is a weighted sum of recent inputs. The bass and treble controls of an amplifier are filters too.

### General: least squares

What are the best coefficients? That is different for each piece of music, so the codec has to calculate them. The usual method is **least squares**: choose the coefficients for which the sum of all *squared* errors is as small as possible.

![Each dot is a sample plotted against the one before it](figures/scatter.svg)

*The simplest case, with one coefficient. Each dot shows a sample and the one before it, for about 6 milliseconds. The orange lines are some of the largest errors.*

Why the squares, and not the errors themselves?

- Positive and negative errors can't cancel each other out.
- A large error counts extra. One error of 10 is worse than ten errors of 1.
- There is a direct way to calculate the answer. No trial and error is needed.

That direct way needs only sums. For each pair of inputs, multiply them and add up the results over all samples. These **sums of products** say how strongly the inputs are related. They lead to a set of equations, one for each coefficient. The solution of those equations gives the best coefficients.

### General: how many coefficients

![The average error drops steeply with the first few coefficients](figures/orders.svg)

*The average error in 0.2 seconds of the right channel, for the best possible coefficients. Each step on the vertical axis is half of the one above it.*

The first few coefficients do most of the work. After that, each one helps less, and it costs time and sometimes space. Every codec has to choose where to stop.

As a rule of thumb, **an error that is half as large costs one bit less** per sample.

### CRAB: pairs of channels

The left and right channels of a recording are often alike, because both microphones hear the same music. Many codecs therefore store the difference between left and right. CRAB does something else. It gives the predictor samples of both channels, and least squares finds out how much each of them helps.

![Which samples of both channels each prediction uses](figures/pair.svg)

*A sketch of the samples that a prediction uses. The orange question mark is the sample to predict.*

- Channels are handled in pairs: 1 and 2, 3 and 4, and so on. If one is left over, it is predicted on its own.
- Each prediction uses half as many samples of the other channel as of its own.
- At each moment, the first channel is coded first. The second channel can then use the first channel's *current* sample, which is usually the most useful one.

The figure in the [previous section](#general-how-many-coefficients) shows the effect: with both channels, the average error in this recording goes from 78 to 62.

> **Similar:** Sac does almost the same: it predicts from both channels, and its second channel sees the current sample of the first. OptimFROG also has a mode with stereo prediction. WavPack and Monkey's Audio let their filters look at the other channel.
>
> **Different:** there is no separate step for stereo. FLAC, WavPack and Monkey's Audio can all store a difference between the channels, and FLAC does nothing else with stereo.

### CRAB: two ways to predict

There are two ways to give the decoder the coefficients, and CRAB has both:

| | Stored coefficients | Adaptive prediction |
| --- | --- | --- |
| Preset | `fast` | `normal` and `max` |
| Who calculates the coefficients | Only the encoder | The encoder and the decoder |
| Are they in the file? | Yes | No |
| How often they change | Once per block | All the time |
| Decoding | Fast | As much work as encoding |
| File size | Small | Smaller |

FLAC also stores its coefficients. The next two chapters explain both ways.

> **Similar:** MPEG-4 ALS also has both ways in one format: stored coefficients, and an adaptive mode called RLS-LMS. FLAC only stores coefficients. WavPack, Monkey's Audio and Sac are adaptive.

## Adaptive prediction

This chapter is about the presets `normal` and `max`.

### General: learning from the past

An **adaptive** predictor changes while it works. After each sample, it compares its prediction with the real value and adjusts itself. The decoder knows the real value too as soon as it has decoded the sample. So it can make exactly the same adjustments, and nothing about the predictor has to be stored in the file.

This is called **backward adaptation**, because it looks only at the past. It has two consequences:

- Coefficients cost no space, so there can be many, and they can change often.
- The decoder has to do all of the same work. It takes about as long as the encoder.

The errors of one step can go to another predictor, which tries to find what the first one missed. Several predictors in a row are a **cascade**. Monkey's Audio works in a way like this too.

### CRAB: step 1, the solvers

A **solver** calculates the best coefficients with [least squares](#general-least-squares), from the audio that was just coded. When the next 128 samples are done, it adds them to its sums of products and calculates new coefficients. At the start of a frame, it does this sooner: after 16, 32 and 64 samples.

Music changes, so old audio should count less than new audio. Before a solver adds a new block, it makes the old sums a bit smaller. This is its **memory**. A long memory gives calm, precise coefficients. A short memory follows quick changes.

![How much older blocks count for a long memory and a short memory](figures/memory.svg)

*The two solvers of the preset `normal`. The height of each bar shows how much that block counts.*

Loud and unpredictable moments would have too much influence on the sums, because large errors weigh so much in least squares. So a block that was hard to predict counts for less.

No single memory is right for all music, so CRAB runs several solvers side by side:

- `normal` has two, and `max` has four. They differ in the number of coefficients, in memory, and in how often they calculate.
- For each sample, all solvers make a prediction, and CRAB takes a weighted average. A solver with small errors in the last samples counts for much more than one with large errors.

> **Similar:** Sac also solves least squares again and again, with a memory that fades. The adaptive mode of MPEG-4 ALS uses recursive least squares (RLS), another way to get such an answer. Monkey's Audio and WavPack don't use least squares.
>
> **Different:** Sac can calculate new coefficients after every sample. CRAB does it once per block, which is much less work.
>
> **Unique, as far as we know:** several solvers with different memories side by side, weighted by their latest errors. Sac and MPEG-4 ALS have one for each channel.

### CRAB: step 2, the adaptive filters

The solvers look back at most 32 samples, less than a millisecond. But a tone of a violin or a piano goes on much longer. The second step finds such patterns, in what the solvers left over.

Its filters look back much further: up to 512 samples for `normal`, and 1,024 for `max`. Least squares would be far too slow for that many. An **adaptive filter** uses a simpler method, known as **LMS**, for "least mean squares". It never calculates the best answer. After every sample, it moves each of its coefficients a small step in the right direction. Here the coefficients are called **weights**, and each place in the filter is a **tap**.

![A filter multiplies recent inputs by weights and adds them, and its error adjusts the weights](figures/filter.svg)

*A sketch of an adaptive filter with 8 taps.*

- **How large is a step?** That is the **learning rate**. If it is too small, the filter learns slowly. If it is too large, the filter becomes nervous and makes errors of its own. CRAB divides the step by the loudness of the input, so that quiet and loud music learn equally fast. This is called **normalized** LMS, or NLMS.
- **A few very large errors must not spoil what a filter has learned.** So it learns no more from an error than from one of four times the recent average.
- **The filters form a cascade.** The longest one comes first, and each filter predicts what the one before it left over. `normal` has three filters and `max` has five.
- **The longest filters also see the other channel:** what the solvers left over there. These are the first two, both in `normal` and in `max`.
- **Learning is one sample late.** The weights learn from the error of the sample before the last one. That makes the prediction hardly worse. In return, the processor can work on two steps at the same time.
- **The filters don't count equally.** Each has its own factor between 0 and 2 that says how much its prediction counts. These factors adapt as well.

![The average size of what is left after each step](figures/cascade.svg)

*The average size of the numbers in the right channel, with the preset `normal`. The solvers do most of the work, and the filters take away another 46%.*

> **Similar:** this is the best-known part of strong lossless codecs. Sac and MPEG-4 ALS also put a cascade of NLMS filters after least squares, and also learn how much each filter counts. Monkey's Audio has a cascade of up to three long filters. Sac's second step also sees the other channel.
>
> **Different:** Monkey's Audio and WavPack learn mostly from the *sign* of the numbers, which is simpler and faster. Sac adds a third step that corrects what the first two get wrong on average, and CRAB has nothing like it.
>
> **Unique, as far as we know:** learning one sample late, to be faster. The idea itself is known from chip design, as "delayed LMS", but we know of no other audio codec that uses it.

### CRAB: one sample from start to end

This is a real sample from the recording, with the preset `normal`:

| Step | Value |
| --- | ---: |
| First solver | 383.3 |
| Second solver | 390.5 |
| Average, where the solver with the smallest errors counts most | 386.4 |
| The three filters together add | 90.4 |
| Prediction, rounded up to a whole number | 477 |
| The real sample | 520 |
| **Error that is stored** | **43** |

### CRAB: the same result on every computer

The encoder and the decoder must get exactly the same prediction, even on different processors. That is not obvious. Numbers with decimals are rounded in a computer, and the order of the calculations changes the rounding.

CRAB uses only operations for which a worldwide standard (IEEE 754) fixes every digit of the result: add, subtract, multiply, divide and square root. The specification also fixes their order. The tests run on processors from Intel or AMD (x86-64) and on ARM64, and compare every byte.

> **Similar:** every lossless codec needs this. FLAC, WavPack and Monkey's Audio predict with whole numbers only, and so does CRAB's preset `fast`.
>
> **Different:** `normal` and `max` use numbers with decimals, and still promise the same result everywhere. Sac uses them too, but warns that another computer or compiler might give another result.

## Stored coefficients

This chapter is about the preset `fast`.

### General: coefficients in the file

The encoder can also calculate the best coefficients in advance, and put them in the file. This is **forward adaptation**. The decoder only has to multiply and add, so it is much faster.

The coefficients take space, so there is a balance. The audio is cut into **blocks**, and each block has its own coefficients. Short blocks follow the music better. Long blocks spend less space on coefficients.

### CRAB: blocks that fit the music

![How the encoder divided the first frame into blocks, and the coefficients of one block](figures/blocks.svg)

*Above: the first frame of the recording, with alternating colours for its blocks. The music sets their lengths. Below: the coefficients of one block.*

- The frame is cut into parts of 16,384 samples. The encoder can cut each part in half, and each half again, down to blocks of 1,024 samples. It cuts only if that makes the file smaller.
- Each channel in a block has at most 32 coefficients for its own samples and 16 for the other channel. The encoder chooses the number for each block.
- Coefficients are rounded before they are stored. The encoder also chooses how precisely.
- The encoder doesn't try all of these choices out. It calculates from the sums of products how large the errors would be with every number of coefficients, and takes the choice with the smallest estimated size.
- The decoder uses only whole numbers for this preset. That is fast, and always exact.

> **Similar:** this is the classic design. FLAC also stores rounded coefficients for each block, also at most 32. MPEG-4 ALS also makes blocks by cutting in half, again and again. OptimFROG also has a mode that stores coefficients for both channels.
>
> **Different:** FLAC never uses the other channel in a prediction, and its usual encoder uses one block length for the whole file.

## Entropy coding

At this point, each sample has become an error, and most errors are small. The last step writes them down in as few bits as possible.

### General: common things get short codes

In Morse code, the common letter E is one dot, and the rare letter Q is four signs long. **Entropy coding** uses the same idea: what happens often gets a short code, and what is rare gets a long one.

![Prediction errors are concentrated around zero, and samples are spread out](figures/histogram.svg)

*How often each value occurs in the right channel. Both areas are equally large, but the samples go on far outside the figure, to beyond -7,000 and 7,000.*

How short can the codes be? That depends on the **probability**, which says how likely something is. The ideal length is:

| Probability | Example | Ideal length |
| --- | --- | ---: |
| 1 in 2 | Heads or tails | 1 bit |
| 1 in 4 | One of four equal cards | 2 bits |
| 1 in 256 | One of 256 equal values | 8 bits |
| 99 in 100 | Something almost certain | 0.014 bits |

Each time something is half as likely, it costs one bit more. The average length over all values is the **entropy**. It measures how unpredictable the numbers are, and no code can do better on average with those probabilities. In this recording, the entropy is about 12.6 bits for a sample and 7.7 bits for a prediction error. That difference is the gain of the prediction.

A codec therefore needs two things: good probabilities, called the **model**, and a **coder** that turns them into bits.

### General: fractions of a bit

A code of whole bits can't use the 0.014 bits from the table. Two kinds of coders can, by spreading the cost over many values.

A **range coder** works with an interval, a piece of a line between two numbers. Each possible value gets a part of the interval as large as its probability. The coder takes the part of the value that really occurs, and divides that part again for the next value.

![A range is divided again and again, by the probability of each symbol](figures/intervals.svg)

*An example with three possible values, A, B and C. In the end, one number stands for the whole message.*

A likely value hardly makes the interval smaller, so it costs almost nothing. The decoder sees in which part the number lies, and knows which value was coded.

An **asymmetric numeral system**, or **ANS**, gets the same result in another way. It keeps everything in one large whole number, the **state**. A likely value makes the state grow only a little, and a rare value makes it grow a lot. Decoding is very fast. The drawback is that the encoder has to work backwards, from the last value to the first. That is difficult if the probabilities change with every value.

FLAC uses a simpler method, the **Rice code**. It always uses whole bits, and one setting for a group of values. That is fast, but costs a bit more space.

### CRAB: splitting the errors

Errors can be large, and it isn't practical to learn a probability for each possible value. So CRAB splits each one:

![A prediction error becomes a number whose highest bits are modelled and whose low bits are not](figures/split.svg)

*The error of 43 from the example above, with the number of bits that it really took.*

1. **Remove the sign.** The errors 0, -1, 1, -2, 2 become 0, 1, 2, 3, 4. Small errors stay small numbers. This is often called **zigzag** coding.
2. **Split off the low bits.** CRAB looks at the size of the latest errors to choose how many. Low bits are practically random, so they are stored as they are.
3. **Code the rest with probabilities.** What remains is the **quotient**, usually a small number. It is coded as one of 16 symbols: 0 to 14, or 15 for "larger, and more follows".

> **Similar:** nearly all lossless codecs remove the sign and split off low bits. FLAC does so with its Rice code, and Monkey's Audio also uses a range coder for the high part.
>
> **Different:** FLAC stores the number of low bits in the file. CRAB derives it from the latest errors, as Monkey's Audio does.

### CRAB: which probabilities

Errors come in groups: after a few large ones, the next is probably large as well. CRAB keeps averages of the size of the latest errors, and chooses a table of probabilities that belongs to them. The situation that decides which table is used is the **context**.

| | `normal` and `max` | `fast` |
| --- | --- | --- |
| Averages | 4: over about 4, 16, 64 and 512 errors | 2: over about 8 and 64 errors |
| Tables | 2 sets of 192. Each error uses the average of one table from both sets | 60 |
| Where they come from | Learned within each frame, from a simple starting point | Fixed. They were made once, from many recordings |
| Coder | Range coder | ANS |

The learned tables fit the recording better, but take more time. The fixed tables are part of the format, so they can't change without a new format version.

With `fast`, each channel has its own ANS state, a **lane**. The processor can work on both channels at the same time, although they share one row of bytes:

![Two lanes take turns to read from one stream](figures/lanes.svg)

*A sketch of two lanes. L1 is the first error of the left channel, R1 the first of the right one.*

> **Similar:** learning probabilities for each context is common in strong general compressors, and Sac does it too. Monkey's Audio uses fixed tables with a range coder, comparable to `fast`.
>
> **Different:** FLAC has no tables at all. Sac codes its errors bit by bit, and CRAB one symbol at a time, which is faster.
>
> **Unique, as far as we know:** ANS in a lossless audio codec, with one lane for each channel. ANS itself is widely used, for example in Zstandard.

## The file

### General: more than audio

A codec's **format** describes what a file looks like, byte by byte. Besides the audio there are usually:

- **Metadata:** information about the audio, such as **tags** with the title and artist, and pictures.
- **Checksums:** small numbers that are calculated from the data. The decoder calculates them again. If one is different, the data was damaged.
- A **hash:** a much longer checksum. In practice, two different recordings never have the same hash.
- An **index**, which says where each frame starts.

### CRAB: layout

![The parts of a CRAB file from start to end](figures/file.svg)

*A CRAB file, and what each frame contains.*

- **The summary** is one line of text for people, with the version, the preset, the length and the compression. `head -n 1 song.crab` shows it, also on a computer without CRAB. Decoders ignore it.
- **The header** has the sample rate, the number of bits and channels, and the length of the frames.
- **Metadata blocks** hold tags, pictures, cue sheets and empty space for later changes. For a WAV file, one block holds everything outside the audio, so that the file can be restored byte for byte.
- **Each frame** starts with a fixed marker of four bytes, and so does each metadata block. If a part of the file is damaged, the decoder looks for the next marker and continues there. After a few numbers about the frame comes the coded audio, the **payload**.
- **The footer** has the index, a copy of the header, and a hash of all audio. It comes last, because the encoder doesn't know the sizes of the frames before they are done. That way it can also write to another program instead of a file.

CRAB uses **CRC-32** for its checksums and **BLAKE3** for its hash.

> **Similar:** a header, blocks of metadata, and frames with a marker and a checksum, as in FLAC. FLAC also stores a hash of the audio, with MD5 instead of BLAKE3.
>
> **Different:** few audio formats start with a readable line. One that does is NIST SPHERE, which is used for speech. In CRAB, the complete index is at the end, together with a copy of the header. FLAC has an optional seek table at the start, which usually lists only some positions.

### CRAB: is the result really the same?

There are four checks:

- When `crab encode` makes a file, it also decodes the file and compares the result with the original.
- When decoding, the checksum of every frame is checked first, to find damage in the file.
- After decoding, each frame has a second checksum for the audio itself, and there is a hash of all audio at the end. These would show that a decoder calculates differently. The checksums also work when only a part of the file is decoded.
- `crab test` does those checks without writing a file.

> **Similar:** FLAC also checks each frame and a hash of all audio, and has `flac --test`. Its encoder can check its own work with the option `--verify`.
>
> **Different:** FLAC has no checksum of the decoded audio in each frame, only the hash of all audio. CRAB also checks its own work without being asked. It can't when it writes to another program instead of a file.

## Many cores

### General: two ways to be faster

- **Threads:** a **thread** is a part of a program that runs at the same time as other parts, usually one per core. Because frames are independent, each thread can take its own frame.
- **SIMD:** one instruction of the processor that does the same calculation with several numbers at once. The name means "single instruction, multiple data". Filters are ideal for this, because they multiply long rows of numbers.

### CRAB: in practice

- One thread reads, the others each work on a frame, and the results are written in the right order.
- Only a few frames are in memory at the same time, however long the recording is. With 20 threads, CRAB needs about 20 to 30 MiB, or 45 MiB with the preset `max`.
- The result doesn't depend on the number of threads. The file is the same, byte for byte.

> **Similar:** WavPack and Monkey's Audio also encode and decode with several threads.
>
> **Different:** the program `flac` uses several threads only for encoding. OptimFROG wasn't faster with more threads in our benchmark.

## Presets

### General: size against time

A **preset** is a set of choices with a name. More calculations give better predictions and smaller files, but each extra percent takes more time than the one before.

### CRAB: three presets

| | `fast` | `normal` | `max` |
| --- | --- | --- | --- |
| Prediction | Stored coefficients | 2 solvers, 3 filters | 4 solvers, 5 filters |
| Past samples used | 32 + 16 | 512 + 128 | 1,024 + 256 |
| Size compared with the smallest FLAC files | -2.99% | -5.60% | -5.98% |
| Encoding on one core | 129 × | 44 × | 19 × |
| Decoding on one core | 301 × | 48 × | 20 × |
| Decoding on 20 threads | 939 × | 176 × | 66 × |

The past samples are those of the channel itself plus those of the other channel, for the longest part of the predictor. The speeds are multiples of the playing speed: at 60 ×, one minute of music takes one second. They were measured on a laptop with an Intel i7-12700H. The sizes are for the held-out set: recordings that were not used to choose the settings. Three of them skip many sample values, and that finding led to a feature of CRAB. Without those three, the sizes are -1.69%, -4.19% and -4.53%.

They are compared with `flac -8 -e -p`, because it makes nearly the smallest files that FLAC can. Most people use `flac -8` or the default setting instead. With `flac -8`, files are only about 0.1% larger, and encoding is about 25 times as fast.

![Size against decoding speed of CRAB and other lossless codecs](figures/trade-off.svg)

*Lower is smaller, and further to the right is faster. The sizes are compared with `flac -8 -e -p`. Each step on the horizontal axis is twice as fast as the one before.*

The [benchmark report](../benchmarks/report.html) compares more codecs and settings.

> **Similar:** every codec here has settings from fast to small. As with Monkey's Audio and OptimFROG, the smallest files also take the longest to decode.
>
> **Different:** decoding FLAC is fast with every setting. In CRAB, that is only true for `fast`.

## CRAB and other codecs

### CRAB: what is new and what is not

**Most of CRAB's building blocks are known ideas.** Prediction, least squares, adaptive filters in a cascade and entropy coding were all used in audio codecs before. What sets CRAB apart is the combination, and a few of the details.

The closest relatives are:

| Part of CRAB | Closest relative | Main difference |
| --- | --- | --- |
| `normal` and `max` | Sac, and the adaptive mode of MPEG-4 ALS | Several solvers, learning one sample late, and the same result on every computer |
| `fast` | FLAC and MPEG-4 ALS | Coefficients for both channels, and ANS with fixed tables |
| The file | FLAC | The complete index and a copy of the header at the end |

**Sac** is an open source research project. It aims for the smallest files, whatever the time. **MPEG-4 ALS** is an official standard, but few programs use it.

As far as we know, these points are unique to CRAB among lossless audio codecs:

- [Several solvers](#crab-step-1-the-solvers) with different memories, weighted by their latest errors
- [Learning one sample late](#crab-step-2-the-adaptive-filters) in the adaptive filters
- [ANS](#crab-which-probabilities) with one lane for each channel

"As far as we know" is meant literally. We compared CRAB with the codecs named in this document, not with every codec that exists. OptimFROG is closed source, so nobody outside can see how it works, apart from what its author has published.

### CRAB: where this comes from

The comparisons were checked in December 2026, with these sources:

- **FLAC:** [the specification, RFC 9639](https://www.rfc-editor.org/rfc/rfc9639.html)
- **Monkey's Audio:** [the decoder in FFmpeg](https://github.com/FFmpeg/FFmpeg/blob/master/libavcodec/apedec.c) and [a description of the format](https://wiki.multimedia.cx/index.php/Monkey%27s_Audio)
- **WavPack:** [a chapter by its developer](https://www.wavpack.com/WavPack.pdf)
- **Sac:** [the source code](https://github.com/slmdev/sac), version 0.7.18
- **MPEG-4 ALS:** summaries of [a paper about its adaptive mode](https://dblp1.uni-trier.de/rec/journals/taslp/HuangFHR08.html) and [a patent about its blocks](https://patents.google.com/patent/US7930177). We have not read the standard itself
- **OptimFROG:** summaries of papers by its author, about [stereo prediction](https://www.aes.org/e-lib/browse.cfm?elib=14070) and [stored coefficients](https://www.aes.org/e-lib/browse.cfm?elib=14862)
- **Our own tests:** restoring a WAV file with extra data, 32-bit samples, and speed with several threads, with the installed versions of FLAC, WavPack, Monkey's Audio and OptimFROG

## What to update

The **General** sections stay the same when CRAB changes. This table shows what belongs to the **CRAB** sections:

| Chapter | Source files in `crates/crab-codec/src` | In [SPEC.md](../SPEC.md) |
| --- | --- | --- |
| Digital audio | `format.rs`, `wav.rs`, `flac.rs`, `original.rs` | 2 and 9 |
| Frames | `encoder.rs` (length), `frame.rs`, `changes.rs`, `candidates.rs` (comparing), `sparse.rs` (unused values), `amplified.rs` and `gain.rs` (amplification) | 3 and 5 |
| Prediction, pairs of channels | `least_squares.rs`, `stored.rs` | 6 and 7 |
| Adaptive prediction | `adaptive.rs`, `least_squares.rs`, `filter.rs`, `predictor.rs` | 6 |
| Stored coefficients | `stored.rs`, `fit.rs` | 7 |
| Entropy coding | `coder.rs`, `residual.rs`, `choice.rs`, `ans.rs`, `tables.rs` | 4, 6 and 7 |
| The file | `container.rs`, `summary.rs`, `metadata.rs`, `checksum.rs` | 2 |
| Many cores | `pool.rs`, `simd.rs`, `lanes.rs` | |
| Presets | `settings.rs` | 8 |

**The figures** in `docs/figures` and the page `how-crab-works.html` are made by a script. Don't edit them by hand. After a change to this text:

```sh
python3 tools/documentation/build.py
```

After a change to the codec, this also follows the recording again. It takes less than a minute:

```sh
python3 tools/documentation/build.py --trace
```

The script calculates the figures with real data, and takes the last figure from the latest folder in `benchmarks/runs`. **It does not change numbers in this text.** Check these by hand:

- The sizes of the violin recording, in [Digital audio](#crab-what-it-accepts)
- The [example of one sample](#crab-one-sample-from-start-to-end), and the 43 and 46% in captions
- The average errors of 78 and 62, in [Pairs of channels](#crab-pairs-of-channels)
- The two entropies, in [Common things get short codes](#general-common-things-get-short-codes)
- The comparisons with other codecs, because those change too. [Where this comes from](#crab-where-this-comes-from) lists the sources
- Memory use, in [Many cores](#crab-in-practice), and the table in [Presets](#crab-three-presets)

## Glossary

| Term | Meaning |
| --- | --- |
| Adaptive filter | A filter that adjusts its own weights after every sample |
| ANS | Asymmetric numeral system: a fast entropy coder that keeps everything in one large number |
| Backward adaptation | Learning from audio that was already decoded, so that nothing about the predictor has to be stored |
| Bit | A 0 or a 1. Eight bits are a byte |
| Bitrate | The number of bits for each second of audio |
| Bits per sample | How precisely each sample is measured. Also called bit depth |
| Block | A part of a frame with its own coefficients, or the samples between two updates of a solver |
| Byte | Eight bits |
| Cascade | Several predictors in a row, each working on what the previous one left over |
| Channel | One of the signals that play at the same time, such as left or right |
| Checksum | A small number calculated from data, to find damage |
| Codec | A program or method that encodes and decodes |
| Coefficient | The number that a past sample is multiplied by in a prediction |
| Context | The situation that decides which probabilities are used |
| Core | A part of the processor that runs a program on its own |
| Decoder | The part of a codec that turns the file back into audio |
| Encoder | The part of a codec that makes the file |
| Entropy | The smallest average number of bits per value that is possible with given probabilities |
| Entropy coding | Writing common values in few bits and rare values in more |
| Filter | A calculation where each output is a weighted sum of recent inputs |
| Format | The description of what a file looks like, byte by byte |
| Forward adaptation | Calculating coefficients in advance and storing them in the file |
| Frame | A piece of audio that is compressed on its own. In CRAB, 2 or 4 seconds |
| Hash | A long checksum that is different for every recording in practice |
| Index | The part of a file that says where each frame starts |
| Lane | One of several ANS states that share the same bytes |
| Learning rate | How large the steps are with which an adaptive filter learns |
| Least squares | Choosing coefficients so that the sum of all squared errors is as small as possible |
| Linear prediction | Predicting a sample by multiplying past samples by coefficients and adding the results |
| LMS, NLMS | Least mean squares: learning in small steps. The N means that the steps depend on the loudness |
| Lossless | Without any loss: the decoded audio is identical to the original |
| Lossy | With loss: details that people hardly hear are thrown away |
| Memory (of a solver) | How quickly older audio counts less |
| Metadata | Information about the audio, such as tags and pictures |
| Model | The part of an entropy coder that supplies the probabilities |
| Order | The number of coefficients of a predictor |
| Payload | The part of a frame with the coded audio, after the frame's own header |
| Prediction error, residual | The real sample minus the prediction |
| Predictor | The part of a codec that guesses the next sample |
| Preset | A set of choices with a name: `fast`, `normal` or `max` |
| Probability | How likely something is |
| Quotient | The high part of a split number, which is coded with probabilities |
| Range coder | An entropy coder that divides an interval again and again |
| Rice code | The simple entropy code that FLAC uses |
| Sample | One measurement of the sound wave, as a whole number |
| Sample rate | The number of samples per second |
| Seeking | Starting to play at another position |
| SIMD | One processor instruction that works on several numbers at once |
| Solver | The part of CRAB that keeps calculating new coefficients with least squares |
| State | The large number in which ANS keeps everything |
| Sums of products | The sums from which least squares calculates the coefficients |
| Tag | A piece of text about the audio, such as the title or the artist |
| Tap | One place in a filter, with its own weight |
| Thread | A part of a program that runs at the same time as other parts |
| Verbatim | Stored as it is, without compression |
| WAV | A file that stores all samples without compression |
| Weight | Another word for coefficient, used for adaptive filters |
| Zigzag | Numbering 0, -1, 1, -2, 2 as 0, 1, 2, 3, 4, so that small errors stay small numbers |
