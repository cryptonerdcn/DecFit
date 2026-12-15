<p align="center">
  <img src="docs/brand/decfit.svg" width="92" height="92" alt="">
</p>

<h1 align="center">DecFit</h1>

<p align="center"><strong>选一个适合你电脑的决策模型，一键启动本地 API。</strong></p>

<p align="center">
  <a href="#获取-decfit">获取 DecFit</a> ·
  <a href="#试着分派一张工单">运行示例</a> ·
  <a href="docs/task-comparison_cn.md">对比模型</a> ·
  <a href="docs/local-api-security_cn.md">接入 API</a> ·
  <a href="README.md">English</a>
</p>

这张工单该交给财务还是物流？哪条搜索结果最能回答用户的问题？DecFit 在你的电脑上运行小模型，返回程序可以直接读取的 JSON。

<p align="center">
  <img src="docs/brand/browse.svg" width="780" alt="Apple M4 Pro 示例界面。当前选中 Coba，Julia、Decima 和 Vela 也符合这台示例主机的条件。">
</p>

- **按任务和硬件选模型。** 下载前就能检查内存、磁盘、设备和输入长度限制。
- **在终端一键部署。** DecFit 自动下载并校验文件，准备运行环境，完成真实推理后才显示启动成功。
- **拿自己的数据做对比。** 用标好答案的样本找出模型分歧，在实际运行模型的电脑上测速度。

## 获取 DecFit

在 [GitHub Releases](https://github.com/cryptonerdcn/DecFit/releases) 查找 **v0.1.0**。如果发布页提供[一行安装命令](docs/one-line-install_cn.md)，可以直接使用。也可以下载对应的完整包。无需安装 Python、Rust 或 Docker，也无需管理员权限。

| 平台 | 发布页中的完整包 | 解压后的启动命令 |
| --- | --- | --- |
| [macOS · Apple Silicon](docs/mac-support-matrix_cn.md) | `decfit-0.1.0-macos-arm64.tar.gz` | `./bin/decfit` |
| [Windows · x64](docs/windows-support-matrix_cn.md) | `decfit-0.1.0-windows-x86_64.zip` | `.\decfit.exe` |
| [Linux · x86-64](docs/linux-support-matrix_cn.md) | `decfit-0.1.0-linux-x86_64.tar.gz` | `./bin/decfit` |

先[核对 SHA-256](docs/getting-started_cn.md)，再完整解压，保留目录结构。这些包没有发布者签名，Mac 包也未经过 Apple 公证。Linux 需要 glibc 2.39 或更新版本，CPU 需支持 AVX2 和 FMA。

**打开终端界面后**，选中 `READY` 模型，按 `3`，再按 `Enter` 部署。在 Service 页按 `a` 发送示例请求。按 `s` 停止服务，或按 `q` 退出并保留已启动的服务。[全部快捷键](docs/tui-spec_cn.md)

## 试着分派一张工单

用 **Coba 150M** 识别退款请求。这个英文示例通过 ONNX Runtime 在 CPU 上运行。首次使用会下载约 67 MB 的模型文件。在解压目录中运行以下命令。Windows 用户请把 `./bin/decfit` 换成 `.\decfit.exe`。

```sh
./bin/decfit --model coba-150m-ternary-onnx-cpu up
./bin/decfit --model coba-150m-ternary-onnx-cpu request
```

内置请求让模型根据 “A customer asks for a refund.” 在 `refund` 和 `other` 之间选择。在 M4 Pro 上运行时，返回的 JSON 包含以下字段。应用只需读取 `answers.intent.choice` 就能分派工单。

```json
{"answers":{"intent":{"type":"choice","choice":"refund"}}}
```

### 试试自己的输入

```sh
./bin/decfit --model coba-150m-ternary-onnx-cpu example --output ticket.json
# 编辑 ticket.json，换成自己的文本和标签。
./bin/decfit --model coba-150m-ternary-onnx-cpu request --file ticket.json
./bin/decfit stop
```

CLI 自动处理 `https://127.0.0.1:11436` 的身份验证。将 `request` 换成 `api-example` 可获取 curl 或 PowerShell 示例。文件缓存完整后，在 `up` 前加 `--offline` 即可离线启动。

## 用你的工单选模型

运行 `./bin/decfit example --suite --output suite.json` 生成[六条示例工单](assets/examples/support-triage-suite.json)。换成自己的工单和预期答案，然后在浏览页按 `i` 导入文件，按 `c` 比较模型。DecFit 会依次下载并运行符合条件的 CPU 模型。[查看指标和下载范围](docs/task-comparison_cn.md)

## 可以运行哪些任务？

| 任务 | 模型示例 | 本地接口 |
| --- | --- | --- |
| 选择标签、判断陈述或打分 | Coba、Decima、Laya、Decider | `/v1/systemone` |
| 给搜索结果重新排序 | MiniLM、BGE | `/v1/rerank` |
| 按自定义标签给文本分类 | ModernBERT | `/v1/classify` |
| 从文本中提取片段 | Vela | `/v1/extract` |
| 看一张图片，选择答案 | Apple Silicon 上的 Decider Vision | `/v1/vision/choice` |

各模型支持的任务和设备不同。`READY` 表示 DecFit 可以部署这项配置。研究候选会显示来源，暂时无法安装。没有符合条件的实测数据时，质量和速度显示为 `unknown`。

[快速入门](docs/getting-started_cn.md) · [任务示例](docs/specialist-api_cn.md) · [本机测速](docs/benchmark-evidence_cn.md) · [安全说明](SECURITY_cn.md) · [许可证](LICENSE) · [模型和运行时许可](THIRD_PARTY_NOTICES.md)
