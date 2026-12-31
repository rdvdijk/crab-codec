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

The prototype meets both size targets on the full test sets. See [Results](#results).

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
- Existing files are only replaced with `--force`. Output goes to a temporary file, which is renamed when it is complete and removed after an error or Ctrl+C.
- Exit codes: 0 if everything went well, 1 if something failed, 2 for a mistake in the command.

## Project layout *(proposed)*

```text
crab-codec/
├── PLAN.md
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
- [x] Publish the documentation and all benchmark results as a website with GitHub Pages: `tools/site/build.py` makes it, and `.github/workflows/site.yml` publishes it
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
| `concerts` | 207 recordings of 10 concerts by 5 artists, downloaded only on request | 10.2 GB |
| `testbench` | 50 FLAC decoder test files, for checking FLAC import only | 47 MB |

- Use `heldout` only to check goals at milestones, never to choose settings. It is not fully independent any more: `hairy-larry` led to renumbering unused values, and every recorded run measured the set.
- The Musopen string quartets and Hebrides overture were left out. They contain almost nothing above 16 kHz, which could make CRAB look better than it is.
- Every recording decodes cleanly. None shows the sharp cutoff of an MP3 conversion: the steepest drop is 15 dB, against 36 to 65 dB for our own MP3 test conversions. This cannot rule out lossy samples inside a mix.
- Known gaps: little modern, heavily limited commercial music, no surround music, and few vocal recordings. Two performers appear in both sets, with different works: Kimiko Ishizaka and the Czech National Symphony Orchestra.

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
- [x] Try the command on Windows. See [Results](#windows-2026-12-28)
- [x] Try the command on macOS: all tests pass there on GitHub, including those of the command
- [x] README and API documentation
- [x] Lower the memory use without changing the files. See [Results](#memory-use-2026-12-28)
- [x] Measure `benchmarks/report.html` again, with format version 5
- [x] New settings for `normal`. See [Results](#new-settings-for-normal-2026-12-30)
- [x] Improve `max` further, with format version 6. See [Results](#ideas-for-max-2026-12-30)
- [x] Measure `benchmarks/report.html` again, with format version 6. See [Results](#benchmark-with-format-version-6-2026-12-30)
- [x] Review the format before it becomes final, with format version 7. See [Results](#format-review-2026-12-30)
- [x] A readable line of text at the start of each file, with format version 8. See [Results](#readable-summary-2026-12-30)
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

## Ideas for later

- [ ] 32-bit integer and 32-bit float audio
- [ ] WebAssembly decoder, so people can try `.crab` files in a browser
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
| 2026-12-29 | Format version 4: a channel that was amplified after it had its final number of bits is stored as it was before. The file says how the program calculated, and has corrections for samples that still differ. See [Results](#amplified-audio-2026-12-29) |
| 2026-12-29 | Format version 5: an amplified channel can also have a constant offset, and a channel that is the same as the one before it is stored only once. The encoder no longer estimates whether such a change helps, but compares the sizes. See [Results](#live-music-corpus-2026-12-29) |
| 2026-12-30 | `normal` gets longer filters, chosen with the live music corpus: concert recordings become about 0.8% smaller, for about a third more time |
| 2026-12-30 | Format version 6: loud errors count less while the solvers and filters learn, which helps `normal` and `max`. `max` gets new filters and frames of 4 seconds, for more memory. Two filter cascades side by side are left out, because they nearly halve the speed for less than 0.1%. See [Results](#ideas-for-max-2026-12-30) |
| 2026-12-30 | Format version 7, after a review: a checksum of the audio in each frame, a marker before each metadata block, data that must end where the decoder does, at most 1 MiB of compressed WAV data, and rules for later versions. See [Results](#format-review-2026-12-30) |
| 2026-12-30 | Format version 8: files start with a line of text for people, which decoders ignore. It has no tags, because those can change and can contain codes for the terminal. See [Results](#readable-summary-2026-12-30) |
| 2026-12-30 | The command shows progress for each file with its own code, without `indicatif`. Terminals without codes to move the cursor get one line with the total |
| 2026-12-30 | The command starts with its version, names a source and output folder only once, and shows the compression of all files together |
| 2026-12-30 | CRAB stays an experiment: no release, no final format, and no support in audio players. The README starts with this, and says that the project is fully vibe-coded with Claude Opus 5.6 |
| 2026-12-30 | The version is `0.8.0` instead of `1.0.0-rc.1`. The second number is always the version of the format, and a test checks that |
| 2026-12-30 | The concerts benchmark uses ten public concerts from archive.org instead of private recordings, so that anybody can repeat it. See [Results](#public-concerts-2026-12-30) |
| 2026-12-31 | The encoder compares candidates for amplified audio on a quarter of each frame, and skips the comparison if there is no doubt. Affected recordings encode about 1.5 times as fast, and are 0.005% larger on average. See [Results](#faster-search-2026-12-31) |
| 2026-12-31 | The project goes to GitHub, still as an experiment. GitHub Actions runs the tests on Linux, Windows and macOS, and publishes the documentation and all benchmark results as a website |
| 2026-12-31 | `claxon` stays the FLAC reader, because CRAB will not be released. It refuses two rare kinds of valid files, and does not notice a change of the sample rate. See [Results](#tags-and-conversion-2026-12-27) |
| 2026-12-31 | The README says that files are usually 3 to 5% smaller than FLAC's, and that OptimFROG reaches about the same size. The totals of the sets depend too much on a few recordings. See [Results](#independent-review-2026-12-31) |
| 2026-12-31 | Claude never pushes to GitHub. Only the owner does |

## Results

### Baselines, 2026-12-27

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

### Prototype, 2026-12-27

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

### Core library, 2026-12-27

- **The container costs 0.007%** of the file size on the quick set, including checksums and the frame index.
- **Round trips:** 1,500 random files with 8 to 24 bits, 1 to 8 channels, frames of 1 sample and longer, and random seeks, as well as every generated edge case.
- **Damage:** in a small file, every single byte was changed in turn, or removed, or had a byte added before it. Each time at most one frame was lost, and the loss was reported. Since milestone 5, a file with a damaged header can be opened with the copy in the footer. 5,000 files with heavier random damage never crashed the decoder or gave wrong audio.
- **Pinned output:** `testdata/expected.tsv` holds the size and hash of 24 encoded files, so any change to the output fails a test.

### Parallelism and SIMD, 2026-12-27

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

### Format specification, 2026-12-27

- **An independent decoder agrees with the library.** A Python decoder that follows `SPEC.md` reads all 19 reference files. It also gave the same result as the library for 6,000 frames with random damage and correct checksums: the same samples, or both refused the frame.
- **Problems found while writing the specification, now fixed:** two calculations could overflow on extreme audio, a tiny invalid frame could cause a lot of work, and the solver of the first stage could fail on very predictable audio.
- **ARM64 gives the same results.** The library's tests pass as ARM64 code in the QEMU emulator, and both the decoded audio and the encoded files are identical. The emulator says nothing about speed, and real ARM64 hardware has not been tried.

Sizes on the full tuning set after these changes, compared with `flac -8 -e -p`. All 24 files were decoded and compared with the original, and speeds on one thread did not change. The held-out set was not used.

| Preset | Before | After |
| --- | ---: | ---: |
| `fast` | -2.75% | -2.73% |
| `normal` | -3.70% | -3.73% |
| `max` | -4.02% | -4.09% |

### Tags and conversion, 2026-12-27

- **WAV files come back byte for byte:** 16 unusual files made by the tests, 11 written by `ffmpeg` and `flac`, the three WAV recordings in the tuning set, and an RF64 file of more than 4 GB. Files with floating-point, A-law or 32-bit audio are refused with a clear error.
- **FLAC metadata is kept unchanged.** For all 21 FLAC recordings in the tuning set, the audio and tags are the same as `flac` and `metaflac` give. The metadata blocks themselves are copied without changes.
- **Damaged input:** 2.8 million randomly damaged WAV, FLAC and CRAB files caused no crash. About 83,000 of the damaged WAV files were still readable, and all of them were restored exactly.
- **The Python decoder** restores WAV files too, from the description in `SPEC.md`.
- **Encoding reads a WAV file twice.** The hash of the whole file is stored before the audio, so it has to be known first.
- **Limits of `claxon`:** it refuses valid FLAC files with escape codes in Rice partitions, and bit depths such as 15 that only the start of the file mentions. It also accepts a file whose sample rate changes halfway, which `flac` refuses. All three are rare. Not every FLAC block is kept: data of other programs (`APPLICATION`) is counted but left out.

### Command-line tool, 2026-12-27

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

### Comparison with other codecs, 2026-12-27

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

### Hardening, 2026-12-27

- **Fuzzing runs clean.** `tools/fuzz/run.sh` ran for an hour with 12 processes and about 44.7 million inputs, and found no problems. It used at most 120 MiB. The slowest input took 12 seconds on the busy computer, for metadata that expands to 64 MiB. Earlier runs reported three problems. All three were mistakes in the fuzzer itself: two wrong expectations and a time limit that was too strict. The fuzzer is our own, because the usual one needs a nightly version of Rust.
- **Memory:** a 3 kB file with 60 frames of silence of the largest size needed 6.6 GB to check, and now needs 0.9 GB. The decoder limits how much audio waits at the same time.
- **Searching:** false frame headers that claim large, overlapping payloads now cost time in proportion to the file size. Repeated frames are decoded only once.
- **Slow frames remain possible.** A 2 kB file with the slowest settings that the format allows takes about 10 minutes of processor time for a single frame. Version 2 of the format limits all filters together to 4,096 taps, which brought this down to about 1.5 minutes. With the four solvers of version 3 it is about 2.5 minutes. The documentation tells programs to stop after a time of their own choice.
- **Also by design:** salvaging a file made for this purpose can write a very large amount of silence.
- **Windows and macOS:** the review led to changes in how files are replaced, how the progress line is cleared, names that differ only in case, and tag files that start with a byte order mark. Both systems were added to the CI workflow, which has not run yet.

### Final benchmarks, 2026-12-27

Measured with version `1.0.0-rc.1` and shown in full in [benchmarks/report.html](benchmarks/report.html). Every encoded file was decoded and compared with the original. Sizes are totals compared with `flac -8 -e -p`. Speeds are multiples of real time, for encoding / decoding.

| Preset | Tuning | Held-out | One thread | 20 threads |
| --- | ---: | ---: | ---: | ---: |
| `fast` | -2.72% | -4.13% | 37× / 49× | 156× / 212× |
| `normal` | -3.72% | -4.87% | 31× / 41× | 134× / 170× |
| `max` | -4.08% | -5.26% | 22× / 25× | 87× / 100× |

- **All size and speed goals are met.** All 47 files are smaller than with FLAC. The scaling goal was measured in milestone 4 and not again.
- **The hardening changed no file size**, and there is no sign that it cost speed. Every codec in this run was 11% to 37% faster than in the run three hours earlier, including those that did not change. That difference comes from the laptop, so compare speeds only within one run.

### Memory use, 2026-12-28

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

### Packed frames, 2026-12-28

Frames now stay in memory with 2 or 3 bytes for each sample instead of 4. The predictors look back only 17 samples, so only a window of 4,096 samples is unpacked at a time. Medians of six runs that alternate between the versions, for 3 minutes of audio with the default preset:

| Audio | Threads | Encoding before | Now | Decoding before | Now |
| --- | ---: | ---: | ---: | ---: | ---: |
| 44.1 kHz, 16-bit | 20 | 61 MiB | 40 MiB | 58 MiB | 38 MiB |
| 96 kHz, 24-bit | 20 | 118 MiB | 101 MiB | 128 MiB | 106 MiB |
| 44.1 kHz, 16-bit | 1 | 9 MiB | 7 MiB | 9 MiB | 7 MiB |

- **Files are identical** for excerpts of 21 tuning recordings with all three presets.
- **Speed is the same** within a few percent. The audio hash covers the packed form, so it no longer needs a conversion of its own.
- **Variable frame lengths were tried and do not help.** Longer frames compress better for every recording, so the best mix nearly always uses the longest frame that is allowed. Compared with 4 seconds, files are 0.30% larger with 1 second, 0.10% larger with 2 seconds, and 0.05% smaller with 8 seconds.

### Would a new format save memory? 2026-12-28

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

### Higher learning rates and 2-second frames, 2026-12-28

Total size of all recordings compared with `flac -8 -e -p`:

| Preset | Tuning before | Now | Held-out before | Now |
| --- | ---: | ---: | ---: | ---: |
| `fast` | -2.72% | -2.71% | -4.13% | -4.10% |
| `normal` | -3.72% | -3.82% | -4.87% | -4.93% |
| `max` | -4.08% | -4.14% | -5.26% | -5.27% |

All 47 files are still smaller than with FLAC. The settings were chosen with excerpts of the tuning set, and the held-out set was used once to check them. Encoding CD audio with 20 threads takes about 27 MiB instead of 39, and decoding 24 MiB instead of 38. Damage now costs 2 seconds of audio instead of 4.

### Speed with a new format, 2026-12-28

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

### Format version 2, 2026-12-28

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

### Better compression for `max`, 2026-12-28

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

### A much faster `fast`, 2026-12-28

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

### Windows, 2026-12-28

Tested on the Windows 11 of the development machine, with programs built in WSL for `x86_64-pc-windows-gnu`. `tools/windows/test.sh` repeats the tests.

- **All tests pass**, including the one with files over 4 GB. Encoded files are the same as on Linux, byte for byte.
- **Real recordings:** four files of 4 to 8 minutes, 16 and 24-bit, are the same as on Linux with every preset, in both directions.
- **Windows itself:** names with accents, Japanese and emoji, paths of more than 260 characters, pipes in `cmd.exe`, read-only files, files that another program has open, and invalid names all behave as intended. Ctrl+C stops within 30 ms, removes the unfinished file and keeps an existing one.
- **Fixed:** when the output cannot be written, the message now names the output file too.
- **Speed:** with 20 threads, `fast` takes about 10% longer than on Linux and `normal` about 30%. This was measured once, and the cause is not known.
- **Not tested:** the MSVC version, which most Rust developers on Windows use, and how the progress line looks in a Windows terminal.

### Clean-up of the code, 2026-12-28

A review of all code removed about 160 lines without changing any encoded byte. Compared with the program from before, on 30 seconds of audio and one thread, `fast` encodes 6 to 13% faster and decodes 5 to 9% faster. `normal` and `max` are about as fast as before. The report has not been measured again.

The four open points of this review were decided and carried out on the same day. See the decision log.

### Amplified audio, 2026-12-29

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

### Live music corpus, 2026-12-29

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

### Benchmark with format version 5, 2026-12-30

Total sizes compared with `flac -8 -e -p`. The two sets of open recordings did not change since version 3:

| Preset | Tuning, version 3 → 5 | Held-out, version 3 → 5 | One thread | 20 threads |
| --- | ---: | ---: | ---: | ---: |
| `fast` | -1.61% → -7.36% | -2.85% → -2.99% | 120× / 297× | 434× / 1001× |
| `normal` | -3.97% → -9.73% | -5.12% → -5.28% | 52× / 64× | 202× / 261× |
| `max` | -4.55% → -10.31% | -5.64% → -5.80% | 19× / 22× | 67× / 73× |
| OptimFROG preset 10 | -4.66% | -5.79% | 10× / 18× | 10× / 19× |

Most of the gain in the tuning set comes from the three tracks of one amplified album. All 47 files are smaller than with FLAC.

### Settings for concert recordings, 2026-12-30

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

### New settings for `normal`, 2026-12-30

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

### Ideas for `max`, 2026-12-30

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

### Benchmark with format version 6, 2026-12-30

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

### Live music corpus with format version 6, 2026-12-30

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

### Format review, 2026-12-30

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

### Readable summary, 2026-12-30

With format version 8, a file starts with 128 bytes of text, before the header:

```text
CRAB 8 (0.8.0) | normal | 44100 Hz, 16 bits, 2 channels | 0m05s, 220500 samples | 46.9%, 662 kbit/s
```

- **`head -n 1` and `less` show it well.** `cat` shows it too, but a file of 5 seconds already gives 2,687 more rows of garbage, so the line scrolls away. A control character to end the text did not stop `type` on Windows.
- **The compression is only known at the end,** so the encoder goes back to the start of the file. It cannot do that when it writes to another program, and then this part is missing.
- **The numbers stay right when tags change,** because metadata does not count.
- **Size:** 128 bytes more for each file. The coded audio is the same as in versions 6 and 7.

### Public concerts, 2026-12-30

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

### Faster search, 2026-12-31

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

### Independent review, 2026-12-31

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

- [ ] Choose new held-out recordings
- [ ] Run the fuzzer on GitHub, and make `--seconds` include the time to read its saved inputs
- Two files whose names differ only in case get the same output on a Windows drive that is used from Linux. Only with `--force`, one can replace the other.
- `kill` leaves an unfinished `.tmp` file. Handling it would also stop work that was started with `nohup`.
