# Decider on Windows CPU and CUDA

[All docs](../README.md) · [简体中文](windows-decider-options-2026-10-05_cn.md)

On October 5, 2026, the development host ran Windows 11 Pro x64 on an i9-13900K with an RTX 4090 and driver 591.86. The experiment compared four fixed requests for each model. The limits were 0.01 for the maximum absolute difference in reported probabilities, 0.05 for scores and no change in the selected choice.

| Model | Q8 probability difference | Q4 probability difference |
| --- | ---: | ---: |
| 0.8B | 0.0077 | 0.0508 |
| 2B v11 | 0.0046 | 0.0155 |
| 4B v2.1 | 0.0063 | 0.0215 |

Q8 passed on these examples. Every Q4 result exceeded the probability limit. Q4 remains CPU only. These checks cannot establish raw logit equality or general quality.

The historical ZIP SHA-256 was `a00ccd47cb8b5fbc5cd20023691e57af20ddcfd5ea0f334a26269ded9eeeaece`. The separate Q4 CUDA experiment used CLI SHA-256 `6f438807fb4655357af8a2c7d85a3ee38bcfd8de460dd83ff3a984bb070c9bb1`. See [Windows support](../platforms/windows-support-matrix.md).
