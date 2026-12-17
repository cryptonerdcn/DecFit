# 故障代码与恢复

[文档目录](../README_cn.md) · [English](diagnostics.md)

DecFit 在受管操作失败时附加诊断。CLI、TUI 和操作 JSON 使用同一故障代码和下一步操作。`decfit doctor --json` 还会检查所选模型的缓存和运行时。这些 doctor 检查只读文件并验证身份，不安装资源、不启动服务，也不删除文件。诊断不能证明模型质量或推理成功。

每条诊断包含 `code`、`stage`、可选的 `model_id`、`message`、`retryable`、`next_action` 和 `repair_scope`。消息保留底层错误链。`retryable=true` 表示完成所列操作或等待后，重试可能有效；它不会自动重试。`false` 表示只重复失败的请求不能解决问题。`null` 表示安全的重试策略未知。修复范围说明下一动作，不会产生新的删除授权。

| 代码 | 已确认的条件 | 下一步 |
|---|---|---|
| `port_in_use` | 所选端口存在其他监听程序，或系统报告地址已占用 | 选择空闲的 `--port`。不要停止 DecFit 不拥有的进程。 |
| `runtime_missing` | 所需的受管运行时或随包文件缺失 | 使用相同模型、设备、缓存和端口选项，在联网条件下运行 `decfit up`。随包归档缺失时，需使用完整且匹配的预编译包。 |
| `runtime_integrity` | 运行时清单、哈希或激活检查失败 | 运行相同的 `decfit up`，复用已有的验证修复流程。随包归档损坏时，重新安装完整且匹配的包。 |
| `runtime_incompatible` | 固定运行时未通过系统或加载器兼容检查 | 使用已验证适用于当前系统、架构和 ABI 的预编译包与后端。安装开发工具不是修复方法。 |
| `unsupported_platform` | 当前系统或架构没有已验证的产品路径 | 使用受支持的平台和匹配的包。 |
| `unsupported_binding` | 所选模型在当前平台没有集成路径 | 选择已集成的 READY 路径。研究候选需另行完成验收。 |
| `unsupported_device` | 所选模型路径不接受请求的设备 | 选择该路径已经验证的设备。仅在该路径支持 CPU 时才可选择 CPU。 |
| `insufficient_disk` | 实测磁盘预算不满足，或系统报告存储已满 | 释放缓存卷空间，或选择其他可写缓存目录。 |
| `insufficient_total_memory` | 检测到的总内存低于模型路径的准入门槛 | 选择更小的已验证模型，或使用总内存更大的主机。关闭应用不会增加总内存。准入估计不是内存峰值实测。 |
| `insufficient_memory` | 操作过程中，系统报告可用内存不足 | 释放可用内存，或选择更小的已验证模型。 |
| `cache_not_writable` | 操作无法创建或打开缓存目录 | 修正访问权限，或选择可写缓存目录。 |
| `cache_incomplete` | 所需固定资源缺失、无效或无法验证 | 联网并去掉 `--offline` 后，重试相同的 `decfit up`。有效文件和可用的下载片段会复用。 |
| `operation_busy` | 现有操作持有缓存锁 | 等待该操作完成。不要删除其锁。 |
| `cancelled` | 操作收到明确的取消信号 | 按 Enter 或重复命令继续。有效资源和可用下载片段保留。 |
| `request_busy` / `queue_timeout` | 容量已满，或请求未在排队期限内开始 | 等待或减少并发请求。仅凭该响应不能认定模型健康状态已降级。 |
| `request_timeout` | 已开始的请求超过结果等待期限 | 重试前检查 `/health`。若健康状态降级，可用相同的 `decfit up` 重启受管服务。 |
| `service_degraded` | 模型健康状态不可用，或受管 worker/传输失败 | 用相同的 `decfit up` 重启受管服务，再检查真实任务请求。 |
| `unknown` | 没有类型明确的检查能确认原因 | 保留错误和日志，用相同选项检查 `decfit doctor`。尚未确认可自动执行的修复。 |

分类依据是有类型的失败和明确的系统错误种类。它不会因为任意错误文本中出现“memory”“missing”或“cancelled”等词就推断原因。未分类的 worker 失败即使返回 HTTP 503，原因仍是 `unknown`。

API 失败响应保留现有 HTTP 状态、`error` 和 `detail` 字段。有类型的运行时失败会增加顶层 `diagnostic`。繁忙服务仍返回 HTTP 503，但模型健康状态可以保持正常。降级的 `/health` 响应增加 `diagnostic.code=service_degraded`，健康检查的 HTTP 状态不变。这些字段不能替代真实任务推理检查。

恢复继续使用已有的 `up`、固定资源检查、运行时代次和进程所有权。它不增加独立修复引擎、源码编译回退、驱动变更，也不授予删除其他模型的权限。离线模式仍可复用已验证的缓存归档来准备运行时；若离线准备失败，诊断会保留已确认的运行时缺失或完整性失败条件。

生成的 Windows PowerShell 示例用内置 JSON 功能读取诊断。若明确收到 `retryable=false`，它会立即停止并显示 `next_action`，不会自行重启服务。旧响应缺少诊断时，仍使用现有的有界 HTTP 重试策略。POSIX curl 示例会显示错误响应体，其有界 HTTP 重试只是通用回退策略；收到不可重试的诊断后，应按下一动作处理，不要继续重复请求。
