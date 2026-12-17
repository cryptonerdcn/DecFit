# DecFit 文档

[返回首页](../README_cn.md) · [English](README.md)

## 开始使用

| 想做什么 | 从这里开始 |
| --- | --- |
| 玩音游 | [自己打，或让本机的 Coba 打一局](guides/beat_cn.md) |
| 安装并运行模型 | [首次使用](guides/getting-started_cn.md) · [一键安装](guides/one-line-install_cn.md) |
| 操作终端界面 | [快捷键和界面](guides/tui-spec_cn.md) · [错误码与故障排查](guides/diagnostics_cn.md) |
| 用自己的数据测试 | [比较模型](models/task-comparison_cn.md) · [按测试集选择模型](models/task-suite-selection_cn.md) |
| 下载前检查模型是否合适 | [按硬件和任务选模型](models/model-selection_cn.md) · [输入限制和模型查找](models/request-fit-and-discovery_cn.md) |

## 接入应用

- [本地 API 访问和身份验证](reference/local-api-security_cn.md) · [接口和请求示例](reference/specialist-api_cn.md)
- [推理进程隔离](reference/worker-isolation_cn.md) · [各平台的差异](reference/worker-isolation-platforms_cn.md)
- [安全措施和限制](reference/security_cn.md) · [报告安全问题](../SECURITY_cn.md)

## 查看平台支持

| 系统 | 支持的配置 | 开发 | 打包和安装 |
| --- | --- | --- | --- |
| macOS · Apple Silicon | [macOS 支持范围](platforms/mac-support-matrix_cn.md) | [Mac 开发环境](maintainers/mac-development_cn.md) | [Mac 发行流程](maintainers/mac-release-runbook_cn.md) |
| Windows · x64 | [Windows 支持范围](platforms/windows-support-matrix_cn.md) | [Windows 开发环境](maintainers/windows-development_cn.md) | [安装与回滚](platforms/windows-local-install_cn.md) · [安装包验证](platforms/windows-package-authentication_cn.md) |
| Linux · x86-64 | [Linux 支持范围](platforms/linux-support-matrix_cn.md) | [Linux 开发环境](maintainers/linux-development_cn.md) | [Linux 发行流程](maintainers/linux-release-runbook_cn.md) |

## 查看实测记录

先看[本机性能测试](models/benchmark-evidence_cn.md)。以下记录只适用于各报告列出的版本和设备。

- [Decima 三平台实测](evidence/decima-clean-cross-platform-2026-10-23_cn.md) · [JSON 结果](evidence/decima-clean-cross-platform-2026-10-23.json)
- [Windows 上的 Decider CPU 和 CUDA](evidence/windows-decider-options-2026-10-05_cn.md) · [Decider 0.8B 构建记录](evidence/decider-0.8b-provenance-2026-10-03.json)
- [Decider Metal 数值研究](evidence/decider-metal-p2c-2026-10-04_cn.md) · [Metal 与 Kev 批处理验证](evidence/metal-safe-batch-m4pro-2026-10-03_cn.md)

## 维护 DecFit

- [仓库规则](maintainers/repository-policy_cn.md) · [项目改进原则](maintainers/project-improvement-principles_cn.md) · [终端界面快照](tui/)
- [运行时分发](maintainers/runtime-distribution-policy_cn.md) · [下载固定版本](maintainers/maintainer-downloads_cn.md) · [构建来源](maintainers/build-provenance_cn.md) · [发行检查](maintainers/first-release-testing_cn.md)
- [许可证](../LICENSE) · [第三方声明](../THIRD_PARTY_NOTICES.md)
