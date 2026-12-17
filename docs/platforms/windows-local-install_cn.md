# Windows 本地安装、更新和回滚

[文档目录](../README_cn.md) · [English](windows-local-install.md)

本指南适用于没有发布者签名的 x64 ZIP 包。参见 [Windows 支持矩阵](windows-support-matrix_cn.md)。

## 使用完整 ZIP

1. 解压整个 ZIP，保留 `decfit.exe`、两份固定 VC 运行库和包清单。
2. 在解压目录打开 PowerShell，执行 `./decfit.exe`。
3. 选择 READY 模型，进入 Deployment，按 Enter。CLI 自动下载、校验、启动并检查真实推理，然后显示本地 API 接入方式。

用户无需安装开发工具。CUDA 路径需要已经安装的兼容 NVIDIA 驱动。Docker 缺失时不产生错误、提醒或安装步骤；存在时，`doctor --json` 只报告 CLI 文件发现结果，不启动 Docker，也不联系 daemon。DecFit 容器推理尚未接入。原始基线把 Linux 记为 mock；后续原生支持范围见当前 [Linux 矩阵](linux-support-matrix_cn.md)。

## 可选的用户目录安装

Windows 自带的 PowerShell 5.1 可以运行安装器。在完整解压目录执行：

```powershell
.\install_windows.ps1
& "$env:LOCALAPPDATA\DecFit\cli\decfit.ps1" doctor
```

安装器不修改系统 PATH。自定义目录使用 `-InstallRoot 'D:\Apps\DecFit'`；后续操作使用同一目录。安装器拒绝接管非空外来目录，拒绝 junction、符号链接和包路径越界。它校验完整文件清单，再复制到新版本目录，复核后原子切换激活记录。文件哈希用于检查完整性，不能证明发布者身份。普通安装记录 `local-consistency-only`。认证模式见[完整包认证](windows-package-authentication_cn.md)。

更新时，用已安装的可信管理器传入新候选包路径，不要执行不可信候选内的管理器来验证自身。已安装启动器调用存储中的可信管理器，检查完整所选代际。旧 CLI 文件保留，因此运行中的旧服务可以继续工作。需要切换服务时，先用旧 CLI 停止该服务，再用新 CLI 启动。安装器只管理 CLI，不触碰模型缓存、共享工具或驱动。

查看状态或回滚：

```powershell
$manager=Join-Path $env:LOCALAPPDATA 'DecFit\cli\trusted-manager.ps1'
& $manager -PackageDirectory $newCompletePackage
& $manager -Action Status
& $manager -Action Rollback
```

回滚先复核上一版本的清单身份和每个文件，再切换激活记录。没有上一版本或上一版本损坏时，回滚失败，当前记录不变。旧版本目录暂时保留，安装器没有自动清理功能。

Windows 入口选用原生发布者模式时，`-RequireSigned` 使用独立公钥和指纹验证完整清单。`-PublisherThumbprint` 为 EXE 增加 Authenticode 检查。安装存储在更新和回滚时保留发布者策略。按入口选择必要的检查，并在干净系统上验证实际下载的包。[原生完整包认证](windows-package-authentication_cn.md) · [分发信任检查](../reference/security_cn.md#发布者认证)
