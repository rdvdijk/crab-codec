# Benchmark results

Each codec used one thread. Every file was decoded and compared with the original.

## Versions

- flac 1.5.0
- crab-codec from this repository

## Sizes: quick

24 files, 10 minutes.

| Codec | Size | Of WAV | Against baseline | Average per file | Files smaller than baseline |
| --- | ---: | ---: | ---: | ---: | ---: |
| flac -8 -e -p | 78.2 MB | 52.01% | baseline |  |  |
| crab fast | 76.0 MB | 50.56% | -2.79% | -3.43% | 24 of 24 |
| crab normal | 75.4 MB | 50.15% | -3.57% | -4.47% | 24 of 24 |
| crab max | 75.1 MB | 49.98% | -3.90% | -4.89% | 24 of 24 |

| Recordings | flac -8 -e -p of WAV | crab fast | crab normal | crab max |
| --- | ---: | ---: | ---: | ---: |
| bat-shimon-burger | 46.8% | -4.10% | -6.80% | -7.49% |
| broke-for-free | 70.1% | -1.93% | -2.28% | -2.43% |
| hpr2620 | 62.3% | -3.83% | -4.13% | -4.19% |
| musopen-orchestral-quiet | 56.2% | -1.54% | -2.36% | -2.66% |
| musopen-schubert | 20.0% | -6.27% | -9.07% | -10.56% |
| open-goldberg | 46.2% | -1.86% | -2.37% | -2.83% |
| paniq | 70.2% | -2.91% | -3.15% | -3.27% |
| the-crypts | 54.5% | -4.28% | -4.94% | -5.16% |
| unfound88 | 57.4% | -3.35% | -3.71% | -3.84% |

## Speed

Multiples of real time on the quick set, one thread, best of up to 3 runs, on 12th Gen Intel(R) Core(TM) i7-12700H.

| Codec | Encoding | Decoding |
| --- | ---: | ---: |
| flac -8 -e -p | 6× | 486× |
| crab fast | 27× | 38× |
| crab normal | 23× | 30× |
| crab max | 15× | 18× |
