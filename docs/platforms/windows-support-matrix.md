# Windows support

[All docs](../README.md) · [简体中文](windows-support-matrix_cn.md)

Target **Windows x64**. The development host ran Windows 11 on an Intel Core i9-13900K with about 63 GiB of usable memory and an RTX 4090. Use the [complete ZIP](windows-local-install.md) with its app-local VC libraries. CPU is the default.

All platforms include Coba 150M, Decima Base Clean INT8 and FP32, Julia Q8, Vela 2.0, MiniLM FP32 and INT8, and ModernBERT on CPU. Vela also supports extraction. See the [catalog](../../src/catalog.rs) and [task limits](../../src/tasks.rs) for sources and device rules.

The counts below cover integrated configurations. Two precisions of one model count separately. Check the actual host and run inference before use. Quality, calibration, peak memory and latency on other hosts remain unknown. The [release notes](https://github.com/cryptonerdcn/DecFit/releases) identify the checks on each packaged build.

## 18 integrated configurations

| Runtime | Additional models |
| --- | --- |
| llama.cpp on CPU or CUDA | Laya Multilingual, Laya Typed Decisions, Decider 0.8B, 2B v11 and 4B v2.1 Q8 |
| llama.cpp on CPU | Decider 0.8B, 2B v11 and 4B v2.1 Q4, Gutsy 0.8B Q8 |
| ONNX Runtime on CPU | BGE reranker v2 m3 |

Press `d` to select an available device. CUDA needs a compatible NVIDIA driver. DecFit does not install a driver. Kev, Von, Vision and Decider Q4 on CUDA remain research. See [Decider device comparisons](../evidence/windows-decider-options-2026-10-05.md).

## Recorded tests

November 2026 checks covered 17 CPU and five CUDA paths across two builds, `7874850369b2` and `844d2134f119`, with driver 610.88. A later build added Coba with 12 same-graph cases and 16 rejection checks. [Decima reference checks](../evidence/decima-clean-cross-platform-2026-10-23.md) · [Windows operations](../maintainers/windows-development.md)
