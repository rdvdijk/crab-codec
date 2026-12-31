# Reference files

Small `.crab` files for testing decoders. Together they use every frame type and every optional part of [SPEC.md](../../SPEC.md).

`expected.tsv` lists the audio format of each file, the number of samples per channel, and two BLAKE3 hashes: one of the file itself and one of the decoded audio, in the form that section 2.4 of the specification describes.

| File | What it tests |
| --- | --- |
| `empty` | No frames |
| `one-sample` | One sample, 8 bits, mono |
| `constant` | Constant frames |
| `verbatim` | Verbatim frames |
| `metadata` | Unknown metadata blocks, one of them empty |
| `wav-8-bit`, `wav-24-bit-in-4-bytes` | WAV files that can be restored. Their other data is stored as it is in the first one, and compressed in the second one |
| `tiny-frames` | Many frames of 17 samples |
| `clicks`, `clicks-fast` | Loud clicks in quiet 24-bit audio, which reach the limits of the arithmetic |
| `gaps-in-one-channel`, `gaps-fast` | One renumbered channel and one normal channel |
| `amplified`, `amplified-fast` | Three channels with an amplification that is undone, each calculated in another way, with corrections |
| `copies`, `copies-fast` | Five channels, two of which are copies of the one before. Two others have an amplification with an offset |
| `silence-in-one-channel` | One channel without sound, except at the end |
| `fade-to-silence` | Sound, and then silence for so long that the sums of the solvers become 0 |
| `unused-bits` | 16-bit audio stored as 24-bit |
| `violin-fast`, `speech-mono`, `violin-normal`, `piano-max` | Recordings, with each preset |
| `8-bit-3-channels`, `12-bit-5-channels`, `20-bit-8-channels`, `24-bit-6-channels` | Other bit depths and channel counts |
| `four-solvers` | Solver settings that no preset uses |
| `no-filters`, `eight-filters`, `longest-filter` | Filter settings that no preset uses |
| `excessive-predictions` | Predictions so large that they are replaced by 0 |

The recordings in `violin-fast`, `violin-normal`, `piano-max`, `unused-bits`, `speech-mono`, `longest-filter`, `four-solvers`, `amplified`, `amplified-fast`, `copies`, `copies-fast`, `silence-in-one-channel`, `gaps-fast` and `gaps-in-one-channel` are parts of the [test audio](../README.md) and keep the licences listed there. The last three are changed versions of `violin-live-16bit`, and the amplified ones and the copies are changed versions of `speech-24bit-mono`. The other files are generated.
