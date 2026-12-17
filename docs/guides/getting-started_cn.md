# DecFit 首次使用

[文档目录](../README_cn.md) · [English](getting-started.md)

## 安装完整包

从 [v0.1.0 发行页](https://github.com/cryptonerdcn/DecFit/releases/tag/v0.1.0) 下载适合你系统的完整包。GitHub 自动生成的源码压缩包不含原生运行时。如果只想[玩音游或看回放](beat_cn.md)，可以直接下载游戏。

使用随版本提供的[一行安装命令](one-line-install_cn.md)，或下载对应平台的完整包。手动下载后，在下载目录中运行下表中的命令。把完整结果与发布说明中的摘要逐位核对。如果不一致，请停止安装。

| 系统 | 校验 0.1.0 版 |
| --- | --- |
| Apple Silicon | `shasum -a 256 decfit-0.1.0-macos-arm64.tar.gz` |
| Windows PowerShell | `Get-FileHash .\decfit-0.1.0-windows-x86_64.zip -Algorithm SHA256` |
| Linux x86-64 | `sha256sum decfit-0.1.0-linux-x86_64.tar.gz` |

请从可信渠道获取摘要。校验和只能验证文件内容。这些包没有发布者签名，Mac 包也未经过 Apple 公证。如果系统阻止运行，请保留系统保护设置，反馈错误信息。

DecFit 默认以当前用户身份运行，执行受管兼容性检查。如需操作系统限制，请使用 `--isolation require` 启用[增强隔离](../reference/worker-isolation_cn.md)。DecFit 会按缓存和端口记住设置。所选组合不受支持时，部署会停止。

## 运行与选择

如果已通过一行命令安装，请使用安装程序显示的路径打开 DecFit，然后从第 3 步开始。运行后续示例时也使用该路径。

1. 解压整个包。可执行文件旁的 `runtimes/onnx` 随包保留。Mac 和 Linux 的可执行文件位于 `bin/`。其它文件也保留在原位置，包括 Windows 根目录 DLL 和 `runtime-windows/`。
2. 在解压目录打开终端。Mac/Linux 运行 `./bin/decfit`；Windows 运行 `.\decfit.exe`。
3. 使用高亮的任务推荐项，或用方向键选择其他模型。按 `Enter` 查看详情，按 `3` 打开部署页。在 READY 条目的部署页按 `Enter`，等待自动下载、校验、启动和实际任务检查。
4. 部署成功后，在 Service 页查看本地地址和实际设备。按 `a` 发送模型示例并查看结果。按 `Enter` 或 `Esc` 返回连接详情。

下方决定模型示例使用 Decima Base Clean INT8 的 CPU 路线。在 macOS arm64、Linux x86_64 和 Windows x86_64 上，这条路线支持 Choice（选择）、Noul（是非）和 Score（评级）。[三平台实测记录](../evidence/decima-clean-cross-platform-2026-10-23_cn.md)

按照平台、设备和现有证据选择其他已集成的模型。MiniLM FP32 用于重排序，ModernBERT 用于分类。两种任务各有 API。模型列表会标明研究候选的限制。

CLI 自动准备所需固定运行时，不要求安装 Rust、编译器、Python、pip、uv 或 Docker。准备期间显示阶段与下载进度；Esc 取消，失败后 Enter 重试。成功后的 q 保留后台服务，部署中的 q 取消并退出。

默认缓存是系统用户缓存目录下的 `decfit/v1`。部署和请求使用同一缓存。原有开发数据保留在原位置。

## 接入与维护

本地 API 自动生成私有凭据，生成的请求和 CLI 检查会自动读取，无需手工准备。请使用相同缓存和端口。参见[本地 API 访问](../reference/local-api-security_cn.md)。

在同一台运行机器上，Mac/Linux 可运行：

```sh
./bin/decfit --model decima-base-clean-int8-onnx-cpu request
./bin/decfit status
./bin/decfit stop
```

先生成请求文件，再按任务修改。部署前检查请求是否适合当前绑定。以下命令始终使用同一个绑定。

```sh
./bin/decfit --model decima-base-clean-int8-onnx-cpu example --output request.json
./bin/decfit --model decima-base-clean-int8-onnx-cpu plan --request request.json
./bin/decfit --model decima-base-clean-int8-onnx-cpu --device cpu up
./bin/decfit --model decima-base-clean-int8-onnx-cpu request --file request.json
```

Windows 使用 `.\decfit.exe` 替换 `./bin/decfit`。样例命令可将 UTF-8 JSON 写入新文件，无需启动服务。为提取绑定生成样例时，在 `example` 后加 `--task extract`。在 TUI 中按 `i` 导入 `request.json`，即可查看部署计划。要比较模型，可用 `example --suite --output suite.json` 生成可编辑任务集，在 TUI 中按 `i` 导入，再按 `c` 比较。参见[任务比较](../models/task-comparison_cn.md)。

通过 `--file` 或 `--stdin` 发送自定义请求。`api-example` 提供 curl 和 PowerShell 接入命令。默认地址是服务主机的 `https://127.0.0.1:11436`。另一台电脑的 localhost 指向它自身。CLI 自动创建私有本地证书，生成的命令和当前客户端会验证该证书，无需更改系统证书库。

也可用 CLI 部署此绑定、离线重启和卸载。

```sh
./bin/decfit --model decima-base-clean-int8-onnx-cpu --device cpu up
./bin/decfit --model decima-base-clean-int8-onnx-cpu request
./bin/decfit stop
./bin/decfit --model decima-base-clean-int8-onnx-cpu --device cpu --offline up
./bin/decfit stop
./bin/decfit --model decima-base-clean-int8-onnx-cpu uninstall
```

卸载模型只删除选中模型的受管资产，不删除其他模型或共享系统工具。CLI 更新和移除方法见 [Mac](../maintainers/mac-release-runbook_cn.md)、[Windows](../platforms/windows-local-install_cn.md)和 [Linux](../maintainers/linux-release-runbook_cn.md)。CLI 安装目录与模型缓存分开；移除 CLI 前先停止不再需要的服务。

## 离线升级和恢复

ONNX 模型使用完整 CLI 安装包和本地已缓存的固定模型文件。运行 `decfit --model <id> --device cpu --offline up`。ONNX Runtime 由 CLI 安装包提供。

离线升级运行时前，先在同系统、同架构的联网机器选择目标绑定和设备，运行 `decfit --model <id> --device <device> prepare-offline --output runtime-supplement`。转移该目录后，在离线机器运行 `decfit --model <id> --device <device> import-offline --input runtime-supplement`，再运行 `decfit --model <id> --device <device> --offline up`。模型权重独立准备，必须已在本地。导入先核对全部固定输入，不停止或激活服务。参见[运行时分发](../maintainers/runtime-distribution-policy_cn.md)。

主 API 密钥或证书身份损坏时，使用 `repair --api-trust`，它保留固定模型和运行时资产。当前服务记录无法证明进程归属时，选择新的缓存或端口。

## 出现问题时

- 查看环境：运行 `doctor --json`。系统、指令集、空间或包不匹配时，先按诊断选择适用模型或完整包。
- 下载失败：保留缓存，重试同一模型；固定校验通过的资产可复用。
- 端口占用：使用 `--port` 选择其他空闲端口，不终止外来服务。
- API 503：服务可能繁忙或 worker 故障。按输出做有界重试，必要时重新运行同一模型的 `up`。
- 查看运行限制：READY 表示功能路径通过，一般质量、校准、其他机器的性能仍为 unknown。

反馈时提供版本、系统/硬件、模型、失败阶段和复现步骤。先移除日志中的个人目录、提示词、图片、主机地址和秘密。不要上传完整缓存。
