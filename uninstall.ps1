<#>
.SYNOPSIS
    One-command celestial uninstaller for Forgum.

.DESCRIPTION
    Safely de-orbits Forgum from your environment with two distinct methods:
    Method 1: Soft Uninstall (Default)
      - Removes binary from disk and PATH
      - Strips shell hooks and completions from profiles (PowerShell, Pwsh, Bash, Zsh, Fish, Nushell)
      - Deletes completions directory (~/.config/forgum/completions)
      - PRESERVES user configuration (~/.config/forgum) and custom cows
    Method 2: Purge Uninstall
      - Complete clean slate removal
      - Deletes binary, PATH, shell hooks, completions
      - PERMANENTLY deletes configuration, cache, logs, daemons, and state

.PARAMETER Method
    Uninstallation mode: 'Soft' (default) or 'Purge'.

.PARAMETER Yes
    Bypass interactive confirmation prompt.

.PARAMETER Tui
    Launch the interactive Celestial De-Orbit TUI wizard.

.EXAMPLE
    ./uninstall.ps1
    ./uninstall.ps1 -Method Purge -Yes
#>
[CmdletBinding()]
param(
    [ValidateSet('Soft', 'Purge')]
    [string] $Method = 'Soft',
    [switch] $Yes,
    [switch] $Tui
)

$ErrorActionPreference = 'Stop'

# Locate binary if available.
# P-8: never Join-Path on a possibly-unset env var under 'Stop' — fall
# through the same non-empty chain as paths.rs (empty/`$null` skips).
$installDir = if ($env:FORGUM_INSTALL_DIR) { $env:FORGUM_INSTALL_DIR }
              elseif ($env:LOCALAPPDATA) { Join-Path $env:LOCALAPPDATA 'Forgum' }
              elseif ($env:USERPROFILE) { Join-Path (Join-Path (Join-Path $env:USERPROFILE 'AppData') 'Local') 'Forgum' }
              elseif ($HOME) { Join-Path $HOME 'Forgum' }
              else { 'Forgum' }
$binPath = Join-Path $installDir 'forgum.exe'
if (-not (Test-Path -LiteralPath $binPath)) {
    $binPath = Join-Path $installDir 'forgum-engine.exe'
}

# If TUI requested or interactive without -Yes, launch interactive TUI wizard if binary exists
$isInteractive = [Environment]::UserInteractive -and -not [Console]::IsInputRedirected
if (($Tui -or (-not $Yes)) -and $isInteractive -and (Test-Path -LiteralPath $binPath)) {
    & "$binPath" uninstall --tui
    exit $LASTEXITCODE
}

Write-Host "━━━ Forgum De-Orbit Uninstaller ━━━" -ForegroundColor Cyan
Write-Host "Method: $Method" -ForegroundColor Yellow

if (-not $Yes) {
    $confirm = Read-Host "Are you sure you want to proceed with $Method uninstallation? [y/N]"
    if ($confirm -notmatch '^[Yy]') {
        Write-Host "Uninstallation cancelled." -ForegroundColor Yellow
        exit 0
    }
}

# If binary is available, delegate to engine uninstaller for complete platform-native de-orbit
if (Test-Path -LiteralPath $binPath) {
    & "$binPath" uninstall --method "$Method" --yes
    exit $LASTEXITCODE
}

# Fallback: Binary was already removed, perform manual script-based cleanup across all shells
# 1. Clean shell profiles
# P-8 residual: never Join-Path on a possibly-unset $HOME under 'Stop'.
$profilePaths = @(
    $PROFILE.CurrentUserCurrentHost,
    $PROFILE.CurrentUserAllHosts
)
if ($HOME) {
    $profilePaths += (Join-Path $HOME '.bashrc')
    $profilePaths += (Join-Path $HOME '.zshrc')
}
# P-8: APPDATA may be unset — only join when present.
if ($env:APPDATA) {
    $profilePaths += (Join-Path $env:APPDATA 'fish\config.fish')
    $profilePaths += (Join-Path $env:APPDATA 'nushell\config.nu')
}

foreach ($p in $profilePaths) {
    if ($p -and (Test-Path -LiteralPath $p)) {
        try {
            $content = Get-Content -LiteralPath $p -Raw
            $origLen = $content.Length
            
            # Remove all variants of forgum delimited blocks
            $patterns = @(
                '(?ms)# >>> forgum >>>.*?# <<< forgum <<<[\r\n]*',
                '(?ms)# >>> forgum completions >>>.*?# <<< forgum completions <<<[\r\n]*',
                '(?ms)# >>> forgum \(.*?\) >>>.*?# <<< forgum <<<[\r\n]*',
                '(?ms)rem >>> forgum \(cmd\) >>>.*?rem <<< forgum \(cmd\) <<<[\r\n]*'
            )
            foreach ($pat in $patterns) {
                $content = $content -replace $pat, ''
            }
            if ($content.Length -ne $origLen) {
                Set-Content -LiteralPath $p -Value $content.TrimEnd() -NoNewline
                Write-Host "✓ Removed hooks from $p" -ForegroundColor Green
            }
        } catch {
            Write-Warning "Could not update profile ${p}: $_"
        }
    }
}

# 2. Remove completions directory
if ($HOME) {
    $compDir = Join-Path $HOME '.config\forgum\completions'
    if (Test-Path -LiteralPath $compDir) {
        Remove-Item -LiteralPath $compDir -Recurse -Force -ErrorAction SilentlyContinue
        Write-Host "✓ Removed completions directory $compDir" -ForegroundColor Green
    }
}

# 3. Remove from User PATH
$currPath = [Environment]::GetEnvironmentVariable('PATH', 'User')
if ($currPath) {
    $parts = $currPath -split ';' | Where-Object { $_ -and $_.TrimEnd('\') -ne $installDir.TrimEnd('\') }
    [Environment]::SetEnvironmentVariable('PATH', ($parts -join ';'), 'User')
    Write-Host "✓ Removed $installDir from User PATH" -ForegroundColor Green
}

# 4. Remove binaries
if (Test-Path -LiteralPath $binPath) {
    try {
        Remove-Item -LiteralPath $binPath -Force
        Write-Host "✓ Deleted $binPath" -ForegroundColor Green
    } catch {
        # If open, rename and schedule delete
        $delPath = "$binPath.del"
        Move-Item -LiteralPath $binPath -Destination $delPath -Force -ErrorAction SilentlyContinue
        Start-Process -FilePath "cmd.exe" -ArgumentList "/C ping 127.0.0.1 -n 2 > nul & del /F /Q `"$delPath`"" -WindowStyle Hidden
        Write-Host "✓ Scheduled deletion of $binPath" -ForegroundColor Green
    }
}
$aliasExe = Join-Path $installDir 'forgum.exe'
if (Test-Path -LiteralPath $aliasExe) {
    Remove-Item -LiteralPath $aliasExe -Force -ErrorAction SilentlyContinue
}

# 5. Method handling: Soft vs Purge
if ($Method -eq 'Purge') {
    Write-Host ">> Executing Purge: Deleting all user configuration, logs, and cache..." -ForegroundColor Yellow
    # Unified root (ADR-001): %USERPROFILE%\.config\forgum holds config, data, logs, runtime.
    # Purge removes the new root AND the pre-ADR-001 leftovers (%APPDATA%\Forgum,
    # %LOCALAPPDATA%\Forgum incl. Logs). Soft uninstall never reaches this branch,
    # so user configuration under ~/.config/forgum is preserved there.
    # P-8: every Join-Path below is guarded by a non-empty env check
    # (paths.rs semantics); $HOME is the always-present final fallback.
    # paths.rs Windows chain: USERPROFILE -> HOME -> APPDATA -> C:\.config
    # (no TEMP fallback — purging $env:TEMP\.config\forgum would delete a
    # directory the engine never resolves to, and miss the real fallback).
    $purgeHome = if ($env:USERPROFILE) { $env:USERPROFILE } elseif ($HOME) { $HOME } elseif ($env:APPDATA) { $env:APPDATA } else { $null }
    $dirsToPurge = @()
    # Containment: recursively delete $installDir only when explicitly
    # configured (FORGUM_INSTALL_DIR) or resolved under a known home root.
    $installResolved = [System.IO.Path]::GetFullPath($installDir)
    $knownRoots = @($env:USERPROFILE, $HOME, $env:LOCALAPPDATA, $env:APPDATA) | Where-Object { $_ }
    # P-8 residual: even an explicit FORGUM_INSTALL_DIR is contained
    # only when it is not a filesystem/drive root (never purge `C:\`),
    # and home-root containment compares with a trailing separator so
    # a sibling like `…\haris-evil` cannot pass for `…\haris`.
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
            # Strictly below the home root (never the home root itself).
            if (($installResolved + '\').StartsWith($rootFull, [System.StringComparison]::OrdinalIgnoreCase) -and (($installResolved + '\').Length -gt $rootFull.Length)) {
                $installContained = $true
                break
            }
        }
    }
    if ($installContained) { $dirsToPurge += $installDir }
    if ($purgeHome) { $dirsToPurge += (Join-Path $purgeHome '.config\forgum') } else { $dirsToPurge += 'C:\.config\forgum' }
    if ($env:APPDATA) { $dirsToPurge += (Join-Path $env:APPDATA 'Forgum') }
    if ($env:LOCALAPPDATA) {
        $localLegacy = Join-Path $env:LOCALAPPDATA 'Forgum'
        $dirsToPurge += $localLegacy
        $dirsToPurge += (Join-Path $localLegacy 'Logs')
    }
    foreach ($d in $dirsToPurge) {
        if (Test-Path -LiteralPath $d) {
            # N-5/P-8 residual: never recurse into a symlink/junction
            # (reparse point) or a filesystem root — mirror the Rust
            # purge guard in uninstaller.rs.
            $item = Get-Item -LiteralPath $d -Force
            $full = [System.IO.Path]::GetFullPath($d)
            if ($item.LinkType -or ($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint)) {
                Write-Warning "Refusing to purge reparse-point path $d"
                continue
            }
            if ($full.TrimEnd('\') -eq [System.IO.Path]::GetPathRoot($full).TrimEnd('\')) {
                Write-Warning "Refusing to purge filesystem-root path $d"
                continue
            }
            Remove-Item -LiteralPath $d -Recurse -Force -ErrorAction SilentlyContinue
            Write-Host "✓ Permanently deleted $d" -ForegroundColor Green
        }
    }
    Write-Host "`n✓ Purge complete. Zero trace of Forgum remains." -ForegroundColor Green
} else {
    Write-Host "`n✓ Soft uninstall complete." -ForegroundColor Green
    Write-Host "✓ Preserved user configuration in ~/.config/forgum/ so your custom settings are saved if you reinstall." -ForegroundColor Cyan
}
