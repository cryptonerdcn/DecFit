# DecFit Beat

[文档目录](../README_cn.md) · [English](beat.md)

## 自己打

1. [下载游戏](https://raw.githubusercontent.com/cryptonerdcn/DecFit/main/demo/DecFit-Beat.zip)，完整解压。如果已经克隆了仓库，直接进入 [demo/beat](../../demo/beat/)。
2. 用新版浏览器打开 `index.html`，游戏期间别切换标签页。自己玩不需要联网、启动服务器或安装模型。
3. 点「自己打」。音符落到鼓面时，红色按 **D** 或 **←**，蓝色按 **F** 或 **→**，也可以直接点左右鼓面。遇到炸弹别敲。按 **Esc** 停止。

一局 15 秒，速度 128 BPM。打中 65 个音符、避开 4 颗炸弹就能拿到全连。早晚不超过 35 毫秒算 **Perfect**，超过 35 毫秒但在 73 毫秒以内算 **Great**。漏敲、多敲或敲到炸弹都会断连。

## 让本机的 Coba 打一局

用完整包[安装 DecFit v0.1.0](getting-started_cn.md)。在游戏里 `index.html` 所在的目录打开终端，把第一行的路径改成你电脑上 DecFit 可执行文件的路径。请保留完整的 DecFit 目录。首次启动会下载约 67 MB 的模型文件。

逐行运行下面的命令。等 `up` 成功后再运行游戏脚本。如果这台电脑已经启动了同一个 Coba 服务，跳过 `up` 和 `stop`。

### macOS 或 Linux

脚本会用到 Perl 和标准模块 JSON::PP、Time::HiRes。示例使用[一键安装](one-line-install_cn.md)的默认路径。如果你手动解压了安装包，把 `dfbin` 改成包中 `bin/decfit` 的完整路径。

```sh
dfbin="$HOME/.local/decfit/bin/decfit"
"$dfbin" --model coba-150m-ternary-onnx-cpu --device cpu up
perl play.pl "$dfbin"
"$dfbin" stop
```

### Windows

使用允许执行脚本的 Windows PowerShell 5.1。把 [Windows 完整包](../platforms/windows-local-install_cn.md)解压到只有你能写入的目录，使用里面的 `decfit.exe`。有些解压软件会多建一层目录，请按实际位置改路径。

```powershell
$dfbin = "$HOME\Downloads\decfit-0.1.0-windows-x86_64\decfit.exe"
& $dfbin --model coba-150m-ternary-onnx-cpu --device cpu up
.\play.ps1 -DecFit $dfbin
& $dfbin stop
```

### 查看成绩

在游戏里点「载入战绩」，选择终端当前目录里新生成的 `beat-*.json`。游戏会按记录回放并计分。文件里有模型 ID、请求次数、动作和耗时，空拍时的等待会省略。浏览器不会向 DecFit 发请求，也不会拿到 API 凭据。

如果端口 11436 已被占用，可以在 `up` 和 `stop` 前都加上 `--port 11437`。运行脚本时用 `perl play.pl "$dfbin" 11437` 或 `.\play.ps1 -DecFit $dfbin -Port 11437`。模型下载完成后，在 `up` 前加 `--offline` 即可离线启动。遇到报错可查[故障排查](diagnostics_cn.md)。

## 这局测了什么

脚本和游戏共用一份[谱面和问题](../../demo/beat/chart.js)。脚本先发一次请求预热，随后通过 `decfit request --stdin` 逐次调用本地 `/v1/systemone` 接口。模型每次只会收到一条文字提示和三个选项。它听不到音乐，看不到画面，也不知道后面有哪些音符。

| 提示 | 正确动作 |
| --- | --- |
| 红音符（`Red note`） | 左鼓（`left`） |
| 蓝音符（`Blue note`） | 右鼓（`right`） |
| 炸弹（`Bomb`）或空拍（`Empty`） | 等待（`wait`） |

从节拍前 64 毫秒到节拍后 48 毫秒，脚本能读到这个音符或炸弹。收到回复就执行动作。等待期间谱面继续走，回得慢可能会漏掉这拍，甚至错过下一拍。每次请求都计入命令行程序的启动时间。脚本连续请求 14 秒，音乐在第 15 秒结束。

「看 Coba 回放」用的是最初在苹果 M4 Pro 上录下的[动作记录](../../demo/beat/replay.js)。当时用 DecFit 0.1.0、Coba 150M ternary 和 ONNX Runtime，在 CPU 上跑推理。原局直接通过本地 HTTPS 发出 344 次请求，耗时中位数为 40.9 毫秒。65 个音符全部命中，4 颗炸弹全部躲过。动图中的 67 MB 指模型下载量。这个成绩只代表当时这台机器上的这局游戏。想知道哪个模型更适合你的任务，可以[用标注好的样本对比](../models/task-comparison_cn.md)。
