<p align="center">
  <img src="docs/brand/decfit.svg" width="72" height="72" alt="">
</p>

<h1 align="center">DecFit</h1>

<p align="center"><strong>按电脑配置挑决策模型，一键启动本地 API。</strong></p>

<p align="center">
  <a href="#安装-decfit">安装 DecFit</a> ·
  <a href="https://raw.githubusercontent.com/cryptonerdcn/DecFit/main/demo/DecFit-Beat.zip">下载音游</a> ·
  <a href="docs/README_cn.md">文档目录</a> ·
  <a href="README.md">English</a>
</p>

<p align="center">
  <a href="docs/guides/beat_cn.md"><img src="demo/beat-preview-cn.webp" width="416" alt="DecFit Beat，Coba 以 128 BPM 的节奏敲红蓝双鼓，避开炸弹。"></a>
</p>

<p align="center"><strong>65 连击，躲过 4 颗炸弹，全程零失误。</strong><br>
Coba 150M 跑在苹果 M4 Pro 的 CPU 上，这局本地 API 请求耗时中位数为 40.9 毫秒。</p>

## 来一局 DecFit Beat

[下载游戏](https://raw.githubusercontent.com/cryptonerdcn/DecFit/main/demo/DecFit-Beat.zip)，完整解压，双击 `index.html` 就能离线玩。已经克隆仓库的话，直接在本机打开 [demo/beat/index.html](demo/beat/index.html)。

- **自己打**。一局 15 秒。红音符按 **D**，蓝音符按 **F**，也可以直接点鼓面。遇到炸弹别敲。
- **看 Coba 回放**。上面这局，游戏每次只给模型一条文字提示。模型看不到画面和后面的谱子，也听不到音乐，只能选左、右或等待。
- **载入战绩**。用下面的命令让 Coba 在你的电脑上打一局，再把战绩导入游戏。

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

[玩法和运行说明](docs/guides/beat_cn.md) · [游戏源码](demo/beat/)

</details>

## 安装 DecFit

DecFit 会先检查硬件，列出适合这台电脑的模型。你可以[用自己的数据比较速度和准确率](docs/models/task-comparison_cn.md)。选好模型后，DecFit 会校验文件、启动服务，实际跑一次推理，确认成功后再显示 API 地址。

可以[用一条命令安装](docs/guides/one-line-install_cn.md)，也可以下载 **v0.1.0** 完整包。无需编译器、Python 环境或管理员权限。

| 平台 | 下载 | 解压后运行 |
| --- | --- | --- |
| [macOS · Apple Silicon](docs/platforms/mac-support-matrix_cn.md) | [tar.gz](https://github.com/cryptonerdcn/DecFit/releases/download/v0.1.0/decfit-0.1.0-macos-arm64.tar.gz) | `./bin/decfit` |
| [Windows · x64](docs/platforms/windows-support-matrix_cn.md) | [ZIP](https://github.com/cryptonerdcn/DecFit/releases/download/v0.1.0/decfit-0.1.0-windows-x86_64.zip) | `.\decfit.exe` |
| [Linux · x86-64](docs/platforms/linux-support-matrix_cn.md) | [tar.gz](https://github.com/cryptonerdcn/DecFit/releases/download/v0.1.0/decfit-0.1.0-linux-x86_64.tar.gz) | `./bin/decfit` |

按[安装指南](docs/guides/getting-started_cn.md)核对[发行页的 SHA-256](https://github.com/cryptonerdcn/DecFit/releases/tag/v0.1.0)，再完整解压到只有你能写入的目录。安装包没有发布者签名，也未经过 Apple 公证。Linux 需要 glibc 2.39 或更高版本，CPU 需支持 AVX2 和 FMA。

选中标有 `READY` 的模型，按 **3**，再按 **Enter** 部署。按 **a** 试发请求，按 **s** 停止服务，按 **q** 退出并保留服务。[终端操作指南](docs/guides/tui-spec_cn.md)

## 本地 API

命令行会自动处理 `https://127.0.0.1:11436` 的身份验证。运行 `decfit api-example` 可以查看 curl 或 PowerShell 示例。下载完成后，在 `up` 前加 `--offline` 就能用缓存离线启动。

| 任务 | 模型示例 | 接口 |
| --- | --- | --- |
| 选择动作、判断陈述或打分 | Coba、Decima、Laya、Decider | `/v1/systemone` |
| 给搜索结果排序 | MiniLM、BGE | `/v1/rerank` |
| 按自定义标签分类 | ModernBERT | `/v1/classify` |
| 提取原文片段 | Vela | `/v1/extract` |
| 根据单张图片选择答案 | Apple Silicon 上的 Decider Vision | `/v1/vision/choice` |

[模型支持范围](docs/models/model-selection_cn.md)取决于任务和设备。只有标有 `READY` 的配置可以部署。音游成绩只代表这局表现，实际业务的速度和准确率要[用自己的数据测](docs/models/benchmark-evidence_cn.md)。

[文档目录](docs/README_cn.md) · [API 访问](docs/reference/local-api-security_cn.md) · [安全](SECURITY_cn.md) · [许可证](LICENSE) · [第三方声明](THIRD_PARTY_NOTICES.md)
