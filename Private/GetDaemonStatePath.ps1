# Private/GetDaemonStatePath.ps1
# Resolve per-session daemon state file path.
#
# The daemon state file stores the PID and optional control-socket path
# for a background daemon launched by the current shell session.

function Get-ForgumSessionId {
    [CmdletBinding()]
    [OutputType([string])]
    param()

    if ($env:TMUX_PANE) { return $env:TMUX_PANE }
    if ($env:ZELLIJ_SESSION_ID) { return $env:ZELLIJ_SESSION_ID }
    return "shell-$PID"
}

function Get-ForgumDaemonStatePath {
    [CmdletBinding()]
    [OutputType([string])]
    param(
        [Parameter(Mandatory)] [string] $SessionId
    )

    if ($env:FORGUM_RUNTIME) {
        $base = $env:FORGUM_RUNTIME
    } elseif ($IsWindows -or $env:OS -eq 'Windows_NT') {
        # Unified Windows root (ADR-001): %USERPROFILE%\.config\forgum\runtime
        $home = if ($env:USERPROFILE) { $env:USERPROFILE } elseif ($env:HOME) { $env:HOME } else { $env:APPDATA }
        if ($home) {
            $base = Join-Path (Join-Path (Join-Path $home '.config') 'forgum') 'runtime'
        } elseif ($env:TEMP) {
            $base = Join-Path (Join-Path (Join-Path $env:TEMP '.config') 'forgum') 'runtime'
        } else {
            # Mirror paths.rs ultimate Windows fallback (C:\.config\forgum).
            $base = 'C:\.config\forgum\runtime'
        }
    } else {
        $base = if ($env:XDG_RUNTIME_DIR) { $env:XDG_RUNTIME_DIR } else { "/tmp" }
        $base = Join-Path $base "Forgum"
    }

    if (-not (Test-Path -LiteralPath $base)) {
        New-Item -ItemType Directory -Path $base -Force | Out-Null
    }

    return Join-Path $base "daemon-$SessionId.json"
}
