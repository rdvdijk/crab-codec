# Benchmark results

Each codec used one thread. Every file was decoded and compared with the original.

## Versions

- flac 1.5.0
- wavpack 5.9.0
- Monkey's Audio Console Front End (v 13.73)
- OptimFROG Lossless Audio Codec (Linux/x64) v5.100 [2016-09-02]

## Sizes: heldout

23 files, 123 minutes.

| Codec | Size | Of WAV | Against baseline | Average per file | Files smaller than baseline |
| --- | ---: | ---: | ---: | ---: | ---: |
| flac -8 -e -p | 831.7 MB | 52.20% | baseline |  |  |
| flac -8 | 832.7 MB | 52.26% | +0.11% | +0.12% | 0 of 23 |
| wavpack -hh -x3 | 828.8 MB | 52.02% | -0.35% | -0.40% | 18 of 23 |
| mac normal | 862.9 MB | 54.16% | +3.74% | +21.64% | 20 of 23 |
| mac extra high | 853.4 MB | 53.56% | +2.61% | +20.09% | 20 of 23 |
| ofr 2 (default) | 798.7 MB | 50.13% | -3.97% | -5.74% | 23 of 23 |
| ofr 10 | 783.6 MB | 49.18% | -5.79% | -8.36% | 23 of 23 |

| Recordings | flac -8 -e -p of WAV | flac -8 | wavpack -hh -x3 | mac normal | mac extra high | ofr 2 (default) | ofr 10 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| der-rabe | 36.3% | +0.15% | -0.72% | -2.35% | -4.25% | -3.17% | -5.35% |
| hairy-larry | 55.6% | +0.12% | -0.94% | -2.28% | -3.81% | -21.24% | -23.83% |
| hpr3553 | 69.4% | +0.14% | -0.63% | -0.86% | -1.34% | -1.96% | -2.66% |
| loyalty-freak | 64.0% | +0.11% | -1.32% | -1.65% | -2.86% | -2.78% | -5.34% |
| musopen-goldberg | 16.9% | +0.16% | +1.08% | +191.43% | +187.94% | -7.35% | -14.14% |
| musopen-orchestral-loud | 62.3% | +0.04% | -0.40% | -0.79% | -1.81% | -1.22% | -3.10% |
| open-wtc | 43.0% | +0.08% | +1.78% | -1.17% | -1.57% | -2.08% | -3.39% |
| orquesta-de-perros | 69.5% | +0.08% | -1.00% | -1.92% | -3.25% | -2.27% | -4.67% |
| unfound53 | 43.8% | +0.25% | -0.10% | -2.39% | -4.37% | -5.04% | -6.58% |
| urban-guerrillas | 67.7% | +0.14% | -1.53% | -2.58% | -3.35% | -3.35% | -4.52% |

## Sizes: quick

24 files, 10 minutes.

| Codec | Size | Of WAV | Against baseline | Average per file | Files smaller than baseline |
| --- | ---: | ---: | ---: | ---: | ---: |
| flac -8 -e -p | 78.2 MB | 52.01% | baseline |  |  |
| flac -8 | 78.2 MB | 52.05% | +0.08% | +0.09% | 0 of 24 |
| wavpack -hh -x3 | 77.8 MB | 51.74% | -0.52% | -0.75% | 21 of 24 |
| mac normal | 83.5 MB | 55.55% | +6.80% | +18.78% | 21 of 24 |
| mac extra high | 82.6 MB | 54.98% | +5.71% | +17.31% | 21 of 24 |
| ofr 2 (default) | 76.2 MB | 50.72% | -2.48% | -3.07% | 24 of 24 |
| ofr 10 | 74.7 MB | 49.70% | -4.44% | -5.60% | 24 of 24 |

| Recordings | flac -8 -e -p of WAV | flac -8 | wavpack -hh -x3 | mac normal | mac extra high | ofr 2 (default) | ofr 10 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| bat-shimon-burger | 46.8% | +0.06% | -1.36% | -2.85% | -6.49% | -3.88% | -9.32% |
| broke-for-free | 70.1% | +0.08% | -0.74% | -0.85% | -1.40% | -1.44% | -2.22% |
| hpr2620 | 62.3% | +0.10% | -0.86% | -1.99% | -3.27% | -3.44% | -4.61% |
| musopen-orchestral-quiet | 56.2% | +0.04% | -0.53% | -1.11% | -1.89% | -1.53% | -3.30% |
| musopen-schubert | 20.0% | +0.07% | -0.19% | +162.79% | +159.42% | -5.37% | -12.11% |
| open-goldberg | 46.2% | +0.05% | +1.48% | -1.05% | -1.57% | -1.78% | -3.32% |
| paniq | 70.2% | +0.15% | -1.35% | -1.76% | -2.45% | -2.47% | -4.43% |
| the-crypts | 54.5% | +0.09% | -1.81% | -2.78% | -3.91% | -3.80% | -5.17% |
| unfound88 | 57.4% | +0.14% | -0.71% | -1.71% | -2.48% | -3.02% | -4.04% |

## Sizes: tuning

24 files, 134 minutes.

| Codec | Size | Of WAV | Against baseline | Average per file | Files smaller than baseline |
| --- | ---: | ---: | ---: | ---: | ---: |
| flac -8 -e -p | 976.4 MB | 52.92% | baseline |  |  |
| flac -8 | 977.3 MB | 52.97% | +0.09% | +0.11% | 0 of 24 |
| wavpack -hh -x3 | 974.1 MB | 52.80% | -0.23% | -0.38% | 19 of 24 |
| mac normal | 1030.5 MB | 55.85% | +5.54% | +18.54% | 21 of 24 |
| mac extra high | 1018.2 MB | 55.19% | +4.28% | +16.95% | 21 of 24 |
| ofr 2 (default) | 953.7 MB | 51.69% | -2.32% | -2.76% | 24 of 24 |
| ofr 10 | 930.9 MB | 50.45% | -4.66% | -5.52% | 24 of 24 |

| Recordings | flac -8 -e -p of WAV | flac -8 | wavpack -hh -x3 | mac normal | mac extra high | ofr 2 (default) | ofr 10 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| bat-shimon-burger | 47.1% | +0.07% | -0.99% | -2.44% | -6.28% | -3.55% | -9.15% |
| broke-for-free | 68.5% | +0.08% | -0.23% | -0.55% | -1.12% | -1.19% | -2.03% |
| hpr2620 | 62.1% | +0.10% | -0.46% | -1.59% | -2.83% | -2.89% | -4.17% |
| musopen-orchestral-quiet | 62.6% | +0.04% | -0.36% | -0.78% | -1.61% | -1.44% | -4.32% |
| musopen-schubert | 20.6% | +0.11% | -0.05% | +156.94% | +153.26% | -4.71% | -11.56% |
| open-goldberg | 45.8% | +0.06% | +1.57% | -0.98% | -1.41% | -1.68% | -3.05% |
| paniq | 66.6% | +0.19% | -1.29% | -1.31% | -2.08% | -2.08% | -4.82% |
| the-crypts | 50.9% | +0.14% | -1.00% | -2.11% | -3.22% | -3.43% | -4.85% |
| unfound88 | 54.0% | +0.14% | -0.14% | -1.65% | -2.79% | -2.95% | -4.46% |

## Speed

Multiples of real time on the quick set, one thread, best of up to 3 runs, on 12th Gen Intel(R) Core(TM) i7-12700H.

| Codec | Encoding | Decoding |
| --- | ---: | ---: |
| flac -8 -e -p | 7× | 602× |
| flac -8 | 172× | 609× |
| wavpack -hh -x3 | 21× | 194× |
| mac normal | 178× | 175× |
| mac extra high | 117× | 118× |
| ofr 2 (default) | 79× | 107× |
| ofr 10 | 9× | 16× |
