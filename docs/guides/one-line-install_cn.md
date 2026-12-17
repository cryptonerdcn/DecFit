# 用一条命令安装 DecFit

[文档目录](../README_cn.md) · [English](one-line-install.md)

打开对应版本的 [GitHub 发布页](https://github.com/cryptonerdcn/DecFit/releases)，选择适合当前系统的命令。仅在发布页提供相应脚本和完整包时使用。命令先核对安装脚本的 SHA-256，再运行脚本。脚本校验归档和内部清单后，才会启动包内安装程序。

| 平台 | 命令文件 | 终端 |
| --- | --- | --- |
| Apple Silicon macOS 与 x86-64 Linux | `install-posix.txt` | POSIX shell |
| x64 Windows | `install-windows.txt` | Windows PowerShell 5.1 |

Mac 软件包的最低构建目标是 macOS 14。Linux 软件包要求 glibc 2.39 或更新版本，且 CPU 支持 AVX2 和 FMA。实测系统见 [Mac](../platforms/mac-support-matrix_cn.md)、[Linux](../platforms/linux-support-matrix_cn.md)和 [Windows](../platforms/windows-support-matrix_cn.md) 支持记录。

将命令文件中的一行粘贴到对应平台的终端。安装使用当前用户身份，无需编译器、Python 或管理员权限。使用安装程序显示的路径启动 DecFit，然后选择模型。参见 [快速入门](getting-started_cn.md)。

HTTPS 命令使用 `curl` 或 `curl.exe` 和系统的 TLS 信任配置。私有 GitHub Release 的下载需要 GitHub CLI，且当前账号有读取该 Release 的权限。传输失败或 SHA-256 不匹配时，命令会在运行下载的文件前停止。

在 Windows 上，用 `powershell.exe` 打开允许执行脚本的 Windows PowerShell 5.1。如果策略阻止脚本执行，用 `Get-ExecutionPolicy -List` 查看策略。按所在组织批准的方式运行脚本。如果策略要求签名，运行的所有脚本都须符合该策略。命令必须与最终安装脚本的字节匹配。如果不能使用脚本入口，请校验完整 Windows ZIP，解压全部文件，再从解压目录运行 `decfit.exe`。[Windows ZIP 用法](../platforms/windows-local-install_cn.md)

## 启动 DecFit

如果安装时指定了目录，请使用安装程序显示的路径。在 macOS 或 Linux 上使用默认安装目录时，运行以下命令。

```sh
"$HOME/.local/decfit/bin/decfit"
```

也可以在当前终端中把 DecFit 加入 `PATH`，之后用 `decfit` 启动。

```sh
export PATH="$HOME/.local/decfit/bin:$PATH"
decfit
```

在 Windows 上使用默认安装目录时，运行以下命令。

```powershell
& "$env:LOCALAPPDATA\DecFit\cli\decfit.ps1"
```

也可以在当前 Windows PowerShell 会话中把启动脚本加入 `PATH`。

```powershell
$env:Path = "$env:LOCALAPPDATA\DecFit\cli;$env:Path"
decfit.ps1
```

## 使用本地归档

从发布维护者处取得对应平台的安装脚本和完整归档。使用离线命令前，先把安装脚本放在当前目录。在粘贴的命令末尾加上归档参数。

| 平台 | 追加内容 |
| --- | --- |
| macOS 与 Linux | ` --archive '/path/to/archive.tar.gz'` |
| Windows | ` -InstallerOptions @{Archive = 'C:\path\to\archive.zip'}` |

在 macOS 和 Linux 上，用 `--prefix` 指定绝对安装路径。在 Windows 上，可在 `-InstallerOptions` 中加入 `InstallRoot = 'C:\path\to\DecFit'` 选择安装路径。如需替换或修复 DecFit 管理的软件包，在 macOS 和 Linux 上加 `--replace`，或在 Windows 的参数表中加入 `Replace = $true`。Windows 发布者选项也放在同一个参数表中，例如 `RequireSigned = $true`。[Windows 发布者选项](../platforms/windows-package-authentication_cn.md)

## 生成发布命令

以下步骤供发布维护者使用。命令在本地生成文件，不会发布 Release。

1. 收集三个已批准的归档及其外层 `package-manifest.json`，将清单和对应归档放在同一目录。分发命令前完成该入口选定的信任检查。如果该入口使用独立的清单签名，用可信公钥和预期源码提交验证签名。[发布认证](../reference/security_cn.md#发布者认证)
2. 从对应的 DecFit 源码目录生成两个安装脚本。生成器调用已有的软件包验证器，核对版本、源码提交和源码文件集，并从已验证的清单中读取每个软件包的两个 SHA-256 值。

   ```sh
   python3 scripts/prepare_release_installers.py prepare \
     --package-manifest /path/to/macos/package-manifest.json \
     --package-manifest /path/to/linux/package-manifest.json \
     --package-manifest /path/to/windows/package-manifest.json \
     --output /path/to/new/installer-directory
   ```

3. 如需在线下载，在 `prepare` 命令中用 `--macos-url`、`--linux-url` 和 `--windows-url` 指定归档的实际地址。HTTPS 地址须以准确且带版本的文件名结尾。私有 GitHub REST 资产地址的格式是 `gh://github.com/repos/OWNER/REPO/releases/assets/ID`，其中 `ID` 是资产的数字编号。把私有资产编号保存在本地发布记录中。省略某个平台的地址时，该平台使用本地归档。
4. 如需给生成的 Windows 脚本签名，请先签名，再计算哈希。准备好最终版安装脚本。生成在线命令时，使用最终的下载地址。省略地址选项时，命令使用当前目录中的安装脚本。

   ```sh
   python3 scripts/prepare_release_installers.py launchers \
     --installers /path/to/installer-directory
   ```

   如需生成在线命令，请添加 `--posix-bootstrap-url` 和 `--windows-bootstrap-url`，指定安装脚本的实际地址。地址格式与归档选项相同。生成器写出 `SHA256SUMS`、`install-posix.txt` 和 `install-windows.txt`。安装脚本的字节有变化时，重新生成命令。分发前，在目标系统上运行实际要分发的命令。

通过可信渠道分发命令。命令中的固定哈希用于校验对应文件。用户仍需要信任命令的来源。[运行时分发规则](../maintainers/runtime-distribution-policy_cn.md)
