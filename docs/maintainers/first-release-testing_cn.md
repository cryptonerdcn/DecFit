# 发行测试

[文档目录](../README_cn.md) · [English](first-release-testing.md)

每份验收绑定最终归档、CLI SHA-256、源码身份、模型与运行时版本。编译、工具隔离、开发机实测、干净系统、签名后入口分别记录，不相互替代。

## 维护者入口

在目标系统使用完整包。Mac 和 Linux 发行手册及 Windows 安装指南列出当前的构建、打包和入口命令。安装后，使用包内 CLI 并参看首次使用指南。完整下载和预置资产运行分别记录。 [Mac 发行手册](mac-release-runbook_cn.md) · [Linux 发行手册](linux-release-runbook_cn.md) · [Windows 安装](../platforms/windows-local-install_cn.md) · [首次使用](../guides/getting-started_cn.md)

运行 `cargo build --locked --release --bin decfit` 构建 CLI。构建、完整包、实际推理与入口的结果分别记录。

`prepare_first_release.py` 校验本地完整归档及其逐个文件，并核对共同源码和版本。本地草案始终标记为 `publication_ready=false`。发布前记录下载入口和干净系统验收结果、各入口选定的信任检查，以及发布批准。[分发信任检查](../reference/security_cn.md#发布者认证)

## 原生包快速验证

使用要验证的完整原生包中的 CLI，保留与 CLI 相邻的固定 ONNX Runtime。Windows 使用包内的 `decfit.exe`。计时前，在专用私有缓存中预置该主机使用的官方固定 MiniLM INT8 资产。该缓存须无运行中的服务，并使用已确认空闲的本地回环端口。 [Mac 资产](../../assets/models/minilm-int8-onnx.json) · [Windows 和 Linux x64 资产](../../assets/models/minilm-int8-windows-onnx.json)

将以下内容以 UTF-8 保存为 `rerank.json`。

```json
{"query":"How can I get a refund for a duplicate charge?","documents":["The weather is sunny today.","Contact billing to reverse the duplicate payment."],"top_n":1}
```

将缓存和端口占位符换成实际值，并将 `decfit` 换成候选 CLI 的路径。在解压目录中，Mac 和 Linux 使用 `./bin/decfit`，Windows 使用 `.\decfit.exe`。

```text
decfit --cache-dir "<test-cache>" --port <unused-port> --model minilm-l6-rerank-int8-onnx-cpu --device cpu --isolation managed --offline up
decfit --cache-dir "<test-cache>" --port <unused-port> --model minilm-l6-rerank-int8-onnx-cpu request --file rerank.json
decfit --cache-dir "<test-cache>" --port <unused-port> stop
```

响应的 `model` 必须为 `minilm-l6-rerank-int8-onnx-cpu`，且只有一个结果，其 `index` 为 `1`。分数数值不作要求。

操作者对每台主机设两分钟上限，从 `up` 开始计至 `stop` 成功。请求失败时记录失败，仍执行 `stop`。超时则中断本次操作，记录失败，再单独清理由该缓存启动的服务。
