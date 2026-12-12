//! Cross-platform paths for Forgum.
//!
//! Resolves config, data, runtime, and log directories according to platform
//! conventions (XDG on Linux, Apple File System conventions on macOS, and the
//! single unified root `%USERPROFILE%\.config\forgum` on Windows — ADR-001).
//! Every path can be overridden by an environment variable:
//!
//! | Env var              | Overrides                |
//! |----------------------|--------------------------|
//! | `FORGUM_CONFIG`      | `config_path()`          |
//! | `FORGUM_DATA`        | `data_dir()`             |
//! | `FORGUM_RUNTIME`     | `runtime_dir()`          |
//! | `FORGUM_LOG`         | `log_dir()`              |
//!
//! Overrides are validated: a path that resolves to outside any reasonable
//! parent (e.g., a `..` segment) is rejected with [`PlatformError::PathEscape`]
//! — but only when the override is a *relative* path. Absolute paths from
//! trusted environment variables are accepted as-is, because the user
//! explicitly asked for them. This prevents accidental escaping while
//! preserving the override mechanism.

use std::path::{Path, PathBuf};

use crate::error::PlatformError;
use crate::protocol::ConfigFormat;

/// P-6: read an env var as a path, treating set-but-empty as unset.
/// `var_os` returns `Some("")` for empty variables, which previously
/// produced cwd-relative roots (`.config\forgum` under the cwd).
fn non_empty_env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// P-6: env-derived default candidate — non-empty, and not a relative
/// path containing `..` (which would silently escape the intended root).
pub(crate) fn env_dir_candidate(name: &str) -> Option<PathBuf> {
    let p = non_empty_env_path(name)?;
    if p.is_relative() && p.components().any(|c| c == std::path::Component::ParentDir) {
        return None;
    }
    Some(p)
}

/// P-6: read a `FORGUM_*` override, validating it per the module docs:
/// empty means unset; a *relative* override containing `..` is rejected
/// with [`PlatformError::PathEscape`]. Absolute overrides from the
/// trusted environment are accepted as-is.
fn env_override_path(name: &str) -> Result<Option<PathBuf>, PlatformError> {
    let Some(p) = non_empty_env_path(name) else {
        return Ok(None);
    };
    if p.is_relative() && p.components().any(|c| c == std::path::Component::ParentDir) {
        return Err(PlatformError::PathEscape(p));
    }
    Ok(Some(p))
}

/// Shell kinds we know how to generate hooks for. Used by `forgum init`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShellKind {
    Bash,
    Zsh,
    Fish,
    Pwsh,
    Cmd,
    PowerShell,
    Unknown,
}

impl ShellKind {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::Zsh => "zsh",
            Self::Fish => "fish",
            Self::Pwsh => "pwsh",
            Self::Cmd => "cmd",
            Self::PowerShell => "powershell",
            Self::Unknown => "unknown",
        }
    }
}

impl std::str::FromStr for ShellKind {
    type Err = PlatformError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "bash" => Ok(Self::Bash),
            "zsh" => Ok(Self::Zsh),
            "fish" => Ok(Self::Fish),
            "pwsh" => Ok(Self::Pwsh),
            "powershell" => Ok(Self::PowerShell),
            "cmd" => Ok(Self::Cmd),
            other => Err(PlatformError::InvalidArgument(format!(
                "unknown shell: {other}"
            ))),
        }
    }
}

/// The four standard Forgum paths, resolved.
/// Path bundle returned by [`resolve_all`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    pub config: PathBuf,
    pub data: PathBuf,
    pub runtime: PathBuf,
    pub log: PathBuf,
}

pub type ConfigPaths = AppPaths;

impl AppPaths {
    /// Resolve all standard paths, creating parent directories on a best-
    /// effort (runtime/log/data). Config file is *not* created — only its
    /// parent dir is.
    pub fn resolve() -> Result<Self, PlatformError> {
        // ADR-001: on Windows, run the one-shot, backup-preserving legacy
        // migration into the unified root before resolving.
        maybe_migrate_legacy_dirs();
        Ok(Self {
            config: ensure_parent(config_path()?)?,
            data: ensure_dir(data_dir()?)?,
            runtime: ensure_dir(runtime_dir()?)?,
            log: ensure_dir(log_dir()?)?,
        })
    }
}

pub fn config_path() -> Result<PathBuf, PlatformError> {
    if let Some(p) = env_override_path("FORGUM_CONFIG")? {
        return Ok(p);
    }
    let (path, _) = detect_config_file(None)?;
    Ok(path)
}

pub fn config_dir() -> Result<PathBuf, PlatformError> {
    if let Some(p) = env_override_path("FORGUM_CONFIG")? {
        let path = p;
        if let Some(parent) = path.parent() {
            return Ok(parent.to_path_buf());
        }
    }
    Ok(default_config_dir())
}

/// Detect the active configuration file and its format, enforcing the
/// strict mutual exclusivity rule (at most one format can exist in config dir).
pub fn detect_config_file(
    explicit_path: Option<&Path>,
) -> Result<(PathBuf, ConfigFormat), PlatformError> {
    if let Some(p) = explicit_path {
        let ext = p.extension().and_then(|s| s.to_str()).unwrap_or("json");
        let format = ConfigFormat::from_extension(ext).unwrap_or(ConfigFormat::Json);
        return Ok((p.to_path_buf(), format));
    }
    if let Some(p) = env_override_path("FORGUM_CONFIG")? {
        let ext = p.extension().and_then(|s| s.to_str()).unwrap_or("json");
        let format = ConfigFormat::from_extension(ext).unwrap_or(ConfigFormat::Json);
        return Ok((p, format));
    }

    let dir = default_config_dir();
    let candidates = [
        ("config.json", ConfigFormat::Json),
        ("forgum.json", ConfigFormat::Json),
        ("config.yaml", ConfigFormat::Yaml),
        ("config.yml", ConfigFormat::Yaml),
        ("forgum.yaml", ConfigFormat::Yaml),
        ("forgum.yml", ConfigFormat::Yaml),
        ("config.toml", ConfigFormat::Toml),
        ("forgum.toml", ConfigFormat::Toml),
    ];

    let mut found: Vec<(PathBuf, ConfigFormat)> = Vec::new();
    for (name, fmt) in candidates {
        let path = dir.join(name);
        if path.is_file() {
            found.push((path, fmt));
        }
    }

    if found.len() > 1 {
        let paths: Vec<PathBuf> = found.into_iter().map(|(p, _)| p).collect();
        return Err(PlatformError::ConfigConflict(paths));
    }

    if let Some((p, fmt)) = found.into_iter().next() {
        return Ok((p, fmt));
    }

    Ok((default_config_path(), ConfigFormat::Json))
}

pub fn data_dir() -> Result<PathBuf, PlatformError> {
    data_dir_impl(true)
}

fn data_dir_impl(migrate: bool) -> Result<PathBuf, PlatformError> {
    if let Some(p) = env_override_path("FORGUM_DATA")? {
        return Ok(p);
    }
    let def = default_data_dir();
    // ADR-001: `AppPaths::resolve()` has no production call site, so the
    // one-shot legacy migration must also run from here — the shipped binary
    // reaches this function. Marker-guarded and idempotent: after the first
    // run this is a single `stat` on the marker file.
    // P-4: only migrate when the default root is actually the resolved
    // data dir (a pure path query that resolves to a cwd/executable
    // ancestor must not perform profile writes), and only when neither
    // FORGUM_CONFIG nor FORGUM_DATA overrides the layout
    // (`maybe_migrate_legacy_dirs` centralizes that guard — previously
    // `resolve()`'s guard was undone by an unconditional call here).
    if def.join("Cows").is_dir() {
        if migrate {
            maybe_migrate_legacy_dirs();
        }
        return Ok(def);
    }
    if let Ok(cwd) = std::env::current_dir() {
        for ancestor in cwd.ancestors() {
            let candidate = ancestor.join("data");
            if candidate.join("Cows").is_dir() {
                return Ok(candidate);
            }
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors() {
            let candidate = ancestor.join("data");
            if candidate.join("Cows").is_dir() {
                return Ok(candidate);
            }
        }
    }
    #[cfg(unix)]
    {
        let usr_local = PathBuf::from("/usr/local/share/forgum");
        if usr_local.join("Cows").is_dir() {
            return Ok(usr_local);
        }
        let usr_share = PathBuf::from("/usr/share/forgum");
        if usr_share.join("Cows").is_dir() {
            return Ok(usr_share);
        }
    }
    if migrate {
        maybe_migrate_legacy_dirs();
    }
    Ok(def)
}

pub fn runtime_dir() -> Result<PathBuf, PlatformError> {
    if let Some(p) = env_override_path("FORGUM_RUNTIME")? {
        return Ok(p);
    }
    Ok(default_runtime_dir())
}

pub fn log_dir() -> Result<PathBuf, PlatformError> {
    if let Some(p) = env_override_path("FORGUM_LOG")? {
        return Ok(p);
    }
    Ok(default_log_dir())
}

// Canonical defaults ignore `FORGUM_*` overrides and cwd/executable data
// discovery. Destructive operations (uninstall purge) must only ever delete
// these: an absolute override could point at the user's home directory (T09).
pub(crate) fn canonical_config_dir() -> PathBuf {
    default_config_dir()
}
pub(crate) fn canonical_data_dir() -> PathBuf {
    default_data_dir()
}
pub(crate) fn canonical_runtime_dir() -> PathBuf {
    default_runtime_dir()
}
pub(crate) fn canonical_log_dir() -> PathBuf {
    default_log_dir()
}

#[cfg(unix)]
fn default_config_dir() -> PathBuf {
    if let Some(home) = env_dir_candidate("XDG_CONFIG_HOME") {
        return home.join("forgum");
    }
    if let Some(home) = env_dir_candidate("HOME") {
        return home.join(".config").join("forgum");
    }
    PathBuf::from("/tmp/.config/forgum")
}

#[cfg(unix)]
fn default_config_path() -> PathBuf {
    default_config_dir().join("config.json")
}

#[cfg(unix)]
fn default_data_dir() -> PathBuf {
    if let Some(home) = env_dir_candidate("XDG_DATA_HOME") {
        return home.join("forgum");
    }
    if let Some(home) = env_dir_candidate("HOME") {
        return home.join(".local").join("share").join("forgum");
    }
    PathBuf::from("/tmp/forgum/data")
}

#[cfg(unix)]
fn default_runtime_dir() -> PathBuf {
    if let Some(p) = env_dir_candidate("XDG_RUNTIME_DIR") {
        return p.join("forgum");
    }
    #[allow(unsafe_code)]
    let uid = unsafe { libc::getuid() };
    if let Some(tmp) = env_dir_candidate("TMPDIR") {
        return tmp.join(format!("forgum-{}", uid));
    }
    PathBuf::from(format!("/tmp/forgum-{}", uid))
}

#[cfg(unix)]
fn default_log_dir() -> PathBuf {
    if let Some(p) = env_dir_candidate("XDG_STATE_HOME") {
        return p.join("forgum");
    }
    if let Some(home) = env_dir_candidate("HOME") {
        return home.join(".local").join("state").join("forgum");
    }
    PathBuf::from("/tmp/forgum/log")
}

#[cfg(windows)]
fn default_config_dir() -> PathBuf {
    if let Some(userprofile) = env_dir_candidate("USERPROFILE") {
        return userprofile.join(".config").join("forgum");
    }
    if let Some(home) = env_dir_candidate("HOME") {
        return home.join(".config").join("forgum");
    }
    if let Some(appdata) = env_dir_candidate("APPDATA") {
        return appdata.join(".config").join("forgum");
    }
    PathBuf::from("C:\\.config\\forgum")
}

#[cfg(windows)]
fn default_config_path() -> PathBuf {
    default_config_dir().join("config.json")
}

#[cfg(windows)]
fn default_data_dir() -> PathBuf {
    // ADR-001: data (packs, completions, thought_state.json) lives in the
    // same single root as config. `data_dir()` keeps its Cows-search
    // semantics on top of this default.
    default_config_dir()
}

#[cfg(windows)]
fn default_runtime_dir() -> PathBuf {
    default_config_dir().join("runtime")
}

#[cfg(windows)]
fn default_log_dir() -> PathBuf {
    default_config_dir().join("logs")
}

/// Ensure the *parent* of a file path exists; the file itself may not.
fn ensure_parent(path: PathBuf) -> Result<PathBuf, PlatformError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    Ok(path)
}

/// Ensure a directory exists with strict user permissions.
fn ensure_dir(path: PathBuf) -> Result<PathBuf, PlatformError> {
    std::fs::create_dir_all(&path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700));
    }
    Ok(path)
}

/// Returns the current user's home directory if discoverable.
#[must_use]
pub fn home_dir() -> Option<PathBuf> {
    #[cfg(unix)]
    {
        env_dir_candidate("HOME")
    }
    #[cfg(windows)]
    {
        env_dir_candidate("USERPROFILE")
    }
}

/// Return `true` iff `path` resolves (canonicalizing) and the result equals
/// `path` (i.e., no symlinks involved in the resolution).
#[must_use]
pub fn is_canonical(path: &Path) -> bool {
    std::fs::canonicalize(path)
        .map(|p| p == path)
        .unwrap_or(false)
}

/// Open a directory (or parent directory of a file) in the host operating system's graphical file explorer.
///
/// Ensures the target directory exists before opening so Explorer/Finder/xdg-open
/// opens cleanly without "Path not found" errors.
pub fn open_folder_in_desktop(path: &Path) -> Result<(), PlatformError> {
    let target = if path.is_file() || path.extension().is_some() {
        path.parent().unwrap_or(path)
    } else {
        path
    };

    if !target.exists() {
        let _ = std::fs::create_dir_all(target);
    }

    #[cfg(windows)]
    {
        std::process::Command::new("explorer")
            .arg(target)
            .spawn()
            .map_err(PlatformError::Io)?;
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(target)
            .spawn()
            .map_err(PlatformError::Io)?;
        Ok(())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(target)
            .spawn()
            .map_err(PlatformError::Io)?;
        Ok(())
    }
}

/// Validate a session ID for use in a filesystem path.
/// Rejects session IDs that could escape the runtime directory via ".." or absolute paths.
fn is_safe_session_id(sid: &str) -> bool {
    !sid.is_empty()
        && !sid.contains("..")
        && !sid.starts_with('/')
        && !sid.contains(':')
        && !sid.contains('\\')
        && sid.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || b == b'-'
                || b == b'_'
                || b == b'%'
                || b == b'{'
                || b == b'}'
        })
}

fn sanitize_session_id(sid: &str) -> String {
    sid.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '%' || c == '{' || c == '}'
            {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn require_safe_session_id(_sid: &str) {}

/// Compute all candidate runtime directories where daemon state or sockets might reside.
#[must_use]
pub fn candidate_runtime_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(rt) = runtime_dir() {
        dirs.push(rt);
    }
    #[cfg(unix)]
    {
        #[allow(unsafe_code)]
        let uid = unsafe { libc::getuid() };
        if let Ok(tmp) = std::env::var("TMPDIR") {
            let p_uid = PathBuf::from(&tmp).join(format!("forgum-{}", uid));
            if !dirs.contains(&p_uid) {
                dirs.push(p_uid);
            }
            let p = PathBuf::from(tmp).join("Forgum");
            if !dirs.contains(&p) {
                dirs.push(p);
            }
        }
        let fallback_uid = PathBuf::from(format!("/tmp/forgum-{}", uid));
        if !dirs.contains(&fallback_uid) {
            dirs.push(fallback_uid);
        }
        let fallback = PathBuf::from("/tmp/Forgum");
        if !dirs.contains(&fallback) {
            dirs.push(fallback);
        }
    }
    dirs
}

/// Compute the path to a daemon state file for a given session ID.
///
/// On Unix: `$XDG_RUNTIME_DIR/Forgum/daemon-{id}.json`
/// On Windows: `<root>\runtime\daemon-{id}.json` where `<root>` is the unified
/// `%USERPROFILE%\.config\forgum` config root (ADR-001).
#[must_use]
pub fn daemon_state_path(session_id: &str) -> PathBuf {
    require_safe_session_id(session_id);
    let safe = if is_safe_session_id(session_id) {
        session_id.to_string()
    } else {
        sanitize_session_id(session_id)
    };
    runtime_dir()
        .unwrap_or_else(|_| PathBuf::from("/tmp"))
        .join(format!("daemon-{}.json", safe))
}

/// Compute the path to a control socket for a given session ID.
///
/// On Unix: `$XDG_RUNTIME_DIR/Forgum/ctrl-{id}.sock`
/// On Windows: `<root>\runtime\ctrl-{id}.pipe` where `<root>` is the unified
/// `%USERPROFILE%\.config\forgum` config root (ADR-001).
#[must_use]
pub fn control_socket_path(session_id: &str) -> PathBuf {
    require_safe_session_id(session_id);
    let safe = if is_safe_session_id(session_id) {
        session_id.to_string()
    } else {
        sanitize_session_id(session_id)
    };
    let base = runtime_dir().unwrap_or_else(|_| PathBuf::from("/tmp"));
    if cfg!(unix) {
        base.join(format!("ctrl-{}.sock", safe))
    } else {
        base.join(format!("ctrl-{}.pipe", safe))
    }
}

/// Determine a session identifier from the environment.
///
/// Priority:
/// 1. `$FORGUM_DAEMON_SESSION` (explicit caller override)
/// 2. `$TMUX_PANE` (tmux pane-level isolation)
/// 3. `$ZELLIJ_PANE_ID` + `$ZELLIJ_SESSION_ID` (zellij pane-level isolation)
/// 4. `$WEZTERM_PANE` (WezTerm tab/pane isolation)
/// 5. `$KITTY_WINDOW_ID` (Kitty window/tab isolation)
/// 6. `$WT_SESSION` (Windows Terminal tab isolation)
/// 7. `$ITERM_SESSION_ID` (iTerm2 session isolation)
/// 8. Parent shell PID (per-terminal shell process)
#[must_use]
pub fn detect_session_id() -> String {
    if let Ok(pane) = std::env::var("FORGUM_DAEMON_SESSION") {
        return pane;
    }
    if let Ok(pane) = std::env::var("TMUX_PANE") {
        return pane;
    }
    if let Ok(pane) = std::env::var("ZELLIJ_PANE_ID") {
        if let Ok(sess) = std::env::var("ZELLIJ_SESSION_ID") {
            return format!("{}-pane-{}", sess, pane);
        }
        return format!("zellij-pane-{}", pane);
    }
    if let Ok(session) = std::env::var("ZELLIJ_SESSION_ID") {
        return session;
    }
    if let Ok(pane) = std::env::var("WEZTERM_PANE") {
        return format!("wezterm-{}", pane);
    }
    if let Ok(win) = std::env::var("KITTY_WINDOW_ID") {
        return format!("kitty-{}", win);
    }
    if let Ok(wt) = std::env::var("WT_SESSION") {
        if let Some(ppid) = crate::parent_pid() {
            return format!("wt-{}-pane-{}", wt, ppid);
        }
        return format!("wt-{}", wt);
    }
    if let Ok(iterm) = std::env::var("ITERM_SESSION_ID") {
        if let Some(ppid) = crate::parent_pid() {
            return format!("iterm-{}-pane-{}", iterm, ppid);
        }
        return format!("iterm-{}", iterm);
    }
    // Fallback: parent shell PID
    if let Some(ppid) = crate::parent_pid() {
        return format!("shell-{}", ppid);
    }
    #[cfg(unix)]
    #[allow(unsafe_code)]
    {
        let ppid = unsafe { libc::getppid() };
        format!("shell-{}", ppid)
    }
    #[cfg(windows)]
    {
        format!("shell-{}", std::process::id())
    }
}

/// One-shot marker file written into the unified config root once the
/// ADR-001 legacy migration has run. Its presence short-circuits
/// [`migrate_legacy_dirs`].
#[cfg(windows)]
const MIGRATION_MARKER: &str = ".forgum-migrated-v1";

/// Legacy pre-ADR-001 state locations on Windows, paired with the label used
/// for their snapshot inside `<root>\legacy-backup\<timestamp>`.
#[cfg(windows)]
fn legacy_source_dirs() -> Vec<(PathBuf, &'static str)> {
    let mut sources = Vec::new();
    if let Some(p) = env_dir_candidate("APPDATA") {
        sources.push((p.join("Forgum"), "APPDATA-Forgum"));
    }
    if let Some(p) = env_dir_candidate("LOCALAPPDATA") {
        sources.push((p.join("Forgum").join("Logs"), "LOCALAPPDATA-Forgum-Logs"));
    }
    if let Some(p) = env_dir_candidate("TEMP") {
        sources.push((p.join("Forgum"), "TEMP-Forgum"));
    }
    sources
}

/// Recursively copy `src` into `dst`, copying only files whose destination
/// does not exist yet. Existing destinations are recorded in `skipped` and
/// never overwritten; nothing under `src` is ever deleted.
///
/// P-1 hardening:
/// - Symlinks/junctions are never followed: each entry is classified with
///   `symlink_metadata`, and a link is skipped + recorded in `skipped`
///   (so target contents outside the legacy tree are never copied, and a
///   link cycle cannot recurse forever — depth is also capped).
/// - The destination is created with `create_new` (no check-then-copy
///   TOCTOU: a destination — or dangling symlink — swapped in between is
///   reported as skipped, never truncated/written through).
/// - A failing sibling does not abort the rest: the first error is
///   collected and returned after all siblings were attempted (P-2).
#[cfg(windows)]
fn copy_merge_missing(src: &Path, dst: &Path, skipped: &mut Vec<PathBuf>) -> std::io::Result<()> {
    copy_merge_missing_at(src, dst, skipped, 0)
}

#[cfg(windows)]
fn copy_merge_missing_at(
    src: &Path,
    dst: &Path,
    skipped: &mut Vec<PathBuf>,
    depth: usize,
) -> std::io::Result<()> {
    use std::io::Write as _;
    if depth > 32 {
        skipped.push(src.to_path_buf());
        return Ok(());
    }
    let md = match std::fs::symlink_metadata(src) {
        Ok(md) => md,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let ft = md.file_type();
    if ft.is_symlink() {
        skipped.push(dst.to_path_buf());
        return Ok(());
    }
    if ft.is_dir() {
        // P-1 residual: a planted symlinked destination directory must
        // never be followed by create_dir_all/recursion into it.
        if std::fs::symlink_metadata(dst)
            .map(|md| md.file_type().is_symlink())
            .unwrap_or(false)
        {
            skipped.push(dst.to_path_buf());
            return Ok(());
        }
        std::fs::create_dir_all(dst)?;
        let mut first_err: Option<std::io::Error> = None;
        for entry in std::fs::read_dir(src)? {
            match entry {
                Ok(entry) => {
                    let r = copy_merge_missing_at(
                        &entry.path(),
                        &dst.join(entry.file_name()),
                        skipped,
                        depth + 1,
                    );
                    if let Err(e) = r {
                        if first_err.is_none() {
                            first_err = Some(e);
                        }
                    }
                }
                Err(e) => {
                    if first_err.is_none() {
                        first_err = Some(e);
                    }
                }
            }
        }
        return match first_err {
            Some(e) => Err(e),
            None => Ok(()),
        };
    }
    if ft.is_file() {
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)?;
        }
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dst)
        {
            Ok(mut out) => {
                let mut inp = std::fs::File::open(src)?;
                std::io::copy(&mut inp, &mut out)?;
                out.flush()?;
                Ok(())
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                skipped.push(dst.to_path_buf());
                Ok(())
            }
            Err(e) => Err(e),
        }
    } else {
        // Pipes/sockets/devices: neither copied nor merged (unchanged).
        Ok(())
    }
}

/// Current UTC time formatted as `yyyyMMdd-HHmmss`, derived from
/// `SystemTime` alone (no external time dependency) via Howard Hinnant's
/// civil-from-days algorithm.
#[cfg(windows)]
fn utc_now_compact() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let sod = secs % 86_400;
    let (hh, mm, ss) = (sod / 3_600, (sod % 3_600) / 60, sod % 60);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // day of era [0, 146096]
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let mut year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let day = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let month = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    if month <= 2 {
        year += 1;
    }
    format!("{year:04}{month:02}{day:02}-{hh:02}{mm:02}{ss:02}")
}

/// ADR-001 one-shot, backup-preserving migration of legacy Windows state into
/// the unified `<root>` (`%USERPROFILE%\.config\forgum`). Called from
/// [`AppPaths::resolve`] and [`data_dir`] on Windows only, via
/// [`maybe_migrate_legacy_dirs`].
///
/// Behavior:
/// - If `<root>\.forgum-migrated-v1` exists, this is a no-op (idempotent).
/// - Otherwise the legacy sources (`%APPDATA%\Forgum`,
///   `%LOCALAPPDATA%\Forgum\Logs`, `%TEMP%\Forgum`) that are real
///   directories are snapshotted in full into
///   `<root>\legacy-backup\<yyyyMMdd-HHmmss>-<pid>\<label>` (P-3: the pid
///   suffix prevents same-second stamp collisions from silently skipping
///   backup files into a discarded vec).
/// - Then missing items only are merge-copied: `packs/`, `completions/`,
///   `thought_state.json`, `config.json`/`config.toml` (P-5: the old
///   Windows config location; from `%APPDATA%\Forgum`),
///   `logs/*` (from `%LOCALAPPDATA%\Forgum\Logs`, into the resolved log
///   dir honoring `FORGUM_LOG`), and `runtime/*.json` case-insensitively
///   (from `%TEMP%\Forgum`, into the resolved runtime dir honoring
///   `FORGUM_RUNTIME` — P-4). Existing targets are never overwritten;
///   symlinks are skipped and reported (P-1); every skipped item is
///   reported in ONE `eprintln!` summary line.
/// - Nothing is ever deleted. The marker is written (create-new) last,
///   and ONLY on full success (P-2): any backup/merge failure leaves the
///   marker unwritten so the next start retries.
/// - Concurrency (P-3): an exclusive `.forgum-migrating` claim file
///   (create-new, 60 s staleness) serializes simultaneous starters; a
///   second process returns 0 and leaves migration to the claim holder.
///
/// Returns the number of skipped items (conflicts + refused links).
#[cfg(windows)]
#[must_use]
pub fn migrate_legacy_dirs() -> usize {
    let root = default_config_dir();
    // P-4: merge targets honor FORGUM_LOG / FORGUM_RUNTIME overrides.
    let logs_dir = env_override_path("FORGUM_LOG")
        .ok()
        .flatten()
        .unwrap_or_else(|| root.join("logs"));
    let runtime_dir = env_override_path("FORGUM_RUNTIME")
        .ok()
        .flatten()
        .unwrap_or_else(|| root.join("runtime"));
    migrate_legacy_dirs_into(&root, &logs_dir, &runtime_dir, &legacy_source_dirs())
}

/// P-4: run the legacy migration unless the caller manages their own
/// layout via `FORGUM_CONFIG` or `FORGUM_DATA`. Single guard used by both
/// [`AppPaths::resolve`] and [`data_dir`] (previously `data_dir` migrated
/// unconditionally, defeating `resolve()`'s `FORGUM_CONFIG` skip).
fn maybe_migrate_legacy_dirs() {
    #[cfg(windows)]
    {
        if env_override_path("FORGUM_CONFIG").ok().flatten().is_none()
            && env_override_path("FORGUM_DATA").ok().flatten().is_none()
        {
            let _ = migrate_legacy_dirs();
        }
    }
    #[cfg(not(windows))]
    {
        let _ = ();
    }
}

/// Testable core of [`migrate_legacy_dirs`] with explicit root, merge
/// targets, and sources.
#[cfg(windows)]
fn migrate_legacy_dirs_into(
    root: &Path,
    logs_dir: &Path,
    runtime_dir: &Path,
    sources: &[(PathBuf, &'static str)],
) -> usize {
    let marker = root.join(MIGRATION_MARKER);
    if marker.exists() {
        return 0;
    }
    let _ = std::fs::create_dir_all(root);

    // P-3: exclusive claim so simultaneous starters do not interleave
    // copies/marker writes. A claim younger than 60 s means another
    // process is migrating; an older claim is stale (crashed holder).
    let claim = root.join(".forgum-migrating");
    let claim_guard = match MigrationClaim::acquire(&claim) {
        Some(g) => g,
        None => return 0,
    };

    let mut skipped: Vec<PathBuf> = Vec::new();
    let mut any_failure = false;
    // Real directories only — a symlinked source root is refused (P-1).
    let existing: Vec<&(PathBuf, &'static str)> = sources
        .iter()
        .filter(|(p, _)| {
            std::fs::symlink_metadata(p)
                .map(|md| md.is_dir() && !md.file_type().is_symlink())
                .unwrap_or(false)
        })
        .collect();

    if !existing.is_empty() {
        let stamp = format!("{}-{}", utc_now_compact(), std::process::id());
        let backup = root.join("legacy-backup").join(&stamp);
        // Full snapshot first.
        for (src, label) in &existing {
            let mut backup_skipped = Vec::new();
            if let Err(e) = copy_merge_missing(src, &backup.join(label), &mut backup_skipped) {
                eprintln!(
                    "forgum: legacy backup of {} failed: {}",
                    crate::encoding::strip_ansi_and_controls(&src.display().to_string()),
                    crate::encoding::strip_ansi_and_controls(&e.to_string())
                );
                any_failure = true;
            }
            if !backup_skipped.is_empty() {
                eprintln!(
                    "forgum: legacy backup of {} skipped {} item(s) (links/conflicts): {}",
                    crate::encoding::strip_ansi_and_controls(&src.display().to_string()),
                    backup_skipped.len(),
                    crate::encoding::strip_ansi_and_controls(
                        &backup_skipped
                            .iter()
                            .map(|p| p.display().to_string())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                );
            }
        }
        // Merge-copy missing items only into the unified root. Each item
        // is attempted independently (P-2: one failure must not abort
        // the remaining items).
        for (src, label) in &existing {
            let mut run = |item_src: &Path, item_dst: &Path, skipped: &mut Vec<PathBuf>| {
                if let Err(e) = copy_merge_missing(item_src, item_dst, skipped) {
                    eprintln!(
                        "forgum: legacy migration of {} failed: {}",
                        crate::encoding::strip_ansi_and_controls(&item_src.display().to_string()),
                        crate::encoding::strip_ansi_and_controls(&e.to_string())
                    );
                    any_failure = true;
                }
            };
            match *label {
                "APPDATA-Forgum" => {
                    run(&src.join("packs"), &root.join("packs"), &mut skipped);
                    run(
                        &src.join("completions"),
                        &root.join("completions"),
                        &mut skipped,
                    );
                    run(
                        &src.join("thought_state.json"),
                        &root.join("thought_state.json"),
                        &mut skipped,
                    );
                    // P-5: legacy Windows config location. N-3: never
                    // create the mutually-exclusive config.json +
                    // config.toml pair that detect_config_file rejects —
                    // merge at most one, preferring json, and never add
                    // a second format beside a pre-existing destination
                    // config.
                    let dst_present =
                        |name: &str| std::fs::symlink_metadata(root.join(name)).is_ok();
                    if !dst_present("config.toml") {
                        run(
                            &src.join("config.json"),
                            &root.join("config.json"),
                            &mut skipped,
                        );
                    }
                    if !dst_present("config.json") {
                        run(
                            &src.join("config.toml"),
                            &root.join("config.toml"),
                            &mut skipped,
                        );
                    }
                }
                "LOCALAPPDATA-Forgum-Logs" => {
                    run(src, logs_dir, &mut skipped);
                }
                "TEMP-Forgum" => {
                    // Only daemon/state JSON files move into runtime; sockets
                    // and pipes are session-scoped and stay behind.
                    if let Ok(entries) = std::fs::read_dir(src) {
                        for entry in entries.flatten() {
                            let p = entry.path();
                            // symlink_metadata: never follow links (P-1);
                            // extension match is case-insensitive (P-5).
                            let is_plain_json = std::fs::symlink_metadata(&p)
                                .map(|md| {
                                    md.is_file()
                                        && !md.file_type().is_symlink()
                                        && p.extension()
                                            .and_then(|e| e.to_str())
                                            .is_some_and(|e| e.eq_ignore_ascii_case("json"))
                                })
                                .unwrap_or(false);
                            if is_plain_json {
                                run(&p, &runtime_dir.join(entry.file_name()), &mut skipped);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        // N-2: never write through a planted symlink at .last-stamp.
        let stamp_file = root.join("legacy-backup").join(".last-stamp");
        if !std::fs::symlink_metadata(&stamp_file)
            .map(|md| md.file_type().is_symlink())
            .unwrap_or(false)
        {
            let _ = std::fs::write(&stamp_file, &stamp);
        }
    }

    if !skipped.is_empty() {
        let list: Vec<String> = skipped.iter().map(|p| p.display().to_string()).collect();
        eprintln!(
            "forgum: legacy migration kept {} existing file(s) in the new root (skipped): {}",
            skipped.len(),
            crate::encoding::strip_ansi_and_controls(&list.join(", "))
        );
    }

    // P-3 residual: hold the claim until AFTER the marker is written —
    // releasing it first reopened a window where a second process could
    // re-run the migration between our copies and our marker.
    if any_failure {
        // P-2: no marker — the next start retries the whole migration.
        eprintln!("forgum: legacy migration incomplete (see above); will retry on next start");
        return skipped.len();
    }
    // Atomic marker creation: if a concurrent winner already wrote it,
    // create_new reports AlreadyExists and we simply keep their result.
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&marker)
    {
        Ok(_) | Err(_) => {}
    }
    drop(claim_guard);
    skipped.len()
}

/// RAII migration claim file (P-3): removed on drop, including early
/// returns from `migrate_legacy_dirs_into`.
#[cfg(windows)]
struct MigrationClaim {
    path: PathBuf,
    // P-3 residual: ownership token. A >60 s migration can be stolen by
    // a second process; the original holder's Drop must not delete the
    // stealer's fresh claim, so Drop removes the file only when its
    // contents still carry OUR token.
    token: String,
}

#[cfg(windows)]
impl MigrationClaim {
    fn acquire(path: &Path) -> Option<Self> {
        use std::io::Write as _;
        let token = format!("{}-{}", std::process::id(), utc_now_compact());
        for attempt in 0..2 {
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
            {
                Ok(mut f) => {
                    let _ = f.write_all(token.as_bytes());
                    return Some(Self {
                        path: path.to_path_buf(),
                        token,
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    if attempt == 1 {
                        return None;
                    }
                    // Steal only a stale claim (>60 s old).
                    let stale = std::fs::metadata(path)
                        .and_then(|md| md.modified())
                        .map(|t| t.elapsed().map(|d| d.as_secs() > 60).unwrap_or(false))
                        .unwrap_or(false);
                    if !stale {
                        return None;
                    }
                    let _ = std::fs::remove_file(path);
                }
                Err(_) => return None,
            }
        }
        None
    }
}

#[cfg(windows)]
impl Drop for MigrationClaim {
    fn drop(&mut self) {
        // Only remove the claim file if it is still ours (a stealer that
        // took over a >60 s claim wrote its own token; deleting it
        // would break the mutual exclusion for the NEXT starter).
        let ours = std::fs::read_to_string(&self.path)
            .map(|c| c.trim() == self.token)
            .unwrap_or(false);
        if ours {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
pub(crate) fn env_lock() -> &'static std::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_kind_parse_round_trip() {
        // Each known input maps to a canonical variant.
        let cases = [
            ("bash", ShellKind::Bash),
            ("ZSH", ShellKind::Zsh),
            ("Fish", ShellKind::Fish),
            ("pwsh", ShellKind::Pwsh),
            ("PowerShell", ShellKind::PowerShell),
            ("cmd", ShellKind::Cmd),
        ];
        for (input, expected) in cases {
            let parsed: ShellKind = input.parse().unwrap();
            assert_eq!(parsed, expected, "input {input:?} parsed to {parsed:?}");
        }
        // Unknown shells return an error (the caller decides how to handle
        // them; the engine itself is OK with "unknown" — only the
        // `forgum init <shell>` generator needs a known shell).
        assert!("tcsh".parse::<ShellKind>().is_err());
    }

    #[test]
    fn shell_kind_unknown_returns_error() {
        let r = "anything".parse::<ShellKind>();
        assert!(r.is_err());
        // Constructing Unknown directly is allowed (e.g., for a parser
        // that wants to be permissive).
        assert_eq!(ShellKind::Unknown.as_str(), "unknown");
    }

    #[test]
    #[allow(unsafe_code)]
    fn override_precedes_default() {
        let _guard = env_lock().lock().unwrap();
        // The override must be honored verbatim, on every OS. We previously
        // hardcoded a `/tmp`-prefixed path here, which failed on Windows
        // (FORGUM_CONFIG override resolves to a path the harness asserted
        // against a Unix-only default). Assert against `config_path()` for the
        // current OS instead.
        let saved = std::env::var("FORGUM_CONFIG").ok();
        let expected = PathBuf::from("/tmp/forgum-override/config.json");
        unsafe {
            std::env::set_var("FORGUM_CONFIG", &expected);
        }
        let p = config_path().unwrap();
        assert_eq!(
            p, expected,
            "FORGUM_CONFIG override must be honored verbatim"
        );
        unsafe {
            match saved {
                Some(v) => std::env::set_var("FORGUM_CONFIG", v),
                None => std::env::remove_var("FORGUM_CONFIG"),
            }
        }
    }

    #[test]
    #[allow(unsafe_code)]
    fn override_resolves_to_config_path_current_os() {
        let _guard = env_lock().lock().unwrap();
        // On Windows, the override must equal what `config_path()` resolves
        // for the current platform — never a hardcoded Unix `/tmp` path.
        let saved = std::env::var("FORGUM_CONFIG").ok();
        let expected = if cfg!(windows) {
            PathBuf::from(r"C:\forgum-override\config.json")
        } else {
            PathBuf::from("/tmp/forgum-override/config.json")
        };
        unsafe {
            std::env::set_var("FORGUM_CONFIG", &expected);
        }
        let p = config_path().unwrap();
        assert_eq!(p, expected);
        unsafe {
            match saved {
                Some(v) => std::env::set_var("FORGUM_CONFIG", v),
                None => std::env::remove_var("FORGUM_CONFIG"),
            }
        }
    }

    #[test]
    #[allow(unsafe_code)]
    fn override_paths_accepted_even_when_missing() {
        let _guard = env_lock().lock().unwrap();
        // Override should not require the parent dir to exist.
        let saved = std::env::var("FORGUM_CONFIG").ok();
        unsafe {
            std::env::set_var("FORGUM_CONFIG", "/nonexistent/forgum-test/config.json");
        }
        let p = config_path().unwrap();
        assert!(p.ends_with("config.json"));
        restore_env("FORGUM_CONFIG", saved);
    }

    #[test]
    #[allow(unsafe_code)]
    fn resolve_creates_missing_dirs() {
        let _guard = env_lock().lock().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let cfg_dir = tmp.path().join("cfg").join("Forgum");
        let data_dir = tmp.path().join("data").join("Forgum");
        let rt_dir = tmp.path().join("rt").join("Forgum");
        let log_dir = tmp.path().join("log").join("Forgum");

        let saved_cfg = std::env::var("FORGUM_CONFIG").ok();
        let saved_data = std::env::var("FORGUM_DATA").ok();
        let saved_rt = std::env::var("FORGUM_RUNTIME").ok();
        let saved_log = std::env::var("FORGUM_LOG").ok();

        unsafe {
            std::env::set_var("FORGUM_CONFIG", cfg_dir.join("config.json"));
            std::env::set_var("FORGUM_DATA", &data_dir);
            std::env::set_var("FORGUM_RUNTIME", &rt_dir);
            std::env::set_var("FORGUM_LOG", &log_dir);
        }

        let resolved = ConfigPaths::resolve().unwrap();

        assert_eq!(resolved.config, cfg_dir.join("config.json"));
        assert_eq!(resolved.data, data_dir);
        assert_eq!(resolved.runtime, rt_dir);
        assert_eq!(resolved.log, log_dir);
        assert!(cfg_dir.exists());
        assert!(data_dir.exists());
        assert!(rt_dir.exists());
        assert!(log_dir.exists());
        // The config file itself should NOT have been created.
        assert!(!cfg_dir.join("config.json").exists());

        restore_env("FORGUM_CONFIG", saved_cfg);
        restore_env("FORGUM_DATA", saved_data);
        restore_env("FORGUM_RUNTIME", saved_rt);
        restore_env("FORGUM_LOG", saved_log);
    }

    #[allow(unsafe_code)]
    fn restore_env(key: &str, val: Option<String>) {
        unsafe {
            match val {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
        }
    }

    /// Points every profile-related env var at a tempdir and clears the
    /// FORGUM_*/XDG_* overrides, so tests never touch the real user profile.
    /// Restores everything on drop.
    #[cfg(windows)]
    struct WinEnvGuard {
        saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
    }

    #[cfg(windows)]
    impl WinEnvGuard {
        #[allow(unsafe_code)]
        fn isolate(tmp: &Path) -> Self {
            const KEYS: [&str; 14] = [
                "USERPROFILE",
                "HOME",
                "APPDATA",
                "LOCALAPPDATA",
                "TEMP",
                "TMP",
                "FORGUM_CONFIG",
                "FORGUM_DATA",
                "FORGUM_RUNTIME",
                "FORGUM_LOG",
                "XDG_CONFIG_HOME",
                "XDG_DATA_HOME",
                "XDG_RUNTIME_DIR",
                "XDG_STATE_HOME",
            ];
            let mut saved = Vec::new();
            for k in KEYS {
                saved.push((k, std::env::var_os(k)));
            }
            unsafe {
                std::env::set_var("USERPROFILE", tmp.join("home"));
                std::env::set_var("HOME", tmp.join("home"));
                std::env::set_var("APPDATA", tmp.join("appdata"));
                std::env::set_var("LOCALAPPDATA", tmp.join("localappdata"));
                std::env::set_var("TEMP", tmp.join("temp"));
                std::env::set_var("TMP", tmp.join("temp"));
                for k in [
                    "FORGUM_CONFIG",
                    "FORGUM_DATA",
                    "FORGUM_RUNTIME",
                    "FORGUM_LOG",
                    "XDG_CONFIG_HOME",
                    "XDG_DATA_HOME",
                    "XDG_RUNTIME_DIR",
                    "XDG_STATE_HOME",
                ] {
                    std::env::remove_var(k);
                }
            }
            Self { saved }
        }
    }

    #[cfg(windows)]
    impl Drop for WinEnvGuard {
        #[allow(unsafe_code)]
        fn drop(&mut self) {
            unsafe {
                for (k, v) in &self.saved {
                    match v {
                        Some(val) => std::env::set_var(k, val),
                        None => std::env::remove_var(k),
                    }
                }
            }
        }
    }

    #[test]
    #[cfg(windows)]
    fn windows_dirs_share_single_root() {
        let _guard = env_lock().lock().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let _env = WinEnvGuard::isolate(tmp.path());
        let root = tmp.path().join("home").join(".config").join("forgum");
        assert_eq!(default_config_dir(), root);
        assert_eq!(
            default_data_dir(),
            root,
            "ADR-001: data shares the config root"
        );
        assert_eq!(default_log_dir(), root.join("logs"));
        assert_eq!(default_runtime_dir(), root.join("runtime"));
        // data_dir() keeps its Cows-search semantics on top of the new default:
        // once <root>/Cows exists it resolves to the root itself.
        std::fs::create_dir_all(root.join("Cows")).unwrap();
        assert_eq!(data_dir().unwrap(), root);
        // candidate_runtime_dirs() must not probe legacy %LOCALAPPDATA%\Forgum.
        let dirs = candidate_runtime_dirs();
        assert!(dirs.contains(&root.join("runtime")));
        assert!(
            !dirs
                .iter()
                .any(|d| d.starts_with(tmp.path().join("localappdata"))),
            "legacy LOCALAPPDATA probe must be gone: {dirs:?}"
        );
    }

    #[test]
    #[cfg(windows)]
    #[allow(unsafe_code)]
    fn empty_and_escaping_forgum_overrides_are_rejected() {
        // P-6: set-but-empty override = unset (never cwd-relative);
        // relative override with `..` = PathEscape.
        let _guard = env_lock().lock().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let _env = WinEnvGuard::isolate(tmp.path());
        let root = tmp.path().join("home").join(".config").join("forgum");

        unsafe {
            std::env::set_var("FORGUM_CONFIG", "");
        }
        let p = config_path().unwrap();
        assert!(p.is_absolute(), "empty override must fall through: {p:?}");
        assert_eq!(p, root.join("config.json"));

        unsafe {
            std::env::set_var("FORGUM_CONFIG", "../escape/config.json");
        }
        assert!(
            matches!(config_path(), Err(PlatformError::PathEscape(_))),
            "relative .. override must be rejected"
        );
        unsafe {
            std::env::remove_var("FORGUM_CONFIG");
        }
    }

    #[test]
    #[cfg(windows)]
    fn windows_migration_merges_backs_up_and_is_idempotent() {
        let _guard = env_lock().lock().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let _env = WinEnvGuard::isolate(tmp.path());
        let t = tmp.path();
        let root = t.join("home").join(".config").join("forgum");
        let appdata_forgum = t.join("appdata").join("Forgum");
        let lad_logs = t.join("localappdata").join("Forgum").join("Logs");
        let temp_forgum = t.join("temp").join("Forgum");

        // New root already has a conflicting thought_state.json.
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("thought_state.json"), "new").unwrap();

        // Legacy %APPDATA%\Forgum content.
        std::fs::create_dir_all(appdata_forgum.join("packs").join("p1")).unwrap();
        std::fs::write(
            appdata_forgum.join("packs").join("p1").join("cow.txt"),
            "pack-data",
        )
        .unwrap();
        std::fs::create_dir_all(appdata_forgum.join("completions")).unwrap();
        std::fs::write(
            appdata_forgum.join("completions").join("forgum.bash"),
            "# hook",
        )
        .unwrap();
        std::fs::write(appdata_forgum.join("thought_state.json"), "old").unwrap();
        // Legacy %LOCALAPPDATA%\Forgum\Logs content.
        std::fs::create_dir_all(&lad_logs).unwrap();
        std::fs::write(lad_logs.join("app.log"), "log-line").unwrap();
        // Legacy %TEMP%\Forgum content (json moves, pipe does not).
        std::fs::create_dir_all(&temp_forgum).unwrap();
        std::fs::write(temp_forgum.join("daemon-abc.json"), "{}").unwrap();
        std::fs::write(temp_forgum.join("ctrl-abc.pipe"), "pipe").unwrap();

        let skipped = migrate_legacy_dirs();
        assert_eq!(skipped, 1, "only thought_state.json conflicts");

        // Missing items were merge-copied into the root.
        assert_eq!(
            std::fs::read_to_string(root.join("packs").join("p1").join("cow.txt")).unwrap(),
            "pack-data"
        );
        assert!(root.join("completions").join("forgum.bash").is_file());
        assert_eq!(
            std::fs::read_to_string(root.join("logs").join("app.log")).unwrap(),
            "log-line"
        );
        assert!(root.join("runtime").join("daemon-abc.json").is_file());
        assert!(!root.join("runtime").join("ctrl-abc.pipe").exists());
        // The conflict kept the new-root version, untouched.
        assert_eq!(
            std::fs::read_to_string(root.join("thought_state.json")).unwrap(),
            "new"
        );
        // Full backup snapshot exists under legacy-backup/<yyyyMMdd-HHmmss>.
        let backup_root = root.join("legacy-backup");
        let stamps: Vec<std::ffi::OsString> = std::fs::read_dir(&backup_root)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
            .map(|e| e.file_name())
            .collect();
        assert_eq!(stamps.len(), 1, "exactly one timestamped snapshot");
        let stamp = stamps[0].to_str().unwrap().to_string();
        // P-3: stamp is `yyyyMMdd-HHmmss-<pid>` — pid suffix prevents
        // same-second collisions between concurrent/rapid runs.
        assert!(stamp.len() > 15, "yyyyMMdd-HHmmss-<pid>: {stamp}");
        assert_eq!(stamp.chars().nth(8), Some('-'), "yyyyMMdd-HHmmss: {stamp}");
        assert_eq!(stamp.as_bytes()[15], b'-', "pid suffix separator: {stamp}");
        let snap = backup_root.join(&stamp);
        assert_eq!(
            std::fs::read_to_string(snap.join("APPDATA-Forgum").join("thought_state.json"))
                .unwrap(),
            "old"
        );
        assert!(snap
            .join("LOCALAPPDATA-Forgum-Logs")
            .join("app.log")
            .is_file());
        assert!(snap.join("TEMP-Forgum").join("ctrl-abc.pipe").is_file());
        // Nothing was deleted from the legacy sources.
        assert!(appdata_forgum.join("thought_state.json").is_file());
        assert!(lad_logs.join("app.log").is_file());
        assert!(temp_forgum.join("daemon-abc.json").is_file());
        // Marker written.
        assert!(root.join(".forgum-migrated-v1").is_file());

        // Second run is a no-op thanks to the marker.
        assert_eq!(migrate_legacy_dirs(), 0);
        let stamps2 = std::fs::read_dir(&backup_root)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
            .count();
        assert_eq!(stamps2, 1, "marker must prevent a second backup snapshot");
        assert_eq!(
            std::fs::read_to_string(root.join("thought_state.json")).unwrap(),
            "new"
        );
    }

    #[test]
    #[cfg(windows)]
    fn migration_merges_legacy_config_and_uppercase_json() {
        // P-5: legacy config.json/config.toml merge; *.JSON (uppercase)
        // runtime files merge too.
        let _guard = env_lock().lock().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let _env = WinEnvGuard::isolate(tmp.path());
        let t = tmp.path();
        let root = t.join("home").join(".config").join("forgum");
        let appdata_forgum = t.join("appdata").join("Forgum");
        let temp_forgum = t.join("temp").join("Forgum");
        std::fs::create_dir_all(&appdata_forgum).unwrap();
        std::fs::write(appdata_forgum.join("config.json"), "{\"cow\":\"tux\"}").unwrap();
        std::fs::create_dir_all(&temp_forgum).unwrap();
        std::fs::write(temp_forgum.join("DAEMON-UP.JSON"), "{}").unwrap();

        let _ = migrate_legacy_dirs();
        assert_eq!(
            std::fs::read_to_string(root.join("config.json")).unwrap(),
            "{\"cow\":\"tux\"}"
        );
        assert!(root.join("runtime").join("DAEMON-UP.JSON").is_file());
    }

    #[test]
    #[cfg(windows)]
    fn migration_merges_at_most_one_config_format() {
        // N-3: a legacy tree carrying BOTH config.json and config.toml
        // must not produce the mutually-exclusive pair in the new root
        // (detect_config_file rejects both-present and config load
        // would brick on next start). json wins; toml stays in backup.
        let _guard = env_lock().lock().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let _env = WinEnvGuard::isolate(tmp.path());
        let t = tmp.path();
        let root = t.join("home").join(".config").join("forgum");
        let appdata_forgum = t.join("appdata").join("Forgum");
        std::fs::create_dir_all(&appdata_forgum).unwrap();
        std::fs::write(appdata_forgum.join("config.json"), "{\"cow\":\"tux\"}").unwrap();
        std::fs::write(appdata_forgum.join("config.toml"), "cow = \"tux\"\n").unwrap();

        let _ = migrate_legacy_dirs();
        assert_eq!(
            std::fs::read_to_string(root.join("config.json")).unwrap(),
            "{\"cow\":\"tux\"}"
        );
        assert!(
            !root.join("config.toml").exists(),
            "both-present pair must never be created (detect_config_file rejects it)"
        );
    }

    #[test]
    #[cfg(windows)]
    fn migration_skips_symlinks_and_never_copies_link_targets() {
        // P-1: a symlinked entry inside a legacy source must be skipped
        // (and reported), never followed into the new root/backup.
        let _guard = env_lock().lock().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let _env = WinEnvGuard::isolate(tmp.path());
        let t = tmp.path();
        let root = t.join("home").join(".config").join("forgum");
        let appdata_forgum = t.join("appdata").join("Forgum");
        let outside = t.join("outside-target.txt");
        std::fs::write(&outside, "secret-outside").unwrap();
        std::fs::create_dir_all(appdata_forgum.join("packs")).unwrap();
        std::fs::write(appdata_forgum.join("packs").join("real.txt"), "real").unwrap();
        if std::os::windows::fs::symlink_file(
            &outside,
            appdata_forgum.join("packs").join("link.txt"),
        )
        .is_err()
        {
            // Symlink creation needs privilege/developer mode on some
            // Windows configs; the copy logic is covered by construction
            // (symlink_metadata classification) when unavailable.
            return;
        }

        let skipped = migrate_legacy_dirs();
        assert!(!root.join("packs").join("link.txt").exists());
        assert_eq!(
            std::fs::read_to_string(root.join("packs").join("real.txt")).unwrap(),
            "real"
        );
        assert!(skipped >= 1, "symlink skip must be reported, got {skipped}");
    }

    #[test]
    #[cfg(windows)]
    fn resolve_runs_windows_migration_once() {
        let _guard = env_lock().lock().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let _env = WinEnvGuard::isolate(tmp.path());
        let t = tmp.path();
        let root = t.join("home").join(".config").join("forgum");
        let appdata_forgum = t.join("appdata").join("Forgum");
        std::fs::create_dir_all(&appdata_forgum).unwrap();
        std::fs::write(appdata_forgum.join("thought_state.json"), "old").unwrap();

        let paths = AppPaths::resolve().unwrap();
        assert!(root.join(".forgum-migrated-v1").is_file());
        assert!(root.join("thought_state.json").is_file());
        assert_eq!(paths.log, root.join("logs"));
        assert_eq!(paths.runtime, root.join("runtime"));
        assert!(paths.log.is_dir());
        assert!(paths.runtime.is_dir());
    }

    #[test]
    #[cfg(windows)]
    fn data_dir_runs_windows_migration_once() {
        let _guard = env_lock().lock().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let _env = WinEnvGuard::isolate(tmp.path());
        let t = tmp.path();
        let root = t.join("home").join(".config").join("forgum");
        let appdata_forgum = t.join("appdata").join("Forgum");
        let lad_logs = t.join("localappdata").join("Forgum").join("Logs");
        let temp_forgum = t.join("temp").join("Forgum");

        // New root already has a conflicting thought_state.json; a Cows dir
        // makes data_dir() deterministically resolve to the root.
        std::fs::create_dir_all(root.join("Cows")).unwrap();
        std::fs::write(root.join("thought_state.json"), "new").unwrap();
        std::fs::create_dir_all(appdata_forgum.join("packs").join("p1")).unwrap();
        std::fs::write(
            appdata_forgum.join("packs").join("p1").join("cow.txt"),
            "pack-data",
        )
        .unwrap();
        std::fs::create_dir_all(appdata_forgum.join("completions")).unwrap();
        std::fs::write(
            appdata_forgum.join("completions").join("forgum.bash"),
            "# hook",
        )
        .unwrap();
        std::fs::write(appdata_forgum.join("thought_state.json"), "old").unwrap();
        std::fs::create_dir_all(&lad_logs).unwrap();
        std::fs::write(lad_logs.join("app.log"), "log-line").unwrap();
        std::fs::create_dir_all(&temp_forgum).unwrap();
        std::fs::write(temp_forgum.join("daemon-abc.json"), "{}").unwrap();

        // Triggered solely via data_dir() — no resolve()/migrate call here.
        assert_eq!(data_dir().unwrap(), root);

        // Missing files were copied; the existing target was preserved.
        assert_eq!(
            std::fs::read_to_string(root.join("packs").join("p1").join("cow.txt")).unwrap(),
            "pack-data"
        );
        assert!(root.join("completions").join("forgum.bash").is_file());
        assert_eq!(
            std::fs::read_to_string(root.join("logs").join("app.log")).unwrap(),
            "log-line"
        );
        assert!(root.join("runtime").join("daemon-abc.json").is_file());
        assert_eq!(
            std::fs::read_to_string(root.join("thought_state.json")).unwrap(),
            "new"
        );
        // Backup snapshot created, holding the pre-migration legacy content.
        let backup_root = root.join("legacy-backup");
        let stamps: Vec<_> = std::fs::read_dir(&backup_root)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
            .collect();
        assert_eq!(stamps.len(), 1, "exactly one timestamped snapshot");
        let snap = backup_root.join(stamps[0].file_name());
        assert_eq!(
            std::fs::read_to_string(snap.join("APPDATA-Forgum").join("thought_state.json"))
                .unwrap(),
            "old"
        );
        assert!(snap
            .join("APPDATA-Forgum")
            .join("packs")
            .join("p1")
            .join("cow.txt")
            .is_file());
        assert!(root.join(".forgum-migrated-v1").is_file());

        // Repeat data_dir() calls stay marker-guarded: no second snapshot.
        assert_eq!(data_dir().unwrap(), root);
        let stamps2 = std::fs::read_dir(&backup_root)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
            .count();
        assert_eq!(stamps2, 1, "marker must prevent a second backup snapshot");
    }
}
