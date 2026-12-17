# Linux 开发与验收

[文档目录](../README_cn.md) · [English](linux-development.md)

实际主机、SSH 账户、工作目录、工具链环境和产物位置集中记录在维护者本地文件 `docs/local/development.md`。该文件及 `docs/local/` 下的原始材料由 Git 忽略，不纳入提交。仓库中的脚本通过参数接收目录，不写入个人主机地址或账户。

## 维护者

scripts/bootstrap_linux_development.sh 只用于维护者：固定 Rust 1.99.1 官方档案及 SHA-256，工具链与 Cargo 缓存在开发目录；不修改用户的登录、系统工具、驱动或 Docker。[工具输入](../../assets/security/rust-toolchain.json)记录固定源码提交和各平台包哈希。Mac 上的元数据及编译器检查不证明新的 Linux 原生执行。

运行 `cargo build --locked --release --bin decfit`。保存工具链、提交和修改文件身份。原生 Linux 推理在目标 Linux 系统执行。

使用 `scripts/package_linux.py` 打包已构建的 x86_64 ELF CLI。用 `--bin` 指定已编译的 CLI，用 `--output` 指定新包目录，用 `--onnx-runtime-package` 指定固定 NuGet 归档。打包工具验证 Microsoft NuGet 归档，提取固定的 Linux x64 文件，并将 ONNX Runtime 放在 `bin/runtimes/onnx`。包中同时附有许可证、运行时清单、构建身份和 `SHA256SUMS`。模型及其他运行时按需下载。源码或包有变化时，重新记录二进制和归档哈希。 [共享 ONNX 清单](../../assets/onnx/runtime-manifest.json) · [Linux llama.cpp 清单](../../assets/linux/llama-cpu-manifest.json)

完整包的安装入口见发行手册。离线复验已有资产时，按实际缓存来源记录。保存跨平台结果时分别标明 x86 和 ARM INT8 图。 [Linux 发行手册](linux-release-runbook_cn.md)

## 普通用户

解压完整预编译包后运行 bin/decfit，在 TUI 选择已通过门槛的原生 CPU binding。CLI/TUI 使用相同部署逻辑，自动下载、校验、配置运行时、启动和真实推理检查，再给出 loopback API。缺少必要系统 ABI 会在大权重下载前说明原因；不要求用户编译或自行安装 Python。Kev/Von CPU 使用 CLI 自动提供的私有预编译解释器和 wheel；对应锁定清单位于 assets/linux/kev 与 assets/linux/von。

即使 umask 为 `0002`，新建的 DecFit 运行时目录和文件也使用私有权限。Unix 受管子进程只在自身执行前设置 umask `0077`，使 uv 创建的文件也符合私有清理规则；调用方／系统 mask 保持不变。实际默认缓存 MiniLM，以及新建 Kev／Von 环境的首次准备、离线推理／重启、所选／重复移除均通过。没有降低模型精度、数值或资源门槛。已有缓存路径或其祖先可被同组写入时仍拒绝。此前失败留下的 `0775` 运行时缓存不会被自动 chmod。应使用正常默认路径，或在可信祖先下使用新的私有缓存；保留旧缓存供检查或明确选择的恢复，不通过放宽规则复用不安全的自定义父目录。

开发包路径以实际 package-manifest.json 为准；尚未发布的下载或 Homebrew 命令不作为可用入口展示。支持状态见 linux-support-matrix.md。

以往的 CPU 对照、线程与部署结果保留其原始主机、模型和输入身份。 [Linux 支持矩阵](../platforms/linux-support-matrix_cn.md)
