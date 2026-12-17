# Linux 发行维护流程

[文档目录](../README_cn.md) · [English](linux-release-runbook.md)

在 Linux 上构建 x86-64 CPU 包。部署前检查 glibc、AVX2 和 FMA。参见 [Linux 支持范围](../platforms/linux-support-matrix_cn.md)。

## 构建与身份

维护者在支持的 Linux x64 目标上，使用固定的 Rust/Cargo 1.99.1 构建。版本由 `rust-toolchain.toml` 选择。官方工具链包的哈希和源码提交见[工具输入](../../assets/security/rust-toolchain.json)。

```sh
cargo build --locked --release --bin decfit
python3 scripts/package_linux.py \
  --bin target/release/decfit --output target/linux-release-candidate \
  --onnx-runtime-package /path/to/microsoft.ml.onnxruntime.1.32.0.nupkg
```

完整包在 `bin/runtimes/onnx` 提供 ORT。

包内包含 `bin/decfit`、许可证、第三方声明、固定运行库清单、`build-identity.json` 和逐文件 `SHA256SUMS`。外部 `package-manifest.json` 记录归档大小、归档 SHA、CLI SHA 和身份文件 SHA；身份文件另记录所有 src/assets 与 Cargo 清单的哈希。开发包的基线 commit 不能替代未提交源文件身份。

CLI 需要 glibc 2.39。固定 ORT 1.32.0 库需要 glibc 2.28 和 GLIBCXX_3.4.22。固定 llama.cpp b12020 库需要 glibc 2.34、GLIBCXX_3.4.30 和 libgomp.so.1。CLI 核对所选运行时的 CPU 指令和系统 ABI 要求。缺少条件时会显示部署错误。

## 用户入口

从已提供的本地完整候选归档解压到用户专属目录，先按随交付的归档 SHA 核验；解压后可运行：

```sh
cd decfit-0.1.0-linux-x86_64
sha256sum -c SHA256SUMS
./bin/decfit
```

TUI 选择 READY 条目，在 Deployment 页按 Enter，CLI 自动下载固定模型及必要运行时、验证、启动并检查真实推理。Kev/Von 使用 DecFit 自动提供的私有预编译 Python/uv/CPU wheel；用户不用准备 Python、pip 或 uv。锁定安装使用 `--locked --no-build`。

决定任务默认选择 Kev。Von 的功能路径可用，但 N100 多轮出现进程换页，保持手动选择，不作为自动推荐。

CLI 示例：

```sh
./bin/decfit --model kev-0.8b-torch-fp32-cpu --device cpu up
./bin/decfit api-example --json
./bin/decfit status
./bin/decfit stop
./bin/decfit --model kev-0.8b-torch-fp32-cpu uninstall
```

默认缓存位于用户目录；`--cache-dir` 可选择专属绝对路径。服务默认监听运行机器的 `127.0.0.1:11436`。在远端 Linux 上启动后，Mac 可以通过用户主动建立的 SSH 转发访问，不能把 Mac 的 localhost 当成 Linux 的 localhost。跨 SSH 时间与 Linux 本机时间分开报告。

完整候选包提供用户目录安装器。解压后执行：

```sh
./install.sh --prefix "$HOME/.local/decfit"
"$HOME/.local/decfit/bin/decfit" doctor --json
```

从新完整包运行 `install.sh --prefix 同一绝对路径 --replace` 更新。安装器先核对全部文件，保留旧 generation，再原子切换入口。使用安装目录内 `install.sh --prefix 同一绝对路径 --rollback` 恢复上一个版本；`--status` 核对当前版本。失败更新、损坏的旧版本、并发安装、链接及外来目录不会改变当前激活状态。Unicode 和空格路径有实际检查。

先用 `decfit stop` 停止不再需要的服务，再运行安装目录内 `uninstall-cli.sh`，只移除专属 CLI store，保留外部模型缓存。模型卸载仍使用 `decfit --model MODEL uninstall`。不要把用户文件放进 CLI store；安装器发现外来根目录文件时拒绝整体删除。

启动入口使用 shell 内置操作，极简 PATH 下也能找到保留的完整 generation。模型运行不依赖用户的 Python 或编译器。普通 Linux shell/coreutils 仍用于安装与清单校验。此用户目录安装器不提供系统级服务或 apt/rpm 注册。
