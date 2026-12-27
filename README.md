# CRAB

**CRAB: Completely Reversible Audio Bitstream** is a lossless audio codec in development, written in Rust. Its files use the `.crab` extension.

CRAB aims to:

- make smaller files than FLAC
- use all CPU cores for both encoding and decoding
- support tags and pictures the way FLAC does
- restore original WAV files byte for byte

**CRAB is not ready for use yet.** The library can write and read `.crab` files, convert WAV and FLAC files and handle tags. Version 1 of the format is final, but the `crab` command does nothing so far. See [PLAN.md](PLAN.md) for the design and progress, and [SPEC.md](SPEC.md) for the format.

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

The recordings are not part of this project and keep their own licences, listed in [tools/corpus/manifest.tsv](tools/corpus/manifest.tsv). The same goes for the excerpts in [testdata](testdata/README.md).

## Licence

The optional `flac` feature of the library is on by default. It uses `claxon`, which is licensed under Apache-2.0 only.

Licensed under either of these, at your option:

- [Apache License, Version 2.0](LICENSE-APACHE)
- [MIT License](LICENSE-MIT)

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this project by you, as defined in the Apache-2.0 licence, shall be dual licensed as above, without any additional terms or conditions.
