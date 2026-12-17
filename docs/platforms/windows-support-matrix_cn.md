# Windows 支持范围

[文档目录](../README_cn.md) · [English](windows-support-matrix.md)

目标平台是 **Windows x64**。开发机运行 Windows 11，配备 Intel Core i9-13900K、约 63 GiB 可用内存和 RTX 4090。请保留[完整 ZIP](windows-local-install_cn.md) 中的 VC 库。默认使用 CPU。

三平台均已接入 Coba 150M、Decima Base Clean INT8 和 FP32、Julia Q8、Vela 2.0、MiniLM FP32 和 INT8、ModernBERT 的 CPU 路径。Vela 还支持文本提取。模型来源、设备规则和输入限制见[模型目录](../../src/catalog.rs)和[任务定义](../../src/tasks.rs)。

同一模型的不同精度按不同配置统计。部署时还要检查当前主机并完成真实推理。通用质量、校准、其他主机的内存峰值和延迟仍未知。各版发行包的实际验证范围见[发布说明](https://github.com/cryptonerdcn/DecFit/releases)。

## 共 18 项已接入配置

| 运行时 | 除三平台共有配置外的模型 |
| --- | --- |
| llama.cpp CPU 或 CUDA | Laya Multilingual、Laya Typed Decisions，以及 Decider 0.8B、2B v11、4B v2.1 的 Q8 版本 |
| llama.cpp CPU | Decider 0.8B、2B v11、4B v2.1 的 Q4 版本，以及 Gutsy 0.8B Q8 |
| ONNX Runtime CPU | BGE reranker v2 m3 |

按 `d` 选择可用设备。CUDA 需要兼容的 NVIDIA 驱动，DecFit 不会安装驱动。Kev、Von、Vision 和 Decider Q4 的 CUDA 路径仍在研究。参见 [Decider 设备对照](../evidence/windows-decider-options-2026-10-05_cn.md)。

## 实测记录

2026 年 11 月，两个构建 `7874850369b2` 和 `844d2134f119` 合计覆盖 17 条 CPU 和 5 条 CUDA 路径，驱动为 610.88。后续版本增加了 Coba，通过 12 项同图对照和 16 项拒绝检查。[Decima 参考对照](../evidence/decima-clean-cross-platform-2026-10-23_cn.md) · [Windows 使用与维护](../maintainers/windows-development_cn.md)
