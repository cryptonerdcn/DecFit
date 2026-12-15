param(
    [string]$Executable=(Join-Path $PSScriptRoot '..\target\release\decfit.exe'),
    [string]$OutputDirectory=(Join-Path $PSScriptRoot '..\target\first-release\windows'),
    [string]$MaintainerPython='python',
    [string]$PublisherSignature,
    [string]$OnnxRuntimePackage
)
$ErrorActionPreference='Stop'
$projectRoot=[IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$Executable=[IO.Path]::GetFullPath($Executable)
$cargo=Get-Content -LiteralPath (Join-Path $projectRoot 'Cargo.toml') -Raw
$version=[regex]::Match($cargo,'(?m)^version\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+(?:-[a-zA-Z0-9.-]+)?)"').Groups[1].Value
if (-not $version) {throw 'Cargo package version is required'}
$name="decfit-$version-windows-x86_64"
$OutputDirectory=[IO.Path]::GetFullPath($OutputDirectory)
$output=Join-Path $OutputDirectory $name
if (Test-Path -LiteralPath $output) {throw 'Use a new package output directory'}
if (-not $OnnxRuntimePackage) {throw 'Provide the fixed Microsoft.ML.OnnxRuntime NuGet CPU package with -OnnxRuntimePackage'}
& $MaintainerPython (Join-Path $PSScriptRoot 'package_onnx_runtime.py') $OnnxRuntimePackage windows $output
if ($LASTEXITCODE -ne 0) {throw 'Fixed ONNX Runtime package check failed'}
$bundle=Join-Path (Split-Path -Parent $Executable) 'runtime-windows'
$fixed=Get-Content -LiteralPath (Join-Path $projectRoot 'assets\windows\vcruntime-manifest.json') -Raw | ConvertFrom-Json
New-Item -ItemType Directory -Path (Join-Path $output 'runtime-windows') -Force | Out-Null
foreach ($property in $fixed.files.PSObject.Properties) {
    $source=Join-Path $bundle $property.Name
    $info=Get-Item -LiteralPath $source
    $hash=(Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($info.Length -ne $property.Value.size -or $hash -ne $property.Value.sha256) {throw "Matching fixed VC runtime is required: $source"}
    Copy-Item -LiteralPath $source -Destination (Join-Path $output 'runtime-windows')
    Copy-Item -LiteralPath $source -Destination $output
}
Copy-Item -LiteralPath $Executable -Destination (Join-Path $output 'decfit.exe')
foreach ($file in @('LICENSE','THIRD_PARTY_NOTICES.md')) {Copy-Item -LiteralPath (Join-Path $projectRoot $file) -Destination $output}
Copy-Item -LiteralPath (Join-Path $projectRoot 'licenses') -Destination $output -Recurse
Copy-Item -LiteralPath (Join-Path $projectRoot 'scripts\install_windows.ps1') -Destination $output
Copy-Item -LiteralPath (Join-Path $projectRoot 'assets\windows\vcruntime-manifest.json') -Destination $output

@'
DecFit for Windows x86-64

Extract the complete ZIP and run .\decfit.exe.
Choose a READY model, open Deployment, then press Enter.
The ONNX runtime is included. Fixed assets and actual task inference are checked before the API is ready.
No Rust, compiler, Python, pip, uv or CUDA Toolkit is required.
CPU is the default. Accepted CUDA routes need a suitable existing driver.
Research routes are visible and cannot be installed with one action.

Optional user install:
.\install_windows.ps1
Run: & "$env:LOCALAPPDATA\DecFit\cli\decfit.ps1" doctor
Update from a new complete package. Use -Action Rollback to restore the old CLI.
Old CLI generations and model caches are retained. PATH is not changed.
Stop the old service before starting another CLI generation.

Existing device evidence: Windows 11, x86_64, i9-13900K.
Other hosts, general quality and calibration remain unknown.
This build has no Authenticode signature.
Package hashes check integrity; they do not authenticate the publisher.
'@ | Set-Content -LiteralPath (Join-Path $output 'README-Windows.txt') -Encoding utf8
# The shared collector hashes the same inputs on each platform. It verifies
# every included path against exact HEAD bytes, including ignored/untracked
# source, and keeps verified source exports explicitly dirty.
$originJson=& $MaintainerPython (Join-Path $PSScriptRoot 'check_source_origin.py') --binary $Executable --platform windows --architecture x86_64
if ($LASTEXITCODE -ne 0) {throw 'Maintainer source identity check failed'}
$sourceOrigin="$originJson" | ConvertFrom-Json
if ($sourceOrigin.source_commit -notmatch '^[0-9a-f]{40}$' -or $sourceOrigin.source_dirty -isnot [bool] -or $null -eq $sourceOrigin.source_files -or $null -eq $sourceOrigin.compiled_build) {throw 'Invalid compiled source identity result'}
$sourceFiles=$sourceOrigin.source_files
$commit=$sourceOrigin.source_commit
$dirty=$sourceOrigin.source_dirty
$snapshotHash=$sourceOrigin.source_snapshot_sha256
$binaryHash=(Get-FileHash -LiteralPath (Join-Path $output 'decfit.exe') -Algorithm SHA256).Hash.ToLowerInvariant()
if ($binaryHash -ne $sourceOrigin.binary_sha256) {throw 'Packaged CLI differs from the verified build'}
$identity=[ordered]@{schema_version=1;version=$version;platform='windows';architecture='x86_64';source_commit=$commit;source_dirty=$dirty;source_files=$sourceFiles;compiled_build=$sourceOrigin.compiled_build;binary_sha256=$binaryHash;release_status='unsigned local release candidate'}
if ($null -ne $sourceOrigin.compiler_inputs) {$identity['compiler_inputs']=$sourceOrigin.compiler_inputs}
if ($snapshotHash) {$identity.source_snapshot_sha256=$snapshotHash;$identity.source_identity_scope='verified exported working-tree snapshot; source_commit identifies its base only'}
$identity | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $output 'build-identity.json') -Encoding utf8
$inventoryHash=& $MaintainerPython (Join-Path $PSScriptRoot 'write_security_inventory.py') --identity (Join-Path $output 'build-identity.json') --output (Join-Path $output 'security-inventory.json')
if ($LASTEXITCODE -ne 0 -or "$inventoryHash".Trim() -notmatch '^[0-9a-f]{64}$') {throw 'Maintainer Python 3.11+ must write the source-bound security inventory'}
$identity['security_inventory_sha256']="$inventoryHash".Trim()
$identity | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $output 'build-identity.json') -Encoding utf8
$files=[ordered]@{}
Get-ChildItem -LiteralPath $output -File -Recurse | Sort-Object FullName | ForEach-Object {
    $relative=$_.FullName.Substring($output.Length+1).Replace('\','/')
    $files[$relative]=[ordered]@{size=$_.Length;sha256=(Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant()}
}
[ordered]@{schema_version=1;version=$version;platform='windows';architecture='x86_64';type='release-candidate';files=$files} | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $output 'package-manifest.json') -Encoding utf8
if ($PublisherSignature) {
    $signature=Get-Item -LiteralPath $PublisherSignature -Force
    if ($signature.PSIsContainer -or ($signature.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $signature.Length -le 0 -or $signature.Length -gt 16384) {throw 'A bounded detached publisher signature is required'}
    # The signer must sign the exact inner manifest bytes. This option includes
    # those bytes; the native installer independently verifies their publisher.
    Copy-Item -LiteralPath $signature.FullName -Destination (Join-Path $output 'package-manifest.sig')
}
$zip=Join-Path $OutputDirectory "$name.zip"
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
$epoch=1791244800
if ($env:SOURCE_DATE_EPOCH) {$epoch=[long]$env:SOURCE_DATE_EPOCH}
$time=[DateTimeOffset]::FromUnixTimeSeconds($epoch)
$stream=[IO.File]::Open($zip,[IO.FileMode]::CreateNew)
$archive=[IO.Compression.ZipArchive]::new($stream,[IO.Compression.ZipArchiveMode]::Create,$false)
try {
    Get-ChildItem -LiteralPath $output -File -Recurse | Sort-Object FullName | ForEach-Object {
        $relative=$_.FullName.Substring($output.Length+1).Replace('\','/')
        $entry=$archive.CreateEntry("$name/$relative",[IO.Compression.CompressionLevel]::Optimal)
        $entry.LastWriteTime=$time
        $target=$entry.Open();$sourceStream=[IO.File]::OpenRead($_.FullName)
        try {$sourceStream.CopyTo($target)} finally {$sourceStream.Dispose();$target.Dispose()}
    }
} finally {$archive.Dispose();$stream.Dispose()}
$sha=(Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
$manifest=[ordered]@{schema_version=1;version=$version;platform='windows';architecture='x86_64';source_commit=$commit;source_dirty=$dirty;release_status='unsigned local release candidate';archive="$name.zip";bundle=$name;size=(Get-Item -LiteralPath $zip).Length;sha256=$sha;binary_sha256=$binaryHash;build_identity_sha256=(Get-FileHash -LiteralPath (Join-Path $output 'build-identity.json') -Algorithm SHA256).Hash.ToLowerInvariant();checksums_sha256=(Get-FileHash -LiteralPath (Join-Path $output 'package-manifest.json') -Algorithm SHA256).Hash.ToLowerInvariant()}
$manifest['security_inventory_sha256']=$identity.security_inventory_sha256
if ($PublisherSignature) {$manifest['publisher_manifest_signature_sha256']=(Get-FileHash -LiteralPath (Join-Path $output 'package-manifest.sig') -Algorithm SHA256).Hash.ToLowerInvariant()}
if ($snapshotHash) {$manifest.source_snapshot_sha256=$snapshotHash;$manifest.source_identity_scope=$identity.source_identity_scope}
$manifest | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath (Join-Path $OutputDirectory 'package-manifest.json') -Encoding utf8
"$sha  $name.zip" | Set-Content -LiteralPath "$zip.sha256" -Encoding ascii
Write-Output $output
Write-Output $zip
