param([string]$Toolchain = '1.94.1')
$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
$developmentRoot = Join-Path $projectRoot '.development-cache\rust'
$env:CARGO_HOME = Join-Path $developmentRoot 'cargo'
$env:RUSTUP_HOME = Join-Path $developmentRoot 'rustup'
$env:CARGO_TARGET_DIR = Join-Path $projectRoot 'target'
$cargoPath = Join-Path $env:CARGO_HOME 'bin\cargo.exe'
if (-not (Test-Path -LiteralPath $cargoPath)) {
    New-Item -ItemType Directory -Path $developmentRoot -Force | Out-Null
    $installer = Join-Path $developmentRoot 'rustup-init.exe'
    $source = 'https://static.rust-lang.org/rustup/dist/x86_64-pc-windows-msvc/rustup-init.exe'
    Invoke-WebRequest -Uri $source -OutFile $installer
    $checksumContent = (Invoke-WebRequest -Uri ($source + '.sha256')).Content
    $checksumText = if ($checksumContent -is [byte[]]) { [Text.Encoding]::UTF8.GetString($checksumContent) } else { [string]$checksumContent }
    $expected = ($checksumText -split '\s+')[0]
    $actual = (Get-FileHash -LiteralPath $installer -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actual -ne $expected) { throw 'Rustup installer SHA-256 differs from the official checksum.' }
    & $installer -y --no-modify-path --profile minimal --default-toolchain $Toolchain
    if ($LASTEXITCODE -ne 0) { throw 'Rust toolchain setup failed.' }
}
& $cargoPath --version
if ($LASTEXITCODE -ne 0) { throw 'Cargo is unavailable.' }
Write-Output ('CARGO_HOME=' + $env:CARGO_HOME)
Write-Output ('RUSTUP_HOME=' + $env:RUSTUP_HOME)
