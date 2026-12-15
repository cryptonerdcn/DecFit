param(
    [ValidateSet('Install','Rollback','Status','Resolve')][string]$Action='Install',
    [string]$PackageDirectory=$PSScriptRoot,
    [string]$InstallRoot=(Join-Path $env:LOCALAPPDATA 'DecFit\cli'),
    [switch]$RequireSigned,
    [string]$PublisherThumbprint,
    [string]$TrustedPublisherKey,
    [string]$TrustedPublisherKeySha256
)
# Works with the Windows PowerShell 5.1 included with Windows.
$ErrorActionPreference='Stop'
Set-StrictMode -Version 2

function Assert-PlainPath([string]$Path) {
    $cursor=[IO.Path]::GetFullPath($Path)
    while ($cursor) {
        $item=Get-Item -LiteralPath $cursor -Force -ErrorAction SilentlyContinue
        if ($null -ne $item) {
            if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {throw "Path alias is not allowed: $cursor"}
        }
        $parent=Split-Path -Parent $cursor
        if ($parent -eq $cursor) {break}
        $cursor=$parent
    }
}
function Get-PlainFiles([string]$Directory) {
    $pending=New-Object 'System.Collections.Generic.Stack[string]'
    $pending.Push($Directory)
    while ($pending.Count) {
        foreach ($item in Get-ChildItem -LiteralPath $pending.Pop() -Force) {
            if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {throw "Package has a path alias: $($item.FullName)"}
            if ($item.PSIsContainer) {$pending.Push($item.FullName)} else {$item}
        }
    }
}
function Read-BoundedBytes([string]$Path,[int]$Maximum) {
    Assert-PlainPath $Path
    $stream=[IO.File]::Open($Path,[IO.FileMode]::Open,[IO.FileAccess]::Read,[IO.FileShare]::Read)
    try {
        if ($stream.Length -gt $Maximum) {throw 'Trust input exceeds its size limit'}
        $memory=[IO.MemoryStream]::new()
        try {
            $buffer=New-Object byte[] 65536
            while (($count=$stream.Read($buffer,0,$buffer.Length)) -gt 0) {
                if ($memory.Length+$count -gt $Maximum) {throw 'Trust input grew beyond its size limit'}
                $memory.Write($buffer,0,$count)
            }
            return ,$memory.ToArray()
        } finally {$memory.Dispose()}
    } finally {$stream.Dispose()}
}
function Get-ByteHash([byte[]]$Bytes) {
    $hash=[Security.Cryptography.SHA256]::Create()
    try {return ([BitConverter]::ToString($hash.ComputeHash($Bytes))).Replace('-','').ToLowerInvariant()} finally {$hash.Dispose()}
}
function Read-JsonBytes([byte[]]$Bytes) {
    $encoding=[Text.UTF8Encoding]::new($false,$true)
    return ($encoding.GetString($Bytes).TrimStart([char]0xfeff) | ConvertFrom-Json)
}
function Has-Field($Value,[string]$Name) {return $null -ne $Value -and $Value.PSObject.Properties.Name -contains $Name}
function Set-Field($Value,[string]$Name,$Contents) {
    if (Has-Field $Value $Name) {$Value.$Name=$Contents} else {$Value | Add-Member -NotePropertyName $Name -NotePropertyValue $Contents}
}
function Open-PublisherKey([byte[]]$Bytes) {
    $key=Read-JsonBytes $Bytes
    if ($key.schema_version -ne 1 -or $key.algorithm -cne 'rsa-pkcs1-sha256') {throw 'Unsupported publisher key format'}
    $parameters=[Security.Cryptography.RSAParameters]::new()
    $parameters.Modulus=[Convert]::FromBase64String($key.modulus)
    $parameters.Exponent=[Convert]::FromBase64String($key.exponent)
    if ($parameters.Modulus.Length -lt 256 -or $parameters.Modulus.Length -gt 1024 -or $key.exponent -cne 'AQAB') {throw 'Publisher RSA key must have 2048-8192 bits and exponent 65537'}
    $rsa=[Security.Cryptography.RSACryptoServiceProvider]::new()
    $rsa.PersistKeyInCsp=$false
    try {$rsa.ImportParameters($parameters);return $rsa} catch {$rsa.Dispose();throw}
}
function Resolve-TrustPolicy($State) {
    $policy=$null
    if (Has-Field $State 'trust_policy') {$policy=$State.trust_policy}
    if ($null -ne $policy -and $policy.mode -cne 'local-consistency-only') {
        if ($policy.schema_version -ne 1 -or $policy.mode -cne 'publisher-rsa-sha256' -or $policy.key_sha256 -cnotmatch '^[0-9a-f]{64}$') {throw 'Stored publisher policy is invalid'}
        $key=[Convert]::FromBase64String($policy.key_base64)
        if ($key.Length -gt 65536 -or (Get-ByteHash $key) -cne $policy.key_sha256) {throw 'Stored publisher trust root changed'}
        $rsa=Open-PublisherKey $key; $rsa.Dispose()
    }
    $requested=([bool]$RequireSigned -or [bool]$TrustedPublisherKey -or [bool]$TrustedPublisherKeySha256 -or [bool]$PublisherThumbprint)
    if ($TrustedPublisherKey -or $TrustedPublisherKeySha256) {
        if (-not $TrustedPublisherKey -or $TrustedPublisherKeySha256 -cnotmatch '^[0-9a-f]{64}$') {throw 'Provide the independent publisher key and its SHA-256 fingerprint together'}
        $key=Read-BoundedBytes ([IO.Path]::GetFullPath($TrustedPublisherKey)) 65536
        if ((Get-ByteHash $key) -cne $TrustedPublisherKeySha256) {throw 'Publisher key differs from the independent fingerprint'}
        $rsa=Open-PublisherKey $key; $rsa.Dispose()
        if ($null -ne $policy -and $policy.mode -ceq 'publisher-rsa-sha256' -and $policy.key_sha256 -cne $TrustedPublisherKeySha256) {throw 'An existing publisher store cannot change its trust root'}
        if ($null -eq $policy -or $policy.mode -cne 'publisher-rsa-sha256') {
            $policy=[pscustomobject]@{schema_version=1;mode='publisher-rsa-sha256';key_sha256=$TrustedPublisherKeySha256;key_base64=[Convert]::ToBase64String($key);authenticode_thumbprint=$null}
        }
    }
    if ($requested -and ($null -eq $policy -or $policy.mode -cne 'publisher-rsa-sha256')) {throw 'Full signed-package verification requires an independent publisher key and SHA-256 fingerprint'}
    if ($PublisherThumbprint) {
        if ($PublisherThumbprint -notmatch '^[a-fA-F0-9]{40}$') {throw 'Invalid additional Authenticode publisher thumbprint'}
        if ($policy.authenticode_thumbprint -and $policy.authenticode_thumbprint -ine $PublisherThumbprint) {throw 'An existing store cannot replace its Authenticode publisher'}
        $policy.authenticode_thumbprint=$PublisherThumbprint.ToLowerInvariant()
    }
    if ($null -eq $policy) {$policy=[pscustomobject]@{schema_version=1;mode='local-consistency-only'}}
    return $policy
}
function Assert-ManifestPublisher([byte[]]$ManifestBytes,[byte[]]$SignatureBytes,$Policy) {
    if ($Policy.mode -ceq 'local-consistency-only') {return}
    if ($Policy.mode -cne 'publisher-rsa-sha256' -or $null -eq $SignatureBytes -or $SignatureBytes.Length -eq 0) {throw 'Publisher-authenticated package manifest signature is required'}
    $key=[Convert]::FromBase64String($Policy.key_base64)
    if ((Get-ByteHash $key) -cne $Policy.key_sha256) {throw 'Publisher trust root differs'}
    $rsa=Open-PublisherKey $key
    try {
        if (-not $rsa.VerifyData($ManifestBytes,'SHA256',$SignatureBytes)) {throw 'Complete package manifest publisher signature is invalid'}
    } finally {$rsa.Dispose()}
}
function Set-PrivateStore([string]$Path) {
    $sid=[Security.Principal.WindowsIdentity]::GetCurrent().User
    $acl=[Security.AccessControl.DirectorySecurity]::new()
    $acl.SetOwner($sid); $acl.SetAccessRuleProtection($true,$false)
    foreach ($principal in @($sid,[Security.Principal.SecurityIdentifier]::new('S-1-5-18'),[Security.Principal.SecurityIdentifier]::new('S-1-5-32-544'))) {
        $rule=[Security.AccessControl.FileSystemAccessRule]::new($principal,[Security.AccessControl.FileSystemRights]::FullControl,([Security.AccessControl.InheritanceFlags]::ContainerInherit -bor [Security.AccessControl.InheritanceFlags]::ObjectInherit),[Security.AccessControl.PropagationFlags]::None,[Security.AccessControl.AccessControlType]::Allow)
        $acl.AddAccessRule($rule)
    }
    if (Test-Path -LiteralPath $Path) {
        Assert-StoreAcl $Path
        Set-Acl -LiteralPath $Path -AclObject $acl
    } else {
        # Apply the protected DACL at creation, before any policy is written.
        [IO.Directory]::CreateDirectory($Path,$acl) | Out-Null
    }
    Assert-StoreAcl $Path
}
function Assert-StoreAcl([string]$Path) {
    $acl=Get-Acl -LiteralPath $Path
    $sid=[Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    $allowed=@($sid,'S-1-5-18','S-1-5-32-544')
    if ($allowed -notcontains $acl.GetOwner([Security.Principal.SecurityIdentifier]).Value) {throw 'CLI store owner is not trusted'}
    $rules=$acl.GetAccessRules($true,$true,[Security.Principal.SecurityIdentifier])
    if ($rules.Count -eq 0) {throw 'CLI store has no usable Windows access restrictions'}
    $writes=[int][Security.AccessControl.FileSystemRights]::Write -bor [int][Security.AccessControl.FileSystemRights]::Delete -bor [int][Security.AccessControl.FileSystemRights]::DeleteSubdirectoriesAndFiles -bor [int][Security.AccessControl.FileSystemRights]::ChangePermissions -bor [int][Security.AccessControl.FileSystemRights]::TakeOwnership -bor 0x10000000 -bor 0x40000000
    foreach ($rule in $rules) {
        if ($rule.AccessControlType -eq 'Allow' -and ($rule.FileSystemRights -band $writes) -ne 0 -and $allowed -notcontains $rule.IdentityReference.Value) {throw 'CLI store permits another principal to change its policy or manager'}
    }
}
function Assert-StoreAncestors([string]$Path) {
    $sid=[Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    $trusted=@($sid,'S-1-5-18','S-1-5-32-544','S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464')
    # CreateDirectories is FILE_APPEND_DATA for a directory. It does not grant
    # the right to replace an existing child, unlike DeleteChild/Delete/DAC.
    $unsafe=[int][Security.AccessControl.FileSystemRights]::WriteData -bor [int][Security.AccessControl.FileSystemRights]::WriteAttributes -bor [int][Security.AccessControl.FileSystemRights]::DeleteSubdirectoriesAndFiles -bor [int][Security.AccessControl.FileSystemRights]::Delete -bor [int][Security.AccessControl.FileSystemRights]::ChangePermissions -bor [int][Security.AccessControl.FileSystemRights]::TakeOwnership -bor 0x10000000 -bor 0x40000000
    $cursor=Split-Path -Parent $Path
    while ($cursor) {
        $item=Get-Item -LiteralPath $cursor -Force -ErrorAction SilentlyContinue
        if ($null -ne $item) {
            if (-not $item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {throw 'CLI store ancestor is not a plain directory'}
            $acl=Get-Acl -LiteralPath $cursor
            if ($trusted -notcontains $acl.GetOwner([Security.Principal.SecurityIdentifier]).Value) {throw 'CLI store ancestor owner is not trusted'}
            $rules=$acl.GetAccessRules($true,$true,[Security.Principal.SecurityIdentifier])
            if ($rules.Count -eq 0) {throw 'CLI store ancestor has no Windows access restrictions'}
            foreach ($rule in $rules) {
                if (($rule.PropagationFlags -band [Security.AccessControl.PropagationFlags]::InheritOnly) -ne 0 -or $rule.AccessControlType -ne 'Allow') {continue}
                if (($rule.FileSystemRights -band $unsafe) -ne 0 -and $trusted -notcontains $rule.IdentityReference.Value) {throw 'CLI store ancestor permits another principal to replace the store'}
            }
        }
        $parent=Split-Path -Parent $cursor
        if ($parent -eq $cursor) {break}
        $cursor=$parent
    }
}
function Write-AtomicBytes([string]$Path,[byte[]]$Bytes) {
    Assert-PlainPath $Path
    $temporary=Join-Path (Split-Path -Parent $Path) ('.write-'+[Guid]::NewGuid().ToString('N')+'.tmp')
    $stream=[IO.File]::Open($temporary,[IO.FileMode]::CreateNew,[IO.FileAccess]::Write,[IO.FileShare]::None)
    try {$stream.Write($Bytes,0,$Bytes.Length);$stream.Flush($true)} finally {$stream.Dispose()}
    $backup=Join-Path (Split-Path -Parent $Path) ('.backup-'+[Guid]::NewGuid().ToString('N')+'.tmp')
    try {
        if (Test-Path -LiteralPath $Path) {[IO.File]::Replace($temporary,$Path,$backup)} else {[IO.File]::Move($temporary,$Path)}
    } finally {
        if (Test-Path -LiteralPath $temporary) {Remove-Item -LiteralPath $temporary -Force}
        if (Test-Path -LiteralPath $backup) {Remove-Item -LiteralPath $backup -Force}
    }
}
function Copy-VerifiedPackage([string]$Source,[string]$Destination,$Admission) {
    foreach ($entry in $Admission.Manifest.files.PSObject.Properties) {
        $path=Join-Path $Source $entry.Name.Replace('/','\')
        Assert-PlainPath $path
        $target=Join-Path $Destination $entry.Name.Replace('/','\')
        New-Item -ItemType Directory -Path (Split-Path -Parent $target) -Force | Out-Null
        $sourceStream=[IO.File]::Open($path,[IO.FileMode]::Open,[IO.FileAccess]::Read,[IO.FileShare]::Read)
        try {
            if ($sourceStream.Length -ne $entry.Value.size) {throw 'Candidate file size changed after admission'}
            $destinationStream=[IO.File]::Open($target,[IO.FileMode]::CreateNew,[IO.FileAccess]::Write,[IO.FileShare]::None)
            try {$sourceStream.CopyTo($destinationStream);$destinationStream.Flush($true)} finally {$destinationStream.Dispose()}
        } finally {$sourceStream.Dispose()}
        if ((Get-Item -LiteralPath $target).Length -ne $entry.Value.size -or (Get-FileHash -LiteralPath $target -Algorithm SHA256).Hash.ToLowerInvariant() -cne $entry.Value.sha256) {throw 'Copied package file differs from the admitted manifest'}
    }
    [IO.File]::WriteAllBytes((Join-Path $Destination 'package-manifest.json'),$Admission.ManifestBytes)
    if ($null -ne $Admission.SignatureBytes) {[IO.File]::WriteAllBytes((Join-Path $Destination 'package-manifest.sig'),$Admission.SignatureBytes)}
}

function Assert-Package([string]$Directory,$Policy) {
    Assert-PlainPath $Directory
    $manifestPath=Join-Path $Directory 'package-manifest.json'
    if (-not (Test-Path -LiteralPath $manifestPath -PathType Leaf)) {throw 'Full package manifest is required'}
    Assert-PlainPath $manifestPath
    $manifestBytes=Read-BoundedBytes $manifestPath 1048576
    $signatureBytes=$null
    $signaturePath=Join-Path $Directory 'package-manifest.sig'
    if (Test-Path -LiteralPath $signaturePath) {$signatureBytes=Read-BoundedBytes $signaturePath 16384}
    Assert-ManifestPublisher $manifestBytes $signatureBytes $Policy
    $manifest=Read-JsonBytes $manifestBytes
    if ($manifest.schema_version -ne 1 -or $manifest.platform -cne 'windows' -or $manifest.architecture -cne 'x86_64') {throw 'Package must be Windows x86_64'}
    $expected=New-Object 'System.Collections.Generic.HashSet[string]' ([StringComparer]::OrdinalIgnoreCase)
    foreach ($entry in $manifest.files.PSObject.Properties) {
        $name=$entry.Name
        if ($name -notmatch '^[a-zA-Z0-9_.-]+(/[a-zA-Z0-9_.-]+)*$' -or $name -in @('package-manifest.json','package-manifest.sig')) {throw 'Invalid package path'}
        foreach ($part in $name.Split('/')) {
            if ($part -in @('.','..') -or $part.EndsWith('.') -or $part -match '^(?i:con|prn|aux|nul|com[1-9]|lpt[1-9])(\.|$)') {throw 'Invalid Windows package path'}
        }
        if (-not $expected.Add($name)) {throw 'Duplicate package path'}
        if ($entry.Value.sha256 -cnotmatch '^[0-9a-f]{64}$' -or $entry.Value.size -is [bool] -or $entry.Value.size -lt 0) {throw 'Invalid package file identity'}
        $path=Join-Path $Directory $name.Replace('/','\')
        Assert-PlainPath $path
        $file=Get-Item -LiteralPath $path -Force
        if ($file.PSIsContainer -or $entry.Value.size -ne $file.Length -or $entry.Value.sha256 -cne (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()) {throw "Package integrity failed: $name"}
    }
    if (-not $expected.Contains('decfit.exe') -or -not $expected.Contains('install_windows.ps1')) {throw 'CLI and installer must be included in the full package'}
    $required=@('vcruntime-manifest.json','THIRD_PARTY_NOTICES.md','concrt140.dll','msvcp140.dll','msvcp140_1.dll','msvcp140_2.dll','vcruntime140.dll','vcruntime140_1.dll','vcomp140.dll')
    foreach ($name in $required) {
        if (-not $expected.Contains($name)) {throw "Complete native package is required: $name"}
        if ($name.EndsWith('.dll') -and -not $expected.Contains('runtime-windows/'+$name)) {throw "Bundled native runtime is required: $name"}
    }
    $actual=@(Get-PlainFiles $Directory)
    $sidecars=1
    if ($null -ne $signatureBytes) {$sidecars++}
    if ($actual.Count -ne $expected.Count+$sidecars) {throw 'Package has missing or extra files'}
    $prefix=$Directory.TrimEnd('\')+'\'
    foreach ($file in $actual) {
        $name=$file.FullName.Substring($prefix.Length).Replace('\','/')
        if ($name -notin @('package-manifest.json','package-manifest.sig') -and -not $expected.Contains($name)) {throw 'Package has an extra file'}
    }
    if ($Policy.mode -ceq 'publisher-rsa-sha256' -and $Policy.authenticode_thumbprint) {
        $signature=Get-AuthenticodeSignature -LiteralPath (Join-Path $Directory 'decfit.exe')
        if ($signature.Status -ne 'Valid' -or $null -eq $signature.SignerCertificate -or $signature.SignerCertificate.Thumbprint -ine $Policy.authenticode_thumbprint) {throw 'CLI does not satisfy the additional Authenticode publisher policy'}
    }
    return [pscustomobject]@{Manifest=$manifest;ManifestBytes=$manifestBytes;SignatureBytes=$signatureBytes}

}
function Read-State {
    $value=Read-JsonBytes (Read-BoundedBytes $statePath 1048576)
    if ($value.owner -ne 'DecFit CLI store' -or $value.format -ne 1) {throw 'Directory is not a DecFit CLI store'}
    foreach ($id in @($value.active,$value.previous)) {
        if ($null -ne $id -and $id -notmatch '^[a-f0-9]{32}$') {throw 'Invalid CLI generation'}
    }
    foreach ($hash in @($value.active_manifest,$value.previous_manifest)) {
        if ($null -ne $hash -and $hash -notmatch '^[a-f0-9]{64}$') {throw 'Invalid package manifest identity'}
    }
    return $value
}
function Write-State($Value) {
    $temporary=Join-Path $InstallRoot ('.state-'+[Guid]::NewGuid().ToString('N')+'.tmp')
    $json=$Value | ConvertTo-Json -Depth 5
    [IO.File]::WriteAllText($temporary,$json,(New-Object Text.UTF8Encoding($false)))
    if (Test-Path -LiteralPath $statePath) {
        $backup=Join-Path $InstallRoot ('.state-backup-'+[Guid]::NewGuid().ToString('N')+'.json')
        [IO.File]::Replace($temporary,$statePath,$backup)
        try {Remove-Item -LiteralPath $backup -ErrorAction Stop} catch {
            # State is already committed. Keep the active generation if backup cleanup fails.
        }
    } else {[IO.File]::Move($temporary,$statePath)}
}
function Assert-Generation([string]$Id,[string]$Hash) {
    $directory=Join-Path $generations $Id
    Assert-PlainPath $directory
    $manifest=Join-Path $directory 'package-manifest.json'
    Assert-PlainPath $manifest
    $admitted=Assert-Package $directory -Policy $script:TrustPolicy
    if ((Get-ByteHash $admitted.ManifestBytes) -cne $Hash) {throw 'Stored package manifest changed'}
    return $directory
}

$InstallRoot=[IO.Path]::GetFullPath($InstallRoot).TrimEnd('\')
$PackageDirectory=[IO.Path]::GetFullPath($PackageDirectory).TrimEnd('\')
if ($InstallRoot -eq [IO.Path]::GetPathRoot($InstallRoot).TrimEnd('\')) {throw 'Use a dedicated CLI directory, not a volume root'}
Assert-PlainPath $InstallRoot
Assert-StoreAncestors $InstallRoot
$statePath=Join-Path $InstallRoot '.decfit-cli-store.json'
if (-not (Test-Path -LiteralPath $statePath)) {
    if ($Action -ne 'Install') {throw 'CLI store is not installed'}
    if ((Test-Path -LiteralPath $InstallRoot) -and @(Get-ChildItem -LiteralPath $InstallRoot -Force).Count) {throw 'Refusing to take over a nonempty directory'}
    Set-PrivateStore $InstallRoot
}
Assert-StoreAncestors $InstallRoot
Assert-StoreAcl $InstallRoot
Assert-PlainPath $statePath
$lockPath=Join-Path $InstallRoot '.decfit-install.lock'
Assert-PlainPath $lockPath
$lock=[IO.File]::Open($lockPath,[IO.FileMode]::OpenOrCreate,[IO.FileAccess]::ReadWrite,[IO.FileShare]::None)
try {
    if (-not (Test-Path -LiteralPath $statePath)) {Write-State @{owner='DecFit CLI store';format=1;active=$null;previous=$null;active_manifest=$null;previous_manifest=$null}}
    $state=Read-State
    $script:TrustPolicy=Resolve-TrustPolicy $state
    $generations=Join-Path $InstallRoot 'generations'
    Assert-PlainPath $generations
    if ($Action -eq 'Install') {
        # Authenticate exact manifest bytes before interpreting or copying payload.
        $admission=Assert-Package $PackageDirectory -Policy $script:TrustPolicy
        $trustedManagerBytes=Read-BoundedBytes $PSCommandPath 1048576
        $id=[Guid]::NewGuid().ToString('N')
        $destination=Join-Path $generations $id
        if (Test-Path -LiteralPath $destination) {throw 'CLI generation destination already exists'}
        New-Item -ItemType Directory -Path $destination -Force | Out-Null
        try {
            Copy-VerifiedPackage $PackageDirectory $destination $admission
            $copied=Assert-Package $destination -Policy $script:TrustPolicy
            if ((Get-ByteHash $copied.ManifestBytes) -cne (Get-ByteHash $admission.ManifestBytes)) {throw 'Copied manifest differs from the authenticated snapshot'}
            $manager=Join-Path $InstallRoot 'trusted-manager.ps1'
            $launcher=Join-Path $InstallRoot 'decfit.ps1'
            $launcherText=@'
$ErrorActionPreference='Stop'
$state=Get-Content -LiteralPath (Join-Path $PSScriptRoot '.decfit-cli-store.json') -Raw | ConvertFrom-Json
if ($state.owner -ne 'DecFit CLI store' -or $state.format -ne 1 -or $state.active -notmatch '^[a-f0-9]{32}$' -or $state.manager_sha256 -notmatch '^[a-f0-9]{64}$') {throw 'Invalid CLI store'}
$manager=Join-Path $PSScriptRoot 'trusted-manager.ps1'
$item=Get-Item -LiteralPath $manager -Force
if (($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or (Get-FileHash -LiteralPath $manager -Algorithm SHA256).Hash.ToLowerInvariant() -cne $state.manager_sha256) {throw 'Trusted store manager changed'}
# Candidate generation scripts are data. The trusted store manager validates
# the complete active payload and persisted publisher policy before execution.
$exe=& $manager -Action Resolve -InstallRoot $PSScriptRoot
& $exe @args
exit $LASTEXITCODE
'@
            $priorManager=$null;$priorLauncher=$null
            if (Test-Path -LiteralPath $manager) {$priorManager=Read-BoundedBytes $manager 1048576}
            if (Test-Path -LiteralPath $launcher) {$priorLauncher=Read-BoundedBytes $launcher 1048576}
            try {
                Write-AtomicBytes $manager $trustedManagerBytes
                Write-AtomicBytes $launcher ([Text.UTF8Encoding]::new($false).GetBytes($launcherText))
                $state.previous=$state.active; $state.previous_manifest=$state.active_manifest
                $state.active=$id; $state.active_manifest=Get-ByteHash $admission.ManifestBytes
                Set-Field $state 'manager_sha256' (Get-ByteHash $trustedManagerBytes)
                Set-Field $state 'trust_policy' $script:TrustPolicy
                Write-State $state
            } catch {
                if ($null -ne $priorManager) {Write-AtomicBytes $manager $priorManager}
                if ($null -ne $priorLauncher) {Write-AtomicBytes $launcher $priorLauncher}
                throw
            }
        } catch {
            if (Test-Path -LiteralPath $destination) {Remove-Item -LiteralPath $destination -Recurse -Force}
            throw
        }
    } elseif ($Action -eq 'Rollback') {
        if ($null -eq $state.previous) {throw 'No previous CLI generation exists'}
        Assert-Generation $state.previous $state.previous_manifest | Out-Null
        $old=$state.active; $oldManifest=$state.active_manifest
        $state.active=$state.previous; $state.active_manifest=$state.previous_manifest
        $state.previous=$old; $state.previous_manifest=$oldManifest
        Write-State $state
    } elseif ($Action -eq 'Resolve') {
        if ($null -eq $state.active) {throw 'No active CLI generation'}
        $directory=Assert-Generation $state.active $state.active_manifest
        return (Join-Path $directory 'decfit.exe')
    } elseif ($null -ne $state.active) {
        Assert-Generation $state.active $state.active_manifest | Out-Null
    }
    return $state
} finally {$lock.Dispose()}
