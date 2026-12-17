# Linux 支持范围

[文档目录](../README_cn.md) · [English](linux-support-matrix.md)

目标平台是 **Linux x86-64**，需要 glibc 2.39 或更新版本、AVX2 和 FMA。开发机运行 Ubuntu 24.04.3，内核为 6.14，配备 Intel N100 和 15.37 GiB 内存。发行包不支持 ARM64、musl 或 GPU 部署。

三平台均已接入 Coba 150M、Decima Base Clean INT8 和 FP32、Julia Q8、Vela 2.0、MiniLM FP32 和 INT8、ModernBERT 的 CPU 路径。Vela 还支持文本提取。模型来源、设备规则和输入限制见[模型目录](../../src/catalog.rs)和[任务定义](../../src/tasks.rs)。

同一模型的不同精度按不同配置统计。部署时还要检查当前主机并完成真实推理。通用质量、校准、其他主机的内存峰值和延迟仍未知。各版发行包的实际验证范围见[发布说明](https://github.com/cryptonerdcn/DecFit/releases)。

## 共 10 项已接入 CPU 配置

另两项是使用固定 PyTorch CPU 运行时的 Kev 0.8B 和 Von 1.2。DecFit 自动准备专用环境。Von 在 N100 上出现换页，需要手动选择。

Laya 和 Decider 在 Linux 上存在数值差异，仍在研究。BGE 超过实测主机的内存门槛。研究候选无法启动部署。

## 实测记录

截至 2026 年 11 月 2 日，多个构建合计通过九项 CPU 配置的任务请求和生命周期验证。11 月 21 日，Coba 在独立的包上通过验证。该包的 SHA-256 为 `54d064d444ff7aa81d31f5edb1ba80c162bcf99b5a974b7b71b0d5ae531ac249`。[Decima 参考对照](../evidence/decima-clean-cross-platform-2026-10-23_cn.md) · [Linux 维护手册](../maintainers/linux-release-runbook_cn.md)
