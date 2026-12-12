<#
.SYNOPSIS
    One-command celestial installer for Forgum.

.DESCRIPTION
    Detects Windows architecture, runs preflight terminal checks (TrueColor, UTF-8),
    detects existing package manager installations (Scoop, WinGet, Chocolatey, Cargo),
    reconciles conflicts interactively, installs forgum to %LOCALAPPDATA%\Forgum,
    ensures PATH integration, and launches the rich Celestial Terminal UI Wizard for interactive
    configuration, shell integration, channel selection, and transparent motivation telemetry consent.

.PARAMETER Version
    Release version to install. Defaults to the version in Cargo.toml at the
    current directory, then to the latest GitHub release.

.PARAMETER Channel
    Release channel stream: 'stable', 'alpha', 'nightly', or 'dev'. Defaults to 'stable'.

.PARAMETER Repo
    owner/name of the GitHub repo. Defaults to HKDevLoops/Forgum.

.PARAMETER Headless
    Perform non-interactive installation without launching the Celestial TUI.

.PARAMETER Telemetry
    In headless mode, 'allow' (yes) or 'decline' (no) motivation telemetry.

.PARAMETER FirstRun
    If set, prints first-run guidance after install.

.EXAMPLE
    ./install.ps1
    ./install.ps1 -Channel alpha
    ./install.ps1 -Channel nightly
    ./install.ps1 -Headless -Telemetry decline
#>
[CmdletBinding()]
param(
    [ValidatePattern('^([vV]?[0-9]+\.[0-9]+\.[0-9]+.*|latest|)$')]
    [string] $Version,
    [ValidateSet('stable', 'alpha', 'nightly', 'dev', '')]
    [string] $Channel = 'stable',
    [ValidatePattern('^[a-zA-Z0-9_.-]+/[a-zA-Z0-9_.-]+$')]
    [string] $Repo = 'HKDevLoops/Forgum',
    [switch] $Headless,
    [ValidateSet('allow', 'decline', '')]
    [string] $Telemetry = '',
    [switch] $FirstRun,
    [Alias('y', 'Yes')]
    [switch] $AssumeYes,
    [switch] $Uninstall,
    [switch] $Purge
)

$ErrorActionPreference = 'Stop'

# --- banner -----------------------------------------------------------------
Write-Host "✦ FORGUM CELESTIAL INSTALLER ✦" -ForegroundColor Magenta
Write-Host "Idempotent, non-destructive installer with conflict reconciliation" -ForegroundColor DarkGray

# --- terminal preflight diagnostics -----------------------------------------
$hasTrueColor = $false
if ($env:WT_SESSION -or ($env:COLORTERM -in @('truecolor', '24bit')) -or ($env:TERM_PROGRAM -in @('vscode', 'warp', 'tabby', 'hyper', 'WezTerm', 'ghostty'))) {
    $hasTrueColor = $true
}

$hasUtf8 = $false
try {
    if ([Console]::OutputEncoding.CodePage -eq 65001 -or $env:WT_SESSION) {
        $hasUtf8 = $true
    }
} catch {
    $hasUtf8 = $true
}

Write-Host ">> Preflight Terminal Diagnostics:" -ForegroundColor Cyan
if ($hasTrueColor) {
    Write-Host "  [✓] 24-bit TrueColor display detected" -ForegroundColor Green
} else {
    Write-Host "  [!] TrueColor not detected (256-color fallback will be used)" -ForegroundColor Yellow
}
if ($hasUtf8) {
    Write-Host "  [✓] UTF-8 encoding active" -ForegroundColor Green
} else {
    Write-Host "  [!] Code page is not UTF-8 (Run 'chcp 65001' or use Windows Terminal for full cosmic art)" -ForegroundColor Yellow
}

# --- ffmpeg optional recording check ----------------------------------------
$hasFfmpeg = [bool](Get-Command ffmpeg -ErrorAction SilentlyContinue)
if ($hasFfmpeg) {
    Write-Host "  [✓] ffmpeg detected (mascot recording and video exports active)" -ForegroundColor Green
} else {
    Write-Host "  [-] ffmpeg not detected (optional)" -ForegroundColor DarkGray
    Write-Host "      Tip: Install via 'winget install Gyan.FFmpeg' or 'scoop install ffmpeg' to record animations." -ForegroundColor DarkGray
}

# --- install location -------------------------------------------------------
$localAppDataDir = if ($env:LOCALAPPDATA) {
    $env:LOCALAPPDATA
} elseif ($env:USERPROFILE) {
    Join-Path $env:USERPROFILE 'AppData\Local'
} else {
    'C:\ProgramData'
}
$installDir = if ($env:FORGUM_INSTALL_DIR) {
    $env:FORGUM_INSTALL_DIR
} else {
    Join-Path $localAppDataDir 'Forgum'
}
if (-not (Test-Path -LiteralPath $installDir)) {
    New-Item -ItemType Directory -LiteralPath $installDir -Force | Out-Null
}
$binPath = Join-Path $installDir 'forgum.exe'

# --- uninstallation routine (soft & purge) ----------------------------------
if ($Uninstall -or $Purge) {
    $mode = if ($Purge) { 'purge' } else { 'soft' }
    Write-Host "━━━ Forgum De-Orbit Uninstaller (PowerShell) ━━━" -ForegroundColor Magenta
    Write-Host "Executing: $mode uninstallation`n" -ForegroundColor Cyan

    # 1. Attempt binary delegation if available
    $binCandidates = @($binPath)
    if (Get-Command forgum -ErrorAction SilentlyContinue) {
        $binCandidates += (Get-Command forgum).Source
    }
    foreach ($cand in $binCandidates) {
        if ($cand -and (Test-Path -LiteralPath $cand)) {
            Write-Host ">> Delegating to Forgum uninstaller: $cand" -ForegroundColor Green
            try {
                & "$cand" uninstall --method $mode --non-interactive
                Write-Host "`n✓ Uninstallation successfully completed via Forgum engine." -ForegroundColor Green
                exit 0
            } catch {
                Write-Host ">> Binary uninstaller returned error, proceeding with PowerShell cleanup..." -ForegroundColor Yellow
            }
        }
    }

    # 2. Standalone PowerShell fallback uninstallation
    Write-Host ">> Performing standalone PowerShell uninstallation..." -ForegroundColor Yellow

    # Excising shell hooks from PowerShell profiles
    $profilesToCheck = @(
        $PROFILE.CurrentUserAllHosts,
        $PROFILE.CurrentUserCurrentHost,
        (Join-Path $HOME 'Documents\PowerShell\Microsoft.PowerShell_profile.ps1'),
        (Join-Path $HOME 'Documents\WindowsPowerShell\Microsoft.PowerShell_profile.ps1'),
        (Join-Path $HOME 'OneDrive\Documents\PowerShell\Microsoft.PowerShell_profile.ps1'),
        (Join-Path $HOME 'OneDrive\Documents\WindowsPowerShell\Microsoft.PowerShell_profile.ps1')
    ) | Where-Object { $_ -and (Test-Path -LiteralPath $_) }

    foreach ($prof in $profilesToCheck) {
        try {
            $content = Get-Content -LiteralPath $prof -Raw -ErrorAction SilentlyContinue
            if ($content -and ($content -match '>>> forgum|forgum')) {
                $cleaned = $content -replace '(?s)# >>> forgum.*?# <<< forgum <<<[\r\n]*', ''
                $cleaned = $cleaned -replace '(?s)rem >>> forgum.*?rem <<< forgum <<<[\r\n]*', ''
                Set-Content -LiteralPath $prof -Value $cleaned -Encoding UTF8 -Force
                Write-Host "  [✓] Cleaned Forgum hooks from $prof" -ForegroundColor Green
            }
        } catch {}
    }

    # Remove completions
    $compDir = Join-Path $HOME '.config\forgum\completions'
    if (Test-Path -LiteralPath $compDir) {
        Remove-Item -LiteralPath $compDir -Recurse -Force -ErrorAction SilentlyContinue
        Write-Host "  [✓] Removed completions directory" -ForegroundColor Green
    }

    # Remove binary
    if (Test-Path -LiteralPath $binPath) {
        Remove-Item -LiteralPath $binPath -Force -ErrorAction SilentlyContinue
        Write-Host "  [✓] Removed binary: $binPath" -ForegroundColor Green
    }

    # Clean User PATH
    try {
        $currPath = [Environment]::GetEnvironmentVariable('PATH', 'User')
        if ($currPath) {
            $parts = $currPath -split ';' | Where-Object { $_ -and $_.TrimEnd('\') -ne $installDir.TrimEnd('\') }
            [Environment]::SetEnvironmentVariable('PATH', ($parts -join ';'), 'User')
            Write-Host "  [✓] Cleaned User PATH" -ForegroundColor Green
        }
    } catch {}

    # If Purge: remove all configuration and data directories
    if ($mode -eq 'purge') {
        Write-Host ">> Purging all configuration, cache, and data directories..." -ForegroundColor Yellow
        # B-01: destructive purge asks first unless -AssumeYes (interactive only;
        # headless callers keep working but stay behind the containment guard below).
        if (-not $AssumeYes -and [Environment]::UserInteractive -and -not [Console]::IsInputRedirected) {
            $confirm = Read-Host "Purge deletes ALL Forgum configuration, data and binaries. Proceed? [y/N]"
            if ($confirm -notmatch '^[Yy]') {
                Write-Host "Purge cancelled; nothing was deleted." -ForegroundColor Yellow
                exit 0
            }
        }
        $cfgDir = Join-Path $HOME '.config\forgum'
        if (Test-Path -LiteralPath $cfgDir) {
            Remove-Item -LiteralPath $cfgDir -Recurse -Force -ErrorAction SilentlyContinue
            Write-Host "  [✓] Purged $cfgDir" -ForegroundColor Green
        }
        # B-01: never recurse into an unvalidated FORGUM_INSTALL_DIR. Mirrors the
        # N-5/P-8 containment in uninstall.ps1 and the Rust purge guard: refuse
        # filesystem roots, reparse points, and home roots; require the path to
        # be explicit or strictly below a known home root.
        if (Test-Path -LiteralPath $installDir) {
            $installResolved = [System.IO.Path]::GetFullPath($installDir)
            $knownRoots = @($env:USERPROFILE, $HOME, $env:LOCALAPPDATA, $env:APPDATA) | Where-Object { $_ }
            $installRoot = [System.IO.Path]::GetPathRoot($installResolved)
            $installTrimmed = $installResolved.TrimEnd('\')
            $installEqualsHome = $false
            foreach ($root0 in $knownRoots) {
                if ([System.IO.Path]::GetFullPath($root0).TrimEnd('\') -eq $installTrimmed) { $installEqualsHome = $true; break }
            }
            $installContained = [bool]$env:FORGUM_INSTALL_DIR -and ($installTrimmed -ne $installRoot.TrimEnd('\')) -and (-not $installEqualsHome)
            if (-not $installContained) {
                foreach ($root0 in $knownRoots) {
                    $rootFull = [System.IO.Path]::GetFullPath($root0).TrimEnd('\') + '\'
                    if (($installResolved + '\').StartsWith($rootFull, [System.StringComparison]::OrdinalIgnoreCase) -and (($installResolved + '\').Length -gt $rootFull.Length)) {
                        $installContained = $true
                        break
                    }
                }
            }
            $item = Get-Item -LiteralPath $installDir -Force
            $isReparse = [bool]($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint)
            $isFsRoot = $installTrimmed -eq $installRoot.TrimEnd('\')
            if (-not $installContained -or $isReparse -or $isFsRoot) {
                Write-Warning "Refusing to purge unsafe path: $installDir (set FORGUM_INSTALL_DIR explicitly or use a path under your home)."
            } else {
                Remove-Item -LiteralPath $installDir -Recurse -Force -ErrorAction SilentlyContinue
                Write-Host "  [✓] Purged $installDir" -ForegroundColor Green
            }
        }
        $tempForgum = Join-Path $env:TEMP 'Forgum'
        if (Test-Path -LiteralPath $tempForgum) {
            Remove-Item -LiteralPath $tempForgum -Recurse -Force -ErrorAction SilentlyContinue
            Write-Host "  [✓] Purged $tempForgum" -ForegroundColor Green
        }
    } else {
        Write-Host "  [-] Preserved user configuration in ~/.config/forgum (Soft mode)" -ForegroundColor DarkGray
    }

    Write-Host "`n✓ Uninstallation completed successfully." -ForegroundColor Green
    exit 0
}

# --- detect existing package manager installations & shadow binaries --------
$existingInstallations = @()

# Check Scoop
$scoopShim = if ($env:SCOOP) { Join-Path $env:SCOOP 'shims\forgum.exe' } else { Join-Path $HOME 'scoop\shims\forgum.exe' }
if (Test-Path -LiteralPath $scoopShim) {
    $existingInstallations += [PSCustomObject]@{
        Manager = 'Scoop'
        Path = $scoopShim
        UpdateCmd = 'scoop update forgum'
    }
}

# Check WinGet
$wingetCmd = Get-Command winget -ErrorAction SilentlyContinue
if ($wingetCmd) {
    try {
        $wingetCheck = winget list --id HKDevLoops.Forgum 2>$null
        if ($wingetCheck -and $LASTEXITCODE -eq 0 -and ($wingetCheck | Select-String "HKDevLoops.Forgum")) {
            $existingInstallations += [PSCustomObject]@{
                Manager = 'WinGet'
                Path = 'WinGet Package (HKDevLoops.Forgum)'
                UpdateCmd = 'winget upgrade HKDevLoops.Forgum'
            }
        }
    } catch {}
}

# Check Chocolatey
$chocoCmd = Get-Command choco -ErrorAction SilentlyContinue
if ($chocoCmd) {
    try {
        $chocoCheck = choco list --local-only forgum 2>$null
        if ($chocoCheck -and ($chocoCheck | Select-String "1 packages installed")) {
            $existingInstallations += [PSCustomObject]@{
                Manager = 'Chocolatey'
                Path = 'Chocolatey Package (forgum)'
                UpdateCmd = 'choco upgrade forgum'
            }
        }
    } catch {}
}

# Check Cargo
$cargoBin = Join-Path $HOME '.cargo\bin\forgum.exe'
if (Test-Path -LiteralPath $cargoBin) {
    $existingInstallations += [PSCustomObject]@{
        Manager = 'Cargo'
        Path = $cargoBin
        UpdateCmd = 'cargo install --force forgum'
    }
}

# Check on-PATH active binary
$activeCmd = Get-Command forgum -ErrorAction SilentlyContinue
if ($activeCmd -and $activeCmd.Source) {
    $isKnown = $false
    foreach ($inst in $existingInstallations) {
        if ($inst.Path -eq $activeCmd.Source) { $isKnown = $true; break }
    }
    if (-not $isKnown -and $activeCmd.Source -ne $binPath) {
        $existingInstallations += [PSCustomObject]@{
            Manager = 'PATH Shadow'
            Path = $activeCmd.Source
            UpdateCmd = "Replace $activeCmd.Source"
        }
    }
}

# --- interactive conflict reconciliation menu -------------------------------
$isInteractive = [Environment]::UserInteractive -and -not [Console]::IsInputRedirected
if ($existingInstallations.Count -gt 0 -and -not $Headless -and -not $AssumeYes -and $isInteractive) {
    Write-Host ""
    Write-Host "⚠ Package Manager Conflict Detected!" -ForegroundColor Yellow
    foreach ($inst in $existingInstallations) {
        Write-Host "  • Found existing Forgum via $($inst.Manager): $($inst.Path)" -ForegroundColor Cyan
    }
    Write-Host ""
    $firstInst = $existingInstallations[0]
    $firstCmdDisplay = switch ($firstInst.Manager) {
        'Scoop'      { 'scoop update forgum' }
        'WinGet'     { 'winget upgrade HKDevLoops.Forgum' }
        'Chocolatey' { 'choco upgrade forgum -y' }
        'Cargo'      { 'cargo install --force forgum' }
        default      { $firstInst.UpdateCmd }
    }
    Write-Host "How would you like to proceed?" -ForegroundColor White
    Write-Host "  [1] Delegate to package manager (Run '$firstCmdDisplay' and exit)" -ForegroundColor Green
    Write-Host "  [2] Switch to standalone channel build (Install to $installDir and update PATH)" -ForegroundColor Cyan
    Write-Host "  [3] Clean reinstall / overwrite" -ForegroundColor Yellow
    Write-Host ""
    
    $choice = Read-Host "Select option [1/2/3] (default: 2)"
    if (-not $choice) { $choice = '2' }
    
    if ($choice.Trim() -eq '1') {
        Write-Host ">> Delegating update to $($firstInst.Manager)..." -ForegroundColor Green
        switch ($firstInst.Manager) {
            'Scoop'      { & scoop update forgum }
            'WinGet'     { & winget upgrade HKDevLoops.Forgum }
            'Chocolatey' { & choco upgrade forgum -y }
            'Cargo'      { & cargo install --force forgum }
            default {
                Write-Host "Manual update required for $($firstInst.Path)" -ForegroundColor Yellow
            }
        }
        exit 0
    }
}

# --- resolve version (100% resilient multi-tier fallback) -------------------
if (-not $Version) {
    if (Test-Path -LiteralPath (Join-Path $PWD 'Cargo.toml')) {
        $versionLine = (Get-Content -LiteralPath (Join-Path $PWD 'Cargo.toml') -Raw) `
            -split "`n" | Where-Object { $_ -match '^version\s*=' } | Select-Object -First 1
        if ($versionLine -match '"([^"]+)"') { $Version = $Matches[1] }
    }
}
if (-not $Version) {
    # Attempt raw GitHub Cargo.toml from repo dev branch (fast 3s timeout)
    try {
        $rawCargo = (Invoke-RestMethod -Uri "https://raw.githubusercontent.com/$Repo/dev/Cargo.toml" `
            -Headers @{ 'User-Agent' = 'forgum-install' } -TimeoutSec 3 -ErrorAction Stop)
        $versionLine = ($rawCargo -split "`n") | Where-Object { $_ -match '^version\s*=' } | Select-Object -First 1
        if ($versionLine -match '"([^"]+)"') {
            $Version = $Matches[1]
        }
    } catch {}
}
if (-not $Version) {
    $Version = "0.0.16-beta"
}

$Tag = "v$Version"
Write-Host ">> Installing Forgum $Version ($Channel channel) from $Repo ($Tag)" -ForegroundColor Cyan

# --- detect architecture ----------------------------------------------------
$arch = if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') { 'arm64' } `
        elseif ($env:PROCESSOR_ARCHITECTURE -eq 'AMD64') { 'x64' } `
        elseif ($env:PROCESSOR_ARCHITECTURE -eq 'x86') { 'x86' } `
        else { $env:PROCESSOR_ARCHITECTURE }

switch ($arch) {
    'x64'   { $asset = "forgum-$Version-windows-x64.zip" }
    'arm64' { $asset = "forgum-$Version-windows-arm64.zip" }
    'x86'   { $asset = "forgum-$Version-windows-x86.zip" }
    default {
        Write-Error "Unsupported Windows architecture '$arch'. Expected x64, arm64, or x86."
        exit 1
    }
}

# Check if local build binary exists first (fast developer install)
$localDebug = Join-Path $PWD 'target\debug\forgum.exe'
$localRelease = Join-Path $PWD 'target\release\forgum.exe'
$localInstalled = $false
if (Test-Path -LiteralPath $localRelease) {
    $localVer = & $localRelease --version 2>$null
    if ($localVer -match [regex]::Escape($Version)) {
        Copy-Item -LiteralPath $localRelease -Destination $binPath -Force
        Write-Host ">> Installed from local release build ($Version): $binPath" -ForegroundColor Green
        $localInstalled = $true
    } else {
        Write-Host ">> Local release build ($localVer) does not match target ($Version). Fetching release asset..." -ForegroundColor Yellow
    }
} elseif (Test-Path -LiteralPath $localDebug) {
    $localVer = & $localDebug --version 2>$null
    if ($localVer -match [regex]::Escape($Version)) {
        Copy-Item -LiteralPath $localDebug -Destination $binPath -Force
        Write-Host ">> Installed from local debug build ($Version): $binPath" -ForegroundColor Green
        $localInstalled = $true
    }
}

if (-not $localInstalled) {
    $targetArch = switch ($arch) {
        'x64'   { 'x86_64' }
        'arm64' { 'aarch64' }
        'x86'   { 'i686' }
        default { $arch }
    }

    $candidateUrls = if ($Channel -eq 'alpha') {
        @(
            "https://github.com/$Repo/releases/download/alpha/forgum-alpha-$targetArch-pc-windows-msvc.zip",
            "https://github.com/$Repo/releases/download/$Tag/$asset",
            "https://github.com/$Repo/releases/download/$Tag/forgum-$Version-$targetArch-pc-windows-msvc.zip",
            "https://github.com/$Repo/releases/download/nightly/forgum-nightly-$targetArch-pc-windows-msvc.zip",
            "https://github.com/$Repo/releases/latest/download/forgum-$targetArch-pc-windows-msvc.zip"
        )
    } elseif ($Channel -eq 'nightly') {
        @(
            "https://github.com/$Repo/releases/download/nightly/forgum-nightly-$targetArch-pc-windows-msvc.zip",
            "https://github.com/$Repo/releases/download/$Tag/$asset"
        )
    } elseif ($Channel -eq 'dev') {
        @()
    } else {
        $urls = @(
            "https://github.com/$Repo/releases/download/$Tag/$asset",
            "https://github.com/$Repo/releases/download/$Tag/forgum-$Version-$targetArch-pc-windows-msvc.zip",
            "https://github.com/$Repo/releases/download/$Tag/forgum-$Tag-$targetArch-pc-windows-msvc.zip"
        )
        if ($Version -eq 'latest') {
            $urls += "https://github.com/$Repo/releases/latest/download/forgum-$targetArch-pc-windows-msvc.zip"
        }
        $urls
    }

    $tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("forgum-" + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -LiteralPath $tmp -Force | Out-Null
    $zipPath = Join-Path $tmp 'archive.zip'

    $downloadOk = $false
    try {
        if ($candidateUrls.Count -eq 0) {
            throw "Dev channel or no prebuilt candidates specified."
        }
        foreach ($candidate in $candidateUrls) {
            $candidateName = [System.IO.Path]::GetFileName($candidate)
            Write-Host ">> Checking prebuilt release archive: $candidateName..." -ForegroundColor Cyan
            $downloadOk = $false
            try {
                Invoke-WebRequest -Uri $candidate -OutFile $zipPath -UseBasicParsing -Headers @{ 'User-Agent' = 'forgum-install' } -TimeoutSec 15 -ErrorAction Stop
            } catch {
                continue
            }
            if (-not (Test-Path -LiteralPath $zipPath) -or (Get-Item -LiteralPath $zipPath).Length -le 0) {
                continue
            }

            # Cryptographic SHA-256 Checksum Verification (fail closed)
            if ($env:FORGUM_INSECURE_SKIP_VERIFY -eq '1') {
                Write-Host "  [!] WARNING: checksum verification skipped (FORGUM_INSECURE_SKIP_VERIFY=1)." -ForegroundColor Yellow
                $downloadOk = $true
                break
            }
            Write-Host ">> Verifying cryptographic SHA-256 checksum for $candidateName..." -ForegroundColor Cyan
            $shaCandidate = "$candidate.sha256"
            $shaPath = Join-Path $tmp 'archive.sha256'
            try {
                Invoke-WebRequest -Uri $shaCandidate -OutFile $shaPath -UseBasicParsing -Headers @{ 'User-Agent' = 'forgum-install' } -TimeoutSec 8 -ErrorAction Stop
            } catch {
                Write-Host ">> SECURITY ERROR: no .sha256 sidecar available for $candidateName." -ForegroundColor Red
                Write-Host ">> Refusing to install an unverified archive. Re-run with FORGUM_INSECURE_SKIP_VERIFY=1 to override." -ForegroundColor Red
                exit 1
            }
            $shaRaw = Get-Content -LiteralPath $shaPath -Raw -ErrorAction SilentlyContinue
            if (-not $shaRaw) {
                Write-Host ">> SECURITY ERROR: empty .sha256 sidecar for $candidateName; refusing to install." -ForegroundColor Red
                exit 1
            }
            $expectedSha = (($shaRaw.Trim() -split '\s+')[0]).Trim().ToLower()
            $actualSha = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash.ToLower()
            if (-not $expectedSha -or -not $actualSha) {
                Write-Host ">> SECURITY ERROR: empty checksum; refusing to install." -ForegroundColor Red
                exit 1
            }
            if ($actualSha -ne $expectedSha) {
                Write-Host ">> SECURITY ERROR: SHA-256 checksum mismatch for $candidateName!" -ForegroundColor Red
                Write-Host "   Expected: $expectedSha"
                Write-Host "   Computed: $actualSha"
                Write-Host ">> Aborting installation of unverified archive to protect system integrity." -ForegroundColor Red
                exit 1
            }
            Write-Host "  [✓] Cryptographic SHA-256 checksum verified: $($actualSha.Substring(0,16))..." -ForegroundColor Green
            $downloadOk = $true
            break
        }

        if (-not $downloadOk) {
            throw "No prebuilt release archive could be downloaded."
        }

        # T13: extract only the binary we need, with an explicit size bound,
        # instead of expanding the whole (potentially bomb) archive.
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $zip = [System.IO.Compression.ZipFile]::OpenRead($zipPath)
        try {
            $entry = $zip.Entries | Where-Object { $_.Name -in @('forgum.exe', 'forgum-engine.exe') } | Select-Object -First 1
            if (-not $entry) {
                throw "forgum binary not found inside archive"
            }
            if ($entry.Length -gt 67108864) {
                throw "forgum binary inside archive exceeds the 64 MB limit"
            }
            $extracted = Join-Path $tmp 'forgum.exe'
            [System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $extracted, $true)
        } finally {
            $zip.Dispose()
        }
        if (-not (Test-Path -LiteralPath $extracted)) {
            throw "forgum binary not found inside archive"
        }

        $extractedVer = (& $extracted --version 2>$null) -replace '^forgum\s+', ''
        if ($extractedVer -and ($Version -ne 'latest') -and ($extractedVer -ne $Version)) {
            throw "Downloaded binary version ($extractedVer) does not match target version ($Version)."
        }

        Copy-Item -LiteralPath $extracted -Destination $binPath -Force
        Write-Host ">> Successfully installed prebuilt binary ($extractedVer): $binPath" -ForegroundColor Green
    } catch {
        if (Get-Command cargo -ErrorAction SilentlyContinue) {
            Write-Host ">> Release archive download unavailable. Compiling via Cargo..." -ForegroundColor Yellow
            if (Test-Path -LiteralPath (Join-Path $PWD 'Cargo.toml')) {
                cargo build --release -p forgum-engine --bin forgum
                Copy-Item -LiteralPath 'target\release\forgum.exe' -Destination $binPath -Force
            } else {
                $branchArgs = if ($Channel -eq 'dev') { @('--branch', 'dev') } else { @() }
                cargo install --git "https://github.com/$Repo.git" @branchArgs --bin forgum --root (Join-Path $HOME '.local') --force
                $cargoBin = Join-Path $HOME '.local\bin\forgum.exe'
                if (Test-Path -LiteralPath $cargoBin) {
                    Copy-Item -LiteralPath $cargoBin -Destination $binPath -Force
                }
            }
            Write-Host ">> Installed via Cargo: $binPath" -ForegroundColor Green
        } else {
            Write-Host ">> Release archive download unavailable and Cargo is not installed." -ForegroundColor Yellow
            if (Get-Command winget -ErrorAction SilentlyContinue) {
                Write-Host ">> Tip: Install Rust via 'winget install Rustlang.Rustup' to compile Forgum from source." -ForegroundColor Cyan
            } elseif (Get-Command scoop -ErrorAction SilentlyContinue) {
                Write-Host ">> Tip: Install Rust via 'scoop install rust' to compile Forgum from source." -ForegroundColor Cyan
            } elseif (Get-Command choco -ErrorAction SilentlyContinue) {
                Write-Host ">> Tip: Install Rust via 'choco install rust -y' to compile Forgum from source." -ForegroundColor Cyan
            }
            Write-Error "Failed to install Forgum: Rust toolchain (cargo) is required to build from source."
            exit 1
        }
    } finally {
        Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
    }
}

# --- add to User PATH (idempotent) & activate in current session ------------
# I-07: ';' or quotes in the install dir would inject additional PATH
# entries - refuse to persist or activate such a value.
if ($installDir -match '[;"]') {
    Write-Warning "FORGUM_INSTALL_DIR contains ';' or a quote; skipping PATH integration: $installDir"
} else {
    $userPath = [Environment]::GetEnvironmentVariable('PATH', 'User') -split ';' | Where-Object { $_ }
    if ($installDir -notin $userPath) {
        $userPath = @($installDir) + $userPath
        [Environment]::SetEnvironmentVariable('PATH', ($userPath -join ';'), 'User')
        Write-Host ">> Prepended $installDir to User PATH" -ForegroundColor Green
    } else {
        Write-Host ">> $installDir already on User PATH"
    }
    if ($installDir -notin ($env:PATH -split ';')) {
        $env:PATH = "$installDir;$env:PATH"
    }
}

# --- record initial receipt if channel is specified -------------------------
try {
    $receiptDir = Join-Path $HOME '.config\forgum'
    if (-not (Test-Path -LiteralPath $receiptDir)) {
        New-Item -ItemType Directory -LiteralPath $receiptDir -Force | Out-Null
    }
    $receiptPath = Join-Path $receiptDir 'install_receipt.json'
    $epochSeconds = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    # I-01: serialize with ConvertTo-Json - never interpolate values into
    # hand-written JSON (a quote in channel/version/bin_path breaks it).
    $receiptObject = [ordered]@{
        installer_source = 'standalone'
        channel          = $Channel
        version          = $Version
        bin_path         = $binPath
        installed_at     = $epochSeconds
        auto_update      = $true
    }
    $receiptContent = $receiptObject | ConvertTo-Json
    Set-Content -LiteralPath $receiptPath -Value $receiptContent -Encoding UTF8 -Force
} catch {}

# --- launch wizard or headless setup ---------------------------------------
$telemetryArg = if ($Telemetry) { @("--telemetry", $Telemetry) } else { @() }
if ($Headless -or -not $isInteractive) {
    & "$binPath" install --headless @telemetryArg
    Write-Host ""
    Write-Host "✦ FORGUM CELESTIAL INSTALLATION COMPLETE ✦" -ForegroundColor Green
    Write-Host "  • Installed binary: $binPath" -ForegroundColor Cyan
    Write-Host "  • Channel: $Channel | Release: $Tag" -ForegroundColor Magenta
    Write-Host "  • Run 'forgum' to launch, or 'forgum tui' for the configuration studio." -ForegroundColor Green
    Write-Host ""
} else {
    # Launch celestial Terminal UI wizard
    & "$binPath" install @telemetryArg
}
