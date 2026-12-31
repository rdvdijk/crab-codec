# CRAB: Completely Reversible Audio Bitstream

Plan and progress tracker for `crab-codec`, a lossless audio codec written in Rust.

**Status:** milestones 0 to 8 are done, and the tests pass on GitHub for Linux, Windows and macOS. CRAB is an experiment that will not be released, so the [format](SPEC.md), now version 8, can change at any time.

Checkboxes track progress. Items marked *(proposed)* are my defaults and open to change. Unresolved choices are listed under [Open questions](#open-questions).

## Goals

| Goal | How we know it is met |
| --- | --- |
| Lossless | Decoded audio is bit-identical to the input for every supported format, checked by tests, fuzzing and a hash stored in each file |
| Reversible WAV files | WAV → CRAB → WAV gives back the original file byte for byte, including its header and extra chunks |
| Smaller than FLAC | On the test corpus, the default preset is smaller than `flac -8 -e -p` in total and on at least 95% of the files. Target: 3% smaller in total, 4% with the `max` preset |
| Fast through parallelism | Encoding and decoding both use all cores. On files of a few minutes or longer, they reach at least 70% of the total speed of as many independent single-thread runs |
| Fast enough on one core | Decoding on one core of the development machine is at least 30× (`fast`), 20× (`normal`) and 10× (`max`) real time |
| Tags like FLAC | Tags, pictures and cue sheets from a FLAC file are kept unchanged in CRAB and can be exported again |
| `.crab` files | One file extension, a documented format, and a version number in the file |

The prototype meets both size targets on the full test sets. See [Results](RESULTS.md).

### Not in the first version

- Lossy or hybrid modes
- DSD audio
- Player plugins, and support in ffmpeg or other tools
- FLAC output. Decode to WAV and use the `flac` tool instead
- GPU encoding
- Hardware or embedded decoders

## The main trade-off

FLAC computes fixed prediction coefficients per block and stores them. That makes decoding extremely cheap, but limits compression. Codecs that compress better, such as Monkey's Audio and OptimFROG, use predictors that keep adapting to each sample. The decoder must then repeat the same work as the encoder.

CRAB takes the second route for `normal` and `max`, and uses parallelism to win back speed. The preset `fast` takes the first route. The consequences of the second route are:

- **Decoding costs about as much as encoding.** Per core, CRAB will decode more slowly than FLAC. Using all cores makes up for some or all of that in elapsed time, but not in energy use.
- **Frames must be independent** to run in parallel, so the predictors restart in every frame. Longer frames compress better; shorter frames give better parallelism and faster seeking.
- **Very short files gain little** from extra cores, because they contain only a few frames.

## Codec design

```text
PCM → split into frames → per frame, in parallel:
      analyse → decorrelate channels → predict → entropy-code residual → checksum
    → write in order
```

### Frames

- Each frame decodes without any other frame.
- About 2 seconds per frame, or 4 seconds for `max`. When this was chosen, frames of 4 seconds saved 0.1% more but took almost twice as much memory, and frames of 1 second cost 0.2%.
- Frame types: silence/constant, compressed, and raw PCM. The raw fallback means incompressible audio grows only by the size of the headers.
- Detect unused low bits, for example 16-bit audio stored as 24-bit.
- Renumber the samples of a channel when it skips many values, or undo the amplification that caused the gaps. The encoder compares the candidates on a quarter of the frame, unless a factor is certain.
- Store a channel that is the same as the one before it only once.

### Prediction

This is how `normal` and `max` predict. See below for `fast`.

1. **Least squares:** a solver predicts from 8 to 32 past samples of the channel and half as many of the other channel. The second channel of a pair also sees the current sample of the first, so no separate stereo step is needed. The coefficients are solved again at least every 128 samples from recent audio, by encoder and decoder alike, so they are not stored. Up to four solvers with long and short memories work side by side, and count for more when they did well lately.
2. **Cascade of adaptive filters:** each one predicts what the previous one left over, and adjusts after every sample. It can also look at what the first stage left over in the other channel. It learns from each error one sample late, so that the processor does not have to wait for it.
3. **Final mix:** the filter outputs are added with weights that also adapt. A filter that does not help gets a low weight.

**All CPUs must calculate exactly the same.** The filters, the probability tables and the least squares solver use floating-point numbers, which is much faster. They use only operations with a result that IEEE 754 fixes (`+`, `-`, `*`, `/` and square root), in an order that the specification fixes. Everything else uses integers.

### Entropy coding

A range coder with adaptive probabilities. A power of two that follows the recent magnitudes splits each prediction error into a quotient and random low bits. The quotient is coded as one of 16 symbols. Two probability tables with different views of the recent magnitudes are averaged. They start each frame with a sensible distribution instead of an empty one.

### Stored coefficients, for `fast`

- **Prediction:** up to 32 past samples of the channel and 16 of the other one, with coefficients that are stored in the file. Blocks have 1,024 to 16,384 samples.
- **Encoder:** calculates the best coefficients, how many to use, how precisely to store them and how to divide the audio into blocks. All of this follows from sums of products, without trying alternatives.
- **Entropy coding:** fixed probability tables, measured on the tuning recordings, and a coder that decodes without divisions (ANS, as in Zstandard).
- **Integers only** in the decoder.

### Presets

| Preset | Purpose | Solvers | Adaptive filters (taps) |
| --- | --- | ---: | --- |
| `fast` | Much faster decoding, still smaller than FLAC | none, stored coefficients | none |
| `normal` | Default; must meet the FLAC size goal | 2 | 512 + 128 of the other channel, 256 + 32, 16 |
| `max` | Smallest files, slowest in both directions | 4 | 1024 + 256 of the other channel, 512 + 32, 256 + 32, 32 + 16, 16 |

These settings are stored in each frame, so the decoder does not need to know about presets.

## Parallelism and speed

- **Between frames:** the calling thread reads and writes files and calculates the hash. A pool of threads encodes or decodes the frames, and the results are put back in order. At most one and a half frames per thread are in progress, and their buffers are used again. Frames stay packed (2 bytes for a 16-bit sample) and only 4,096 samples at a time are unpacked, so memory use depends on the thread count and not on the file length.
- **Dynamic scheduling:** workers take the next frame when they are free. This matters on CPUs with mixed fast and slow cores, such as the i7-12700H in the development machine.
- **Decoding:** the frame index lets workers start anywhere in the file. For piped input, a reader finds the frames in sequence and still passes them to the workers.
- **Many files:** all files share one pool, so short files keep every core busy too.
- **Within a frame:** the whole frame loop is compiled twice, for AVX2 and for any processor, and chosen at runtime. Only the filter loop and the sum for stored coefficients are written by hand for AVX2. A plain Rust version is the reference, and the AVX2 version must match it bit for bit.
- **ARM64:** every ARM64 processor has NEON, so the compiler already uses it for the plain version. GitHub tests it, but a hand-written version needs an ARM64 machine to measure whether it helps.
- **Control:** `--threads N`, defaulting to all available threads. Output is byte-identical for any thread count.

## File format

[SPEC.md](SPEC.md) describes the format in full. This is the outline:

| Part | Contents |
| --- | --- |
| Summary | 128 bytes of text for people, such as the preset, length and compression |
| Header | Magic bytes `CRAB`, format version, sample type, bit depth, channel count, sample rate, channel layout, frame length, checksum |
| Metadata blocks | Marker, kind, length and two checksums, then the data. The kinds are tags, pictures, cue sheet, original file and padding. Unknown kinds are skipped |
| Audio frames | Marker, frame number, sample count, payload length, checksums of the payload, the decoded audio and the header, then the payload, which includes the filter settings |
| Footer | Marker, copy of the file header, total sample count, BLAKE3 hash of all audio, size of every frame, checksum, the footer's own length, end marker |

- **The index is at the end**, so the encoder can write to a pipe without knowing the length in advance. If the footer is missing or damaged, the decoder rebuilds the index by walking the frames.
- **Damage stays local:** a corrupt frame is reported with the range of samples that is missing, and the rest of the file remains decodable. If the file header is damaged, a seekable file can be opened with the copy in the footer.
- **All checksums are CRC-32.** They find damage before decoding. The BLAKE3 hash confirms the decoded audio.
- **Frames have a fixed length** within a file, at most 4,194,304 samples per channel. That gives every frame a known position and limits the memory that a decoder needs.
- **Supported audio:** integer PCM from 8 to 24 bits, 1 to 8 channels, any sample rate up to 768 kHz. 32-bit integer and 32-bit float may come later, with room reserved in the format. Until then, `encode` refuses them with a clear error.

### Restoring the original WAV file

- Store everything in the WAV file outside the audio samples: the header, extra chunks, padding bytes and any trailing data. Compress it when that makes it smaller.
- Store a BLAKE3 hash of the original file, so that `decode` and `test` can confirm the restored file is identical.
- `encode --discard-wav-data` leaves this data out. Decoding then writes a standard WAV header, and only the audio is guaranteed to be identical.
- Editing CRAB tags does not change the stored WAV data, so the original file can still be restored. Tags inside the WAV file are also copied to CRAB tags where possible.
- If a WAV file is malformed or uses an unsupported audio format, `encode` refuses it with a clear error instead of storing something it cannot restore.

## Tags

- Use the FLAC/Vorbis comment model: UTF-8 `NAME=value` pairs, case-insensitive names, repeated names allowed, order preserved.
- Support the usual fields, such as `TITLE`, `ARTIST`, `ALBUM`, `TRACKNUMBER`, `DATE` and `REPLAYGAIN_*`, along with any custom name.
- Store pictures with the same fields as FLAC: type, MIME type, description, dimensions and data.
- Store tags at the front with padding, so most edits do not rewrite the audio.
- Copy tags, pictures and cue sheets when converting from FLAC. They are stored exactly as FLAC stores them, so FLAC output can still be added later.
- Export tags as a text file that `metaflac` can import, and pictures as image files.

## Command line

The [README](README.md#use) shows the commands, and `crab help` all options.

- Input: WAV, FLAC and raw PCM. Output: WAV and raw PCM. AIFF can follow later.
- `encode`, `decode` and `test` accept several files, folders with `--recursive`, and pipes. Folders keep their structure, files that are already converted are skipped, and the originals are never deleted.
- At most 4 files are handled at the same time, and they share one thread pool.
- `encode` decodes its own output and compares it with the input, unless `--no-verify` is used. This costs time, but a new codec should prove itself first.
- `decode --salvage` replaces damaged audio with silence.
- Existing files are only replaced with `--force`. Output goes to a temporary file, which is renamed when it is complete and removed after an error or Ctrl+C. Named pipes and devices are written directly, and symbolic links stay links.
- Exit codes: 0 if everything went well, 1 if something failed, 2 for a mistake in the command.

## Project layout *(proposed)*

```text
crab-codec/
├── PLAN.md
├── RESULTS.md           measurements and test results, by date
├── SPEC.md              format specification
├── crates/
│   ├── crab-codec/      library: codec, container, tags, streaming API
│   ├── crab-test-signals/  generated edge cases for tests
│   └── crab-cli/        the `crab` command
├── tools/corpus/        corpus manifest and download script
├── tools/codecs/        install scripts for the codecs we compare with
├── tools/bench/         comparison with other codecs
├── tools/reference-decoder/  slow Python decoder that checks SPEC.md
├── tools/recordings/    measurements of concerts and of the live music corpus
├── tools/windows/       runs the tests on Windows, started from WSL
├── tools/site/          makes the website for GitHub Pages
├── tools/fuzz/          random input that tries to break the decoder and file readers
├── tools/documentation/ draws the figures of docs/ and makes the web page
├── docs/                explanation of how CRAB works, for readers new to compression
├── benchmarks/          recorded results and report.html, with graphs
├── testdata/            small audio set for automated tests
└── corpus/              test audio, ignored by git
```

- Keep dependencies few: the library uses `blake3` and `crc32fast`, and for FLAC input `claxon` and `md5`. FLAC input is a feature that can be switched off, because `claxon` is licensed under Apache-2.0 only. The thread pool uses only the standard library. The command also uses `clap` for its options and `ctrlc` to clean up after Ctrl+C. Check each crate's licence and maintenance before adding it.
- `unsafe` is allowed only in the SIMD module, for one Windows call in the command, and in the fuzzer.

## Milestones

Each milestone ends with its "Done when" condition met.

### 0. Project setup

- [x] Create the git repository and Cargo workspace
- [x] Choose a licence: `MIT OR Apache-2.0`
- [x] Add `LICENSE-MIT`, `LICENSE-APACHE`, the `Cargo.toml` licence field and a contribution note in the README
- [x] Write the CI workflow: formatting, Clippy, documentation, tests on x86-64 and ARM64
- [x] Push to GitHub and see CI pass on both architectures
- [x] Publish the documentation and all benchmark results as a website with GitHub Pages: `tools/site/build.py` makes it, and `.github/workflows/site.yml` publishes it after all checks pass, except perhaps those on macOS
- [x] Choose **GitHub Actions** as the source under **Settings → Pages**, and see the website work: <https://rdvdijk.github.io/crab-codec/>
- [x] Check that the names are free on crates.io: `crab-codec` and `crab-cli` were free on 2026-12-27. `crab` is taken, so only the command uses that name

**Done when** CI passes on an empty workspace.

### 1. Measurement tools

- [x] Select the corpus: varied genres, quiet and loud masters, mono, speech, 16- and 24-bit, high sample rates
- [x] Split it into a tuning set and a held-out set by release, so that we do not tune to the test
- [x] Write a repeatable, verified download script
- [x] Download the full corpus and check every file for signs of earlier lossy compression
- [x] Take a 25-second excerpt of every tuning recording for quick checks, 10 minutes in total. The benchmark tool cuts these itself
- [x] Generate edge cases: silence, full-scale noise, impulses, single samples, extreme values. See `crates/crab-test-signals`
- [x] Write install scripts for Monkey's Audio and OptimFROG, which put both in `tools/codecs/bin/` (ignored by git)
- [x] Write the benchmark tool, `tools/bench`: size and speed against FLAC, Monkey's Audio, OptimFROG and WavPack, with tool versions recorded
- [x] Record the baselines. FLAC is the one to beat; the others show how much room is left
- [x] Add a small set of freely licensed audio to the repository for CI, in `testdata/audio`

**Done when** one command produces a repeatable comparison table.

#### Test corpus

Open recordings, and concerts that the artists allow fans to share without selling them, listed with licence, creator and checksum in `tools/corpus/manifest.tsv`. Run `tools/corpus/fetch.sh` to download them.

| Set | Contents | Size |
| --- | --- | --- |
| `tuning` | 24 recordings from 9 releases, 134 minutes | 1.05 GB |
| `heldout` | 23 recordings from 10 releases, 123 minutes | 0.90 GB |
| `independent` | 20 recordings from 20 releases, 122 minutes | 0.94 GB |
| `concerts` | 207 recordings of 10 concerts by 5 artists, downloaded only on request | 10.2 GB |
| `testbench` | 50 FLAC decoder test files, for checking FLAC import only | 47 MB |

- Never choose settings with `heldout`. It is not fully independent any more: `hairy-larry` led to renumbering unused values, and every recorded run measured the set.
- Measure `independent` only at milestones, and never choose or change anything because of a single recording in it. The benchmark refuses to record it. If it ever leads to a change, it needs a successor.
- The 12 concerts in `independent` were drawn at random with a fixed seed: one for each decade since the 1970s from a soundboard, and one from the audience. The other 8 were chosen partly by hand, because many uploads with an open licence are really commercial albums or made by AI. Each release gives one track, usually the one nearest the middle that lasts 2.5 to 12 minutes. No artist is in another set.
- The Musopen string quartets and Hebrides overture were left out. They contain almost nothing above 16 kHz, which could make CRAB look better than it is.
- Every recording decodes cleanly. None shows the sharp cutoff of an MP3 conversion: the steepest drop is 15 dB, against 36 to 65 dB for our own MP3 test conversions. This cannot rule out lossy samples inside a mix.
- Known gaps: little modern, heavily limited commercial music, no surround music, and few vocal recordings. Two performers appear in both `tuning` and `heldout`, with different works: Kimiko Ishizaka and the Czech National Symphony Orchestra.

### 2. Compression prototype

- [x] Single-threaded integer predictor and entropy coder, with a working decoder
- [x] Compare frame lengths, filter lengths, stereo methods, warm start and entropy coders
- [x] Test per-frame filter selection, replaying the start of each frame, and blended entropy models. Keep each one only if its gain justifies its cost
- [x] Measure decoding speed per core for each option
- [x] Test coding around unused sample values. No tuning recording has them, so develop this with generated signals
- [x] Set the minimum decoding speed for each preset
- [x] Record the results and the chosen design in this file

**Done when** the prototype round-trips the corpus and beats `flac -8 -e -p` on the held-out set. **If it misses the 3% target, we stop and reconsider the design before building further.**

### 3. Core library

- [x] Frame encoder and decoder based on the chosen design
- [x] Container reading and writing, including footer recovery
- [x] Frame checksums and BLAKE3 hash of all audio
- [x] Streaming API and seeking to an exact sample
- [x] Property tests over sample values, lengths, bit depths and channel counts
- [x] CI check that fails when the CI audio set gets larger or its output changes unexpectedly

**Done when** all supported formats round-trip through `.crab` files.

### 4. Parallelism and SIMD

- [x] Parallel encoder and decoder with bounded memory
- [x] AVX2 filter loop, tested against the plain version
- [ ] NEON filter loop, if measurements on ARM64 show that it helps (postponed until there is an ARM64 machine to measure on)
- [x] Test that output is identical for different thread counts
- [x] Measure scaling from one thread to all threads, and fix bottlenecks

**Done when** the scaling goal is met in both directions.

### 5. Format specification

- [x] Write `SPEC.md` in enough detail for an independent decoder
- [x] Write that decoder in Python, and compare it with the library on valid and damaged frames
- [x] Define behaviour for every invalid or unknown value
- [x] Create small reference files with expected hashes, in `testdata/reference`
- [x] Confirm that the reference files decode identically on ARM64, in an emulator
- [x] Get `SPEC.md` approved
- [x] Freeze format version 1: set the version number to 1 and write the reference files again
- [x] Replace it with the faster version 2, as there has been no release
- [x] Replace that with version 3, for better compression
- [x] Replace that with version 4, which can undo an amplification
- [x] Replace that with version 5, with offsets and copied channels
- Dropped: freeze the format with the first release. CRAB stays an experiment

**Done when** the reference files decode correctly and you have approved the specification.

### 6. Tags and conversion

- [x] Tags, pictures, cue sheets and padding
- [x] Tag editing in place, with a safe rewrite when the padding runs out
- [x] WAV input and output, and FLAC input
- [x] Byte-for-byte WAV restoration, tested with unusual headers, odd-sized chunks, trailing data and RF64 files over 4 GB
- [x] Decoding without the stored WAV data, for the `--discard-wav-data` option of milestone 7

**Done when** FLAC → CRAB keeps the audio, tags, pictures and cue sheets unchanged, and WAV → CRAB → WAV gives identical files.

### 7. Command-line tool

- [x] `encode`, `decode`, `test`, `info` (including `--md5`) and `tag`
- [x] WAV input through a pipe. The library needs to read the whole file first, so this uses a temporary file
- [x] Multiple files, recursive folder conversion, pipes, progress display and useful exit codes
- [x] Progress, compression and time left for each file that is being handled
- [x] Export of tags, pictures and cue sheets
- [x] End-to-end tests

**Done when** every command works on the corpus.

### 8. Hardening and release

- [x] Fuzz the decoder and metadata parser: no panics, hangs or unbounded memory use
- [x] Limit allocations based on untrusted sizes in the file
- [x] Limit the time spent searching for frames in a file made to slow the decoder down, with many valid frame headers that claim large payloads
- [x] Final benchmarks with settings and versions, in `benchmarks/report.html`
- [x] Try the command on Windows. See [Results](RESULTS.md#windows-2026-12-28)
- [x] Try the command on macOS: all tests pass there on GitHub, including those of the command
- [x] README and API documentation
- [x] Lower the memory use without changing the files. See [Results](RESULTS.md#memory-use-2026-12-28)
- [x] Measure `benchmarks/report.html` again, with format version 5
- [x] New settings for `normal`. See [Results](RESULTS.md#new-settings-for-normal-2026-12-30)
- [x] Improve `max` further, with format version 6. See [Results](RESULTS.md#ideas-for-max-2026-12-30)
- [x] Measure `benchmarks/report.html` again, with format version 6. See [Results](RESULTS.md#benchmark-with-format-version-6-2026-12-30)
- [x] Review the format before it becomes final, with format version 7. See [Results](RESULTS.md#format-review-2026-12-30)
- [x] A readable line of text at the start of each file, with format version 8. See [Results](RESULTS.md#readable-summary-2026-12-30)
- Dropped: version 1.0. CRAB stays an experiment, so the version went from `1.0.0-rc.1` to `0.8.0`

**Done when** fuzzing runs clean and all goals above are met or revised.

Milestones 9 and 10 were planned before version 1.0, because they can change the format.

### 9. Better compression for `max`

`max` saves only about 0.35% compared with `normal`, for 1.7 times the work, and makes some recordings larger. OptimFROG's preset 10 is at least 0.6% smaller, so there is room.

- [x] Find out where the remaining gain is: prediction, mixing or entropy coding
- [x] Test ideas on excerpts of the tuning set: a last correction step, better mixing, other filters, and better probabilities
- [x] Choose a design with its cost in speed, and keep decoding on one core at 10× real time or faster
- [x] Build it, with the specification, Python decoder, reference files and tests
- [x] Measure everything again, with the held-out set once at the end

**Done when** `max` is clearly smaller than now and not larger than `normal` on any tuning recording, or when the tests show that this costs too much.

### 10. A much faster `fast`

`fast` is only about 1.3 times as fast as `normal`. FLAC decodes about 7 times as fast on one core.

- [x] Find out which parts take the time, and how simple a preset can be while it still makes smaller files than `flac -8 -e -p`
- [x] Choose a design from measurements of size and speed
- [x] Build it, with the specification, Python decoder, reference files and tests
- [x] Measure everything again, with the held-out set once at the end

**Done when** `fast` is much faster than `normal` on one core in both directions and still beats `flac -8 -e -p` in total size.

### 11. Implementation guide

A technical guide to the code, in [docs/implementation-guide.md](docs/implementation-guide.md).

- [x] The encoder with the preset `normal`, with one real frame as the example
- [x] The decoder with the preset `normal`, with the same frame
- [ ] The preset `fast`: stored coefficients and the ANS coder

**Done when** a reader can follow every step of the encoder and the decoder in the code.

## Ideas for later

- [ ] 32-bit integer and 32-bit float audio
- [ ] WebAssembly decoder, so people can try `.crab` files in a browser
- [x] Choose new held-out recordings: the set `independent`
- [x] Run the fuzzer on GitHub, and make `--seconds` include the time to read its saved inputs
- Dropped: a C interface and a Symphonia decoder, as routes into audio players. CRAB stays an experiment without player support

## Risks

| Risk | Response |
| --- | --- |
| Compression gain is smaller than hoped | Milestone 2 tests this first, before most of the work |
| Decoding is too slow on weak devices | Measure per-core speed early; `fast` limits the cost |
| Restarting predictors in each frame costs too much | Tune the frame length and try the warm start |
| Encoder and decoder disagree on some CPU | Only operations with exactly defined results, reference files, tests on two architectures |
| Heavily limited, noisy masters barely shrink | Report results per file, not only as an average |

## Open questions

None at the moment.

## Decision log

| Date | Decision |
| --- | --- |
| 2026-12-27 | Name: CRAB, "CRAB: Completely Reversible Audio Bitstream". Project: `crab-codec`. Extension: `.crab` |
| 2026-12-27 | Slower per-core decoding than FLAC is acceptable in exchange for smaller files, so CRAB uses adaptive prediction |
| 2026-12-27 | "Completely reversible" means that WAV files are restored byte for byte by default, with an option to leave the non-audio data out |
| 2026-12-27 | 32-bit audio comes after version 1, with room reserved in the format |
| 2026-12-27 | Hashes use BLAKE3, because it can run in parallel. MD5 is calculated only on request |
| 2026-12-27 | Licence: `MIT OR Apache-2.0`, so that players and tools can adopt CRAB easily |
| 2026-12-27 | Filter settings are stored per frame, so the encoder can choose the best ones for each frame |
| 2026-12-27 | Test corpus: openly licensed recordings only for now, so that anyone can repeat the measurements |
| 2026-12-27 | The project stays local for now. ARM64 must be tested before the format is frozen in milestone 5 |
| 2026-12-27 | The size target for `max` is 4% instead of 5%, because the baselines show that 5% would mean beating OptimFROG near its maximum |
| 2026-12-27 | Left out, because milestone 2 showed almost no gain: a warm start, replaying the frame start, choosing filters per frame, trying both channel orders, and learned blending of entropy models |
| 2026-12-27 | Minimum decoding speed on one core: 30× (`fast`), 20× (`normal`) and 10× (`max`) |
| 2026-12-27 | Checksums use CRC-32, which is fast and enough to find accidental damage. The BLAKE3 hash covers the rest |
| 2026-12-27 | The first stage uses a stronger regularization, because the solver sometimes failed on very predictable audio. This also makes files slightly smaller |
| 2026-12-27 | `SPEC.md` is approved as the basis for format version 1, including the copy of the file header in the footer. The freeze follows after the ARM64 test |
| 2026-12-27 | ARM64 is tested with the QEMU emulator while the project stays local |
| 2026-12-27 | Format version 1 is frozen. Every later version of CRAB must read these files, and existing reference files never change |
| 2026-12-27 | No FLAC output. It is unusual for a codec's own tools and would need a FLAC encoder. Metadata is stored as in FLAC, so it can be added later |
| 2026-12-27 | Scaling is compared with independent runs instead of the number of cores, because the power limit of a laptop slows all cores down when many of them work |
| 2026-12-28 | Lower the memory use only in ways that keep files identical. Frames stay 4 seconds long: 2 seconds would halve the memory again, but make files about 0.1% larger |
| 2026-12-28 | Higher learning rates and frames of 2 seconds instead of 4. Files stay as small, and memory use drops by 30 to 40% |
| 2026-12-28 | The format is not frozen any more, because there has been no release. It may change to gain speed, and is frozen again before version 1.0 |
| 2026-12-28 | Format version 2 replaces version 1, without support for the old files. It is about twice as fast, with files that are 0.1% larger |
| 2026-12-28 | Improve the compression of `max` first, then make `fast` much faster, both before version 1.0 |
| 2026-12-28 | Format version 3: up to four solvers side by side, filters that see both channels, and probability tables that do not start empty. `max` takes twice as long for files that are 0.5% smaller |
| 2026-12-28 | `fast` stores its coefficients in the file, as FLAC does, instead of learning them while decoding. This is a new frame type, still in format version 3. Three presets stay enough |
| 2026-12-28 | `normal` gets a second solver and a filter that also sees the other channel: about 0.2% smaller for about 12% more time |
| 2026-12-28 | `Settings`, `Adaptive`, `Solver` and `Filter` are marked `#[non_exhaustive]` and have functions to create them, so they can get new fields and kinds after version 1.0 |
| 2026-12-28 | `Decoder::recover_with_pool` opens files with a damaged header with all threads, and `crab` uses it |
| 2026-12-28 | `replace_metadata` and `copy_with_metadata` let a program choose where a file with new tags is written, so that Ctrl+C during `crab tag` leaves nothing behind |
| 2026-12-28 | `crab decode --salvage` finds the problems while it writes what is left, so it decodes a damaged file at most twice instead of three times |
| 2026-12-29 | Damage in the last 8 bytes of a file is reported too, as the specification asks. No audio is lost then, and `--salvage` still restores the original WAV file |
| 2026-12-29 | Format version 4: a channel that was amplified after it had its final number of bits is stored as it was before. The file says how the program calculated, and has corrections for samples that still differ. See [Results](RESULTS.md#amplified-audio-2026-12-29) |
| 2026-12-29 | Format version 5: an amplified channel can also have a constant offset, and a channel that is the same as the one before it is stored only once. The encoder no longer estimates whether such a change helps, but compares the sizes. See [Results](RESULTS.md#live-music-corpus-2026-12-29) |
| 2026-12-30 | `normal` gets longer filters, chosen with the live music corpus: concert recordings become about 0.8% smaller, for about a third more time |
| 2026-12-30 | Format version 6: loud errors count less while the solvers and filters learn, which helps `normal` and `max`. `max` gets new filters and frames of 4 seconds, for more memory. Two filter cascades side by side are left out, because they nearly halve the speed for less than 0.1%. See [Results](RESULTS.md#ideas-for-max-2026-12-30) |
| 2026-12-30 | Format version 7, after a review: a checksum of the audio in each frame, a marker before each metadata block, data that must end where the decoder does, at most 1 MiB of compressed WAV data, and rules for later versions. See [Results](RESULTS.md#format-review-2026-12-30) |
| 2026-12-30 | Format version 8: files start with a line of text for people, which decoders ignore. It has no tags, because those can change and can contain codes for the terminal. See [Results](RESULTS.md#readable-summary-2026-12-30) |
| 2026-12-30 | The command shows progress for each file with its own code, without `indicatif`. Terminals without codes to move the cursor get one line with the total |
| 2026-12-30 | The command starts with its version, names a source and output folder only once, and shows the compression of all files together |
| 2026-12-30 | CRAB stays an experiment: no release, no final format, and no support in audio players. The README starts with this, and says that the project is fully vibe-coded with Claude Opus 5.6 |
| 2026-12-30 | The version is `0.8.0` instead of `1.0.0-rc.1`. The second number is always the version of the format, and a test checks that |
| 2026-12-30 | The concerts benchmark uses ten public concerts from archive.org instead of private recordings, so that anybody can repeat it. See [Results](RESULTS.md#public-concerts-2026-12-30) |
| 2026-12-31 | The encoder compares candidates for amplified audio on a quarter of each frame, and skips the comparison if there is no doubt. Affected recordings encode about 1.5 times as fast, and are 0.005% larger on average. See [Results](RESULTS.md#faster-search-2026-12-31) |
| 2026-12-31 | The project goes to GitHub, still as an experiment. GitHub Actions runs the tests on Linux, Windows and macOS, and publishes the documentation and all benchmark results as a website |
| 2026-12-31 | `claxon` stays the FLAC reader, because CRAB will not be released. It refuses two rare kinds of valid files, and does not notice a change of the sample rate. See [Results](RESULTS.md#tags-and-conversion-2026-12-27) |
| 2026-12-31 | The README says that files are usually 3 to 5% smaller than FLAC's, and that OptimFROG reaches about the same size. The totals of the sets depend too much on a few recordings. See [Results](RESULTS.md#independent-review-2026-12-31) |
| 2026-12-31 | Claude never pushes to GitHub. Only the owner does |
| 2026-12-31 | A new set of 20 recordings, `independent`, takes over from the held-out set for milestones. The benchmark refuses to record it, so that it stays independent. See [Results](RESULTS.md#independent-recordings-2026-12-31) |
| 2026-12-31 | The README now says usually 3 to 8% smaller than FLAC's instead of 3 to 5%. With `normal`, that holds for 16 of the 20 independent recordings, and for 178 of all 274 open ones. See [Results](RESULTS.md#independent-recordings-2026-12-31) |
| 2026-12-31 | After the independent review: undoing amplification stays, the results get their own file, and the code for frames is split into three files |
| 2026-12-31 | After a strict review of the Rust code: a failed write can no longer lead to a file that seems complete, a failed read no longer looks like damage, and `ThreadPool::new` returns an error if threads cannot start |
| 2026-12-31 | From the same review: clearer code, documentation of all public parts and their errors, and lints that keep it that way. The workspace states Rust 1.91 as its minimum, which only Clippy checks. Skipped: another dependency for the Windows terminal, and changes to the library that only matter for a release |
| 2026-12-31 | A review for edge case bugs found none in the codec, and seven around it, now fixed: outputs and exports never replace each other or the input, names can be as long as the system allows, pipes work as input, `--raw` finds all audio behind damaged metadata, the FLAC reader continues after an interruption, and names of files cannot control the terminal |
| 2026-12-31 | `crab info --histogram` shows the distribution of the bitrate, its course over time, and the settings and changes of the frames, without decoding the audio |
