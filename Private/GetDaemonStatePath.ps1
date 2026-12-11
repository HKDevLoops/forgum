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
        } else {
            # paths.rs Windows has no TEMP fallback: ultimate fallback is
            # C:\.config\forgum\runtime (P-9).
            # Mirror paths.rs ultimate Windows fallback (C:\.config\forgum).
            $base = 'C:\.config\forgum\runtime'
        }
    } else {
        # paths.rs unix runtime_dir: $XDG_RUNTIME_DIR/forgum, else
        # ($TMPDIR or /tmp)/forgum-$uid.
        if ($env:XDG_RUNTIME_DIR) {
            $base = Join-Path $env:XDG_RUNTIME_DIR 'forgum'
        } else {
            $uid = $null
            try { $uid = (& id -u 2>$null) } catch { }
            if (-not $uid) { $uid = [System.Environment]::UserName }
            $tmpBase = if ($env:TMPDIR) { $env:TMPDIR } else { "/tmp" }
            $base = Join-Path $tmpBase "forgum-$uid"
        }
    }

    # W-08: never trust a pre-created runtime dir - refuse symlinks, and on
    # Unix refuse directories we do not own (a planted daemon.json could
    # name any PID and the stop helper would kill it).
    if (Test-Path -LiteralPath $base) {
        $item = Get-Item -LiteralPath $base -Force
        $isReparse = [bool]($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint)
        $ownedByMe = $true
        if ($env:OS -ne 'Windows_NT') {
            try {
                $dirUid = (& stat -c %u $base 2>$null)
                $myUid = (& id -u 2>$null)
                $ownedByMe = [bool]($dirUid -and $myUid -and ($dirUid -eq $myUid))
            } catch { $ownedByMe = $false }
        }
        if ($isReparse -or -not $ownedByMe) {
            $base = Join-Path (Join-Path (Join-Path $home '.config') 'forgum') 'runtime'
        }
    }

    if (-not (Test-Path -LiteralPath $base)) {
        New-Item -ItemType Directory -Path $base -Force | Out-Null
    }

    # N-4: SessionId is env-derived (TMUX_PANE, ...) — strip every
    # character that could traverse out of $base or form a path.
    $safeSession = ($SessionId -replace '[^A-Za-z0-9._-]', '_') -replace '^\.+', '_'
    return Join-Path $base "daemon-$safeSession.json"
}
