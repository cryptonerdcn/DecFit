[CmdletBinding()]
param(
    [string]$Archive,
    [string]$InstallRoot,
    [switch]$Replace,
    [switch]$RequireSigned,
    [string]$PublisherThumbprint,
    [string]$TrustedPublisherKey,
    [string]$TrustedPublisherKeySha256
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 2
$version = '@DECFIT_VERSION@'
$archiveUrl = '@DECFIT_WINDOWS_URL@'
$archiveHash = '@DECFIT_WINDOWS_SHA256@'
$manifestHash = '@DECFIT_WINDOWS_MANIFEST_SHA256@'
$bundle = "decfit-$version-windows-x86_64"

$architecture = $env:PROCESSOR_ARCHITEW6432
if (-not $architecture) { $architecture = $env:PROCESSOR_ARCHITECTURE }
if ([Environment]::OSVersion.Platform -ne 'Win32NT' -or $architecture -ne 'AMD64') {
    throw 'This DecFit package requires Windows x86-64.'
}
if ($PSVersionTable['PSEdition'] -ne 'Desktop' -or $PSVersionTable.PSVersion -lt [version]'5.1') {
    throw 'Use Windows PowerShell 5.1 (powershell.exe) to install this package.'
}
# An x64 process on Arm can see the emulated architecture in its environment.
$nativeArchitecture = Get-CimInstance -ClassName Win32_Processor -Property Architecture |
    Select-Object -First 1 -ExpandProperty Architecture
if ($nativeArchitecture -ne 9) { throw 'This DecFit package requires native Windows x86-64.' }
if ($version -cnotmatch '^\d+\.\d+\.\d+(?:[-+][a-zA-Z0-9.+-]+)?$' -or
    $archiveHash -cnotmatch '^[0-9a-f]{64}$' -or $manifestHash -cnotmatch '^[0-9a-f]{64}$') {
    throw 'The DecFit release installer has not been generated with valid release pins.'
}

function Save-HttpsArchive([uri]$Uri, [string]$Destination) {
    Add-Type -AssemblyName System.Net.Http
    $handler = [Net.Http.HttpClientHandler]::new()
    $handler.AllowAutoRedirect = $false
    $client = [Net.Http.HttpClient]::new($handler)
    $protocols = [Net.ServicePointManager]::SecurityProtocol
    try {
        [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
        for ($hop = 0; $hop -lt 10; $hop++) {
            if (-not $Uri.IsAbsoluteUri -or $Uri.Scheme -cne 'https' -or $Uri.UserInfo) {
                throw 'The DecFit package URL and all redirects must use HTTPS without embedded credentials.'
            }
            $response = $client.GetAsync($Uri, [Net.Http.HttpCompletionOption]::ResponseHeadersRead).GetAwaiter().GetResult()
            try {
                if ([int]$response.StatusCode -in @(301, 302, 303, 307, 308) -and $response.Headers.Location) {
                    $Uri = [uri]::new($Uri, $response.Headers.Location)
                    continue
                }
                $response.EnsureSuccessStatusCode() | Out-Null
                $file = [IO.File]::Open($Destination, [IO.FileMode]::CreateNew)
                try { [void]$response.Content.CopyToAsync($file).GetAwaiter().GetResult() } finally { $file.Dispose() }
                return
            } finally { $response.Dispose() }
        }
        throw 'The DecFit package URL has too many redirects.'
    } finally {
        $client.Dispose()
        [Net.ServicePointManager]::SecurityProtocol = $protocols
    }
}

function Save-GitHubArchive([string]$Endpoint, [string]$Destination) {
    $gh = Get-Command gh.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if (-not $gh) { throw 'The private draft requires GitHub CLI with release access. Use -Archive for a local ZIP.' }
    $start = [Diagnostics.ProcessStartInfo]::new($gh.Source)
    $start.Arguments = "api --hostname github.com --header `"Accept: application/octet-stream`" $Endpoint"
    $start.UseShellExecute = $false
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $start.EnvironmentVariables['GH_PROMPT_DISABLED'] = '1'
    $process = [Diagnostics.Process]::Start($start)
    try {
        # Windows PowerShell 5.1 redirection converts native stdout to text.
        $errorRead = $process.StandardError.ReadToEndAsync()
        $file = [IO.File]::Open($Destination, [IO.FileMode]::CreateNew)
        try { $process.StandardOutput.BaseStream.CopyTo($file) } finally { $file.Dispose() }
        $process.WaitForExit()
        [void]$errorRead.GetAwaiter().GetResult()
        if ($process.ExitCode -ne 0) { throw 'The GitHub CLI could not download the private package. Check release access or use -Archive.' }
    } finally { $process.Dispose() }
}

function Get-AbsoluteFilePath([string]$Path) {
    return [IO.Path]::GetFullPath($ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Path))
}

function New-PrivateStaging([string]$Path) {
    $acl = [Security.AccessControl.DirectorySecurity]::new()
    $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User
    $acl.SetOwner($sid)
    $acl.SetAccessRuleProtection($true, $false)
    foreach ($principal in @($sid, [Security.Principal.SecurityIdentifier]::new('S-1-5-18'),
            [Security.Principal.SecurityIdentifier]::new('S-1-5-32-544'))) {
        $rule = [Security.AccessControl.FileSystemAccessRule]::new($principal, 'FullControl',
            'ContainerInherit, ObjectInherit', 'None', 'Allow')
        $acl.AddAccessRule($rule)
    }
    [void][IO.Directory]::CreateDirectory($Path, $acl)
}

function Assert-CliRuns([string]$Path) {
    $result = & $Path --version
    if ($LASTEXITCODE -ne 0 -or ($result -join "`n").Trim() -cne "decfit $version") {
        throw "The DecFit $version CLI did not pass the Windows startup check."
    }
}

function Test-InstalledEntrypoints([string]$ManagerPath, [string]$ManagerHash, $State) {
    $liveManager = Get-Item -LiteralPath (Join-Path $InstallRoot 'trusted-manager.ps1') -ErrorAction SilentlyContinue
    $liveLauncher = Get-Item -LiteralPath (Join-Path $InstallRoot 'decfit.ps1') -ErrorAction SilentlyContinue
    foreach ($file in @($liveManager, $liveLauncher)) {
        if (-not $file -or $file.PSIsContainer -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)) { return $false }
    }
    if ($State.manager_sha256 -cne $ManagerHash -or
        (Get-FileHash -LiteralPath $liveManager.FullName -Algorithm SHA256).Hash -ine $ManagerHash) { return $false }

    # Compare the generated launcher to the literal in the pinned package manager.
    $ast = [System.Management.Automation.Language.Parser]::ParseFile($ManagerPath, [ref]$null, [ref]$null)
    $assignment = $ast.Find({ param($node)
        $node -is [System.Management.Automation.Language.AssignmentStatementAst] -and
            $node.Left -is [System.Management.Automation.Language.VariableExpressionAst] -and
            $node.Left.VariablePath.UserPath -ceq 'launcherText'
    }, $true)
    return $null -ne $assignment -and $assignment.Right.Expression.Value -ceq [IO.File]::ReadAllText($liveLauncher.FullName)
}

function Read-PinnedManifest([string]$Path) {
    if ((Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash -ine $manifestHash) {
        throw 'The Windows package manifest SHA-256 does not match the DecFit release pin.'
    }
    $identity = Get-Content -LiteralPath $Path -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($identity.version -cne $version -or $identity.platform -cne 'windows' -or $identity.architecture -cne 'x86_64') {
        throw 'The package manifest does not identify this DecFit Windows x86-64 release.'
    }
    return $identity
}

function Get-CachedPackage([string]$WorkDirectory) {
    # Treat the store as untrusted until the copies match the release pins.
    try {
        $state = Get-Content -LiteralPath (Join-Path $InstallRoot '.decfit-cli-store.json') -Raw -Encoding UTF8 | ConvertFrom-Json
        if ($state.active_manifest -cne $manifestHash -or $state.active -cnotmatch '^[0-9a-f]{32}$') { return }
        $generation = Join-Path $InstallRoot "generations\$($state.active)"
        $manifestCopy = Join-Path $WorkDirectory 'installed-manifest.json'
        $managerCopy = Join-Path $WorkDirectory 'installed-manager.ps1'
        Copy-Item -LiteralPath (Join-Path $generation 'package-manifest.json') -Destination $manifestCopy
        $identity = Read-PinnedManifest $manifestCopy
        Copy-Item -LiteralPath (Join-Path $generation 'install_windows.ps1') -Destination $managerCopy
        if ((Get-FileHash -LiteralPath $managerCopy -Algorithm SHA256).Hash -ieq $identity.files.'install_windows.ps1'.sha256) {
            return @{ Manager = $managerCopy; Identity = $identity }
        }
    } catch {
        # A missing or changed cached package can only be inspected with a fresh pinned package.
        return
    }
}

function Get-StorePolicy($State) {
    if ($State.PSObject.Properties['trust_policy'] -and $State.trust_policy.mode -ceq 'publisher-rsa-sha256') {
        return $State.trust_policy
    }
}

function Get-StoreStatus([string]$Manager) {
    try { & $Manager -Action Status -InstallRoot $InstallRoot } catch [System.Management.Automation.PSSecurityException] {
        throw
    } catch {
        if (-not $Replace) { throw }
        # Native Install can repair a damaged active generation after it checks the stored policy.
    }
}

function Test-SameRelease([string]$Manager, $Identity, $State, [hashtable]$Options) {
    $policy = Get-StorePolicy $State
    $sameTrust = -not $requestedTrust -or ($policy -and
        (-not $requestedKey -or $TrustedPublisherKeySha256 -ceq $policy.key_sha256) -and
        (-not $PublisherThumbprint -or $PublisherThumbprint -ieq $policy.authenticode_thumbprint))
    if (-not $State.active -or $State.active_manifest -cne $manifestHash -or -not $sameTrust -or
        -not (Test-InstalledEntrypoints $Manager $Identity.files.'install_windows.ps1'.sha256 $State)) { return $false }

    if ($requestedTrust) { $State = & $Manager -Action Status @Options }
    if ($State.active_manifest -cne $manifestHash) { throw 'The DecFit store changed during verification. Run the installer again.' }
    Assert-CliRuns (Join-Path $InstallRoot "generations\$($State.active)\decfit.exe")
    return $true
}

$localData = [Environment]::GetFolderPath('LocalApplicationData')
if (-not $InstallRoot) { $InstallRoot = Join-Path $localData 'DecFit\cli' }
$InstallRoot = (Get-AbsoluteFilePath $InstallRoot).TrimEnd('\')
if ($InstallRoot -eq [IO.Path]::GetPathRoot($InstallRoot + '\').TrimEnd('\')) {
    throw 'Use a dedicated DecFit directory.'
}
$hasStore = Test-Path -LiteralPath $InstallRoot
$statePath = Join-Path $InstallRoot '.decfit-cli-store.json'
if ($hasStore -and -not (Test-Path -LiteralPath $statePath -PathType Leaf)) {
    throw 'The destination already exists and is not a DecFit CLI store. Choose another -InstallRoot.'
}
$options = @{ InstallRoot = $InstallRoot }
foreach ($key in @('RequireSigned', 'PublisherThumbprint', 'TrustedPublisherKey', 'TrustedPublisherKeySha256')) {
    if ($PSBoundParameters.ContainsKey($key)) { $options[$key] = $PSBoundParameters[$key] }
}
if ($TrustedPublisherKey) { $options.TrustedPublisherKey = Get-AbsoluteFilePath $TrustedPublisherKey }
$requestedKey = $TrustedPublisherKey -or $TrustedPublisherKeySha256
$requestedTrust = $RequireSigned -or $requestedKey -or $PublisherThumbprint
$launcher = (Join-Path $InstallRoot 'decfit.ps1').Replace("'", "''")

$operationId = [guid]::NewGuid().ToString('N')
$work = Join-Path $localData "DecFit-install-$operationId"
$pendingStore = $null
try {
    New-PrivateStaging $work
    if ($hasStore -and -not $Archive) {
        $cached = Get-CachedPackage $work
        if ($cached) {
            $current = Get-StoreStatus $cached.Manager
            if ($current -and (Test-SameRelease $cached.Manager $cached.Identity $current $options)) {
                Write-Output "DecFit $version is already installed. Run: & '$launcher'"
                return
            }
        }
    }
    if ($Archive) {
        $zip = Get-AbsoluteFilePath $Archive
    } else {
        if (-not $archiveUrl) { throw 'Use -Archive with the complete Windows x86-64 ZIP for this offline installer.' }
        $zip = Join-Path $work "$bundle.zip"
        if ($archiveUrl -cmatch '^gh://github\.com/(repos/[a-zA-Z0-9_.-]+/[a-zA-Z0-9_.-]+/releases/assets/[0-9]+)$') {
            Save-GitHubArchive $Matches[1] $zip
        } else {
            Save-HttpsArchive $archiveUrl $zip
        }
    }

    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zipLock = [IO.File]::Open($zip, 'Open', 'Read', 'Read')
    try {
        if ((Get-FileHash -InputStream $zipLock -Algorithm SHA256).Hash -ine $archiveHash) {
            throw 'The Windows ZIP SHA-256 does not match the DecFit release pin.'
        }
        [IO.Compression.ZipFile]::ExtractToDirectory($zip, $work)
    } finally { $zipLock.Dispose() }

    $package = Join-Path $work $bundle
    $identity = Read-PinnedManifest (Join-Path $package 'package-manifest.json')
    $manager = Join-Path $package 'install_windows.ps1'
    $options.PackageDirectory = $package
    $trialOptions = $options.Clone()

    if ($hasStore) {
        # The pinned manager checks ownership, ACLs and the complete generation under the store lock.
        $current = Get-StoreStatus $manager
        if ($current -and (Test-SameRelease $manager $identity $current $options)) {
            Write-Output "DecFit $version is already installed. Run: & '$launcher'"
            return
        }
        if (-not $Replace) { throw 'This DecFit store needs an explicit update. Use -Replace or choose another -InstallRoot.' }
    }

    if (-not $hasStore) {
        # Stage beside the target. A same-volume move publishes a complete store, or fails if a target appeared.
        $pendingStore = Join-Path (Split-Path -Parent $InstallRoot) ".decfit-install-$operationId"
        $trialOptions.InstallRoot = $pendingStore
    } else {
        $trialOptions.InstallRoot = Join-Path $work 'candidate'
        New-PrivateStaging $trialOptions.InstallRoot
        # Carry forward the stored publisher policy before testing the new executable.
        # The real Install action checks the current state again under its own lock.
        Copy-Item -LiteralPath $statePath -Destination (Join-Path $trialOptions.InstallRoot '.decfit-cli-store.json')
    }
    $result = & $manager -Action Install @trialOptions
    Assert-CliRuns (Join-Path $trialOptions.InstallRoot "generations\$($result.active)\decfit.exe")
    if (-not $hasStore) {
        [IO.Directory]::Move($pendingStore, $InstallRoot)
        $pendingStore = $null
    } else {
        & $manager -Action Install @options | Out-Null
    }
    Write-Output "Installed DecFit $version. Run: & '$launcher'"
} catch [System.Management.Automation.PSSecurityException] {
    throw 'PowerShell policy blocked the DecFit package installer. Check Get-ExecutionPolicy -List or use the verified ZIP directly.'
} finally {
    foreach ($directory in @($pendingStore, $work)) {
        if ($directory -and (Test-Path -LiteralPath $directory)) {
            Remove-Item -LiteralPath $directory -Recurse -Force -ErrorAction Continue
        }
    }
}
