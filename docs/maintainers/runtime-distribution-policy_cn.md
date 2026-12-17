# DecFit 一键安装与运行时分发原则

[文档目录](../README_cn.md) · [English](runtime-distribution-policy.md)

状态：**安装、运行时分发与卸载的权威开发指导**。用户于 2026-09-30 确认采用本原则。

适用于 DecFit 本体及所有模型 binding，不仅限于 Decider。最新用户指示优先；本文件落实 [仓库规则](repository-policy_cn.md) 的一键服务目标。安装与分发方案以本文件为准，交互细节由 [TUI 规格](../guides/tui-spec_cn.md)定义；旧研究文档中的源码安装方案只代表历史实现，不能成为正式发布的默认要求。

## 1. 正式发布的用户体验

**编译发生在维护者的构建环境，普通用户只下载经过验证的程序、运行时和模型资产。**

- DecFit 发布对应平台的预编译 Rust CLI；用户不必安装 Rust 或 Cargo。
- 用户选定已验证 binding 后，DecFit 自动检测环境、选择运行时包、下载固定版本、校验、部署、启动、核实执行设备、执行真实推理，并给出本地 API 接入方式。
- 默认模型安装流程不要求用户安装 clang/GCC、CMake、Visual Studio、Python、pip 或 uv，也不要求用户自行执行构建或依赖修复命令。必要的用户态运行时由 DecFit 管理。
- 不得依赖 Ollaya 的二进制、daemon、registry 或 API 来实现上述流程。
- 缺少适用的预编译包时，说明平台/架构/设备限制；不得静默回退到源码构建，也不得把仅下载成功写成可运行。
- 源码构建可以作为维护者流程或高级用户主动选择的选项；不能成为普通用户安装失败后的隐式后备路径。

“无需用户端编译”不等于没有系统要求。最低 OS、CPU 指令集、必要系统库及 GPU 驱动条件须明确列出并检测；未经用户主动选择，不安装系统开发工具、不修改系统驱动。

## 2. 模型资产与运行时分开管理

- 模型权重、tokenizer 和配置固定 revision 并逐项校验 SHA-256；GGUF 已是二进制模型资产，无需为了分发把权重编译进可执行文件。
- 运行时按 **OS × CPU 架构 × ABI/最低系统版本 × 执行后端** 构建与选择。同名模型的 CPU、Metal、CUDA 等路径分别验证，不因一个后端通过而开放其他后端。
- 允许采用可执行程序加必要动态库的运行时包，也允许托管 Python 加预编译 wheel。单文件可执行程序不是验收要求；用户无需自行配置环境才是要求。
- 每个包须记录上游来源与固定版本/commit、构建配置、目标平台和兼容范围、全部必需资产的 URL/大小/SHA-256、许可证与署名、真实验证证据及对应 DecFit 构建身份。
- 构建不能无意继承构建机专用指令集，例如把 `-march=native` 的结果当作通用 x86_64 包。优化包须有明确能力检测及已经验证的适用范围。
- 校验成功后才激活运行时；下载中断、解包或推理失败须保留可复用的已校验资产，并给出失败阶段和重试入口。离线模式不得触发下载或源码构建。

## 3. 平台与第三方代码

目标设备见 [Mac](../platforms/mac-support-matrix_cn.md)、[Linux](../platforms/linux-support-matrix_cn.md) 和 [Windows](../platforms/windows-support-matrix_cn.md) 支持矩阵。每版都要在对应平台实测。历史结果不能代替当前发行验收。

DecFit 管理服务并提供适配器。上游作者保留模型和库的权利。每个包都要带上[第三方声明](../../THIRD_PARTY_NOTICES.md)和适用的许可证。

## 4. Homebrew 与直接下载遵循同一要求

- **Homebrew 是正式的一键安装入口，纳入相同的无用户端编译验收。** 在用户已有可用 Homebrew、且系统处于发布支持范围的前提下，一条 `brew install` 命令应完成 DecFit 本体安装；随后运行 DecFit、选择模型，由 DecFit 自动完成该模型的运行时与资产部署。安装 CLI 时无需预先下载全部模型。
- 首选 formula + 按平台提供的 bottle。Homebrew 会在存在匹配系统的 bottle 时自动下载并安装预编译包；自有 tap 也可以提供 bottles。初期自有 tap 与后续申请进入 homebrew/core 均须满足本原则，不把进入 core 当作首次分发的前置条件。[Homebrew bottles 文档](https://docs.brew.sh/Bottles)
- 发布支持矩阵必须覆盖相应 OS/架构、Homebrew prefix/Cellar 兼容范围及必要依赖的二进制安装。没有匹配 bottle、使用不兼容 prefix 或用户主动指定源码构建时，Homebrew 可能改走源码路径；这些情况不得宣称为已经验证的无需编译的一键入口，也不能靠忽略它们通过验收。源码构建依赖按 Homebrew 的 `:build` 方式声明，不作为普通 bottle 安装的运行依赖。[Formula 依赖说明](https://docs.brew.sh/Formula-Cookbook#specifying-other-formulae-as-dependencies)
- Homebrew 的 DecFit bottle 解决 CLI 本体安装；模型选择后的运行时准备仍由 DecFit 保证无需本地编译。CLI bottle 成功不等于 Decider 运行时已经准备好。
- 不假设 brew 用户已有 clang。Homebrew 当前允许 Apple Silicon 在没有开发工具时安装 bottles；源码构建要求另行处理。[Homebrew 安装要求](https://docs.brew.sh/Installation)
- Homebrew 源码 formula 的构建依赖属于维护者/源码构建路径；普通 bottle 用户及直接下载用户不得因此被要求在模型安装时补齐编译工具。
- 两种入口共用固定资产、运行时选择、校验、实际设备/推理检查与卸载逻辑；发布前分别验证入口。
- Homebrew 入口额外保存实际从匹配 bottle 安装的证据，并使用安装后的 CLI 完成空模型/运行时缓存部署、真实 API 推理及按模型卸载；不能用本机 Cargo 构建的程序替代这项入口验收。
- 公共发布须先有可下载的固定版本运行时资产与 manifest；本机临时构建产物或缓存命中不能替代正式分发。

## 5. 一键卸载边界

- 卸载选中模型时先停止它的受管服务/worker，再删除其模型资产、专属运行时和相关 benchmark/状态；重复卸载应成功。
- 保留其他模型及其运行服务。共享运行时若仍被其他模型使用则保留，并说明清理范围。
- 不卸载或修改用户已有的 Homebrew、系统 Python、Xcode/Command Line Tools、GPU 驱动或其他共享系统工具。
- 清理仅限 DecFit 管理的路径，保留已有的路径归属与符号链接检查；不要为了清理模型执行全局包卸载。

## 6. 正式一键安装验收

在干净的受支持系统上测试每条对外提供的实际下载或包管理入口。根据该入口及验收结果，记录适用的发布者认证和平台签名检查。[分发信任检查](../reference/security_cn.md#发布者认证)

每条准备对外宣称无需开发工具的一键 binding 必须保存以下可复现证据：

1. 追溯固定发行资产、构建配置、许可证、清单和 SHA-256。随包运行时从完整安装包核验。部署时取得的运行时须通过全新下载和完整性校验。
2. 从空 DecFit 缓存，在无可用编译器、无需用户安装 Python/pip/uv 的目标环境执行默认流程；记录环境与实际执行过程，确认没有触发源码构建或手工补依赖。
3. 实际加载指定模型并核实执行设备；`choice`、`noul`、`score` 真实 API 推理及输入拒绝/回归检查通过。端口开启或进程存活不能代替推理检查。
4. 离线重启通过；下载中断、校验失败与不兼容环境有可理解的错误和可复用缓存，不能误报安装成功。
5. 卸载、重复卸载、再次安装通过；卸载后没有该模型的受管进程，其他模型和共享系统工具未被破坏。
6. CLI/TUI 状态、来源与支持范围一致；交互变化同步 [TUI 规格](../guides/tui-spec_cn.md)和 Rust 生成的屏幕快照。

上述验收证明安装与功能路径，不能证明一般任务质量、概率校准、其他后端兼容或优于竞品。这些结论继续要求各自的独立证据。当前 `READY` 的含义与已有实测范围不因本文件写入而自动改变。

## 运行时补充包与库文件集合

2026-11-02 基线中，Mac 候选 `b886e4382285` 使用保留的缓存和导入的补充包，完成 Python 3.12.16 离线准备及 Core ML CPU 推理。Windows ZIP 通过原生和当时的 ONNX 补充包检查，补充包不完整时保留运行中的服务。Linux Kev 和 Von 使用固定补充包，通过离线准备、真实任务、重启和选定模型删除。每条实测只适用于对应制品。

对需要补充包的路线，在联网主机上为相同的模型和平台准备补充包。

```text
decfit --model MODEL prepare-offline --output KIT_DIRECTORY
```

离线主机保留原有固定模型资产，然后执行：

```text
decfit --cache-dir CACHE --model MODEL import-offline --input KIT_DIRECTORY
decfit --cache-dir CACHE --model MODEL --offline up
```

补充包包含固定原始运行时、解释器、源码归档；受管 Python 路线还包含该平台锁文件中的兼容 wheel。它不包含凭据或已安装环境，模型权重另行管理。导入先核对全部必需固定输入，再复制原始缓存资产；不停止服务，不激活运行时。不同绑定需要完全相同的固定运行时输入时，可复用同一补充包。运行时或模型输入缺失时，在停止旧服务前失败。

## 随包提供 ONNX Runtime

完整的 macOS arm64、Windows x64 和 Linux x64 安装包，在可执行文件目录下的 `runtimes/onnx` 提供 ONNX Runtime。请将这些文件与可执行文件一起保留。DecFit 在下载模型前核对随包文件和系统要求。服务通过 Rust `ort` 装载原生库并核对 API 及构建，再核对实际设备和真实任务答复。普通部署、离线重启和本地任务比较使用同一个随包运行时。离线部署需要提前缓存固定模型文件。运行时文件缺失或损坏时，请使用完整安装包。

维护者将固定的 Microsoft CPU 包传给打包器。macOS 和 Linux 用 `--onnx-runtime-package`，Windows 用 `-OnnxRuntimePackage`。公共打包代码校验官方归档，从中选择目标平台的原生库、许可证和声明文件。发行和运行时校验都使用固定清单中的文件身份。 [Microsoft C API 包](https://onnxruntime.ai/docs/get-started/with-c.html#builds) · [固定清单](../../assets/onnx/runtime-manifest.json)

## 固定 Python 环境和 llama.cpp

普通 Python 准备仍使用 `uv sync --locked --no-build`。使用 wheel 补充包创建新离线环境时，同一个随带 uv 导出固定锁文件，以固定解释器创建私有环境，再在无索引、无网络的条件下安装经哈希核对的二进制 wheel。用户不安装 Python、pip、uv 或编译器。

新的 Mac 共享库安装从未改动的官方 b12020 归档中，只提取固定的库、别名和许可证集合。归档直接依赖的 CPU、BLAS、Metal、RPC 库按需保留。旧完整缓存仍可复用，不自动裁剪。运行时下载量不变。arm64 安装后的普通库及所选集合文件从 41,750,118 减至 11,410,702 字节；新 x86_64 普通文件总量为 6,632,406 字节。这些数字不含文件系统分配和模型权重，也不代表整个 CLI、源码或运行时下载体积缩小，不能代替设备和推理验收。
