//! Complete Uninstallation Engine supporting Soft and Purge methods.
//!
//! # Methods
//! - [`UninstallMode::Soft`]:
//!   Uninstalls binary from disk and PATH, excises shell hooks and completions,
//!   deletes completions scripts, but PRESERVES user configurations (`~/.config/forgum/`),
//!   custom mascot cows, themes, and preferences for future reinstallation.
//!
//! - [`UninstallMode::Purge`]:
//!   Clean slate removal. Performs all Soft actions, and permanently removes
//!   configuration, cache, logs, data, runtime sockets, and daemon states.

use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::process::Command;

use crate::shell::{uninstall_all_shell_integrations, Shell};

/// Uninstallation operational mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UninstallMode {
    /// Soft uninstall: remove binary and hooks, keep user configs and custom cows.
    Soft,
    /// Purge uninstall: clean slate, delete binary, hooks, configs, cache, and logs.
    Purge,
}

impl UninstallMode {
    pub fn title(self) -> &'static str {
        match self {
            UninstallMode::Soft => "Soft Uninstall (Preserve Configurations & Custom Cows)",
            UninstallMode::Purge => "Purge Uninstall (Clean Slate — Remove Everything)",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            UninstallMode::Soft => {
                "Removes Forgum from PATH, strips shell hooks and completions, \
                 and removes binaries, but retains ~/.config/forgum so your settings \
                 and custom mascots remain intact."
            }
            UninstallMode::Purge => {
                "Completely erases all Forgum files, binaries, shell hooks, \
                 completions, configuration directory, logs, cache, and runtime daemons."
            }
        }
    }
}

/// Comprehensive report generated after uninstallation.
#[derive(Debug, Clone)]
pub struct UninstallReport {
    pub mode: UninstallMode,
    pub shells_cleaned: Vec<(Shell, bool)>,
    pub completions_removed: bool,
    pub path_cleaned: bool,
    pub binary_removed: bool,
    pub config_removed: bool,
    pub data_removed: bool,
    pub logs_removed: bool,
    pub runtime_removed: bool,
    pub logs: Vec<String>,
    pub errors: Vec<String>,
}

/// CWE-150: every log/error string may embed env-derived paths and
/// OS error text. Neutralize control chars and collapse newlines so
/// reporters (CLI runner, TUI wizard) can never be line-forged or
/// OSC-injected by a hostile path/name.
fn sanitize_report_line(s: impl Into<String>) -> String {
    crate::encoding::strip_ansi_and_controls(&s.into())
        .replace(['\n', '\r', '\u{2028}', '\u{2029}'], " ")
}

/// P-7: recursively delete `dir` only if it is a real directory (never a
/// symlink — `remove_dir_all` on a symlink/junction must not be reached,
/// and a symlinked leaf is refused + reported instead). `expected_leaf`,
/// when set, must match the final path component case-insensitively, so
/// an env-derived path that resolves somewhere unexpected (empty env →
/// cwd-relative `Forgum`, `..` escapes) is never purge-deleted.
fn purge_remove_dir_all(
    dir: &Path,
    expected_leaf: Option<&str>,
    logs: &mut Vec<String>,
    errors: &mut Vec<String>,
) -> bool {
    let md = match std::fs::symlink_metadata(dir) {
        Ok(md) => md,
        Err(_) => return false,
    };
    if md.file_type().is_symlink() || !md.is_dir() {
        errors.push(format!(
            "Refusing to purge non-directory/symlink path: {}",
            dir.display()
        ));
        return false;
    }
    // P-7 residual: a filesystem root (or any path with no final
    // component, e.g. FORGUM_CONFIG=C:\x.json resolving its parent to
    // C:\) must never be recursively deleted.
    if dir.file_name().is_none() {
        errors.push(format!(
            "Refusing to purge filesystem-root path: {}",
            dir.display()
        ));
        return false;
    }
    if let Some(leaf) = expected_leaf {
        let actual = dir.file_name().and_then(|s| s.to_str()).unwrap_or_default();
        if !actual.eq_ignore_ascii_case(leaf) {
            errors.push(format!(
                "Refusing to purge {}: leaf '{actual}' != expected '{leaf}'",
                dir.display()
            ));
            return false;
        }
    }
    match std::fs::remove_dir_all(dir) {
        Ok(()) => {
            logs.push(format!("✓ Deleted directory: {}", dir.display()));
            true
        }
        Err(e) => {
            errors.push(format!("Cannot remove {}: {e}", dir.display()));
            false
        }
    }
}

/// Execute uninstallation according to the specified mode.
pub fn perform_uninstallation(mode: UninstallMode) -> UninstallReport {
    let mut logs = Vec::new();
    let mut errors = Vec::new();

    // 1. Excising shell integrations across all 15 supported shells
    let mut shells_cleaned = Vec::new();
    for (sh, res) in uninstall_all_shell_integrations() {
        match res {
            Ok(true) => {
                logs.push(format!("✓ Removed hooks & completions from {sh}"));
                shells_cleaned.push((sh, true));
            }
            Ok(false) => {
                shells_cleaned.push((sh, false));
            }
            Err(e) => {
                errors.push(format!("Failed unhooking {sh}: {e}"));
                shells_cleaned.push((sh, false));
            }
        }
    }

    // 2. Remove completions directory (~/.config/forgum/completions)
    let completions_removed = clean_completions_dir(&mut logs, &mut errors);

    // 3. Remove Forgum from User PATH
    let path_cleaned = remove_from_user_path(&mut logs, &mut errors);

    // 4. Remove binaries
    let binary_removed = remove_binaries(&mut logs, &mut errors);

    // 5. Purge mode actions
    let mut config_removed = false;
    let mut data_removed = false;
    let mut logs_removed = false;
    let mut runtime_removed = false;

    if mode == UninstallMode::Purge {
        logs.push("Purge mode active: excising user configuration, data, and cache...".to_string());

        // T09: never follow FORGUM_* overrides during a recursive purge. An
        // absolute override (FORGUM_DATA=$HOME) would otherwise delete an
        // arbitrary directory. Canonical defaults only.
        for var in [
            "FORGUM_CONFIG",
            "FORGUM_DATA",
            "FORGUM_LOG",
            "FORGUM_RUNTIME",
        ] {
            if std::env::var_os(var).is_some_and(|v| !v.is_empty()) {
                logs.push(format!(
                    "Note: {var} override is ignored during purge; remove that directory manually."
                ));
            }
        }

        // Unified config root (~/.config/forgum on every OS, incl. Windows — ADR-001)
        config_removed = purge_remove_dir_all(
            &crate::paths::canonical_config_dir(),
            None,
            &mut logs,
            &mut errors,
        );

        // Data directory (never trigger legacy migration during purge)
        data_removed = purge_remove_dir_all(
            &crate::paths::canonical_data_dir(),
            None,
            &mut logs,
            &mut errors,
        );

        // Log directory
        logs_removed = purge_remove_dir_all(
            &crate::paths::canonical_log_dir(),
            None,
            &mut logs,
            &mut errors,
        );

        // Runtime directory
        runtime_removed = purge_remove_dir_all(
            &crate::paths::canonical_runtime_dir(),
            None,
            &mut logs,
            &mut errors,
        );

        // Legacy pre-ADR-001 split roots (Windows only): %APPDATA%\Forgum,
        // %LOCALAPPDATA%\Forgum (incl. Logs), %TEMP%\Forgum.
        // P-7: env-derived paths via the shared paths catalog helper
        // (non-Unicode preserved, empty/`..`-relative rejected) — never
        // `env::var` + unchecked remove_dir_all.
        #[cfg(windows)]
        {
            let mut legacy: Vec<PathBuf> = Vec::new();
            if let Some(a) = crate::paths::env_dir_candidate("APPDATA") {
                legacy.push(a.join("Forgum"));
            }
            if let Some(l) = crate::paths::env_dir_candidate("LOCALAPPDATA") {
                legacy.push(l.join("Forgum"));
            }
            if let Some(t) = crate::paths::env_dir_candidate("TEMP") {
                legacy.push(t.join("Forgum"));
            }
            for dir in legacy {
                let _ = purge_remove_dir_all(&dir, Some("Forgum"), &mut logs, &mut errors);
            }
        }
    } else {
        logs.push("Soft mode active: preserved configuration in ~/.config/forgum/".to_string());
    }

    let logs = logs.into_iter().map(sanitize_report_line).collect();
    let errors = errors.into_iter().map(sanitize_report_line).collect();
    UninstallReport {
        mode,
        shells_cleaned,
        completions_removed,
        path_cleaned,
        binary_removed,
        config_removed,
        data_removed,
        logs_removed,
        runtime_removed,
        logs,
        errors,
    }
}

/// Delete the completions directory ~/.config/forgum/completions/
fn clean_completions_dir(logs: &mut Vec<String>, errors: &mut Vec<String>) -> bool {
    // Route through the purge guard (leaf must be `completions`, never
    // a symlink/root) instead of an unchecked exists()+remove_dir_all.
    if let Some(comp_dir) = Shell::Bash
        .completions_script_path()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
        return purge_remove_dir_all(&comp_dir, Some("completions"), logs, errors);
    }
    false
}

/// Strip Forgum install directory from the User PATH environment.
fn remove_from_user_path(logs: &mut Vec<String>, errors: &mut Vec<String>) -> bool {
    #[cfg(windows)]
    {
        let install_dir = match std::env::var("LOCALAPPDATA") {
            Ok(lad) => format!("{lad}\\Forgum"),
            Err(_) => return false,
        };

        let escaped_target = install_dir.replace('\'', "''");
        let script = format!(
            "$target = '{escaped_target}'; \
             $curr = [Environment]::GetEnvironmentVariable('PATH', 'User'); \
             if ($curr) {{ \
                 $parts = $curr -split ';' | Where-Object {{ $_ -and $_.TrimEnd('\\') -ne $target.TrimEnd('\\') }}; \
                 [Environment]::SetEnvironmentVariable('PATH', ($parts -join ';'), 'User'); \
             }}"
        );

        match Command::new("powershell.exe")
            .arg("-NoProfile")
            .arg("-NonInteractive")
            .arg("-Command")
            .arg(&script)
            .status()
        {
            Ok(s) if s.success() => {
                logs.push(format!("✓ Removed {} from User PATH", install_dir));
                true
            }
            Ok(s) => {
                errors.push(format!("PowerShell PATH removal returned exit code {s}"));
                false
            }
            Err(e) => {
                errors.push(format!("Failed to invoke PowerShell for PATH cleanup: {e}"));
                false
            }
        }
    }

    #[cfg(unix)]
    {
        let mut cleaned_any = false;
        if let Ok(home) = std::env::var("HOME") {
            let home_p = PathBuf::from(home);
            for rc_name in &[".bashrc", ".zshrc", ".bash_profile", ".profile"] {
                let rc_path = home_p.join(rc_name);
                if rc_path.is_file() {
                    if let Ok(content) = std::fs::read_to_string(&rc_path) {
                        let (cleaned, removed) = crate::shell::remove_delimited_block(
                            &content,
                            "# >>> forgum path >>>",
                            "# <<< forgum path <<<",
                        );
                        if removed {
                            if let Err(e) = std::fs::write(&rc_path, cleaned) {
                                errors.push(format!(
                                    "Failed to clean PATH from {}: {e}",
                                    rc_path.display()
                                ));
                            } else {
                                logs.push(format!(
                                    "✓ Removed Forgum PATH export from {}",
                                    rc_path.display()
                                ));
                                cleaned_any = true;
                            }
                        }
                    }
                }
            }
        }
        cleaned_any
    }
}

/// Remove Forgum binaries from common installation paths.
fn remove_binaries(logs: &mut Vec<String>, errors: &mut Vec<String>) -> bool {
    let mut any_removed = false;

    // Check if binary was managed by an external package manager (SEC-007 / BUG-015)
    let source = crate::package_manager::detect_installation_source();
    if source != crate::package_manager::PackageManager::DirectBinary {
        logs.push(format!(
            "Notice: Forgum was detected as installed via {} package manager. Run '{}' to cleanly reconcile system package records.",
            source.name(),
            source.uninstall_command()
        ));
    }

    // Collect candidate binary paths
    let mut candidate_paths: Vec<PathBuf> = Vec::new();

    #[cfg(windows)]
    {
        if let Ok(lad) = std::env::var("LOCALAPPDATA") {
            let forgum_dir = PathBuf::from(lad).join("Forgum");
            candidate_paths.push(forgum_dir.join("forgum-engine.exe"));
            candidate_paths.push(forgum_dir.join("forgum.exe"));
        }
    }

    #[cfg(unix)]
    {
        if let Ok(home) = std::env::var("HOME") {
            let home_p = PathBuf::from(home);
            candidate_paths.push(home_p.join(".local/bin/forgum-engine"));
            candidate_paths.push(home_p.join(".local/bin/forgum"));
            candidate_paths.push(home_p.join("bin/forgum-engine"));
            candidate_paths.push(home_p.join("bin/forgum"));
        }
        candidate_paths.push(PathBuf::from("/usr/local/bin/forgum-engine"));
        candidate_paths.push(PathBuf::from("/usr/local/bin/forgum"));
    }

    // Also include current running exe path
    if let Ok(curr_exe) = std::env::current_exe() {
        if !candidate_paths.contains(&curr_exe) {
            candidate_paths.push(curr_exe);
        }
    }

    for path in candidate_paths {
        if path.is_file() {
            #[cfg(windows)]
            {
                // If this is the currently executing process, rename to .del and schedule deletion
                let is_current = std::env::current_exe().map(|c| c == path).unwrap_or(false);
                if is_current {
                    let temp_del = path.with_extension("exe.del");
                    let _ = std::fs::rename(&path, &temp_del);
                    // Schedule background deletion after process termination if path is safe
                    let target_str = temp_del.to_string_lossy().to_string();
                    if !target_str.contains('&')
                        && !target_str.contains('%')
                        && !target_str.contains('^')
                    {
                        let _ = Command::new("cmd.exe")
                            .args([
                                "/C",
                                "ping 127.0.0.1 -n 2 > nul & del /F /Q",
                                &format!("\"{target_str}\""),
                            ])
                            .spawn();
                    }
                    logs.push(format!("✓ Scheduled binary deletion: {}", path.display()));
                    any_removed = true;
                    continue;
                }
            }

            match std::fs::remove_file(&path) {
                Ok(_) => {
                    logs.push(format!("✓ Deleted binary: {}", path.display()));
                    any_removed = true;
                }
                Err(e) => {
                    errors.push(format!("Could not delete binary {}: {e}", path.display()));
                }
            }
        }
    }

    any_removed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_report_line_strips_injection_and_collapses_newlines() {
        // OSC 52 clipboard write + CSI + BEL + CRLF + Unicode line separators:
        // none may survive into a report line.
        let poisoned = "removed C:\\temp\\\x1b]52;c;aGF2Zg==\x07evil\x1b[31m.log\r\nfake-log-line\u{2028}forged\u{2029}tail";
        let out = sanitize_report_line(poisoned.to_string());
        assert!(!out.contains('\x1b'), "escape bytes leaked: {out:?}");
        assert!(!out.contains('\x07'), "BEL leaked: {out:?}");
        assert!(
            !out.contains('\n') && !out.contains('\r'),
            "newlines leaked: {out:?}"
        );
        assert!(
            !out.contains('\u{2028}') && !out.contains('\u{2029}'),
            "unicode line sep leaked: {out:?}"
        );
        // The visible payload text may remain, but on ONE physical line.
        assert!(out.contains("fake-log-line"));
    }

    #[test]
    fn sanitize_report_line_plain_text_unchanged() {
        let plain = "Removed completions for bash (path C:\\Users\\haris\\.config\\forgum)";
        assert_eq!(sanitize_report_line(plain.to_string()), plain);
        assert_eq!(sanitize_report_line(String::new()), "");
    }

    #[test]
    fn mode_descriptions() {
        assert!(UninstallMode::Soft.title().contains("Soft"));
        assert!(UninstallMode::Purge.title().contains("Purge"));
        assert!(UninstallMode::Soft.description().contains(".config/forgum"));
        assert!(
            UninstallMode::Purge.description().contains("clean slate")
                || UninstallMode::Purge.description().contains("clean")
                || UninstallMode::Purge.description().contains("erases")
        );
    }

    #[test]
    fn purge_refuses_wrong_leaf_and_missing_paths() {
        // Serialize with paths.rs env-mutating tests: tempfile resolves
        // via process-wide TEMP, which WinEnvGuard rewrites in parallel.
        let _env_lock = crate::paths::env_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // P-7: env-derived paths with an unexpected leaf (e.g. empty
        // APPDATA collapsing to cwd-relative `Forgum` mismatches are
        // prevented at construction; here the leaf guard itself) and
        // non-existent paths must never reach remove_dir_all.
        let tmp = tempfile::tempdir().unwrap();
        let wrong = tmp.path().join("definitely-not-forgum");
        std::fs::create_dir_all(&wrong).unwrap();
        let (mut logs, mut errors) = (Vec::new(), Vec::new());
        assert!(!purge_remove_dir_all(
            &wrong,
            Some("Forgum"),
            &mut logs,
            &mut errors
        ));
        assert!(wrong.is_dir(), "refused path must survive");
        assert!(!errors.is_empty());

        let right = tmp.path().join("Forgum");
        std::fs::create_dir_all(&right).unwrap();
        assert!(purge_remove_dir_all(
            &right,
            Some("Forgum"),
            &mut logs,
            &mut errors
        ));
        assert!(!right.exists());
    }

    #[test]
    fn purge_refuses_filesystem_root() {
        // Serialize with paths.rs env-mutating tests (see sibling test).
        let _env_lock = crate::paths::env_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // P-7 residual: an env override resolving to a filesystem root
        // (no final component, e.g. FORGUM_CONFIG=C:\x.json -> parent
        // C:\) must be refused before any remove_dir_all.
        let tmp = tempfile::tempdir().unwrap();
        let root: PathBuf = tmp
            .path()
            .ancestors()
            .last()
            .map(Path::to_path_buf)
            .expect("temp path has a root ancestor");
        assert!(root.file_name().is_none(), "test root must have no leaf");
        let (mut logs, mut errors) = (Vec::new(), Vec::new());
        assert!(!purge_remove_dir_all(&root, None, &mut logs, &mut errors));
        assert!(
            errors.iter().any(|e| e.contains("filesystem-root")),
            "refusal must name the root guard: {errors:?}"
        );
        assert!(root.is_dir(), "root must survive");
    }
}
