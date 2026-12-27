# Benchmark results

Each codec used one thread. Every file was decoded and compared with the original.

## Versions

- flac 1.5.0
- crab-codec from this repository

## Sizes: tuning

24 files, 134 minutes.

| Codec | Size | Of WAV | Against baseline | Average per file | Files smaller than baseline |
| --- | ---: | ---: | ---: | ---: | ---: |
| flac -8 -e -p | 976.4 MB | 52.92% | baseline |  |  |
| crab fast | 949.6 MB | 51.47% | -2.75% | -3.24% | 24 of 24 |
| crab normal | 940.3 MB | 50.96% | -3.70% | -4.35% | 24 of 24 |
| crab max | 937.1 MB | 50.79% | -4.02% | -4.74% | 24 of 24 |

| Recordings | flac -8 -e -p of WAV | crab fast | crab normal | crab max |
| --- | ---: | ---: | ---: | ---: |
| bat-shimon-burger | 47.1% | -3.75% | -6.57% | -7.27% |
| broke-for-free | 68.5% | -1.71% | -2.03% | -2.16% |
| hpr2620 | 62.1% | -3.31% | -3.67% | -3.75% |
| musopen-orchestral-quiet | 62.6% | -1.81% | -3.16% | -3.56% |
| musopen-schubert | 20.6% | -5.61% | -8.47% | -9.77% |
| open-goldberg | 45.8% | -1.77% | -2.22% | -2.64% |
| paniq | 66.6% | -2.81% | -2.97% | -3.03% |
| the-crypts | 50.9% | -3.96% | -4.57% | -4.75% |
| unfound88 | 54.0% | -3.48% | -4.04% | -4.25% |
