# macOS support

[All docs](../README.md) · [简体中文](mac-support-matrix_cn.md)

Target **Apple Silicon**. The development host ran macOS 27 on an M4 Pro with 48 GiB of memory. macOS 14 is a build target. Other chips, smaller memory sizes and older systems need separate tests. Intel Mac has no release package.

All platforms include Coba 150M, Decima Base Clean INT8 and FP32, Julia Q8, Vela 2.0, MiniLM FP32 and INT8, and ModernBERT on CPU. Vela also supports extraction. See the [catalog](../../src/catalog.rs) and [task limits](../../src/tasks.rs) for sources and device rules.

The counts below cover integrated configurations. Two precisions of one model count separately. Check the actual host and run inference before use. Quality, calibration, peak memory and latency on other hosts remain unknown. The [release notes](https://github.com/cryptonerdcn/DecFit/releases) identify the checks on each packaged build.

## 19 integrated configurations

| Runtime | Additional models |
| --- | --- |
| llama.cpp on CPU or Metal | Laya Multilingual and Laya Typed Decisions |
| Core ML on CPU | Laya Multilingual |
| llama.cpp on CPU | Decider 0.8B Q8, 2B v11 Q4 and 4B v2.1 Q4 |
| MLX on Metal with a CPU head | Kev 0.8B and 4B |
| MPS | Von 1.2 and Decider Vision 2B |
| ONNX Runtime on CPU | BGE reranker v2 m3 |

## Recorded tests

On November 2, 2026, CLI `8f413b296397` passed functional checks on 18 configurations across 20 device paths. A separate November build added Coba and passed CPU inference on this Mac. See the [Decima reference checks](../evidence/decima-clean-cross-platform-2026-10-23.md).

Decider GGUF on Metal and Core ML GPU or ANE remain research. See [Metal differences](../evidence/metal-safe-batch-m4pro-2026-10-03.md) and [the hybrid experiment](../evidence/decider-metal-p2c-2026-10-04.md). See the [Mac runbook](../maintainers/mac-release-runbook.md) for installation and updates.
