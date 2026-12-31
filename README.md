# CRAB

> [!WARNING]
> **This is an experiment, and it is fully vibe-coded with Claude Opus 5.6.**
>
> - **Written by AI:** Claude Opus 5.6, an AI model by Anthropic, wrote all of the code, the tests, the file format and the documentation, including this page. A human gave the directions and made the choices.
> - **No release:** CRAB will not be released. There is no stable version, and none is planned.
> - **The format can change at any time:** a newer version of CRAB may not be able to read your older `.crab` files. The second number of the version is the format: CRAB 0.8.0 uses format 8.
> - **No audio player supports it:** you have to convert `.crab` files back to WAV to listen to them.
>
> Do not use CRAB as the only copy of audio that you want to keep. Use [FLAC](https://xiph.org/flac/) for that.

**CRAB: Completely Reversible Audio Bitstream** is an experimental lossless audio codec, written in Rust. Its files use the `.crab` extension.

CRAB:

- makes smaller files than FLAC: usually 3 to 8% smaller, and more than 10% for some recordings that were made louder afterwards
- uses all CPU cores for both encoding and decoding
- supports tags and pictures the way FLAC does
- restores original WAV files byte for byte
- keeps damage local: a damaged file loses only the parts that were hit

OptimFROG makes files of about the same size. With the preset that comes closest, it takes about 4 times as long to encode and 3 times as long to decode on one thread, and it gains nothing from more threads. CRAB is also open source, and can decode what is left of a damaged file.

Decoding takes about 15 times as much work as for FLAC: an hour of music takes about 20 seconds on a laptop with 20 threads, and about 75 seconds on one thread. The preset `fast` needs only 4 and 12 seconds, for files that are usually only 1 to 3% smaller than FLAC. It also needs more memory: about 30 MB for CD audio with that many threads, or 47 MB with the preset `max`, and less than 10 MB with one thread. [benchmarks/report.html](benchmarks/report.html) compares CRAB with FLAC, ALAC, WavPack, Monkey's Audio and OptimFROG. [benchmarks/concerts/report.html](benchmarks/concerts/report.html) does the same for ten complete concerts from [archive.org](https://archive.org/details/etree). The [website](https://rdvdijk.github.io/crab-codec/) shows both, and the results of all earlier measurements. Without it, download the files to view them in a browser.

See [PLAN.md](PLAN.md) for the design and progress, [RESULTS.md](RESULTS.md) for all measurements, and [SPEC.md](SPEC.md) for the format.

[How CRAB works](docs/how-crab-works.md) explains the compression step by step, with diagrams, for readers who are new to it. The same text is also a [web page](docs/how-crab-works.html).

The [implementation guide](docs/implementation-guide.md) follows one frame through the encoder and back through the decoder, with links to every function ([web page](docs/implementation-guide.html)). It covers the preset `normal`.

## Use

Build and install the `crab` command:

```bash
cargo install --path crates/crab-cli
```

| Command | What it does |
| --- | --- |
| `crab encode song.wav` | Writes `song.crab`, and decodes it again to check it. Also takes FLAC files |
| `crab encode -r music -o crab-music` | Converts all WAV and FLAC files in a folder, and skips those already done |
| `crab decode song.crab` | Writes `song.wav`: the same file as the original, if that was a WAV file |
| `crab test song.crab` | Checks whether a file is intact |
| `crab info song.crab` | Shows the audio format, size, tags and pictures |
| `crab info --histogram song.crab` | Also shows how the bitrate varies, and how the audio is compressed |
| `crab tag song.crab --set TITLE=Name` | Changes tags without encoding again |

`crab help encode` shows all options, and the same goes for the other commands. Existing files are never replaced without `--force`. The exit code is 0 if everything went well, 1 if something failed and 2 for a mistake in the command.

Every file starts with a line of text that says what it is, also where CRAB is not installed:

```bash
head -n 1 song.crab
```

```text
CRAB 8 (0.8.0) | normal | 44100 Hz, 16 bits, 2 channels | 4m05s, 10804500 samples | 62.3%, 879 kbit/s
```

The numbers say the version of the format and of the program, then the preset, the audio, its length, and its size compared with the audio without compression. Tags and pictures don't count.

A WAV file comes back exactly as it was, so changes that you made to the tags of the `.crab` file are not in it. If the original was a FLAC file, the new WAV file has no tags or pictures, and `crab decode` says so.

CRAB does not write FLAC files, but `flac` and `metaflac` can take over the audio and the tags:

```bash
crab decode song.crab && flac song.wav
```

```bash
crab tag song.crab --export-tags - | metaflac --import-tags-from=- song.flac
```

While it works, `crab` shows a line for each file, with the progress, the size and the time left:

```text
CRAB 0.8.0
From: music
To:   crab-music
cd1/01 First song.flac -> 01 First song.crab: 29.8 MB, 42.4%
cd1/02 Second song.flac  checking   80%  size 45.0%   0m03s left
cd2/01 Third song.flac   encoding   31%  size 58.1%   0m09s left
Total: 1 of 12 files   28%  size 48.4%   0m31s left
```

Sizes in percent are compared with the audio without compression. They can still change a little while a file is being encoded. `--quiet` only leaves the problems. All of this goes to standard error, so standard output can go to another program.

### What it supports

- **Audio:** 8 to 24 bits, 1 to 8 channels, up to 768 kHz. 32-bit integer and floating-point audio is refused.
- **Input:** WAV, including files over 4 GB (RF64), FLAC and raw audio.
- **Systems:** GitHub runs all tests on Linux (x86-64 and ARM64), Windows and macOS. On macOS, nobody has used the command by hand yet. On Windows, use `-r` with a folder instead of `*.wav`, because the command line there does not expand `*`.

### Damaged files

`crab test` says which samples are damaged. `crab decode --salvage` writes what is left, with silence in place of the damage. If no audio is lost, the original WAV file is still restored exactly. A damaged file can claim to be much longer than it is, so results of more than 1 GB that are mostly silence need `--allow-huge` as well.

## Use in a program

The library `crab-codec` reads and writes streams, with or without threads. This command opens its documentation, with examples:

```bash
cargo doc -p crab-codec --no-deps --open
```

Broken or malicious files give an error, not a crash, and memory use has a limit. Time does not: silence takes almost no space, and in the worst case that the format allows, a frame of a few kB takes two and a half minutes. A small file can also become very large when decoded. A program that accepts files from strangers should set its own limits for the time and the size of the result.

## Development

```bash
cargo test --workspace
tools/windows/test.sh   # the same tests on Windows, started from WSL
```

Compression tests use about 2 GB of openly licensed recordings. This command downloads and verifies them:

```bash
tools/corpus/fetch.sh
```

A second decoder in Python follows the specification step by step, to check that the document is right. It is very slow and only meant for small files:

```bash
python3 tools/reference-decoder/crab_decode.py testdata/reference/violin-normal.crab
```

The fuzzer changes files at random to find input that breaks the decoder or the file readers. It takes a minute by default, and keeps what it learned for the next time:

```bash
tools/fuzz/run.sh
```

For every change to `main`, GitHub runs the tests on Linux, Windows and macOS, and the fuzzer for two minutes. If all of that passes, except perhaps the tests on macOS, it publishes the documentation and the benchmark results as a website. In a new copy of the repository, first choose **GitHub Actions** as the source under **Settings → Pages**. This command makes the same website in `target/site`:

```bash
tools/site/build.py
```

Benchmarks compare CRAB with FLAC, WavPack, Monkey's Audio and OptimFROG. FLAC and WavPack are available from most package managers. These scripts install the other two in `tools/codecs/bin`, inside this project only:

```bash
tools/codecs/install-monkeys-audio.sh
```

```bash
tools/codecs/install-optimfrog.sh
```

OptimFROG is optional. It is closed source and is downloaded over an unencrypted connection, so the script only checks that the file is the same one we first tested.

This command compares the installed codecs on ten minutes of excerpts. Add `--help` to see the other options:

```bash
cargo run --release -p crab-bench
```

This command measures everything and draws [benchmarks/report.html](benchmarks/report.html), a page with graphs of file sizes, speeds and memory use:

```bash
cargo run --release -p crab-bench -- --record tuning heldout
```

It takes about an hour, and other work on the computer would distort the speeds. Each run is saved in [benchmarks/runs](benchmarks/runs), and the page shows what changed since an earlier run. To see the effect of a change, leave out `heldout`, so that the settings do not follow those recordings. ALAC is measured with `ffmpeg`.

A third set is for milestones only, so that it stays a fair test. The benchmark does not record it with the others:

```bash
cargo run --release -p crab-bench -- independent --out benchmarks/independent
```

CRAB is mainly meant for live recordings, so there is a separate benchmark with ten concerts: two each by Grateful Dead, Drive-By Truckers, Billy Strings, Elliott Smith and Godspeed You! Black Emperor. These commands download 10 GB, measure for about four hours, and write [benchmarks/concerts/report.html](benchmarks/concerts/report.html):

```bash
tools/corpus/fetch.sh concerts
```

```bash
python3 tools/recordings/measure.py && python3 tools/recordings/report.py
```

The artists allow fans to share these recordings, but not to sell them.

The recordings are not part of this project and keep their own licences, listed in [tools/corpus/manifest.tsv](tools/corpus/manifest.tsv). The same goes for the excerpts in [testdata](testdata/README.md).

## Licence

The optional `flac` feature of the library is on by default. It uses `claxon`, which is licensed under Apache-2.0 only.

Licensed under either of these, at your option:

- [Apache License, Version 2.0](LICENSE-APACHE)
- [MIT License](LICENSE-MIT)

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this project by you, as defined in the Apache-2.0 licence, shall be dual licensed as above, without any additional terms or conditions.
