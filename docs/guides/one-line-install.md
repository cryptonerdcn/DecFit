# Install DecFit with one command

[All docs](../README.md) · [简体中文](one-line-install_cn.md)

Open the [GitHub release](https://github.com/cryptonerdcn/DecFit/releases) for your version. Select the command for your platform. Use it only when the release includes the corresponding installer and archive. The command verifies the installer SHA-256 before execution. The installer checks the archive and its internal manifest before it starts the package installer.

| Platform | Command file | Shell |
| --- | --- | --- |
| Apple Silicon macOS and x86-64 Linux | `install-posix.txt` | POSIX shell |
| x64 Windows | `install-windows.txt` | Windows PowerShell 5.1 |

The Mac package has a macOS 14 build target. The Linux package requires glibc 2.39 or later and a CPU with AVX2 and FMA. See the [Mac](../platforms/mac-support-matrix.md), [Linux](../platforms/linux-support-matrix.md), and [Windows](../platforms/windows-support-matrix.md) support records for tested systems.

Paste the one line in the command file into the shell for your platform. The installation uses your user account and needs no compiler, Python, or administrator rights. Run the path that the installer prints to open DecFit and choose a model. See the [quick start](getting-started.md).

An HTTPS command uses `curl` or `curl.exe` and the system TLS trust settings. For a private GitHub release, the download needs the GitHub CLI and an active account that can read the release. A transfer error or a wrong SHA-256 stops the command before it runs the downloaded file.

On Windows, open Windows PowerShell 5.1 with `powershell.exe` where script execution is permitted. If the effective policy blocks a script, use `Get-ExecutionPolicy -List` to see which policy applies. Follow your organization's approved method for running scripts. If the policy requires signatures, all scripts you run must meet that policy. The command must match the final installer bytes. If you cannot use the script entry, verify the complete Windows ZIP, extract all its files, and run `decfit.exe` from the extracted directory. [Windows ZIP instructions](../platforms/windows-local-install.md)

## Start DecFit

Use the path from the installer if you selected a different install directory. With the default directory on macOS and Linux, run:

```sh
"$HOME/.local/decfit/bin/decfit"
```

In the same shell, you can add DecFit to `PATH` and then use `decfit`:

```sh
export PATH="$HOME/.local/decfit/bin:$PATH"
decfit
```

With the default directory on Windows, run:

```powershell
& "$env:LOCALAPPDATA\DecFit\cli\decfit.ps1"
```

In the same Windows PowerShell session, you can add the launcher to `PATH`:

```powershell
$env:Path = "$env:LOCALAPPDATA\DecFit\cli;$env:Path"
decfit.ps1
```

## Use a local archive

Get the installer and the complete archive for your platform from the release maintainer. For an offline command, put the installer in your current directory before you paste the command. Append the archive argument to the same line.

| Platform | Text to append |
| --- | --- |
| macOS and Linux | ` --archive '/path/to/archive.tar.gz'` |
| Windows | ` -InstallerOptions @{Archive = 'C:\path\to\archive.zip'}` |

On macOS and Linux, `--prefix` selects an absolute install path. On Windows, add `InstallRoot = 'C:\path\to\DecFit'` to `-InstallerOptions` to select the install path. Use `--replace` on macOS and Linux or `Replace = $true` in the Windows hashtable to authorize the installer to replace or repair a package in a store that DecFit owns. Windows publisher options, including `RequireSigned = $true`, use the same hashtable. [Windows publisher options](../platforms/windows-package-authentication.md)

## Build the release commands

These steps are for release maintainers. They produce files locally and do not publish a release.

1. Collect the three approved archives and their outer `package-manifest.json` files. Keep each manifest beside its archive. Complete the trust checks selected for the entry before distributing its command. If that entry uses independent manifest signatures, verify them with the trusted key and expected source. [Release authentication](../reference/security.md#publisher-authentication)
2. Use the corresponding DecFit checkout to build the two installers. The generator runs the package verifier. It checks that the archives use the same version, source commit, and source files, and it takes the two SHA-256 values for each package from the verified manifest.

   ```sh
   python3 scripts/prepare_release_installers.py prepare \
     --package-manifest /path/to/macos/package-manifest.json \
     --package-manifest /path/to/linux/package-manifest.json \
     --package-manifest /path/to/windows/package-manifest.json \
     --output /path/to/new/installer-directory
   ```

3. For online use, add `--macos-url`, `--linux-url`, and `--windows-url` with the actual archive locations to `prepare`. HTTPS URLs must end in the exact versioned filename. A private GitHub REST asset URI has the form `gh://github.com/repos/OWNER/REPO/releases/assets/ID`, where `ID` is the asset's numeric identifier. Keep private asset identifiers in local release records. An omitted URL configures that platform for a local archive.
4. Finish any required signature on the generated Windows script before you calculate its hash. Stage the exact installer files. Use their final locations for online commands. Omit the URL options for commands that use local installer files.

   ```sh
   python3 scripts/prepare_release_installers.py launchers \
     --installers /path/to/installer-directory
   ```

   For online commands, add `--posix-bootstrap-url` and `--windows-bootstrap-url` with the actual installer locations. These options accept the same URL forms as the archive options. The generator writes `SHA256SUMS`, `install-posix.txt`, and `install-windows.txt`. Regenerate the commands after any change to the installer bytes. Test the exact commands on their target systems before distribution.

Distribute the command through a trusted channel. A command that contains its own hash can verify the files to which it refers. The user must still trust the source of the command. [Runtime distribution policy](../maintainers/runtime-distribution-policy.md)
