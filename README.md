# CRAB

**CRAB: Completely Reversible Audio Bitstream** is a lossless audio codec in development, written in Rust. Its files use the `.crab` extension.

CRAB aims to:

- make smaller files than FLAC
- use all CPU cores for both encoding and decoding
- support tags and pictures the way FLAC does
- restore original WAV files byte for byte

**CRAB is new, so keep your originals for now.** Everything below works, and version 1 of the format is final, but it still needs more testing before version 1.0. See [PLAN.md](PLAN.md) for the design and progress, and [SPEC.md](SPEC.md) for the format.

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
| `crab tag song.crab --set TITLE=Name` | Changes tags without encoding again |

`crab help encode` shows all options, and the same goes for the other commands. Existing files are never replaced without `--force`. The exit code is 0 if everything went well, 1 if something failed and 2 for a mistake in the command.

CRAB does not write FLAC files, but `flac` and `metaflac` can take over the audio and the tags:

```bash
crab decode song.crab && flac song.wav
```

```bash
crab tag song.crab --export-tags - | metaflac --import-tags-from=- song.flac
```

## Development

```bash
cargo test --workspace
```

Compression tests use about 2 GB of openly licensed recordings. This command downloads and verifies them:

```bash
tools/corpus/fetch.sh
```

A second decoder in Python follows the specification step by step, to check that the document is right. It is very slow and only meant for small files:

```bash
python3 tools/reference-decoder/crab_decode.py testdata/reference/violin-normal.crab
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

It takes about an hour, and other work on the computer would distort the speeds. Each run is saved in [benchmarks/runs](benchmarks/runs), and the page shows what changed since an earlier run. To see the effect of a change, leave out `heldout`: those recordings are only for milestones, so that they never influence the settings. ALAC is measured with `ffmpeg`.

The recordings are not part of this project and keep their own licences, listed in [tools/corpus/manifest.tsv](tools/corpus/manifest.tsv). The same goes for the excerpts in [testdata](testdata/README.md).

## Licence

The optional `flac` feature of the library is on by default. It uses `claxon`, which is licensed under Apache-2.0 only.

Licensed under either of these, at your option:

- [Apache License, Version 2.0](LICENSE-APACHE)
- [MIT License](LICENSE-MIT)

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this project by you, as defined in the Apache-2.0 licence, shall be dual licensed as above, without any additional terms or conditions.
