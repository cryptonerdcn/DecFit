# Windows local installation, updates, and rollback

[All docs](../README.md) · [简体中文](windows-local-install_cn.md)

This guide covers the x64 ZIP without a publisher signature. See the [Windows matrix](windows-support-matrix.md).

## Use the complete ZIP

1. Extract the entire ZIP. Keep `decfit.exe`, both copies of the fixed VC libraries, and package manifests.
2. Open PowerShell in the extracted directory. Run `./decfit.exe`.
3. Select a READY model, open Deployment, and press Enter. The CLI downloads, checks, starts, and tests real inference, then shows the local API.

Users need no development tools. CUDA needs an installed compatible NVIDIA driver. Missing Docker causes no error, reminder, or installation step. If present, `doctor --json` reports the discovered CLI file only; it does not start Docker or contact its daemon. Container inference is not integrated. The original baseline called Linux a mock; later native support is defined by the current [Linux matrix](linux-support-matrix.md).

## Optional installation in a user directory

The installer runs with Windows PowerShell 5.1. In the complete extracted package, run:

```powershell
.\install_windows.ps1
& "$env:LOCALAPPDATA\DecFit\cli\decfit.ps1" doctor
```

The installer does not change system PATH. Set a custom directory with `-InstallRoot 'D:\Apps\DecFit'` and use that directory for later actions. It rejects nonempty foreign directories, junctions, symbolic links, and paths outside the package. It checks the complete file list, copies to a new version directory, checks again, then switches the active record atomically. File hashes prove integrity, not publisher identity. The default installer records `local-consistency-only`. For the authenticated mode, see [complete-package authentication](windows-package-authentication.md).

To update, call the installed trusted manager with the new candidate path. Do not execute a manager from an untrusted candidate to verify itself. The installed launcher uses the trusted store manager, then checks the complete selected generation. Old CLI files stay in place so an existing service can continue. To switch that service, stop it with the old CLI, then start it with the new CLI. The installer manages only the CLI; it keeps model caches, shared tools, and drivers.

Inspect status or roll back:

```powershell
$manager=Join-Path $env:LOCALAPPDATA 'DecFit\cli\trusted-manager.ps1'
& $manager -PackageDirectory $newCompletePackage
& $manager -Action Status
& $manager -Action Rollback
```

Rollback checks the previous manifest identity and every file before switching. If the previous version is missing or damaged, it fails and keeps the current record. Old version directories stay; there is no automatic cleanup.

When the Windows entry uses the native publisher mode, `-RequireSigned` checks the complete manifest with an independent key and fingerprint. `-PublisherThumbprint` adds an Authenticode check for the EXE. The store keeps its publisher policy for updates and rollback. Select the required checks for the entry and verify the downloaded package on a clean system. [Native format and workflow](windows-package-authentication.md) · [Distribution trust checks](../reference/security.md#publisher-authentication)
