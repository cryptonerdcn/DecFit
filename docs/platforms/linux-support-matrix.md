# Linux support

[All docs](../README.md) · [简体中文](linux-support-matrix_cn.md)

Target **Linux x86-64** with glibc 2.39 or later, AVX2 and FMA. The development host ran Ubuntu 24.04.3 with kernel 6.14 on an Intel N100 with 15.37 GiB of memory. ARM64, musl and GPU deployments have no release support.

All platforms include Coba 150M, Decima Base Clean INT8 and FP32, Julia Q8, Vela 2.0, MiniLM FP32 and INT8, and ModernBERT on CPU. Vela also supports extraction. See the [catalog](../../src/catalog.rs) and [task limits](../../src/tasks.rs) for sources and device rules.

The counts below cover integrated configurations. Two precisions of one model count separately. Check the actual host and run inference before use. Quality, calibration, peak memory and latency on other hosts remain unknown. The [release notes](https://github.com/cryptonerdcn/DecFit/releases) identify the checks on each packaged build.

## 10 integrated CPU configurations

The two additional models are Kev 0.8B and Von 1.2 with the fixed PyTorch CPU runtime. DecFit prepares their private runtime. On the N100, Von caused paging and requires manual selection.

Laya and Decider remain research after numerical differences on Linux. BGE exceeds the tested host's memory threshold. A research entry cannot start a deployment.

## Recorded tests

On November 2, 2026, nine CPU configurations passed task requests and lifecycle checks across builds. A separate Coba package passed on November 21. Its SHA-256 is `54d064d444ff7aa81d31f5edb1ba80c162bcf99b5a974b7b71b0d5ae531ac249`. [Decima reference checks](../evidence/decima-clean-cross-platform-2026-10-23.md) · [Linux runbook](../maintainers/linux-release-runbook.md)
