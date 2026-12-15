#!/usr/bin/env python3
"""Prepare pinned DecFit installers and commands from local release artifacts."""

import argparse
from pathlib import Path
import re
import shlex

from prepare_first_release import verify_package
from release_common import ROOT, sha, version


PACKAGES = {
    "macos": ("macos-arm64", "tar.gz"),
    "linux": ("linux-x86_64", "tar.gz"),
    "windows": ("windows-x86_64", "zip"),
}
INSTALLERS = {"posix": ("sh", "utf-8"), "windows": ("ps1", "utf-8-sig")}
TOKEN = re.compile(r"@DECFIT_[A-Z_0-9]+@")
GITHUB_ASSET = re.compile(
    r"gh://github\.com/(repos/[A-Za-z0-9][A-Za-z0-9-]*/[A-Za-z0-9_][A-Za-z0-9_.-]*/releases/assets/[1-9][0-9]*)"
)
CURL_OPTIONS = '--disable --fail --silent --show-error --location --proto "=https" --proto-redir "=https"'


def fixed_url(url, filename):
    if not url or GITHUB_ASSET.fullmatch(url):
        return url
    if re.fullmatch(r"https://[A-Za-z0-9.-]+(?::[0-9]+)?(?:/[A-Za-z0-9_.~-]+)+", url):
        parts = url.split("/")[3:]
        if parts[-1] == filename and not {".", "..", "latest"}.intersection(part.lower() for part in parts):
            return url
    raise ValueError(f"Use a fixed HTTPS URL ending in {filename}, or a GitHub REST asset URI")


def installer_name(platform):
    return f"install-decfit-{version()}.{INSTALLERS[platform][0]}"


def prepare(args):
    release = version()
    values = {"@DECFIT_VERSION@": release}
    packages = {}
    source = None
    for path in args.package_manifest:
        manifest, identity, _ = verify_package(path)
        platform = manifest["platform"]
        if platform in packages:
            raise ValueError(f"Duplicate package for {platform}")
        source_identity = (identity["source_commit"], identity["source_files"])
        if source is not None and source != source_identity:
            raise ValueError("Packages do not share the same source commit and files")
        source = source_identity
        target, extension = PACKAGES[platform]
        bundle = f"decfit-{release}-{target}"
        filename = f"{bundle}.{extension}"
        if manifest["bundle"] != bundle or manifest["archive"] != filename:
            raise ValueError(f"Unexpected archive or bundle name for {platform}; expected {filename}")
        packages[platform] = {
            "URL": fixed_url(getattr(args, f"{platform}_url"), filename),
            "SHA256": manifest["sha256"],
            "MANIFEST_SHA256": manifest["checksums_sha256"],
        }
    missing = PACKAGES.keys() - packages.keys()
    if missing:
        raise ValueError("Missing packages for " + ", ".join(sorted(missing)))

    scripts = {}
    for platform, (extension, encoding) in INSTALLERS.items():
        supported = ("windows",) if platform == "windows" else ("macos", "linux")
        substitutions = dict(values)
        for target in supported:
            substitutions.update({f"@DECFIT_{target.upper()}_{key}@": value for key, value in packages[target].items()})
        template = (ROOT / "packaging" / f"install-release.{extension}").read_text(encoding="utf-8-sig")
        if set(TOKEN.findall(template)) != substitutions.keys():
            raise ValueError(f"Installer template tokens differ for {platform}")
        scripts[installer_name(platform)] = TOKEN.sub(lambda token: substitutions[token.group()], template).encode(encoding)

    args.output.mkdir(mode=0o700, parents=True)
    for name, content in scripts.items():
        (args.output / name).write_bytes(content)
    print(f"Wrote {', '.join(scripts)} to {args.output}. Use the launchers command to pin the final files.")


def posix_launcher(filename, digest, url):
    github = GITHUB_ASSET.fullmatch(url)
    if github:
        transfer = f'GH_PROMPT_DISABLED=1 gh api --hostname github.com -H "Accept: application/octet-stream" "{github[1]}" > "$p"'
    elif url:
        transfer = f'curl {CURL_OPTIONS} --output "$p" -- "{url}"'
    else:
        transfer = f'cp "./{filename}" "$p"'
    action = "download" if url else "copy"
    command = " ".join((
        'umask 077;',
        'case "$(uname -s)" in Darwin) t=/private/tmp;; Linux) t=/tmp;;',
        '*) printf "%s\\n" "Run this command on macOS or Linux." >&2; exit 1;; esac;',
        'd=$(mktemp -d "$t/decfit-bootstrap.XXXXXXXX") || exit 1;',
        'trap "rm -rf -- \\"\\$d\\"" EXIT; trap "exit 130" HUP INT TERM;',
        'p=$d/installer.sh;',
        f'if ! {transfer}; then printf "%s\\n" "Could not {action} the DecFit installer." >&2; exit 1; fi;',
        'case "$t" in /private/tmp) h=$(/usr/bin/shasum -a 256 "$p") || exit 1;;',
        '*) h=$(sha256sum "$p") || exit 1;; esac;',
        f'if [ "${{h%% *}}" != "{digest}" ]; then printf "%s\\n" "DecFit installer SHA-256 differs." >&2; exit 1; fi;',
        '/bin/sh "$p" "$@"',
    ))
    return f"/bin/sh -c {shlex.quote(command)} decfit-install"


def windows_launcher(filename, digest, url):
    github = GITHUB_ASSET.fullmatch(url)
    if github:
        transfer = " ".join((
            '$i = New-Object System.Diagnostics.ProcessStartInfo;',
            '$i.FileName = (Get-Command gh.exe -CommandType Application).Source;',
            f'$i.Arguments = \'api --hostname github.com -H "Accept: application/octet-stream" {github[1]}\';',
            "$i.EnvironmentVariables['GH_PROMPT_DISABLED'] = '1';",
            '$i.UseShellExecute = $false; $i.RedirectStandardOutput = $true;',
            '$g = [Diagnostics.Process]::Start($i);',
            'try { $f = [IO.File]::Create($p); try { $g.StandardOutput.BaseStream.CopyTo($f) } finally { $f.Dispose() };',
            "$g.WaitForExit(); if ($g.ExitCode -ne 0) { throw 'Could not download the DecFit installer.' }",
            '} finally { $g.Dispose() };',
        ))
    elif url:
        transfer = (f"& curl.exe {CURL_OPTIONS} --output $p -- '{url}'; "
                    "if ($LASTEXITCODE -ne 0) { throw 'Could not download the DecFit installer.' };")
    else:
        transfer = f"Copy-Item -LiteralPath '.\\{filename}' -Destination $p;"
    return " ".join((
        '& { param([hashtable]$InstallerOptions = @{});',
        "$ErrorActionPreference = 'Stop';",
        "if ($PSVersionTable.PSEdition -ne 'Desktop' -or $PSVersionTable.PSVersion -lt [version]'5.1') {",
        "throw 'Use Windows PowerShell 5.1 (powershell.exe) to run the DecFit installer.' };",
        "$d = Join-Path $env:LOCALAPPDATA ('decfit-bootstrap-' + [Guid]::NewGuid().ToString('N'));",
        '$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User;',
        '$acl = [Security.AccessControl.DirectorySecurity]::new(); $acl.SetAccessRuleProtection($true, $false); $acl.SetOwner($sid);',
        "$acl.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new($sid, 'FullControl', 'ContainerInherit,ObjectInherit', 'None', 'Allow'));",
        '$null = [IO.Directory]::CreateDirectory($d, $acl);',
        "try { $p = Join-Path $d 'installer.ps1';",
        transfer,
        f"if ((Get-FileHash -LiteralPath $p -Algorithm SHA256).Hash -ne '{digest}') {{ throw 'DecFit installer SHA-256 differs.' }};",
        '$global:LASTEXITCODE = 0; try { & $p @InstallerOptions }',
        "catch [System.Management.Automation.PSSecurityException] { throw 'PowerShell policy blocked the DecFit installer. Check Get-ExecutionPolicy -List.' };",
        'if ($LASTEXITCODE -ne 0) { throw "DecFit installer exited with code $LASTEXITCODE." }',
        '} finally { Remove-Item -LiteralPath $d -Recurse -Force } }',
    ))


def launchers(args):
    checksums = []
    commands = {}
    for platform, launcher in (("posix", posix_launcher), ("windows", windows_launcher)):
        filename = installer_name(platform)
        url = fixed_url(getattr(args, f"{platform}_bootstrap_url"), filename)
        digest = sha(args.installers / filename)
        checksums.append(f"{digest}  {filename}\n")
        commands[f"install-{platform}.txt"] = launcher(filename, digest, url) + "\n"
    for name, content in {"SHA256SUMS": "".join(checksums), **commands}.items():
        (args.installers / name).write_bytes(content.encode("utf-8"))
    print(f"Wrote SHA256SUMS, {', '.join(commands)} to {args.installers}.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    subcommands = parser.add_subparsers(required=True)
    package_parser = subcommands.add_parser("prepare", help="Verify packages and render new installer files")
    package_parser.add_argument("--package-manifest", type=Path, action="append", required=True)
    package_parser.add_argument("--output", type=Path, required=True, help="New directory for the installer files")
    for platform in PACKAGES:
        package_parser.add_argument(f"--{platform}-url", default="", help="Fixed archive URL; omit for offline use")
    package_parser.set_defaults(run=prepare)
    launcher_parser = subcommands.add_parser("launchers", help="Pin the final installer files and write one-line commands")
    launcher_parser.add_argument("--installers", type=Path, required=True, help="Directory with the final installer files")
    for platform in INSTALLERS:
        launcher_parser.add_argument(f"--{platform}-bootstrap-url", default="", help="Fixed installer URL; omit to use the local file")
    launcher_parser.set_defaults(run=launchers)
    args = parser.parse_args()
    try:
        args.run(args)
    except (KeyError, OSError, ValueError) as error:
        parser.exit(1, f"{parser.prog}: {error}\n")


if __name__ == "__main__":
    main()
