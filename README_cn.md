<p align="center">
  <img src="docs/brand/decfit.svg" width="72" height="72" alt="">
</p>

<h1 align="center">DecFit</h1>

<p align="center"><strong>按硬件配置选决策模型，一键部署为本地 API。</strong></p>

<p align="center">
  <a href="#安装-decfit">安装 DecFit</a> ·
  <a href="#本地-api">本地 API</a> ·
  <a href="#比较模型">比较模型</a> ·
  <a href="docs/README_cn.md">文档目录</a> ·
  <a href="README.md">English</a>
</p>

DecFit 是个在本地运行决策模型的命令行工具。你可以用它选择下一步动作、给搜索结果排序，或按自定义标签给文本分类。

DecFit 会根据设备、可用内存和任务筛选模型。下载前就能看到哪些模型可以部署。拿不准选哪个，可以[用自己的数据比较速度和准确率](#比较模型)。

<p align="center">
  <a href="docs/guides/tui-spec_cn.md"><img src="docs/brand/browse.svg" width="780" alt="DecFit 终端界面示例，列出 M4 Pro 上可部署的模型，当前选中 Coba。"></a>
</p>

## 安装 DecFit

可以[用一条命令安装](docs/guides/one-line-install_cn.md)，也可以下载 **v0.1.0** 完整包。无需编译器、Python 环境或管理员权限。

| 平台 | 下载 | 解压后运行 |
| --- | --- | --- |
| [macOS · Apple Silicon](docs/platforms/mac-support-matrix_cn.md) | [tar.gz](https://github.com/cryptonerdcn/DecFit/releases/download/v0.1.0/decfit-0.1.0-macos-arm64.tar.gz) | `./bin/decfit` |
| [Windows · x64](docs/platforms/windows-support-matrix_cn.md) | [ZIP](https://github.com/cryptonerdcn/DecFit/releases/download/v0.1.0/decfit-0.1.0-windows-x86_64.zip) | `.\decfit.exe` |
| [Linux · x86-64](docs/platforms/linux-support-matrix_cn.md) | [tar.gz](https://github.com/cryptonerdcn/DecFit/releases/download/v0.1.0/decfit-0.1.0-linux-x86_64.tar.gz) | `./bin/decfit` |

按[安装指南](docs/guides/getting-started_cn.md)核对[发行页的 SHA-256](https://github.com/cryptonerdcn/DecFit/releases/tag/v0.1.0)，再完整解压到只有你能写入的目录。安装包没有发布者签名，也未经过 Apple 公证。Linux 需要 glibc 2.39 或更高版本，CPU 需支持 AVX2 和 FMA。

启动 DecFit，选中标有 `READY` 的模型，按 **3**，再按 **Enter**。DecFit 会下载并校验文件，启动服务，实际跑一次推理。验证通过后，终端会显示本地 API 地址。

按 **a** 试发请求，按 **s** 停止服务，按 **q** 退出并保留服务。[终端操作指南](docs/guides/tui-spec_cn.md)

<p align="center">
  <a href="#demo"><img src="demo/beat-preview-cn.webp" width="336" alt="Coba 通过 DecFit 本地 API 控制双鼓，打出 65 连击。"></a>
</p>

<p align="center">敲左鼓、敲右鼓，还是等一拍？游戏调用 DecFit 的本地 API，让 Coba 150M 来选。<br>
M4 Pro CPU · 65 连击 · 本局请求耗时中位数 40.9 毫秒 · <a href="#demo">试试 Demo</a></p>

## 本地 API

默认地址是 `https://127.0.0.1:11436`。DecFit 命令行会自动处理身份验证。运行 `decfit api-example` 可以查看 curl 或 PowerShell 示例。如果没把 `decfit` 加到 `PATH`，请用上表里的可执行文件路径。

首次下载完成后，在 `up` 前加 `--offline` 就能用缓存离线启动模型。

| 任务 | 模型示例 | 接口 |
| --- | --- | --- |
| 选择动作、判断陈述或打分 | Coba、Decima、Laya、Decider | `/v1/systemone` |
| 给搜索结果排序 | MiniLM、BGE | `/v1/rerank` |
| 按自定义标签分类 | ModernBERT | `/v1/classify` |
| 提取原文片段 | Vela | `/v1/extract` |
| 根据单张图片选择答案 | Apple Silicon 上的 Decider Vision | `/v1/vision/choice` |

[支持的模型和设备](docs/models/model-selection_cn.md) · [接口示例](docs/reference/specialist-api_cn.md) · [身份验证](docs/reference/local-api-security_cn.md)

## 比较模型

运行 `decfit example --suite --output suite.json` 生成样例文件，换成自己的输入和预期答案。在模型列表按 **i** 导入文件，再按 **c** 开始比较。

DecFit 会依次运行符合条件的 CPU 模型。你可以比较各模型的耗时和准确率，查看哪些样本答错了，再选一个部署。[比较方法](docs/models/task-comparison_cn.md) · [性能测试](docs/models/benchmark-evidence_cn.md)

## Demo

**DecFit Beat** 是一款 15 秒的双鼓音游。[下载游戏 ZIP](https://raw.githubusercontent.com/cryptonerdcn/DecFit/main/demo/DecFit-Beat.zip)，完整解压后双击 `index.html`。如果已经克隆仓库，直接在本机打开 [demo/beat/index.html](demo/beat/index.html)。

- 点「自己打」，红音符按 **D**，蓝音符按 **F**，遇到炸弹别敲。也可以直接点鼓面。
- 点「看 Coba 回放」，重看动图里的那一局。模型每次只收到一条文字提示，看不到画面和后面的谱子，也听不到音乐。

这两种玩法都能离线运行，无需安装 DecFit。想测自己的电脑，可以按下面的步骤让 Coba 重新打一局。

<details>
<summary><strong>让本机的 Coba 打一局</strong></summary>

先[安装 DecFit](#安装-decfit)，再在解压后的游戏目录（含 `index.html`）打开终端。把第一行改成你的 DecFit 路径。首次启动会下载约 67 MB 的模型文件。如果 Coba 已在运行，跳过 `up` 和 `stop`。

**macOS 或 Linux**，需有 Perl。下面用的是 DecFit 默认安装路径。

```sh
dfbin="$HOME/.local/decfit/bin/decfit"
"$dfbin" --model coba-150m-ternary-onnx-cpu --device cpu up
perl play.pl "$dfbin"
"$dfbin" stop
```

**Windows PowerShell 5.1**，下面假设你已把 DecFit 完整解压到下载目录。

```powershell
$dfbin = "$HOME\Downloads\decfit-0.1.0-windows-x86_64\decfit.exe"
& $dfbin --model coba-150m-ternary-onnx-cpu --device cpu up
.\play.ps1 -DecFit $dfbin
& $dfbin stop
```

点「载入战绩」，选刚生成的 `beat-*.json`。游戏按收到回复的时间判定命中。原局直接调用 API，脚本每次请求还要启动一次命令行程序，这段时间也计入成绩。

</details>

[玩法和运行说明](docs/guides/beat_cn.md) · [游戏源码](demo/beat/)

---

[文档目录](docs/README_cn.md) · [API 访问](docs/reference/local-api-security_cn.md) · [安全](SECURITY_cn.md) · [许可证](LICENSE) · [第三方声明](THIRD_PARTY_NOTICES.md)
