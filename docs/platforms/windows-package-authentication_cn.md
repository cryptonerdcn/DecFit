# Windows 完整包认证

[文档目录](../README_cn.md) · [English](windows-package-authentication.md)

默认安装器使用普通安装模式，检查包的一致性，并记录 `local-consistency-only`。哈希匹配表示文件字节与预期摘要一致。本文的发布者模式增加了独立可信公钥验证。按实际分发入口和验收结果决定适用的信任检查。[分发信任检查](../reference/security_cn.md#发布者认证)

## 使用可信入口

请用可信安装器检查候选包，不要运行不可信候选中的脚本来证明其自身可信。安装后，`decfit.ps1` 调用存储目录中的 `trusted-manager.ps1`，先核对保存的管理器哈希。管理器检查完整激活代际后，才返回可执行文件路径。启动器不执行代际内的 `install_windows.ps1`。

创建发布者认证的存储时，使用通过独立渠道认证的公钥，以及独立确认的 SHA-256 指纹：

```powershell
& $trustedInstaller -PackageDirectory $candidate -InstallRoot $store `
  -RequireSigned -TrustedPublisherKey $publisherPublicKey `
  -TrustedPublisherKeySha256 $confirmedKeySha256
```

此流程使用 Windows PowerShell 5.1 和 Windows .NET 密码功能。用户无需安装 Python、OpenSSL 或构建工具。缺少公钥、指纹错误、签名缺失或签名无效时，在复制或激活包文件前失败。此示例没有指定真实发布者密钥。

存储在受保护状态中保留完整公钥及其指纹。后续更新、状态查询、解析和回滚即使省略签名参数，或原公钥文件已经不在，仍使用此策略。已有发布者存储拒绝换用其他密钥或未签名包。`-RequireSigned:$false` 不能移除保存的策略。本地存储升级为发布者模式时，必须先认证新包；此后旧的未签名代际不能通过回滚认证。

`-PublisherThumbprint <certificate-thumbprint>` 额外检查 EXE 的 Authenticode 签名，同时仍要求完整包认证。只有 EXE 签名不能认证旁边的脚本和 DLL。所选入口要求 Windows 平台签名时核对该签名，并确认首次下载的安装器来自可信入口。

## 签名格式

完整载荷列表是 `package-manifest.json`，每项包含文件长度和 SHA-256。清单覆盖 EXE、管理脚本、两份 CRT、声明和其他包文件。`package-manifest.sig` 是对**清单精确字节**的 RSA PKCS#1 v1.5 SHA-256 分离签名，包含实际存在的 BOM 或末尾换行。清单及签名不列入自身载荷列表。

公钥文件是 UTF-8 JSON，字段如下：

```json
{
  "schema_version": 1,
  "algorithm": "rsa-pkcs1-sha256",
  "modulus": "<base64 unsigned RSA modulus>",
  "exponent": "AQAB"
}
```

模数长度须为 2048 至 8192 位。指纹是公钥文件精确字节的 SHA-256。只由候选包提供的指纹不是独立信任。包及存储目录都不应包含私钥。

管理器先认证有长度上限的私有清单快照，再解释 JSON。它只复制已准入的文件集合，保留已认证的清单及签名字节，并在激活前用同一准入结果复核目标。准入后修改候选清单不能替换已准入字节；载荷字节变化会使目标复核失败。

存储使用受保护的用户 DACL。已有祖先目录必须有可信所有者，且不能让其他主体删除、替换或接管存储。正常的创建目录权限本身不等于删除已有子项的权限。请使用独立用户目录；共享目录或链接路径可能无法通过此门禁。

## 维护者包装和测试

`scripts/package_windows.ps1 -PublisherSignature <detached-signature>` 在生成内部清单后，加入有长度上限的签名旁路文件，并在外部包清单记录其哈希。签名必须对应生成的内部清单精确字节。若分两次包装，源码、二进制及包输入须保持相同。加入签名文件或哈希相符不等于发布者验证；请用可信原生管理器和独立公钥检查结果。其他发行门禁通过前，候选仍未发布。

`scripts/verify_release.py` 在解释包前，通过独立发布者密钥认证外部归档清单。该维护者门禁与原生 Windows 存储门禁保护不同入口，不能相互替代。

[发行测试](../maintainers/first-release-testing_cn.md)介绍了原生包的验证方法。发布者认证与干净系统测试需要单独的证据。
