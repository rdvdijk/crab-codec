# Test audio

Five-second excerpts for automated tests, so that they do not need the full corpus. They come from the `tuning` set, shortened, recompressed as FLAC and with embedded artwork removed. The full recordings and their sources are listed in [tools/corpus/manifest.tsv](../tools/corpus/manifest.tsv).

`expected.tsv` lists the size and hash of each file after encoding with every preset. A test compares them with the current encoder. After an intended change, run it with `UPDATE_EXPECTED=1`:

```sh
UPDATE_EXPECTED=1 cargo test -p crab-codec --test testdata
```

The recordings are not covered by CRAB's own licence:

| File | Recording | Creator | Licence |
| --- | --- | --- | --- |
| `orchestra-24bit-48k` | Grieg, In the Hall of the Mountain King, from 2:10 | Czech National Symphony Orchestra, for Musopen | Public domain |
| `piano-16bit-in-24bit` | Schubert, Sonata D. 664, third movement, from 1:00 | Paul Pitman, for Musopen | Public domain |
| `piano-24bit-96k` | Bach, Goldberg Variations, Aria, from 1:00 | Kimiko Ishizaka | [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/) |
| `speech-24bit-mono` | Hacker Public Radio 2620, from 5:00 | dodddummy | [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/) |
| `electronic-24bit-48k` | As Colourful As Ever, from 1:30 | Broke For Free | [CC BY 3.0](https://creativecommons.org/licenses/by/3.0/) |
| `electronic-16bit` | Box, from 2:00 | Yoma | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) |
| `rock-16bit` | Teenager, from 0:40 | The Crypts! | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) |
| `violin-live-16bit` | Opening, from 2:00 | Yael Bat-Shimon and Ariel Burger | [CC BY 3.0](https://creativecommons.org/licenses/by/3.0/) |
