# Mac 发行维护流程

[文档目录](../README_cn.md) · [English](mac-release-runbook.md)

## 1. 构建与完整包

CLI 内嵌实际编译时的产品源码清单和构建配置。打包和严格验证会拒绝同版本的旧二进制、其他目标平台或不同源码来源。产品输入变化后必须重新构建。审计策略变化仍由完整包源码清单记录。输入边界和自行报告的限制见[编译源码身份](build-provenance_cn.md)。

```sh
MACOSX_DEPLOYMENT_TARGET=14.0 \
RUSTFLAGS="--remap-path-prefix=$PWD=DecFit --remap-path-prefix=$HOME=MaintainerHome" \
  cargo +1.99.1 build --locked --release --offline --bin decfit \
  --config profile.release.build-override.strip=false
python3 scripts/package_mac_test.py --output target/mac-release-candidate \
  --onnx-runtime-package /path/to/microsoft.ml.onnxruntime.1.32.0.nupkg
```

包中保存 `share/decfit/runtimes/llama.cpp/manifest.json`，其字节必须与可信源码中该架构的 manifest 相同。用户选择模型后，CLI 自动下载已公开的固定 b12020 预编译归档，校验大小、哈希、完整文件清单和 ABI，再激活。模型有独立固定身份。这些原生路线不要求用户安装编译器、Python、pip 或 uv，也不回退到源码构建。

旧 0.3.35 wheel 载荷及其构建和验收入口已退役。更新运行时需要新的源码清单、CLI 和真实推理检查。旧包和旧主机报告保留历史意义，不能满足新包约定。

### 固定维护工具与此前 Rust 1.88 的处理

维护者正式构建使用 Rust/Cargo 1.99.1。[固定工具输入](../../assets/security/rust-toolchain.json)记录编译器策略和官方包哈希。`Cargo.toml` 仍将 Rust 1.88 作为最低源码兼容要求；这不表示新的检查已在每个平台的 Rust 1.88 上执行。用户仍取得预编译包。

此前的 arm64 构建使用 Rust/Cargo 1.88.0，部署目标为 macOS 14.0。在这台 macOS 27 主机上，release 构建继承符号剥离设置后生成的编译器宏库被 `dyld` 拒绝，错误为 `mis-aligned LINKEDIT string pool`。上述命令保留此前的局部处理，只关闭构建依赖的符号剥离，其中包括编译器宏库。该历史失败不能证明 1.99.1 也需要此处理。最终 CLI 保留 release profile 的 `strip = true` 设置。以实际消费者 `zerofrom` 进行的局部构建已通过该参数验证。

构建记录须保留精确源码、工具链、部署目标、路径映射、局部参数、构建日志和最终 CLI 哈希。先确认生成的 CLI 能启动，再执行完整包和真实推理验收。这项主机结果不能确定通用的最低 macOS 版本。用户取得预编译包；以上命令供维护者构建使用。

## 2. 直接安装入口

先对归档运行 `shasum -a 256`，与维护者通过可信渠道提供的 manifest 比较，再解包。包内运行：

```sh
./install.sh --prefix /absolute/dedicated/decfit
/absolute/dedicated/decfit/bin/decfit
```

更新同一个所属安装目录时加 `--replace`。安装器校验完整文件清单及 SHA-256，保留每个独立 CLI 代，并在校验完成后切换启动器的激活记录。它不修改 PATH，也不读取模型缓存。从保留代启动的运行中服务，在后续更新或回退时继续使用原程序路径。

```sh
./install.sh --prefix /absolute/dedicated/decfit --replace
/absolute/dedicated/decfit/install.sh --prefix /absolute/dedicated/decfit --status
/absolute/dedicated/decfit/install.sh --prefix /absolute/dedicated/decfit --rollback
```

目标目录已有历史开发安装时，为当前包选择新的安装目录。原有开发文件保留在原位置。

模型缓存应保留在专属 CLI 目录之外，默认缓存布局满足这一条件。`uninstall-cli.sh` 只移除所属 CLI 安装目录及保留的 CLI 代。需要删除模型时，使用 `decfit --model <id> uninstall`。退出 TUI 会保留已就绪的服务。移除 CLI 前先停止服务。

从安装的 CLI 进入普通产品流程。完整下载与使用预置资产的结果分别记录。 [首次使用](../guides/getting-started_cn.md)

## 3. 本地 Homebrew bottle

```sh
python3 scripts/prepare_mac_homebrew.py \
  --archive target/mac-release-candidate/decfit-0.1.0-macos-arm64.tar.gz \
  --output target/mac-release-candidate/homebrew/decfit-p3.rb
```

生成的 `decfit-p3` formula 使用本地完整预编译包。固定运行时元数据与 CLI 保持相邻的 `libexec/bin` 和 `libexec/share` 布局。此前的本地 bottle 结果覆盖当时的包和 macOS 27 arm64。

## 4. 签名、公证与公开发行

所选 Mac 入口需要 Developer ID 签名和公证时，使用本节流程。根据入口规则和实际验收结果确定这项要求。[分发信任检查](../reference/security_cn.md#发布者认证)

先准备签名阶段。脚本把完整包复制到新的私有输出目录，使用 **Developer ID Application** 和 Hardened Runtime 签名 CLI，保留从源码复制的固定运行时元数据，并更新逐文件哈希。脚本把签名包保存在 `decfit/`，把该包的准确校验身份保存在 `signing.json`。

签名前，私有副本必须通过与发行归档相同的正式内容检查：当前版本和 Mac 架构、类型正确的干净源码身份、匹配的 CLI 与构建身份、完整校验清单、绑定源码的安全输入清单、所需许可、可信的原生运行时 manifest 与归档固定身份，以及不含个人构建路径。目录和所有内层归档共用 100,000 个成员、512 MiB 展开数据的上限。脚本先为外层大小计数，再把内容读入内存。只有完整校验和的小目录不满足这些条件。

```sh
python3 scripts/sign_notarize_mac.py \
  --package /absolute/complete-package --output /absolute/private/signed-stage \
  --identity 'Developer ID Application: YOUR IDENTITY'
```

保留签名准备目录不变。实际入口证据记录使用的 CLI 和包身份。直接安装和 Homebrew 结果分别记录。 [首发验收](first-release-testing_cn.md)

健康和推理请求使用所选本地回环 HTTPS 服务。现有本地客户端通过相同 CLI、缓存和端口取得缓存证书与会话凭证，验证 TLS，忽略代理设置，并拒绝重定向或 API 示例中的不同来源。主动重启后的 401 允许刷新一次会话。客户端不使用明文 HTTP，也不关闭证书验证。

使用同一签名身份和已存在的钥匙串 profile 完成公证。保留口令在现有钥匙串中。

```sh
python3 scripts/sign_notarize_mac.py \
  --prepared /absolute/private/signed-stage --output /absolute/private/notarized-stage \
  --identity 'Developer ID Application: YOUR IDENTITY' \
  --notary-profile EXISTING_KEYCHAIN_PROFILE
```

最终处理把保存的完整包复制到私有输出目录，并核对 CLI、固定运行时清单、固定归档及 `SHA256SUMS` 与 `signing.json` 的记录。它验证已有 CLI 签名，在创建 DMG 前后核对包内容，再签名并验证 DMG。公证结果须为 `Accepted`，随后脚本执行 staple 和 validate。版本 1 的签名准备目录仍须使用当前版本重新生成。

原生库字节由 SHA-256 固定。CLI 动态库加载需要明确的 library-validation entitlement。Apple Development 证书不能替代公开分发身份。Gatekeeper、实际下载入口和所有准备发布的模型路线仍须验收。脚本保留 `public_release_ready=false`；准备好的签名包或已公证 DMG 都不能单独证明可以公开发行。实际 Apple 签名和公证需要独立证据。

在未安装开发工具的干净主机上验证发布文件。只在文档中展示经验证渠道的安装命令。

来源：[Homebrew bottle 文档](https://docs.brew.sh/Bottles)、[Homebrew 安装文档](https://docs.brew.sh/Installation)、[Apple Developer ID](https://developer.apple.com/developer-id/)、[Apple 公证文档](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution)。本项目实测与这些上游流程说明分别记录。
