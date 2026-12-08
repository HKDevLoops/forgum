# Private/GetConfigPath.ps1
# Resolve the Forgum config path, honoring overrides.
#
# Precedence:
#   1. $env:FORGUM_CONFIG (explicit override)
#   2. Platform default: %USERPROFILE%\.config\forgum\config.json (Windows)
#                       $HOME/.config/forgum/config.json (Linux/macOS)
#
# The unified %USERPROFILE%\.config\forgum root (ADR-001) holds config, data,
# logs, and runtime on Windows; it matches crates/platform/src/paths.rs.
#
# **The fix for BUG-C3**: $env:FORGUM_CONFIG is honored everywhere.

function Get-ForgumConfigPath {
    [CmdletBinding()]
    [OutputType([string])]
    param()

    if ($env:FORGUM_CONFIG) {
        return $env:FORGUM_CONFIG
    }

    # XDG first on Unix only (mirrors paths.rs unix default_config_dir).
    # On Windows paths.rs ignores XDG entirely and checks
    # USERPROFILE -> HOME -> APPDATA, so the XDG branch must be skipped
    # there or a Windows user with XDG_CONFIG_HOME set resolves a
    # different config in PowerShell than in the engine (P-9).
    $isWindows = ($env:OS -eq 'Windows_NT')
    if (-not $isWindows -and $env:XDG_CONFIG_HOME) {
        return (Join-Path (Join-Path $env:XDG_CONFIG_HOME 'forgum') 'config.json')
    }

    $home = if ($env:USERPROFILE) { $env:USERPROFILE } elseif ($env:HOME) { $env:HOME } else { $env:APPDATA }
    if ($home) {
        return (Join-Path (Join-Path (Join-Path $home '.config') 'forgum') 'config.json')
    }

    # paths.rs ultimate fallbacks: Windows C:\.config\forgum (no TEMP
    # branch); Unix /tmp/.config/forgum.
    if ($isWindows) {
        return 'C:\.config\forgum\config.json'
    }
    # paths.rs unix ultimate fallback is /tmp/.config/forgum regardless
    # of $TMPDIR/$TEMP (those only affect runtime_dir).
    return (Join-Path (Join-Path (Join-Path '/tmp' '.config') 'forgum') 'config.json')
}

function Initialize-ForgumConfig {
    [CmdletBinding()]
    param(
        [string] $Path
    )

    if (-not $Path) { $Path = Get-ForgumConfigPath }

    if (Test-Path -LiteralPath $Path) {
        return Get-Item -LiteralPath $Path
    }

    $parent = Split-Path -Path $Path -Parent
    if ($parent -and -not (Test-Path -LiteralPath $parent)) {
        New-Item -ItemType Directory -Path $parent -Force | Out-Null
    }

    # Minimal default config. Phase 2 will flesh this out.
    $default = [pscustomobject]@{
        cow       = 'default'
        effect    = 'static'
        background = $false
        duration  = 0
        fps       = 30
        eyes      = 'oo'
        tongue    = ' '
        animation = [pscustomobject]@{
            mode    = 'static'
            lolcat  = $false
            palette = 'default'
        }
    }
    $default | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $Path -Encoding utf8
    return Get-Item -LiteralPath $Path
}

function Get-ForgumConfig {
    [CmdletBinding()]
    param(
        [string] $Path
    )

    if (-not $Path) { $Path = Get-ForgumConfigPath }

    if (-not (Test-Path -LiteralPath $Path)) {
        Initialize-ForgumConfig -Path $Path | Out-Null
    }
    return Get-Content -LiteralPath $Path -Raw | ConvertFrom-Json
}

function Set-ForgumConfig {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory)] [hashtable] $Values,
        [string] $Path
    )

    if (-not $Path) { $Path = Get-ForgumConfigPath }

    if (-not (Test-Path -LiteralPath $Path)) {
        Initialize-ForgumConfig -Path $Path | Out-Null
    }
    $cfg = Get-Content -LiteralPath $Path -Raw | ConvertFrom-Json
    foreach ($k in $Values.Keys) {
        $cfg.$k = $Values[$k]
    }
    $cfg | ConvertTo-Json -Depth 10 | Set-Content -LiteralPath $Path -Encoding utf8
}