# Benchmark results

Each codec used one thread. Every file was decoded and compared with the original.

## Versions

- flac 1.5.0
- crab-codec from this repository

## Sizes: heldout

23 files, 123 minutes.

| Codec | Size | Of WAV | Against baseline | Average per file | Files smaller than baseline |
| --- | ---: | ---: | ---: | ---: | ---: |
| flac -8 -e -p | 831.7 MB | 52.20% | baseline |  |  |
| crab fast | 796.6 MB | 50.00% | -4.23% | -6.01% | 23 of 23 |
| crab normal | 790.7 MB | 49.63% | -4.93% | -7.02% | 23 of 23 |
| crab max | 787.7 MB | 49.44% | -5.29% | -7.64% | 23 of 23 |

| Recordings | flac -8 -e -p of WAV | crab fast | crab normal | crab max |
| --- | ---: | ---: | ---: | ---: |
| der-rabe | 36.3% | -4.68% | -5.52% | -5.82% |
| hairy-larry | 55.6% | -20.89% | -21.83% | -22.73% |
| hpr3553 | 69.4% | -2.41% | -2.57% | -2.54% |
| loyalty-freak | 64.0% | -3.20% | -4.18% | -5.04% |
| musopen-goldberg | 16.9% | -8.02% | -10.96% | -12.65% |
| musopen-orchestral-loud | 62.3% | -1.26% | -2.24% | -2.49% |
| open-wtc | 43.0% | -2.20% | -2.55% | -2.95% |
| orquesta-de-perros | 69.5% | -2.70% | -3.59% | -4.31% |
| unfound53 | 43.8% | -5.11% | -5.46% | -5.53% |
| urban-guerrillas | 67.7% | -3.65% | -4.11% | -4.26% |
