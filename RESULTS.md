# Results

What was measured and tested during the development of CRAB, in order of time. Each part describes the version of its date, so later parts can replace earlier ones. [PLAN.md](PLAN.md) has the design and the decisions.

## Baselines, 2026-12-27

Full tables are in [benchmarks/baseline/report.md](benchmarks/baseline/report.md). Sizes are totals compared with `flac -8 -e -p`. Speeds are multiples of real time on one thread of an i7-12700H.

| Codec | Tuning | Held-out | Encoding | Decoding |
| --- | ---: | ---: | ---: | ---: |
| flac -8 -e -p | baseline | baseline | 7× | 602× |
| flac -8 | +0.09% | +0.11% | 172× | 609× |
| wavpack -hh -x3 | -0.23% | -0.35% | 21× | 194× |
| mac extra high | +4.28% | +2.61% | 117× | 118× |
| ofr 2 (default) | -2.32% | -3.97% | 79× | 107× |
| ofr 10 | -4.66% | -5.79% | 9× | 16× |

- **Monkey's Audio** does not detect 16-bit audio stored as 24-bit. Without those recordings it is 2.4% (tuning) and 2.6% (held-out) smaller than FLAC.
- **Unused sample values** explain OptimFROG's better result on the held-out set. In the three `hairy-larry` recordings, 57% to 84% of the values near zero never occur. Without them, `ofr 2` saves 2.6% and `ofr 10` saves 4.4%.
- **We have now looked at the held-out set once.** That finding came from it, so report CRAB's held-out results both with and without `hairy-larry`.

## Prototype, 2026-12-27

Full tables are in [benchmarks/prototype](benchmarks/prototype). Every file was decoded and compared with the original. Sizes are totals compared with `flac -8 -e -p`. Speeds are multiples of real time on one thread, in a build that may use AVX2.

| Preset | Tuning | Held-out | Held-out without `hairy-larry` | Smaller files | Encoding | Decoding |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `fast` | -2.75% | -4.23% | -2.91% | 47 of 47 | 27× | 38× |
| `normal` | -3.70% | -4.93% | -3.60% | 47 of 47 | 23× | 30× |
| `max` | -4.02% | -5.29% | -3.92% | 47 of 47 | 15× | 18× |

- **`max` only just reaches its 4% target.** Without `hairy-larry` it misses it slightly on the held-out set.
- **AVX2 matters.** Without it, `normal` decodes at about 20× and `max` at about 8×, so milestone 4 must choose the instructions at runtime.
- **The FLAC testbench** was checked too: all 43 files that `ffmpeg` can read and that hold 8- to 24-bit audio came back exactly. One file has 32-bit audio. The other six are unusual or damaged on purpose, and `ffmpeg` cannot read them.
- **Every generated edge case** round-trips with all three presets, and the damaged frames in the tests never crash the decoder.

What each option was worth for `normal` on the quick set, in percentage points of the FLAC size. Rows marked * are estimates from a floating-point experiment, not from the codec itself:

| Option | Gain | Kept |
| --- | ---: | --- |
| Range coder instead of adaptive Rice codes * | 0.9 | Yes |
| Averaging two entropy models instead of one * | 0.06 | Yes |
| Learned blending of four entropy models * | 0.02 | No |
| Frames of 8 seconds instead of 4 | 0.05 | No |
| Never restarting the predictors (one 25-second frame), the limit for a warm start | 0.1 | No |
| Trying both channel orders, at twice the encoding time * | 0.04 | No |
| Replaying the first 20,000 samples of each frame * | 0.00 | No |
| Best of three filter sets for each frame | 0.00 | No |
| 32 + 16 samples in the first stage instead of 16 + 8 | -0.08 | No |
| Solving the first stage every 32 samples instead of 64 | 0.03 | No |

The held-out set was used once for this check, after all settings were fixed.

## Core library, 2026-12-27

- **The container costs 0.007%** of the file size on the quick set, including checksums and the frame index.
- **Round trips:** 1,500 random files with 8 to 24 bits, 1 to 8 channels, frames of 1 sample and longer, and random seeks, as well as every generated edge case.
- **Damage:** in a small file, every single byte was changed in turn, or removed, or had a byte added before it. Each time at most one frame was lost, and the loss was reported. Since milestone 5, a file with a damaged header can be opened with the copy in the footer. 5,000 files with heavier random damage never crashed the decoder or gave wrong audio.
- **Pinned output:** `testdata/expected.tsv` holds the size and hash of 24 encoded files, so any change to the output fails a test.

## Parallelism and SIMD, 2026-12-27

Speeds of the default preset on the first 4 minutes of one 24-bit, 48 kHz recording, as multiples of real time. Repeat this with `cargo run --release -p crab-bench -- --scaling`.

| Threads | Encoding | Of independent runs | Decoding | Of independent runs |
| ---: | ---: | ---: | ---: | ---: |
| 1 | 29× | 104% | 38× | 104% |
| 2 | 49× | 100% | 63× | 102% |
| 4 | 75× | 98% | 94× | 98% |
| 8 | 96× | 95% | 127× | 102% |
| 14 | 116× | 92% | 152× | 94% |
| 20 | 128× | 90% | 170× | 91% |

- **The thread pool loses at most 10%** against independent runs, so the goal is met in both directions.
- **The laptop is the limit, not the codec.** All 20 threads together are only about 4.5 times as fast as one. A loop of pure AVX2 arithmetic that uses no memory also stops at 4.7 times on this machine.

Speeds on one thread over the quick set, now with a standard build that chooses AVX2 at runtime. The prototype needed a special build for its speeds:

| Preset | Encoding | Prototype | Decoding | Prototype | Minimum |
| --- | ---: | ---: | ---: | ---: | ---: |
| `fast` | 33× | 27× | 45× | 38× | 30× |
| `normal` | 28× | 23× | 37× | 30× | 20× |
| `max` | 19× | 15× | 23× | 18× | 10× |

## Format specification, 2026-12-27

- **An independent decoder agrees with the library.** A Python decoder that follows `SPEC.md` reads all 19 reference files. It also gave the same result as the library for 6,000 frames with random damage and correct checksums: the same samples, or both refused the frame.
- **Problems found while writing the specification, now fixed:** two calculations could overflow on extreme audio, a tiny invalid frame could cause a lot of work, and the solver of the first stage could fail on very predictable audio.
- **ARM64 gives the same results.** The library's tests pass as ARM64 code in the QEMU emulator, and both the decoded audio and the encoded files are identical. The emulator says nothing about speed, and real ARM64 hardware has not been tried.

Sizes on the full tuning set after these changes, compared with `flac -8 -e -p`. All 24 files were decoded and compared with the original, and speeds on one thread did not change. The held-out set was not used.

| Preset | Before | After |
| --- | ---: | ---: |
| `fast` | -2.75% | -2.73% |
| `normal` | -3.70% | -3.73% |
| `max` | -4.02% | -4.09% |

## Tags and conversion, 2026-12-27

- **WAV files come back byte for byte:** 16 unusual files made by the tests, 11 written by `ffmpeg` and `flac`, the three WAV recordings in the tuning set, and an RF64 file of more than 4 GB. Files with floating-point, A-law or 32-bit audio are refused with a clear error.
- **FLAC metadata is kept unchanged.** For all 21 FLAC recordings in the tuning set, the audio and tags are the same as `flac` and `metaflac` give. The metadata blocks themselves are copied without changes.
- **Damaged input:** 2.8 million randomly damaged WAV, FLAC and CRAB files caused no crash. About 83,000 of the damaged WAV files were still readable, and all of them were restored exactly.
- **The Python decoder** restores WAV files too, from the description in `SPEC.md`.
- **Encoding reads a WAV file twice.** The hash of the whole file is stored before the audio, so it has to be known first.
- **Limits of `claxon`:** it refuses valid FLAC files with escape codes in Rice partitions, and bit depths such as 15 that only the start of the file mentions. It also accepts a file whose sample rate changes halfway, which `flac` refuses. All three are rare. Not every FLAC block is kept: data of other programs (`APPLICATION`) is counted but left out.

## Command-line tool, 2026-12-27

All commands were used on the tuning set: 24 recordings, 134 minutes.

| Command | Time | Of real time |
| --- | ---: | ---: |
| `encode -r`, including the check | 2:05 | 64× |
| `test -r` | 0:47 | 171× |
| `decode -r` | 0:47 | 171× |

- **WAV:** the three WAV recordings came back identical.
- **FLAC:** for all 21 recordings, `info --md5` gives the hash in the FLAC file, and the exported tags equal those of `metaflac`. So do all 8 covers, and a cue sheet apart from the file name in it.
- **The way back to FLAC works:** `metaflac` imports the exported tags without changes.
- **Damage:** the tests cover a damaged frame, a damaged file header and bad files among good ones.

## Comparison with other codecs, 2026-12-27

[benchmarks/report.html](benchmarks/report.html) shows this with graphs. Repeat it with `cargo run --release -p crab-bench -- --record tuning heldout`. Sizes are totals compared with `flac -8 -e -p`. Speeds are multiples of real time with 20 threads allowed, for the installed programs including reading and writing files.

| Codec | Tuning | Held-out | Encoding | Decoding |
| --- | ---: | ---: | ---: | ---: |
| `ofr 10` | -4.66% | -5.79% | 7× | 14× |
| `crab max` | -4.08% | -5.26% | 64× | 75× |
| `crab normal` | -3.72% | -4.87% | 102× | 127× |
| `crab fast` | -2.72% | -4.13% | 119× | 157× |
| `ofr 2` | -2.32% | -3.97% | 68× | 90× |
| `wavpack -hh -x3` | -0.23% | -0.35% | 78× | 630× |
| `flac -8 -e -p` | baseline | baseline | 23× | 391× |
| `flac -8` | +0.09% | +0.11% | 698× | 453× |
| `flac -5` | +0.66% | +0.79% | 1050× | 520× |
| `wavpack` | +1.90% | +1.94% | 538× | 928× |
| `mac extra high` | +4.28% | +2.61% | 423× | 416× |
| `mac normal` | +5.54% | +3.74% | 707× | 662× |
| `alac` (`ffmpeg`) | +10.99% | +9.27% | 144× | 668× |

- **CRAB makes every one of the 47 files smaller than FLAC does**, with all three presets. Only OptimFROG at its strongest setting makes smaller files in total.
- **One group of held-out recordings, `hairy-larry`, is unusual:** CRAB and OptimFROG save more than 20% there. Without it, CRAB saves 2.8%, 3.5% and 3.9% (`fast`, `normal`, `max`).
- **Monkey's Audio and ALAC do not detect 16-bit audio in 24-bit files.** Without those files, Monkey's Audio at extra high saves 2.4% (tuning) and 2.6% (held-out).
- **Memory is CRAB's weak point:** about 150 MiB for encoding and 70 MiB for decoding with 20 threads. FLAC needs 16 and 3 MiB. This was [improved later](#memory-use-2026-12-28).

## Hardening, 2026-12-27

- **Fuzzing runs clean.** `tools/fuzz/run.sh` ran for an hour with 12 processes and about 44.7 million inputs, and found no problems. It used at most 120 MiB. The slowest input took 12 seconds on the busy computer, for metadata that expands to 64 MiB. Earlier runs reported three problems. All three were mistakes in the fuzzer itself: two wrong expectations and a time limit that was too strict. The fuzzer is our own, because the usual one needs a nightly version of Rust.
- **Memory:** a 3 kB file with 60 frames of silence of the largest size needed 6.6 GB to check, and now needs 0.9 GB. The decoder limits how much audio waits at the same time.
- **Searching:** false frame headers that claim large, overlapping payloads now cost time in proportion to the file size. Repeated frames are decoded only once.
- **Slow frames remain possible.** A 2 kB file with the slowest settings that the format allows takes about 10 minutes of processor time for a single frame. Version 2 of the format limits all filters together to 4,096 taps, which brought this down to about 1.5 minutes. With the four solvers of version 3 it is about 2.5 minutes. The documentation tells programs to stop after a time of their own choice.
- **Also by design:** salvaging a file made for this purpose can write a very large amount of silence.
- **Windows and macOS:** the review led to changes in how files are replaced, how the progress line is cleared, names that differ only in case, and tag files that start with a byte order mark. Both systems were added to the CI workflow, which has not run yet.

## Final benchmarks, 2026-12-27

Measured with version `1.0.0-rc.1` and shown in full in [benchmarks/report.html](benchmarks/report.html). Every encoded file was decoded and compared with the original. Sizes are totals compared with `flac -8 -e -p`. Speeds are multiples of real time, for encoding / decoding.

| Preset | Tuning | Held-out | One thread | 20 threads |
| --- | ---: | ---: | ---: | ---: |
| `fast` | -2.72% | -4.13% | 37× / 49× | 156× / 212× |
| `normal` | -3.72% | -4.87% | 31× / 41× | 134× / 170× |
| `max` | -4.08% | -5.26% | 22× / 25× | 87× / 100× |

- **All size and speed goals are met.** All 47 files are smaller than with FLAC. The scaling goal was measured in milestone 4 and not again.
- **The hardening changed no file size**, and there is no sign that it cost speed. Every codec in this run was 11% to 37% faster than in the run three hours earlier, including those that did not change. That difference comes from the laptop, so compare speeds only within one run.

## Memory use, 2026-12-28

Highest memory use and time for 3 minutes of audio with the default preset. With 20 threads, these are medians of five runs that alternate between the versions. Memory with 1 and 8 threads comes from one run.

| Audio | Threads | Encoding before | Now | Decoding before | Now |
| --- | ---: | ---: | ---: | ---: | ---: |
| 44.1 kHz, 16-bit | 1 | 14 MiB | 8 MiB | 8 MiB | 9 MiB |
| 44.1 kHz, 16-bit | 8 | 73 MiB | 29 MiB | 35 MiB | 29 MiB |
| 44.1 kHz, 16-bit | 20 | 146 MiB | 58 MiB | 66 MiB | 58 MiB |
| 96 kHz, 24-bit | 20 | 293 MiB | 123 MiB | 142 MiB | 123 MiB |

- **What changed:** the encoder writes samples straight into the buffers that it works on, instead of making up to four copies. Buffers are used again for later frames. One and a half frames for each thread are in progress instead of two.
- **Files did not change:** excerpts of 40 test recordings are byte-identical with all three presets, and all 47 full recordings have the same size as before. The pinned files and reference files are the same too.
- **Speed is the same** within the differences between runs, with 1, 8 and 20 threads.
- **Only the reading of extreme silent files became slower:** a 3 kB file that holds 4 minutes of 8-channel silence at 768 kHz takes about 9.6 instead of 7.5 seconds to check, because one thread now puts the channels together. It takes 0.7 GB, as before.
- **The report was measured again.** With 20 threads and the default preset, it shows 62 MiB for encoding (was 150) and 58 MiB for decoding (was 69). A first run was thrown away, because the laptop was still warm from the tests and slowed down the codecs that are measured first. Let the computer cool down before recording a run.

## Packed frames, 2026-12-28

Frames now stay in memory with 2 or 3 bytes for each sample instead of 4. The predictors look back only 17 samples, so only a window of 4,096 samples is unpacked at a time. Medians of six runs that alternate between the versions, for 3 minutes of audio with the default preset:

| Audio | Threads | Encoding before | Now | Decoding before | Now |
| --- | ---: | ---: | ---: | ---: | ---: |
| 44.1 kHz, 16-bit | 20 | 61 MiB | 40 MiB | 58 MiB | 38 MiB |
| 96 kHz, 24-bit | 20 | 118 MiB | 101 MiB | 128 MiB | 106 MiB |
| 44.1 kHz, 16-bit | 1 | 9 MiB | 7 MiB | 9 MiB | 7 MiB |

- **Files are identical** for excerpts of 21 tuning recordings with all three presets.
- **Speed is the same** within a few percent. The audio hash covers the packed form, so it no longer needs a conversion of its own.
- **Variable frame lengths were tried and do not help.** Longer frames compress better for every recording, so the best mix nearly always uses the longest frame that is allowed. Compared with 4 seconds, files are 0.30% larger with 1 second, 0.10% larger with 2 seconds, and 0.05% smaller with 8 seconds.

## Would a new format save memory? 2026-12-28

Memory use is mostly the number of threads times the frame length, so the question is what makes short frames cheaper. Each frame starts learning from zero, which costs about 500 bytes. These experiments used 24 seconds of 21 tuning recordings with the default preset. Sizes are compared with the current settings and 4-second frames:

| Version | 4 s | 2 s | 1 s | 0.5 s |
| --- | ---: | ---: | ---: | ---: |
| Now | 0 | +0.10% | +0.29% | +0.64% |
| Format 1 with learning rates three times as high | -0.14% | -0.05% | +0.12% | +0.45% |
| Best new format | -0.17% | -0.10% | +0.03% | +0.27% |

- **The best new format** starts every frame with learned probabilities and coefficients, and with filters that learn faster at first. Its gain over format 1 is only 0.03 to 0.17 percentage points.
- **The learning rates of the presets were too low.** Files store them, so format 1 allows higher ones. For `max`, about twice to three times the rate saves 0.12%, and for `fast` 0.04%.
- **In the real program**, on 64 seconds of the same recordings, three times the rate gives files that are 0.17% smaller with 4-second frames and 0.08% smaller with 2-second frames. The current version reads them.
- **Did not work:** starting with filter weights from the same recording makes files larger. Storing the weights in every frame would cost more than the 500 bytes that it could save.

Memory with 20 threads for each frame length, encoding / decoding:

| Audio | 4 s | 2 s | 1 s | 0.5 s |
| --- | ---: | ---: | ---: | ---: |
| 44.1 kHz, 16-bit | 39 / 38 MiB | 27 / 24 MiB | 20 / 16 MiB | 21 / 11 MiB |
| 96 kHz, 24-bit | 101 / 106 MiB | 58 / 62 MiB | 36 / 35 MiB | 24 / 22 MiB |

## Higher learning rates and 2-second frames, 2026-12-28

Total size of all recordings compared with `flac -8 -e -p`:

| Preset | Tuning before | Now | Held-out before | Now |
| --- | ---: | ---: | ---: | ---: |
| `fast` | -2.72% | -2.71% | -4.13% | -4.10% |
| `normal` | -3.72% | -3.82% | -4.87% | -4.93% |
| `max` | -4.08% | -4.14% | -5.26% | -5.27% |

All 47 files are still smaller than with FLAC. The settings were chosen with excerpts of the tuning set, and the held-out set was used once to check them. Encoding CD audio with 20 threads takes about 27 MiB instead of 39, and decoding 24 MiB instead of 38. Damage now costs 2 seconds of audio instead of 4.

## Speed with a new format, 2026-12-28

A prototype encodes about 2.5 times as fast and decodes almost twice as fast as the current version, with files that are about 0.1% larger. Nearly all changes need a new format. Seconds for 3:20 of CD audio, encoding / decoding:

| Preset | 1 thread now | Prototype | 20 threads now | Prototype |
| --- | ---: | ---: | ---: | ---: |
| `fast` | 4.85 / 3.50 | 1.86 / 1.59 | 1.02 / 0.74 | 0.35 / 0.31 |
| `normal` | 6.09 / 4.41 | 2.35 / 2.30 | 1.11 / 0.99 | 0.41 / 0.51 |
| `max` | 8.71 / 7.24 | 4.24 / 3.86 | 1.96 / 1.71 | 0.96 / 1.10 |

90 seconds of 96 kHz, 24-bit audio gave similar factors. Every file was restored exactly. Total size of 12-second excerpts of 21 tuning recordings: `fast` +0.14%, `normal` +0.09%, `max` +0.05%, with +0.99% for the worst file. Memory use stays about the same.

Time per sample for one thread and `normal`, after each step:

| Step | Encoding | Decoding | Size |
| --- | ---: | ---: | ---: |
| Before | 367 ns | 233 ns | 0 |
| Solve the first stage in floating point | 305 ns | 213 ns | 0.00% |
| Choose the scale from 1/8 of the frame (needs no new format) | 246 ns | 206 ns | 0.00% |
| Filters in floating point that learn one sample later | 199 ns | 170 ns | +0.01% |
| Code residuals as one of 16 symbols instead of bit by bit | 161 ns | 148 ns | +0.04% |
| Half of the symmetric sums, vector solver, no scale | 146 ns | 135 ns | +0.04% |
| Solve every 128 samples instead of 64 | about 130 ns | about 120 ns | +0.08% |

- **The filters were slow because every step waited for the previous one.** Their arithmetic was not the limit. Learning from each error one sample later removes most of that wait.
- **Floating point is safe here.** Addition, multiplication, division and square roots give the same result on every processor that follows IEEE 754, as long as the format fixes their order. Fused operations must not be used.
- **Floating-point filters do not need a scale**, so the encoder reads each frame only once.
- **Did not help:** storing the random bits separately from the range coder, and avoiding reads of values that were just written.
- **Not tested:** ARM64, processors without AVX2, damaged files and the held-out set.

## Format version 2, 2026-12-28

The prototype above is now part of CRAB. Speeds for CD audio, in times real time:

| Preset | Encoding, 1 thread | Decoding, 1 thread | Encoding, 20 threads | Decoding, 20 threads |
| --- | ---: | ---: | ---: | ---: |
| `fast` | 34 → 93 | 48 → 95 | 156 → 317 | 218 → 384 |
| `normal` | 29 → 73 | 40 → 73 | 127 → 255 | 171 → 296 |
| `max` | 21 → 42 | 25 → 44 | 84 → 144 | 99 → 154 |

The old speeds are from the run before 2-second frames. The other codecs measured the same in both runs, within a few percent.

Total size of all recordings compared with `flac -8 -e -p`. All 47 files are smaller than with FLAC:

| Preset | Tuning, version 1 | Version 2 | Held-out, version 1 | Version 2 |
| --- | ---: | ---: | ---: | ---: |
| `fast` | -2.71% | -2.60% | -4.10% | -3.95% |
| `normal` | -3.82% | -3.75% | -4.93% | -4.81% |
| `max` | -4.14% | -4.09% | -5.27% | -5.16% |

- **Checked:** all tests on x86-64, and on ARM64 in an emulator with the same bytes as a result. The Python decoder, written from the specification, decodes all reference files. 100 seconds of fuzzing for each target found no problems.
- **Tiny numbers:** some programs make the processor round them to 0. 46 files gave the same results in that mode.
- **Silence:** the tests showed that the prototype stored one bit for every silent sample. The sign is now part of the number that the learned symbols cover, so silence is nearly free again.
- **The commit with 2-second frames had a failing test.** It limits the cost of listing the used sample values, which is stored once in each frame and so counts more in short frames. The limit is now 2% instead of 1%.
- **Only the long filter loop is written with vector instructions by hand.** The compiler shuffled its numbers around, which made `max` 50% slower.

## Better compression for `max`, 2026-12-28

Total size compared with `flac -8 -e -p`, before and after. Every one of the 47 files got smaller with every preset, and `max` is now smaller than `normal` on all of them:

| Preset | Tuning | Held-out | Change |
| --- | ---: | ---: | ---: |
| `fast` | -2.60% → -2.64% | -3.95% → -4.02% | -0.05 to -0.06% |
| `normal` | -3.75% → -3.81% | -4.81% → -4.89% | -0.06 to -0.08% |
| `max` | -4.09% → -4.55% | -5.16% → -5.64% | -0.48 to -0.50% |
| OptimFROG preset 10 | -4.66% | -5.79% | |

`max` closes about three quarters of the gap to OptimFROG 10, at about twice its encoding speed on one core and 7 times on 20 threads. It is smaller on 21 of the 47 files. Speeds of `max` in times real time:

| | Encoding, 1 thread | Decoding, 1 thread | Encoding, 20 threads | Decoding, 20 threads |
| --- | ---: | ---: | ---: | ---: |
| Before | 42 | 44 | 144 | 154 |
| Now | 19 | 20 | 68 | 71 |

`fast` and `normal` measured 3 to 5% slower on one thread, and the same on 20 threads. Memory use grew by at most 5 MiB.

What each idea was worth for `max`, on 12-second excerpts of 21 tuning recordings:

| Idea | Gain | Kept |
| --- | ---: | --- |
| Four solvers with long and short memories, weighted by their recent errors | 0.27% | Yes |
| Filters that also look at the other channel | 0.13% | Yes |
| Probability tables that start with a geometric distribution (all presets, no cost in speed) | 0.05% | Yes |
| Filters of 512 and 128 taps instead of 256 | 0.03% | Yes |
| Faster learning of the final mix (all presets) | 0.02% | Yes |
| Frames of 4 seconds instead of 2, for more memory | 0.13% | No |
| Blending the probability distributions of several predictors, at a high cost in speed | 0.09%, partly the same gain as the tables | No |
| More contexts for the probability tables | 0.01% | No |
| Final mix by least squares, or a last least squares step after the filters | -0.1 to 0.02% | No |
| Higher learning rates for recent samples in the filters | 0.00% | No |
| A filter of 2,048 taps as well | 0.04% | No |

- **Not done yet:** a second small solver would make `normal` 0.12 to 0.15% smaller in 10 to 25% more time. The format already allows it.
- **Checked:** the same tests as for version 2, on x86-64 and in the ARM64 emulator, with the same bytes. The Python decoder reads all reference files. Fuzzing found no problems.

## A much faster `fast`, 2026-12-28

Total size compared with `flac -8 -e -p`. All 47 files are smaller than FLAC's with every preset:

| Preset | Tuning | Held-out |
| --- | ---: | ---: |
| `fast` | -2.64% → -1.61% | -4.02% → -2.85% |
| `normal` | -3.81% → -3.97% | -4.89% → -5.12% |
| `max` | -4.55% | -5.64% |

Speed in times real time, for CD audio:

| | Encoding, 1 thread | Decoding, 1 thread | Encoding, 20 threads | Decoding, 20 threads |
| --- | ---: | ---: | ---: | ---: |
| `fast` | 88 → 157 | 91 → 314 | 320 → 470 | 394 → 862 |
| `normal` | 69 → 61 | 71 → 63 | 258 → 235 | 296 → 258 |
| `flac -8` | 196 | 701 | 846 | 521 |

`fast` decodes about half as fast as FLAC on one core. With 20 threads it uses 33 MiB for encoding (was 26) and 21 MiB for decoding (was 27).

What was tried for `fast`, on 12-second excerpts of 21 tuning recordings:

| Design | Size | Decoding |
| --- | ---: | --- |
| Before: solver, two filters, learned tables | -2.15% | 1 |
| Smaller solver, one filter, simpler tables | about -1.5% | 1.4 times as fast |
| Stored coefficients, the same choice for each block | about 0% | about 4 times as fast |
| Stored coefficients, best of many choices for each block | -1.2 to -1.4% | about 4 times as fast |
| **Stored coefficients, calculated choices** | **-1.22%** | **4.3 times as fast** |

- **Not kept:** trying both orders of the channels (0.02% for twice the solving), tables that learn now and then (0.04%), and parts of 32,768 samples (0.02%, more memory).
- **24-bit audio** decodes 3.3 times as fast as before, because it needs 64-bit sums.
- **Checked:** all tests on x86-64 and in the ARM64 emulator, with the same bytes. The Python decoder reads all 27 reference files. Fuzzing found no problems.

## Windows, 2026-12-28

Tested on the Windows 11 of the development machine, with programs built in WSL for `x86_64-pc-windows-gnu`. `tools/windows/test.sh` repeats the tests.

- **All tests pass**, including the one with files over 4 GB. Encoded files are the same as on Linux, byte for byte.
- **Real recordings:** four files of 4 to 8 minutes, 16 and 24-bit, are the same as on Linux with every preset, in both directions.
- **Windows itself:** names with accents, Japanese and emoji, paths of more than 260 characters, pipes in `cmd.exe`, read-only files, files that another program has open, and invalid names all behave as intended. Ctrl+C stops within 30 ms, removes the unfinished file and keeps an existing one.
- **Fixed:** when the output cannot be written, the message now names the output file too.
- **Speed:** with 20 threads, `fast` takes about 10% longer than on Linux and `normal` about 30%. This was measured once, and the cause is not known.
- **Not tested:** the MSVC version, which most Rust developers on Windows use, and how the progress line looks in a Windows terminal.

## Clean-up of the code, 2026-12-28

A review of all code removed about 160 lines without changing any encoded byte. Compared with the program from before, on 30 seconds of audio and one thread, `fast` encodes 6 to 13% faster and decodes 5 to 9% faster. `normal` and `max` are about as fast as before. The report has not been measured again.

The four open points of this review were decided and carried out on the same day. See the decision log.

## Amplified audio, 2026-12-29

A test with 89 private recordings of six concerts showed that one concert had been made 10 dB louder after it had its final 24 bits. Only 1 in 3.16 sample values occurs in it. CRAB now finds such a factor in each channel of each frame, and stores the smaller samples from before.

Size compared with `flac -8 -e -p`:

| Preset | 2023 concert | All six concerts |
| --- | ---: | ---: |
| `fast` | -2.3% → -14.6% | -2.7% → -6.7% |
| `normal` | -7.0% → -19.3% | -6.4% → -10.3% |
| `max` | -7.3% → -19.6% | -7.0% → -10.9% |

In the open corpus, the three tracks of one album became 34 to 44% smaller with `fast`.

- **Finding the factor:** the spacing of the sample values gives a peak in the spectrum of a histogram of the quiet samples. The whole search takes about 4 ms for each channel of a frame if there is a peak, and much less if there is none.
- **How the program calculated** decides the lowest bit. The format knows 12 ways: with 32 or 64 bits, with 2^23 or 2^23 - 1 as full scale, and three kinds of rounding. The concert used 32 bits, 2^23 - 1 and rounding towards zero.
- **Corrections** make every case lossless, so a factor that is slightly wrong only costs a few bytes.
- **Speed:** encoding amplified audio with `fast` on one thread takes about twice as long as before. For other audio, the difference is too small to measure.
- **Limits:** a frame needs at least 600 quiet samples to find a factor. Audio that was mixed, faded or dithered after the amplification has no gaps, so there is nothing to find.
- **Fixed on the way:** a frame that started with silence was taken for amplified audio, and became 4% larger. Silence no longer counts. The reference files for renumbered channels turned out not to use that feature, and now they do.
- **Checked:** all tests on Linux and Windows, the test with files over 4 GB, and the Python decoder on all 29 reference files. All tests also passed as ARM64 code, and after the fix for silence the unit and reference tests were repeated there. Fuzzing found no problems.

## Live music corpus, 2026-12-29

A private collection of 2,574 recordings of concerts, 264 hours, each a single song. It is what CRAB is mainly for, so it may be used for choosing settings. Results are anonymous, and the recordings are only read where they are. `tools/recordings/scan.py` measures each one, and `tools/recordings/split.py` divides them into 1,258 for tuning and 1,316 that are kept aside. All recordings of one show are in the same half.

The first 1,600 recordings of the scan showed where files were larger than necessary, which led to version 5 of the format:

- **Copies:** almost all files that were larger than with FLAC were mono recordings stored as stereo. A channel that is the same as the one before it is now stored once.
- **Offsets:** many amplified recordings were also shifted by a constant. The gain can now have an offset, and the search looks for it.
- **Comparing instead of estimating:** a peak in the spectrum can stand for two factors, and the estimated saving was sometimes wrong. The encoder now codes such a frame in each way and keeps the smallest. `normal` and `max` compare with their first solver only. Comparing with stored coefficients made one recording with almost equal channels 12% larger.
- **16-bit audio** can now also have an amplification undone, instead of only a list of used values.

Change in size compared with version 4, on excerpts of 20 seconds for `fast` and 8 seconds for `normal`:

| Recordings | `fast` | `normal` |
| --- | ---: | ---: |
| Mono as stereo, 9 and 12 | -26% | -13% |
| 24-bit with gaps, 42 and 45 | -3.4% | -3.5% |
| 16-bit with gaps, 40 | -1.9% | -1.8% |

No excerpt became more than 0.01% larger. Encoding ordinary audio takes about as long as before, and audio with gaps up to three times as long with `fast` and twice with `normal`.

**Checked:** all tests on Linux and Windows and as ARM64 code, the test with files over 4 GB, and the Python decoder on all 31 reference files. Fuzzing found no problems. An input that claims the largest header takes 13 seconds in the fuzzing build, so it can pass the limit of 30 seconds on a busy computer.

**All 2,574 recordings,** compared with `flac -8`. Every recording counts equally, and all came back exactly with both versions:

| Recordings | Number | `fast`, version 4 → 5 | `normal`, version 4 → 5 |
| --- | ---: | ---: | ---: |
| All | 2,574 | -3.57% → -4.05% | -6.16% → -6.49% |
| Mono as stereo | 18 | +28.57% → -5.46% | +1.80% → -9.82% |
| 24-bit with gaps | 80 | -6.74% → -8.94% | -8.08% → -10.31% |
| 16-bit with gaps | 202 | -10.45% → -11.70% | -13.12% → -14.47% |
| Other 16-bit | 2,182 | -3.21% → -3.29% | -5.63% → -5.71% |
| Other 24-bit | 91 | -1.83% → -2.08% | -3.19% → -3.43% |
| 8-bit | 1 | +113.5% | -17.05% |

- **Larger than FLAC:** none with `normal` (was 16), and 11 with `fast` (was 27).
- **Larger than with version 4:** at most 0.05% with `fast` and 0.26% with `normal`.
- **What is left for `fast`:** the 8-bit recording repeats each sample about four times, and two others have channels that are almost equal. The stored coefficients cannot use either well. The other eight are at most 5.3% larger than with FLAC.

## Benchmark with format version 5, 2026-12-30

Total sizes compared with `flac -8 -e -p`. The two sets of open recordings did not change since version 3:

| Preset | Tuning, version 3 → 5 | Held-out, version 3 → 5 | One thread | 20 threads |
| --- | ---: | ---: | ---: | ---: |
| `fast` | -1.61% → -7.36% | -2.85% → -2.99% | 120× / 297× | 434× / 1001× |
| `normal` | -3.97% → -9.73% | -5.12% → -5.28% | 52× / 64× | 202× / 261× |
| `max` | -4.55% → -10.31% | -5.64% → -5.80% | 19× / 22× | 67× / 73× |
| OptimFROG preset 10 | -4.66% | -5.79% | 10× / 18× | 10× / 19× |

Most of the gain in the tuning set comes from the three tracks of one amplified album. All 47 files are smaller than with FLAC.

## Settings for concert recordings, 2026-12-30

About 50 combinations of settings were tried on 12 seconds of 150 recordings from the tuning half of the live music corpus. The best were then measured once on 100 recordings that were kept aside, and on 40 excerpts of the open tuning set. Average size compared with `normal` as it was then:

| Settings | Kept aside | Open set | Time |
| --- | ---: | ---: | ---: |
| `normal`: 512 + 128, 256 + 32 and 16 taps | -0.76% | -0.62% | ×1.35 |
| The same, with 32 + 16 taps before the last | -0.79% | -0.68% | ×1.42 |
| Current `max` | -0.96% | -0.95% | ×3.0 |
| `max`: 1,024 + 256, 512 + 32, 256 + 32, 32 + 16 and 16 taps | -1.08% | -0.97% | ×3.1 |

- **The settings:** both long filters of the new `normal` learn at 5,500 and the last one at 2,949, and the second solver has a memory of 2 instead of 1. The filters of the new `max` learn at 3,671, 3,671, 5,506, 4,128 and 4,128.
- **Time** was measured while other work was running, so it is not exact.
- **Not everything gets smaller** with the new `normal`: 4 of the 100 kept-aside excerpts became at most 0.13% larger, and 8 of the 40 open ones at most 1.2%.
- **Decision:** `normal` gets the new settings. `max` stays as it is for now.

## New settings for `normal`, 2026-12-30

Total size compared with `flac -8 -e -p`, and speed as encoding / decoding, before and after:

| | Before | After |
| --- | ---: | ---: |
| Tuning set | -9.73% | -10.08% |
| Held-out set | -5.28% | -5.51% |
| One thread | 52× / 64× | 41× / 48× |
| 20 threads | 202× / 261× | 154× / 178× |
| Memory with 20 threads | 26 / 29 MiB | 28 / 30 MiB |

- **Smaller gain than for concerts:** the files of the open sets became 0.39% and 0.24% smaller in total.
- **Slower:** encoding takes 27 to 31% longer. Decoding takes 34% longer on one thread and 46% longer on 20.
- **Not everything gets smaller:** 8 of the 47 files became larger, one by 1.4% and the others by at most 0.51%. All are still smaller than with FLAC.
- **`max` is now only 0.3% smaller than `normal`** and takes a bit more than twice as long. One file is 0.6% larger with `max`.
- **The live music corpus** was not measured again as a whole. The numbers for all 2,574 recordings are from before this change. They were [measured again](#live-music-corpus-with-format-version-6-2026-12-30) with version 6.

## Ideas for `max`, 2026-12-30

An experimental copy of the codec was tried on 12 seconds of tuning recordings from the live music corpus. The best ideas were then measured on 100 recordings that were kept aside and 40 excerpts of the open tuning set. Average size compared with the current `max`, where each row adds to the one before it:

| | Kept aside | Open set | Time |
| --- | ---: | ---: | ---: |
| New filter settings | -0.12% | -0.02% | ×1.13 to 1.25 |
| Loud errors count less while learning | -0.18% | -0.16% | ×1.17 to 1.26 |
| Frames of 4 seconds instead of 2 | -0.32% | -0.24% | ×1.10 to 1.16 |
| Two filter cascades side by side, one slow and one quick | -0.39% | -0.32% | ×1.7 to 1.9 |

- **Loud errors count less** in two places. The solvers give a block less weight if it was hard to predict, and the filters limit the size of an error to four times the average. This also makes `normal` smaller, by 0.07% (kept aside) and 0.19% (open set), without measurable extra time. It changes the format.
- **Longer frames** need more memory, and make a file with many changes in volume up to 4% larger, probably because a frame can undo only one amplification per channel. Everything else gets smaller. They do not change the format.
- **No gain:** higher learning rates at the start of a frame, going through the start of a frame twice, a filter of 2,048 taps, weighting the solvers in another way, a second cascade with fewer filters. Other solvers gave at most 0.03% for 25% more time.
- **Built:** the first three rows, as format version 6. The codec gives the same sizes as the experiment, and the Python decoder reads all 32 reference files.

## Benchmark with format version 6, 2026-12-30

Total size compared with `flac -8 -e -p`, version 5 → 6. Both have the new settings for `normal`:

| Preset | Tuning | Held-out | One thread, version 6 | 20 threads, version 6 |
| --- | ---: | ---: | ---: | ---: |
| `fast` | -7.36% → -7.36% | -2.99% → -2.99% | 121× / 299× | 440× / 1018× |
| `normal` | -10.08% → -10.17% | -5.51% → -5.61% | 39× / 46× | 151× / 175× |
| `max` | -10.31% → -10.40% | -5.80% → -5.98% | 18× / 20× | 62× / 67× |
| OptimFROG preset 10 | -4.66% | -5.79% | 10× / 18× | 10× / 19× |

- **Smaller gain than in the experiment:** `max` became 0.10% and 0.19% smaller in total, and `normal` 0.10% in both sets. The experiment gave 0.24% to 0.32% for `max`, as an average over excerpts.
- **Six files became larger with `max`**, five of them by at most 0.32%. The sixth grew by 1.9%. It is from the amplified album, where longer frames can hurt. Without it, the tuning set would be 0.17% smaller.
- **`max` compared with `normal`:** 0.26% and 0.39% smaller, for a bit more than twice the time. Three files are larger with `max`, one of them by 1.7%.
- **`max` compared with OptimFROG 10:** smaller in total in both sets, and on 31 of the 47 files.
- **Memory** of `max` with 20 threads grew from 30 / 33 to 45 / 46 MiB for encoding / decoding. The other presets stayed the same.
- **Speed:** `normal` is 2 to 4% slower, and `max` 4 to 10%.

## Live music corpus with format version 6, 2026-12-30

All 2,574 recordings were encoded again with `normal`, which now has longer filters and lets loud errors count less. **All came back exactly.** Average size compared with `flac -8`:

| Recordings | Number | Version 5 | Version 6 |
| --- | ---: | ---: | ---: |
| All | 2,574 | -6.49% | -7.05% |
| Other 16-bit | 2,182 | -5.71% | -6.28% |
| 16-bit with gaps | 202 | -14.47% | -15.13% |
| Other 24-bit | 91 | -3.43% | -3.73% |
| 24-bit with gaps | 80 | -10.31% | -10.62% |
| Mono as stereo | 18 | -9.82% | -10.23% |
| 8-bit | 1 | -17.05% | -17.06% |

- **Larger than FLAC:** none. The smallest gain is 1.3%.
- **The settings are not fitted to the recordings they were chosen with:** the tuning half improved from -6.49% to -7.04%, and the half that was kept aside from -6.50% to -7.05%.
- **Compared with version 5,** files are 0.60% smaller on average. 54 became larger, two of them by more than 1%: 1.04% and 1.31%.
- **In total,** all files together went from -6.33% to -6.84%.
- **Not measured:** `fast` gave the same sizes on 28 recordings, so it was left out. `max` was never part of these scans.

## Format review, 2026-12-30

`SPEC.md` was compared with the Rust code. They agreed, except for where to continue after a frame with invalid contents, which is corrected. Format version 7 changes five things:

| Change | Reason |
| --- | --- |
| Each frame has a checksum of its decoded audio | Only the hash of the whole file could show that a decoder calculates differently. It did not say where, and was not checked after seeking or damage |
| Each metadata block starts with a marker | One wrong byte in the header of a block lost all blocks after it, which can include the data that restores a WAV file |
| Every frame must end where its audio does | Range-coded data that ended too early was read as zeros without an error |
| At most 1 MiB of WAV data outside the audio is compressed, instead of 64 MiB | A file of 121 bytes took 3 seconds and 70 MB |
| The specification says when the version changes | Later decoders have to read all released versions |

- **Size:** 4 bytes more for each frame and each metadata block, including the end of the metadata. The coded audio is the same, so the measurements with version 6 still count.
- **Time:** a hostile file can still be slow to decode, but needs a few kB for each slow frame instead of about 100 bytes.
- **Later:** audio of 32 bits needs new rules for the predictions. The header has room for it, and older decoders refuse such files.

## Readable summary, 2026-12-30

With format version 8, a file starts with 128 bytes of text, before the header:

```text
CRAB 8 (0.8.0) | normal | 44100 Hz, 16 bits, 2 channels | 0m05s, 220500 samples | 46.9%, 662 kbit/s
```

- **`head -n 1` and `less` show it well.** `cat` shows it too, but a file of 5 seconds already gives 2,687 more rows of garbage, so the line scrolls away. A control character to end the text did not stop `type` on Windows.
- **The compression is only known at the end,** so the encoder goes back to the start of the file. It cannot do that when it writes to another program, and then this part is missing.
- **The numbers stay right when tags change,** because metadata does not count.
- **Size:** 128 bytes more for each file. The coded audio is the same as in versions 6 and 7.

## Public concerts, 2026-12-30

[benchmarks/concerts/report.html](benchmarks/concerts/report.html) now measures 207 recordings of ten concerts from archive.org, 22.7 hours. Total size compared with `flac -8 -e -p`:

| Codec | Size | Smallest and largest gain of a concert |
| --- | ---: | ---: |
| `fast` | -2.5% | -1.2% to -11.7% |
| `normal` | -4.8% | -2.9% to -15.1% |
| `max` | -5.2% | -3.3% to -15.6% |
| OptimFROG preset 10 | -4.6% | -2.3% to -15.4% |

- **Every track is smaller than FLAC** with `normal`, and everything came back exactly.
- **One concert was made louder** after it had its final 16 bits: 5.0 dB in the first set and 4.0 dB in the second. CRAB undoes that, and OptimFROG seems to use it as well.
- **Encoding is much slower for some recordings.** On one thread, `fast` reaches about 200× for four concerts, 137× for one, and only 34× to 83× for five: the three with 24 bits, the amplified one and the old cassette. Decoding differs much less. See below.
- **The settings were not chosen with these recordings,** so they can be used to check later changes. They should not be used for tuning.

Why encoding is slow for these five, in 25 seconds of each on one thread. A frame of two seconds normally takes `fast` about 10 ms:

- **They seem to be amplified, or look like it.** All three 24-bit concerts have a real factor in at least some frames, and undoing it makes these clips 0.4 to 1.1% smaller. In the 1977 cassette, the factor that is found never helps.
- **Finding the factor** takes 15 ms for each frame, or 5 ms for the cassette, instead of 1 ms.
- **Trying the candidates** takes another 10 to 42 ms with `fast` and 12 to 60 ms with `normal`. There can be four of them, and each one is a complete frame.

This led to a faster search. See [the next part](#faster-search-2026-12-31).

## Faster search, 2026-12-31

The encoder now finds the factor of amplified audio faster, and tries fewer candidates. The format stays the same.

- **Comparing on a quarter.** The candidates are compared on every fourth part of a frame, instead of on all of it.
- **Skipping what is certain.** If nearly all samples fit one factor, and that factor explains all unused values, the encoder uses it without a comparison.
- **Two factors that both seem right.** All multiples of a large factor also fit a much smaller one, so the small one always looks perfect. The large one is used if it explains clearly more, and otherwise both are compared. Earlier versions of this rule made some recordings much larger, up to 27% in a clip of 12 seconds.

All recordings of the live music corpus, 264 hours, compared with the version before:

| Recordings | `fast` | `normal` |
| --- | ---: | ---: |
| All 2,574 | -0.0004% | not measured |
| 388 where the search matters most | +0.0045% | +0.0058% |

- **All of them came back exactly.** The size stayed exactly the same for 2,354 recordings with `fast`.
- **Single recordings differ little.** The worst is 1.2% larger with `fast` and 0.6% larger with `normal`, and the best is 1.4% smaller with both. Four recordings with `fast` are more than 0.1% larger.
- **The time to encode** clips of 12 seconds from the 388 recordings went from 303 to 187 seconds with `fast`, and from 674 to 452 seconds with `normal`, added up over all threads.

Both benchmarks were measured again. The ten public concerts, for 25 seconds of each on one thread:

| Preset | Encode before | Encode now | Total size |
| --- | ---: | ---: | ---: |
| `fast` | 73× | 90× | +0.0005% |
| `normal` | 31× | 40× | -0.0001% |
| `max` | 15× | 19× | -0.0002% |

- **The slowest concert** now encodes at 45× with `fast`, instead of 34×. The five concerts without amplification are about as fast as before.
- **Converting all 22.7 hours** with `normal` and all threads takes 15:34 minutes instead of 17:37, including the check of each file.
- **The tuning and held-out sets** became 0.002% to 0.003% larger. On one thread, `normal` now encodes at 44× instead of 39× there, `fast` at 129× instead of 121×, and `max` at 19× instead of 18×. The previous run was with format version 6, so not all of this comes from the search.

## Independent review, 2026-12-31

A new session without any history of the project reviewed everything. It found no way to lose or change audio without an error, but it did find claims that were too favourable, and problems around the codec.

**Claims.** Total size compared with `flac -8 -e -p`, with and without a few recordings that skip many sample values:

| Recordings | `fast` | `normal` | `max` | OptimFROG preset 10 |
| --- | ---: | ---: | ---: | ---: |
| Tuning set | -7.36% | -10.17% | -10.40% | -4.66% |
| Without the amplified album | -1.84% | -4.88% | -5.22% | -5.12% |
| Held-out set | -2.99% | -5.60% | -5.98% | -5.79% |
| Without `hairy-larry` | -1.69% | -4.19% | -4.53% | -4.37% |
| Ten concerts | -2.53% | -4.84% | -5.17% | -4.65% |
| Without the amplified concert | -1.76% | -3.96% | -4.29% | -3.74% |

- **The held-out set is not fully independent:** `hairy-larry` led to renumbering unused values. The report and the documentation now say so, and the report can leave these recordings out.

**Fixed,** each with a test and without changing the format:

- `--salvage` keeps the other data of the original WAV file, and restores that file exactly if no audio is lost.
- A damaged file header can be replaced even if the end of the file changed as well.
- Changing tags never writes over the data that restores the original file, so a power cut cannot damage it. For older files, the first change makes a new file.
- Messages that nobody reads, such as after `2>&1 | head`, no longer stop the program.
- Tags of several lines are left out of an exported text file, with an error. They came back as separate tags, or not at all.
- `--salvage` asks for `--allow-huge` before it writes more than 1 GB of mostly silence.
- `decode` says which tags and pictures are left out, and when some of the metadata is damaged.
- `--raw-format` refuses WAV, FLAC and CRAB files, and in folders it only takes files with the extension `raw`.
- Folder mode mentions files that are skipped although they are newer than their output.

**Not changed:**

- New held-out recordings, which came later the same day. See [Independent recordings](#independent-recordings-2026-12-31).
- Two files whose names differ only in case get the same output on a Windows drive that is used from Linux. Only with `--force`, one can replace the other.
- `kill` leaves an unfinished `.tmp` file. Handling it would also stop work that was started with `nohup`.

**Better checks,** also from this review:

- The fuzzer has two new targets. `tags` changes the metadata of a file, and also stops halfway. `long` uses frames of 65,536 samples, for which the encoder compares only a quarter of the samples. Both noticed a mistake that was made on purpose, and neither found a real problem.
- `--seconds` now includes the time to read saved inputs. Each process starts with other ones, because there can be too many to read them all.
- GitHub also runs the fuzzer for two minutes and tests the library without FLAC support. It publishes the website only if everything passes, except perhaps the tests on macOS, because GitHub does not always have a Mac available.

## Independent recordings, 2026-12-31

20 new recordings by 20 artists that are in none of the other sets, 122 minutes in total. They were chosen before anything was measured, and format 8 was finished before that. [benchmarks/independent](benchmarks/independent/report.md) has the results of every codec for every recording. Each file was decoded and compared.

| Compared with `flac -8 -e -p` | CRAB `fast` | CRAB `normal` | CRAB `max` | OptimFROG | OptimFROG 10 | Monkey's Audio, extra high |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| All 20 recordings | -3.05% | -5.33% | -5.67% | -3.61% | -5.45% | -3.04% |
| Without Fat Tuesday | -2.24% | -4.57% | -4.95% | -2.93% | -4.81% | -2.99% |
| 12 concerts | -3.44% | -5.12% | -5.39% | -3.86% | -5.10% | -2.80% |
| 8 others | -2.09% | -5.86% | -6.37% | -2.98% | -6.31% | -3.64% |
| Median recording | -2.02% | -5.44% | -5.88% | -2.81% | -5.70% | -3.69% |

- **CRAB works as well on music that had no influence on it.** Every preset makes every recording smaller than FLAC does. The earlier sets gave about the same numbers.
- **The gain differs a lot:** with `normal`, from 2.0% to 20.3%. Star Kitchen, the only recording at 96 kHz, gains the least. It takes a quarter of the total size, so it pulls the totals down.
- **Fat Tuesday is an outlier.** OptimFROG also makes it 17 to 18% smaller, and Monkey's Audio only 4%. Nobody looked for the reason, to keep the set independent.
- **`max` is smaller than OptimFROG 10** in total, and for 16 of the 20 recordings. `normal` is slightly larger than OptimFROG 10 in total.
- **Left out before measuring:** an interview. It has almost nothing above 17.7 kHz, with the sharp edge of a lossy format. So the set has no speech. The recordings of John Cipollina and Exthausiva also become quiet near 16 kHz, but more gradually.
- **Not a random sample of all music:** the concerts were drawn at random, but from recordings that fans share, and the other recordings were chosen partly by hand.
