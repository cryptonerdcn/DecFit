param([Parameter(ValueFromRemainingArguments = $true)][string[]]$CargoArguments)
$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
$env:CARGO_HOME = Join-Path $projectRoot '.development-cache\rust\cargo'
$env:RUSTUP_HOME = Join-Path $projectRoot '.development-cache\rust\rustup'
$env:PATH = (Join-Path $env:CARGO_HOME 'bin') + ';' + $env:PATH
# Use encoded arguments so paths with spaces remain single rustc arguments.
$pathMappings = @("--remap-path-prefix=$projectRoot=DecFit")
if ($env:USERPROFILE) { $pathMappings += "--remap-path-prefix=$env:USERPROFILE=MaintainerHome" }
if ($env:CARGO_ENCODED_RUSTFLAGS) { $pathMappings = @($env:CARGO_ENCODED_RUSTFLAGS) + $pathMappings }
$env:CARGO_ENCODED_RUSTFLAGS = $pathMappings -join [char]31
& (Join-Path $env:CARGO_HOME 'bin\cargo.exe') @CargoArguments
exit $LASTEXITCODE
