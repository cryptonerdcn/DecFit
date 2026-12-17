# macOS 支持范围

[文档目录](../README_cn.md) · [English](mac-support-matrix.md)

目标平台是 **Apple Silicon**。实测开发机为 macOS 27、M4 Pro、48 GiB 内存。macOS 14 是构建目标。其他芯片、较小内存和旧系统需单独验证。没有 Intel Mac 发行包。

三平台均已接入 Coba 150M、Decima Base Clean INT8 和 FP32、Julia Q8、Vela 2.0、MiniLM FP32 和 INT8、ModernBERT 的 CPU 路径。Vela 还支持文本提取。模型来源、设备规则和输入限制见[模型目录](../../src/catalog.rs)和[任务定义](../../src/tasks.rs)。

同一模型的不同精度按不同配置统计。部署时还要检查当前主机并完成真实推理。通用质量、校准、其他主机的内存峰值和延迟仍未知。各版发行包的实际验证范围见[发布说明](https://github.com/cryptonerdcn/DecFit/releases)。

## 共 19 项已接入配置

| 运行时 | 除三平台共有配置外的模型 |
| --- | --- |
| llama.cpp CPU 或 Metal | Laya Multilingual、Laya Typed Decisions |
| Core ML CPU | Laya Multilingual |
| llama.cpp CPU | Decider 0.8B Q8、2B v11 Q4、4B v2.1 Q4 |
| MLX Metal 主干与 CPU 输出头 | Kev 0.8B、4B |
| MPS | Von 1.2、Decider Vision 2B |
| ONNX Runtime CPU | BGE reranker v2 m3 |

## 实测记录

2026 年 11 月 2 日，CLI `8f413b296397` 在 18 项配置、20 条设备路径上通过功能验证。11 月的另一版增加了 Coba，并在这台 Mac 上通过 CPU 推理验证。另见 [Decima 参考对照](../evidence/decima-clean-cross-platform-2026-10-23_cn.md)。

Decider GGUF 的 Metal 路径和 Core ML 的 GPU、ANE 路径仍在研究。见 [Metal 数值差异](../evidence/metal-safe-batch-m4pro-2026-10-03_cn.md)和[混合计算实验](../evidence/decider-metal-p2c-2026-10-04_cn.md)。安装和更新见 [Mac 维护手册](../maintainers/mac-release-runbook_cn.md)。
