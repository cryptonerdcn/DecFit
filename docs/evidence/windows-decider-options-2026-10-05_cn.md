# Windows 上的 Decider CPU 与 CUDA

[文档目录](../README_cn.md) · [English](windows-decider-options-2026-10-05.md)

2026 年 10 月 5 日，开发机使用 Windows 11 Pro x64、i9-13900K、RTX 4090 和驱动 591.86。每个模型比较四个固定请求。通过条件为返回概率的最大绝对差不超过 0.01，分数差不超过 0.05，选项保持一致。

| 模型 | Q8 概率差 | Q4 概率差 |
| --- | ---: | ---: |
| 0.8B | 0.0077 | 0.0508 |
| 2B v11 | 0.0046 | 0.0155 |
| 4B v2.1 | 0.0063 | 0.0215 |

Q8 在这些用例上通过。三个 Q4 结果均超过概率差门槛，仍只支持 CPU。这些检查不证明原始 logits 相等或通用质量。

历史 ZIP 的 SHA-256 为 `a00ccd47cb8b5fbc5cd20023691e57af20ddcfd5ea0f334a26269ded9eeeaece`。独立 Q4 CUDA 实验的 CLI SHA-256 为 `6f438807fb4655357af8a2c7d85a3ee38bcfd8de460dd83ff3a984bb070c9bb1`。参见 [Windows 支持范围](../platforms/windows-support-matrix_cn.md)。
