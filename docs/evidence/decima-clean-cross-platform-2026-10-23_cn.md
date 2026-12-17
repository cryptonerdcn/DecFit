# Decima clean：三平台原生验收

[文档目录](../README_cn.md) · [English](decima-clean-cross-platform-2026-10-23.md)

日期：2026-10-23。本记录新增 `decima-base-clean-int8-onnx-cpu` 和 `decima-base-clean-fp32-onnx-cpu` 两条本地决定路线，使用 Rust 和固定 ONNX Runtime 1.30.0 CPU provider。产品无需准备 Python 环境或编译器。[机器可读证据](decima-clean-cross-platform-2026-10-23.json)分开记录数值对照构建、最终已安装包、早期空缓存检查和失败对照。旧证据保留原构建身份。

## 结果与实测范围

| 平台 | 实际主机 | 新增路线 | 当前目录：已接入 / 研究 |
|---|---|---|---:|
| macOS arm64 | macOS 27 / M4 Pro / 48 GiB | INT8、FP32 CPU | 16 / 20 |
| Windows x86_64 | Windows 11 / i9-13900K / 约 64 GiB | INT8、FP32 CPU | 15 / 37 |
| Linux x86_64 | Ubuntu 24.04.3 / N100 / 15.37 GiB | INT8、FP32 CPU | 7 / 33 |

这些是 binding 数量，不是独立模型家族数，也不是硬件能运行的模型上限。研究候选继续可见，但不能安装。Linux 既有 Laya/Decider 数值门槛和未验收 GPU 路线仍然有效。本次测试了三台已有开发主机；其他芯片、干净系统、最低系统版本和 GPU 后端不能继承结果。

每个平台的每种精度均通过 **35 个请求包 / 66 个问题**的上游对照，所比较的公开舍入答案差异为零。参考使用固定上游源码、ONNX Runtime 1.30.0、Transformers 5.9.0、tokenizers 0.22.2、NumPy 2.2.6。参考使用单 CPU 线程，产品报告成功创建会话时的四线程设置。INT8 与独立逐问的上游 `decide` 一致；FP32 在这些用例中也与上游多问题批处理一致。上游补齐形状的 INT8 批处理在 Mac 对照中有 13/35 包不同，因此保留每个问题原始计算形状。结果不证明原始张量逐值相等、所有 SDK 模式或通用模型质量。

完整包已在专属用户目录实际安装。完整回归构建（source05）的每种精度通过真实 C/N/S API、60 场景 / 180 标签回归集、30 次短输入 HTTP benchmark、离线重启和当前构建任务集选型。随后仅修正 TUI/README 文字的最终 source06 包，另通过 10 场景 / 30 标签的当前构建反馈、30 次短输入 benchmark、离线、终端和卸载检查。更改 `DECFIT_CPU_THREADS` 后，旧任务证据失效；恢复配置后重新可用。Mac 和 Linux 还通过真实 80×24 终端选择与 Enter 部署，按 q 退出后 API 继续响应。Windows 有原生 CLI 验收及共享渲染器快照，本记录不声称最终包经过 ConPTY 实测。

完整回归构建另做了现有模型回归：Mac 的 Laya、Decider、MiniLM；Windows 的 Gutsy、Laya、Decider、MiniLM；Linux 的 MiniLM。Linux Laya 继续受既有数值门槛阻止。检查覆盖当前 CPU API 和离线重启，没有重做所有旧路线的独立数值验收。Gutsy 是恢复的已验收 Windows 工作，不算本次研究新接入的家族。各模型输入规则仍不同：例如 Gutsy 要求非空 instructions；Decider Noul 需要 instructions 或 true/false 描述。早期控制器误以为 bare null 对所有模型都有效，修正了控制器，没有修改产品代码。

## 固定资产与行为

模型 revision 为 `a37e006fd4015c3c96176c341f3d6620f8a101f3`，上游代码为 `9705517ea8b0ca6612571187b40bab154e6d2583`。每种精度选取七项模型资产，INT8 合计 **371,303,226 字节**，FP32 合计 **1,319,536,449 字节**，均不含运行时下载。资产固定大小和 SHA-256，并保留 Apache-2.0 声明。clean 训练数据描述属于发布者披露，不是独立训练审计。见 [INT8 manifest](../../assets/models/decima-base-clean-int8.json)、[FP32 manifest](../../assets/models/decima-base-clean-fp32.json)。

支持 Choice、Noul 和有序 Score 子集。上限为 32 个问题、255 个选择项、10 个评分等级、512 个问题加 state token、64 个选项 token、每请求 16,384 个编码 token。超限返回 422。唯一的问题适配沿用上游重复问题在词边界缩短的规则；state 和选项不静默截断。`long`、`ordinal`、`over` 等未支持扩展会被拒绝。CPU adapter 保留各问题原始图形状；有界选项缓存核对完整 token 身份，state 只复用最近的完整编码，不复用双向编码的局部前缀。

最终默认最多使用四个 CPU 线程，受可用并行度限制。N100 上，数值对照构建的 255 选项请求返回 200，INT8 耗时 15.60 秒，FP32 耗时 25.13 秒。另一个合法长请求实际触发 30 秒上限，返回结构化 `request_timeout` / 503，随后的小型 C/N/S 请求成功，健康状态保持正常。早期单线程超时后永久降级的失败记录继续保留。这些时间只描述固定输入和对应构建，不代表普遍速度。

## 生命周期与包身份

早期检查使用真正的空模型及运行时缓存。最终安装包复测预置了之前下载的固定字节，再由 CLI 校验，不重复声称空下载验收。产品环境禁止或排除了编译器、Python、pip、uv；Linux 还排除 `df`，磁盘检查改用原生系统调用。离线重启、共享运行时保留、删除运行中的模型、最后一个 ORT 用户删除、无关文件保留及重复卸载均通过。原验收缓存单独保留，本任务启动的服务均已停止。

最终 source06 源码清单 SHA-256 为 `47d01368be3d4bb6eb24cb56d7fa751e61da80e68d9f0afc3cf5e147fdc6c3ca`，冻结档案 SHA-256 为 `bf5083b348756502d0941f16a942fed6ca75fa35e41e6248ebc864302bfabfb2`。source05 完整回归构建另保留其身份。从数值对照构建到 source05，仅修改任务缓存的执行环境校验、研究候选的保守设备元数据及 Linux 包 README；从 source05 到 source06，仅修正 TUI/README 文字，包括删除 Linux 为 mock 的过时提示。adapter、模型及运行时 manifest、tokenizer、API 数学和图代码相同。最终包另做功能与任务证据检查，数值结果仍归属于之前二进制的哈希。

| 本地完整包 | 档案 SHA-256 |
|---|---|
| macOS arm64 | `6d0494e3b8ade2d50cd859bd54768fa1b90e6083d177666595ba8ca3762a57b2` |
| Windows x86_64 | `fa518fb99d295ce01e60dee57d145ff717835e62d1460243ceb344561bdf02c3` |
| Linux x86_64 | `3490d7c096f0422170dd3765709b99b66293dc635141eca69ae33c2064b0664d` |

这些是未签名的本地开发候选包，记录了完整工作区源码清单。Git 基线 commit 不等于完整构建源码。正式发布的干净源码门槛会正确拒绝 dirty snapshot，不能绕过。公开签名、公证、干净主机、公共下载和 Homebrew 入口验收仍未完成。包哈希检查完整性，不认证发布者。

手写回归集含英文、中文、日文各 20 个场景，显示准确率、Brier、Score 误差的取舍，两种精度均留在 Pareto 候选清单。它不是具有代表性的留出质量集或校准证据。独占峰值内存、通用质量、校准和其他主机延迟仍为 `unknown`。
