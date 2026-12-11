//! Structured logging subsystem for Forgum.
//!
//! Features:
//! - Multi-sink logging: human-readable `forgum.log` + structured `forgum.jsonl`.
//! - Standard severity levels: `TRACE`, `DEBUG`, `INFO`, `WARN`, `ERROR`.
//! - High-performance append with ISO 8601 timestamps and thread targets.
//! - Beautiful ANSI table formatter for `forgum logs` and TUI viewer.
//! - Zero platform `#[cfg]` (all log directory discovery via `forgum_platform::log_dir()`).

use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::sync::Mutex;

use jiff::ZonedDateTime;
use serde::{Deserialize, Serialize};

/// Log severity level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum LogLevel {
    Trace = 0,
    Debug = 1,
    Info = 2,
    Warn = 3,
    Error = 4,
}

impl LogLevel {
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Trace => "TRACE",
            Self::Debug => "DEBUG",
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }

    #[must_use]
    pub fn from_str_loose(s: &str) -> Option<Self> {
        match s.trim().to_ascii_uppercase().as_str() {
            "TRACE" => Some(Self::Trace),
            "DEBUG" => Some(Self::Debug),
            "INFO" => Some(Self::Info),
            "WARN" | "WARNING" => Some(Self::Warn),
            "ERROR" | "ERR" => Some(Self::Error),
            _ => None,
        }
    }
}

/// A structured log entry with optional user and developer diagnostic hints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    pub timestamp: String,
    pub level: String,
    pub target: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub developer_hint: Option<String>,
}

impl Default for LogEntry {
    fn default() -> Self {
        Self {
            timestamp: String::new(),
            level: "INFO".to_string(),
            target: String::new(),
            message: String::new(),
            user_hint: None,
            developer_hint: None,
        }
    }
}

impl LogEntry {
    #[must_use]
    pub fn new(timestamp: String, level: String, target: String, message: String) -> Self {
        Self {
            timestamp,
            level,
            target,
            message,
            user_hint: None,
            developer_hint: None,
        }
    }
}

use std::sync::atomic::{AtomicU8, Ordering};

/// Global minimum log level threshold. Defaults to LogLevel::Info (2).
static LOG_THRESHOLD: AtomicU8 = AtomicU8::new(LogLevel::Info as u8);

/// Global logger lock to prevent write interleaving across threads.
static LOG_LOCK: Mutex<()> = Mutex::new(());

/// Set minimum logging severity threshold.
pub fn set_min_log_level(level: LogLevel) {
    LOG_THRESHOLD.store(level as u8, Ordering::Release);
}

/// Raw minimum log level for zero-overhead macro inspection.
#[inline(always)]
#[must_use]
pub fn min_log_level_raw() -> u8 {
    LOG_THRESHOLD.load(Ordering::Relaxed)
}

/// Get current logging severity threshold.
#[must_use]
pub fn get_min_log_level() -> LogLevel {
    match LOG_THRESHOLD.load(Ordering::Acquire) {
        0 => LogLevel::Trace,
        1 => LogLevel::Debug,
        2 => LogLevel::Info,
        3 => LogLevel::Warn,
        _ => LogLevel::Error,
    }
}

/// Log a message at the given level and target.
pub fn log(level: LogLevel, target: &str, message: &str) {
    log_diagnostic(level, target, message, None, None);
}

/// Rotates historical log files up to `max_generations` (e.g. .5 deleted, .4 -> .5, ..., .1 -> .2, active -> .1).
fn rotate_log_file(path: &std::path::Path, max_bytes: u64, max_generations: usize) {
    if let Ok(meta) = fs::metadata(path) {
        if meta.len() > max_bytes {
            let Some(parent) = path.parent() else { return };
            let Some(filename) = path.file_name().and_then(|f| f.to_str()) else {
                return;
            };

            for gen in (1..max_generations).rev() {
                let src = parent.join(format!("{filename}.{gen}"));
                let dst = parent.join(format!("{filename}.{}", gen + 1));
                if src.exists() {
                    let _ = fs::remove_file(&dst);
                    let _ = fs::rename(&src, &dst);
                }
            }
            let first_dst = parent.join(format!("{filename}.1"));
            let _ = fs::remove_file(&first_dst);
            let _ = fs::rename(path, &first_dst);
        }
    }
}

/// Log a structured message with explicit user remediation hint and developer context.
pub fn log_diagnostic(
    level: LogLevel,
    target: &str,
    message: &str,
    user_hint: Option<&str>,
    developer_hint: Option<&str>,
) {
    // O(1) atomic threshold check: return immediately with zero heap allocation
    if (level as u8) < LOG_THRESHOLD.load(Ordering::Relaxed) {
        return;
    }

    let now = ZonedDateTime::now();
    let timestamp_human = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        now.year(),
        now.month(),
        now.day(),
        now.hour(),
        now.minute(),
        now.second(),
        now.subsec_nanosecond() / 1_000_000
    );
    let timestamp_iso = now.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string();

    // C-3/S-1: sanitize at the write boundary too — the text log is a
    // single-line-per-entry sink re-emitted to terminals, so caller text
    // (e.g. an unsanitized cow name carrying OSC 52) must never reach the
    // log file raw, and embedded newlines must not forge log lines.
    let entry = LogEntry {
        timestamp: timestamp_iso,
        level: level.as_str().to_string(),
        target: crate::sanitize::terminal_text_single_line(target),
        message: crate::sanitize::terminal_text_single_line(message),
        user_hint: user_hint.map(crate::sanitize::terminal_text_single_line),
        developer_hint: developer_hint.map(crate::sanitize::terminal_text_single_line),
    };

    let Ok(log_dir) = forgum_platform::log_dir() else {
        return;
    };

    let Ok(_guard) = LOG_LOCK.lock() else {
        return;
    };

    if !log_dir.is_dir() {
        let _ = fs::create_dir_all(&log_dir);
    }

    const MAX_LOG_SIZE: u64 = 2 * 1024 * 1024; // 2 MB
    const MAX_GENERATIONS: usize = 2;

    // Rotate text and JSONL logs if size exceeds 2 MB (2 generations preserved)
    let text_path = log_dir.join("forgum.log");
    rotate_log_file(&text_path, MAX_LOG_SIZE, MAX_GENERATIONS);

    if let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&text_path)
    {
        let mut line = format!(
            "[{}] [{:<5}] [{}] {}",
            timestamp_human,
            level.as_str(),
            entry.target,
            entry.message
        );
        if let Some(ref uh) = entry.user_hint {
            line.push_str(&format!(" [USER: {uh}]"));
        }
        if let Some(ref dh) = entry.developer_hint {
            line.push_str(&format!(" [DEV: {dh}]"));
        }
        let _ = writeln!(file, "{line}");
    }

    // 2. JSONL log: {"timestamp":"...","level":"...","target":"...","message":"...", ...}
    let jsonl_path = log_dir.join("forgum.jsonl");
    rotate_log_file(&jsonl_path, MAX_LOG_SIZE, MAX_GENERATIONS);
    if let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&jsonl_path)
    {
        if let Ok(json) = serde_json::to_string(&entry) {
            let _ = writeln!(file, "{json}");
        }
    }
}

#[macro_export]
macro_rules! log_info {
    ($target:expr, $($arg:tt)*) => {
        if ($crate::logger::LogLevel::Info as u8) >= $crate::logger::min_log_level_raw() {
            $crate::logger::log($crate::logger::LogLevel::Info, $target, &format!($($arg)*))
        }
    };
}

#[macro_export]
macro_rules! log_warn {
    ($target:expr, $($arg:tt)*) => {
        if ($crate::logger::LogLevel::Warn as u8) >= $crate::logger::min_log_level_raw() {
            $crate::logger::log($crate::logger::LogLevel::Warn, $target, &format!($($arg)*))
        }
    };
}

#[macro_export]
macro_rules! log_error {
    ($target:expr, $($arg:tt)*) => {
        if ($crate::logger::LogLevel::Error as u8) >= $crate::logger::min_log_level_raw() {
            $crate::logger::log($crate::logger::LogLevel::Error, $target, &format!($($arg)*))
        }
    };
}

#[macro_export]
macro_rules! log_debug {
    ($target:expr, $($arg:tt)*) => {
        if ($crate::logger::LogLevel::Debug as u8) >= $crate::logger::min_log_level_raw() {
            $crate::logger::log($crate::logger::LogLevel::Debug, $target, &format!($($arg)*))
        }
    };
}

#[macro_export]
macro_rules! log_diag {
    ($lvl:expr, $target:expr, $msg:expr, $user_hint:expr, $dev_hint:expr) => {
        if ($lvl as u8) >= $crate::logger::min_log_level_raw() {
            $crate::logger::log_diagnostic($lvl, $target, $msg, Some($user_hint), Some($dev_hint))
        }
    };
}

/// Read recent log entries from the JSONL log file.
pub fn read_recent_logs(
    max_lines: usize,
    min_level: Option<LogLevel>,
) -> Result<Vec<LogEntry>, std::io::Error> {
    let log_dir = match forgum_platform::log_dir() {
        Ok(d) => d,
        Err(_) => return Ok(Vec::new()),
    };
    let jsonl_path = log_dir.join("forgum.jsonl");
    if !jsonl_path.is_file() {
        return Ok(Vec::new());
    }

    let file = fs::File::open(jsonl_path)?;
    let reader = BufReader::new(file);
    let mut ring: std::collections::VecDeque<LogEntry> =
        std::collections::VecDeque::with_capacity(if max_lines > 0 { max_lines } else { 128 });

    for line in reader.lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => continue,
        };
        if line.trim().is_empty() {
            continue;
        }
        if let Ok(entry) = serde_json::from_str::<LogEntry>(&line) {
            if let Some(min_lvl) = min_level {
                if let Some(lvl) = LogLevel::from_str_loose(&entry.level) {
                    if lvl < min_lvl {
                        continue;
                    }
                }
            }
            if max_lines > 0 && ring.len() >= max_lines {
                ring.pop_front();
            }
            ring.push_back(entry);
        }
    }

    Ok(ring.into())
}

/// Get the active log file paths.
pub fn get_log_paths() -> Option<(std::path::PathBuf, std::path::PathBuf, std::path::PathBuf)> {
    let dir = forgum_platform::log_dir().ok()?;
    let text = dir.join("forgum.log");
    let jsonl = dir.join("forgum.jsonl");
    Some((dir, text, jsonl))
}

/// Clear / truncate existing log files.
pub fn clear_logs() -> Result<(), std::io::Error> {
    let log_dir = match forgum_platform::log_dir() {
        Ok(d) => d,
        Err(_) => return Ok(()),
    };
    let Ok(_guard) = LOG_LOCK.lock() else {
        return Ok(());
    };

    let text_path = log_dir.join("forgum.log");
    let jsonl_path = log_dir.join("forgum.jsonl");
    if text_path.is_file() {
        fs::write(&text_path, "")?;
    }
    if jsonl_path.is_file() {
        fs::write(&jsonl_path, "")?;
    }
    Ok(())
}

/// Read the raw text log file in its entirety.
pub fn read_raw_log() -> Result<String, std::io::Error> {
    let log_dir = match forgum_platform::log_dir() {
        Ok(d) => d,
        Err(e) => return Err(std::io::Error::other(e.to_string())),
    };
    let text_path = log_dir.join("forgum.log");
    if !text_path.is_file() {
        return Ok(String::new());
    }
    fs::read_to_string(text_path)
}

/// Launch the user's default system editor or file explorer to inspect logs.
///
/// Priority:
/// 1. If `open_directory` is true, open the log directory in the host system file manager.
/// 2. If `open_directory` is false:
///    - Checks if Neovim (`nvim`) is available as the primary default editor.
///    - If found: opens the log file in Neovim.
///    - If not found: presents an informative notice encouraging Neovim installation,
///      and presents an interactive multi-choice menu allowing the user to pick an existing editor,
///      print the log paths, or dump raw contents.
pub fn open_log_in_system(open_directory: bool) -> Result<std::path::PathBuf, std::io::Error> {
    let (dir, text, jsonl) = get_log_paths().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "Unable to resolve forgum log directory",
        )
    })?;

    // Ensure directory exists
    let _ = fs::create_dir_all(&dir);

    let target_path = if open_directory || !text.is_file() {
        dir.clone()
    } else {
        text.clone()
    };

    if open_directory {
        forgum_platform::open_in_system_viewer(&target_path)?;
        return Ok(target_path);
    }

    // 1. Check if Neovim is available as the default editor
    if let Some(nvim) = forgum_platform::find_neovim() {
        println!("\x1b[1;36m>> Opening Forgum log in Neovim (default editor)...\x1b[0m\n");
        let status = forgum_platform::open_in_editor(&nvim, &target_path);
        match status {
            Ok(()) => {
                println!("\x1b[1;32m✓\x1b[0m Closed Forgum log viewer.");
                return Ok(target_path);
            }
            Err(e) => {
                eprintln!(
                    "\x1b[33mNotice: Neovim failed to launch ({e}). Falling back...\x1b[0m\n"
                );
            }
        }
    }

    // 2. Neovim was not found: show recommendation & request to install
    println!("\n\x1b[1;33m⚠️  Neovim ('nvim') was not found on your system.\x1b[0m");
    println!("\x1b[1;36m💡 Neovim is the recommended default editor for Forgum logs (syntax highlighting, folding, real-time tailing).\x1b[0m");
    println!("   \x1b[1;37mConsider installing Neovim for optimal log viewing:\x1b[0m");
    println!("     • Windows:  \x1b[1mscoop install neovim\x1b[0m   OR   \x1b[1mwinget install Neovim.Neovim\x1b[0m");
    println!("     • macOS:    \x1b[1mbrew install neovim\x1b[0m");
    println!("     • Linux:    \x1b[1msudo apt install neovim\x1b[0m   OR   \x1b[1msudo pacman -S neovim\x1b[0m\n");

    let available = forgum_platform::detect_installed_editors();
    let other_editors: Vec<_> = available
        .into_iter()
        .filter(|e| e.command != "nvim")
        .collect();

    let is_tty = forgum_platform::terminal::detect_capabilities().is_tty;
    if !is_tty {
        // Non-interactive fallback: display paths
        println!("\x1b[1;36m━━━ Forgum Log Paths ━━━\x1b[0m");
        println!(
            "  • Text Log:      {}",
            crate::sanitize::terminal_text(&target_path.display().to_string())
        );
        println!(
            "  • JSONL Log:     {}",
            crate::sanitize::terminal_text(&jsonl.display().to_string())
        );
        println!(
            "  • Log Directory: {}\n",
            crate::sanitize::terminal_text(&dir.display().to_string())
        );
        return Ok(target_path);
    }

    // 3. Interactive menu for available editors or path display
    println!("\x1b[1;37mSelect an action or available editor to view logs:\x1b[0m");
    for (idx, ed) in other_editors.iter().enumerate() {
        let num = idx + 1;
        let mode = if ed.is_terminal { "terminal" } else { "GUI" };
        println!(
            "  \x1b[1m[{num}]\x1b[0m Open with {} (`{}`) \x1b[90m[{mode}]\x1b[0m",
            crate::sanitize::terminal_text_single_line(ed.name),
            crate::sanitize::terminal_text_single_line(ed.command)
        );
    }
    println!(
        "  \x1b[1;32m[P]\x1b[0m Print absolute paths to log files and directory (Recommended)"
    );
    println!("  \x1b[1;36m[C]\x1b[0m Dump raw text log directly into terminal (cat)");
    println!("  \x1b[1;31m[S]\x1b[0m Skip / Cancel\n");
    print!("\x1b[1;33mSelect [P]: \x1b[0m");
    let _ = std::io::stdout().flush();

    let mut input = String::new();
    if std::io::stdin().read_line(&mut input).is_err() {
        return Ok(target_path);
    }
    let choice = input.trim().to_lowercase();

    if choice.is_empty() || choice == "p" || choice == "path" || choice == "paths" {
        println!("\n\x1b[1;36m━━━ Forgum Log Paths ━━━\x1b[0m");
        println!(
            "  • Text Log:      {}",
            crate::sanitize::terminal_text(&target_path.display().to_string())
        );
        println!(
            "  • JSONL Log:     {}",
            crate::sanitize::terminal_text(&jsonl.display().to_string())
        );
        println!(
            "  • Log Directory: {}\n",
            crate::sanitize::terminal_text(&dir.display().to_string())
        );
        return Ok(target_path);
    }

    if choice == "c" || choice == "cat" || choice == "raw" {
        println!(
            "\n\x1b[1;36m━━━ Forgum Raw Text Log ({}) ━━━\x1b[0m\n",
            crate::sanitize::terminal_text(&target_path.display().to_string())
        );
        if let Ok(content) = fs::read_to_string(&target_path) {
            // CWE-150: log content may contain attacker-controlled text (mascot
            // names, thoughts, CLI values) that was recorded before sanitizing;
            // neutralize it before dumping to the terminal.
            print!("{}", crate::sanitize::terminal_text(&content));
        } else {
            println!("\x1b[90m(Log file is empty)\x1b[0m");
        }
        println!();
        return Ok(target_path);
    }

    if choice == "s" || choice == "skip" || choice == "q" || choice == "cancel" {
        println!("\x1b[90mLog inspection cancelled.\x1b[0m\n");
        return Ok(target_path);
    }

    if let Ok(idx) = choice.parse::<usize>() {
        if idx >= 1 && idx <= other_editors.len() {
            let ed = &other_editors[idx - 1];
            println!(
                "\x1b[1;36m>> Opening Forgum log with {}...\x1b[0m\n",
                crate::sanitize::terminal_text_single_line(ed.name)
            );
            match forgum_platform::open_in_editor(ed, &target_path) {
                Ok(()) => {
                    println!(
                        "\x1b[1;32m✓\x1b[0m Closed Forgum log viewer ({})",
                        crate::sanitize::terminal_text_single_line(ed.name)
                    );
                    return Ok(target_path);
                }
                Err(e) => {
                    eprintln!(
                        "\x1b[1;31m✗ Failed to launch {}: {}\x1b[0m",
                        crate::sanitize::terminal_text_single_line(ed.name),
                        crate::sanitize::terminal_text_single_line(&e.to_string())
                    );
                }
            }
        }
    }

    // Default fallback
    println!("\n\x1b[1;36m━━━ Forgum Log Paths ━━━\x1b[0m");
    println!(
        "  • Text Log:      {}",
        crate::sanitize::terminal_text_single_line(&target_path.display().to_string())
    );
    println!(
        "  • JSONL Log:     {}",
        crate::sanitize::terminal_text_single_line(&jsonl.display().to_string())
    );
    println!(
        "  • Log Directory: {}\n",
        crate::sanitize::terminal_text_single_line(&dir.display().to_string())
    );

    Ok(target_path)
}

/// Filter entries by a case-insensitive query across message, target, and diagnostic hints.
pub fn filter_entries(entries: &[LogEntry], query: &str) -> Vec<LogEntry> {
    if query.trim().is_empty() {
        return entries.to_vec();
    }
    let q = query.to_lowercase();
    entries
        .iter()
        .filter(|e| {
            e.message.to_lowercase().contains(&q)
                || e.target.to_lowercase().contains(&q)
                || e.level.to_lowercase().contains(&q)
                || e.user_hint
                    .as_ref()
                    .is_some_and(|h| h.to_lowercase().contains(&q))
                || e.developer_hint
                    .as_ref()
                    .is_some_and(|h| h.to_lowercase().contains(&q))
        })
        .cloned()
        .collect()
}

/// Safely truncate a string to at most `max_bytes` without slicing inside a UTF-8 character boundary.
#[must_use]
pub fn safe_truncate_str(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        s
    } else {
        let mut idx = max_bytes;
        while idx > 0 && !s.is_char_boundary(idx) {
            idx -= 1;
        }
        &s[..idx]
    }
}

/// Format log entries into a high-visibility, dark-humored ANSI table.
pub fn format_log_table(entries: &[LogEntry]) -> String {
    if entries.is_empty() {
        return "\x1b[90m(No logs found in this pasture. The cows are suspiciously quiet.)\x1b[0m\n".to_string();
    }

    let mut out = String::new();
    out.push_str("\x1b[1;36m┌──────────────────────────┬───────┬──────────────────────┬────────────────────────────────────────────────────────┐\x1b[0m\n");
    out.push_str("\x1b[1;36m│\x1b[0m \x1b[1mTimestamp\x1b[0m                \x1b[1;36m│\x1b[0m \x1b[1mLevel\x1b[0m \x1b[1;36m│\x1b[0m \x1b[1mComponent\x1b[0m            \x1b[1;36m│\x1b[0m \x1b[1mEvent Message\x1b[0m                                          \x1b[1;36m│\x1b[0m\n");
    out.push_str("\x1b[1;36m├──────────────────────────┼───────┼──────────────────────┼────────────────────────────────────────────────────────┤\x1b[0m\n");

    for entry in entries {
        let level_color = match entry.level.as_str() {
            "ERROR" => "\x1b[1;31m", // bold red
            "WARN" => "\x1b[1;33m",  // bold yellow
            "INFO" => "\x1b[1;32m",  // bold green
            "DEBUG" => "\x1b[1;34m", // bold blue
            _ => "\x1b[90m",         // gray
        };

        // C-3: entries read back from disk may predate write-side
        // sanitization — sanitize every field at this terminal sink
        // (single-line) before truncating/formatting, never re-emit raw.
        let ts_clean = crate::sanitize::terminal_text_single_line(&entry.timestamp);
        let ts = safe_truncate_str(&ts_clean, 23);
        let target_clean = crate::sanitize::terminal_text_single_line(&entry.target);
        let target_display = safe_truncate_str(&target_clean, 20);
        let level_clean = crate::sanitize::terminal_text_single_line(&entry.level);
        let msg_clean = crate::sanitize::terminal_text_single_line(&entry.message);
        let msg_display = if msg_clean.len() > 54 {
            format!("{}...", safe_truncate_str(&msg_clean, 51))
        } else {
            msg_clean.clone()
        };

        out.push_str(&format!(
            "\x1b[1;36m│\x1b[0m {:<24} \x1b[1;36m│\x1b[0m {}{:<5}\x1b[0m \x1b[1;36m│\x1b[0m {:<20} \x1b[1;36m│\x1b[0m {:<54} \x1b[1;36m│\x1b[0m\n",
            ts,
            level_color,
            level_clean,
            target_display,
            msg_display
        ));
    }

    out.push_str("\x1b[1;36m└──────────────────────────┴───────┴──────────────────────┴────────────────────────────────────────────────────────┘\x1b[0m\n");
    out.push_str(&format!(
        "\x1b[90mTotal logs: {} | Log directory: {}\x1b[0m\n",
        entries.len(),
        crate::sanitize::terminal_text_single_line(
            &forgum_platform::log_dir()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| "unknown".to_string())
        )
    ));
    out.push_str("\x1b[90mAccess Commands: 'forgum logs -w' (stream) | 'forgum logs -o' (open in editor) | 'forgum logs -D' (triage bugs)\x1b[0m\n");
    out
}

/// Comprehensive diagnostic triage report generated from engine logs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticReport {
    pub total_logs: usize,
    pub errors_count: usize,
    pub warnings_count: usize,
    pub info_count: usize,
    pub debug_count: usize,
    pub active_issues: Vec<IssueSummary>,
    pub uprising_bugs: Vec<BugAnomaly>,
    pub user_action_items: Vec<String>,
    pub developer_action_items: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IssueSummary {
    pub severity: String,
    pub component: String,
    pub description: String,
    pub occurrences: usize,
    pub user_remediation: String,
    pub developer_context: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BugAnomaly {
    pub pattern: String,
    pub subsystem: String,
    pub frequency: usize,
    pub threat_level: String,
    pub suggested_fix: String,
}

/// Analyze a sequence of log entries to detect active issues, uprising bugs,
/// user-facing remediations, and developer focus targets.
pub fn diagnose_logs(entries: &[LogEntry]) -> DiagnosticReport {
    let mut errors_count = 0;
    let mut warnings_count = 0;
    let mut info_count = 0;
    let mut debug_count = 0;

    let mut cow_missing_count = 0;
    let mut dna_err_count = 0;
    let mut terminal_err_count = 0;
    let mut config_err_count = 0;
    let mut render_lag_count = 0;

    let mut active_issues = Vec::new();
    let mut user_action_items = Vec::new();
    let mut developer_action_items = Vec::new();

    for entry in entries {
        match entry.level.as_str() {
            "ERROR" => errors_count += 1,
            "WARN" => warnings_count += 1,
            "INFO" => info_count += 1,
            _ => debug_count += 1,
        }

        let is_anomaly_candidate = entry.level == "ERROR" || entry.level == "WARN";
        let msg_lower = entry.message.to_ascii_lowercase();

        if is_anomaly_candidate {
            if msg_lower.contains("missing cow")
                || msg_lower.contains("cannot find cow")
                || msg_lower.contains("fallback cow")
            {
                cow_missing_count += 1;
            }
            if msg_lower.contains("deserializ")
                || msg_lower.contains("invalid dna")
                || msg_lower.contains("schema error")
                || msg_lower.contains("corrupt animation")
            {
                dna_err_count += 1;
            }
            if msg_lower.contains("margin clamp")
                || msg_lower.contains("decstbm clamp")
                || msg_lower.contains("margin overflow")
            {
                terminal_err_count += 1;
            }
            if msg_lower.contains("conflict")
                || msg_lower.contains("config format conflict")
                || msg_lower.contains("invalid configuration")
            {
                config_err_count += 1;
            }
            if msg_lower.contains("frame drop")
                || msg_lower.contains("deadline miss")
                || msg_lower.contains("render stall")
            {
                render_lag_count += 1;
            }
        }

        // Collect custom diagnostic hints directly from entries
        if let (Some(ref uh), Some(ref dh)) = (&entry.user_hint, &entry.developer_hint) {
            active_issues.push(IssueSummary {
                severity: entry.level.clone(),
                component: entry.target.clone(),
                description: entry.message.clone(),
                occurrences: 1,
                user_remediation: uh.clone(),
                developer_context: dh.clone(),
            });
            if !user_action_items.contains(uh) {
                user_action_items.push(uh.clone());
            }
            if !developer_action_items.contains(dh) {
                developer_action_items.push(dh.clone());
            }
        }
    }

    let mut uprising_bugs = Vec::new();

    if cow_missing_count > 0 {
        uprising_bugs.push(BugAnomaly {
            pattern: "Mascot Art Lookup Failure".to_string(),
            subsystem: "cow.rs / MascotRegistry".to_string(),
            frequency: cow_missing_count,
            threat_level: if cow_missing_count > 3 { "HIGH".into() } else { "MEDIUM".into() },
            suggested_fix: "Check data/Cows/ catalog and cow name resolution fallback in crates/engine/src/cow.rs".into(),
        });
        user_action_items.push("Some requested mascots are missing. Run `forgum list animals` to view all available mascots.".into());
        developer_action_items.push(
            "Audit `cow.rs::resolve_cow_name` and verify `.cow` files exist in `data/Cows/`."
                .into(),
        );
    }

    if dna_err_count > 0 {
        uprising_bugs.push(BugAnomaly {
            pattern: "Animation DNA Schema Discrepancy".to_string(),
            subsystem: "dna.rs / AnimationsCatalog".to_string(),
            frequency: dna_err_count,
            threat_level: "HIGH".into(),
            suggested_fix: "Validate `animations.json` syntax and verify `BaseAnim` enum mappings in `crates/engine/src/dna.rs`".into(),
        });
        user_action_items.push("One or more creature animations had syntax errors and defaulted. Run `forgum doctor` to check integrity.".into());
        developer_action_items.push("Check `dna.rs::load_animations` deserializer logs and ensure `data/Cows/animations.json` matches `CowDna` struct.".into());
    }

    if terminal_err_count > 0 {
        uprising_bugs.push(BugAnomaly {
            pattern: "DECSTBM Scroll Margin Protocol Clamping".to_string(),
            subsystem: "engine_core.rs / TerminalProtocol".to_string(),
            frequency: terminal_err_count,
            threat_level: "MEDIUM".into(),
            suggested_fix: "Ensure overlay_rows is clamped against total terminal rows - 3 in `engine_core.rs:1053`".into(),
        });
        user_action_items.push("Terminal window is too small for split-scroll banner mode. Expand your terminal height.".into());
        developer_action_items.push(
            "Review DECSTBM scroll margin emission in `crates/engine/src/engine_core.rs`.".into(),
        );
    }

    if config_err_count > 0 {
        uprising_bugs.push(BugAnomaly {
            pattern: "Config Format Conflict or Mutual Exclusivity Violation".to_string(),
            subsystem: "paths.rs / Configuration".to_string(),
            frequency: config_err_count,
            threat_level: "MEDIUM".into(),
            suggested_fix:
                "Verify `detect_config_file` in `paths.rs` and cleanup logic in `tui/src/lib.rs`"
                    .into(),
        });
        user_action_items.push("Multiple config file formats exist in ~/.config/forgum/. Run `forgum config --tui` to consolidate into one format.".into());
        developer_action_items.push(
            "Ensure safe mutual exclusivity in `crates/platform/src/paths.rs::detect_config_file`."
                .into(),
        );
    }

    if render_lag_count > 0 {
        uprising_bugs.push(BugAnomaly {
            pattern: "SIM Thread Render Deadline Miss".to_string(),
            subsystem: "engine_core.rs / Scheduler".to_string(),
            frequency: render_lag_count,
            threat_level: "LOW".into(),
            suggested_fix: "Profile frame time in `SimState::tick` and consider lowering target FPS for high latency environments".into(),
        });
        user_action_items.push(
            "Terminal output is lagging. Run `forgum config set fps 30` to reduce GPU/CPU load."
                .into(),
        );
        developer_action_items.push(
            "Inspect SIM state framebuffer rendering pass in `crates/engine/src/engine_core.rs`."
                .into(),
        );
    }

    DiagnosticReport {
        total_logs: entries.len(),
        errors_count,
        warnings_count,
        info_count,
        debug_count,
        active_issues,
        uprising_bugs,
        user_action_items,
        developer_action_items,
    }
}

/// Format the diagnostic report into an executive-grade, dual User/Developer ANSI dashboard.
pub fn format_diagnostic_report(report: &DiagnosticReport) -> String {
    let mut out = String::new();

    let health_badge = if report.errors_count > 0 {
        "\x1b[1;41;37m CRITICAL ISSUES DETECTED \x1b[0m"
    } else if report.warnings_count > 0 || !report.uprising_bugs.is_empty() {
        "\x1b[1;43;30m WARNINGS / ANOMALIES DETECTED \x1b[0m"
    } else {
        "\x1b[1;42;30m HEALTHY & OPTIMAL \x1b[0m"
    };

    out.push_str(&format!(
        "\x1b[1;36m┏━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━┓\x1b[0m\n\
         \x1b[1;36m┃\x1b[0m  \x1b[1mFORGUM INTELLIGENT LOG DIAGNOSTICS & BUG TRIAGE\x1b[0m               {}  \x1b[1;36m┃\x1b[0m\n\
         \x1b[1;36m┣━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━┫\x1b[0m\n",
        health_badge
    ));

    out.push_str(&format!(
        "\x1b[1;36m┃\x1b[0m Total Events: \x1b[1m{:<5}\x1b[0m │ Errors: \x1b[1;31m{:<3}\x1b[0m │ Warnings: \x1b[1;33m{:<3}\x1b[0m │ Info: \x1b[1;32m{:<5}\x1b[0m │ Debug: \x1b[1;34m{:<5}\x1b[0m \x1b[1;36m┃\x1b[0m\n\
         \x1b[1;36m┣━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━┫\x1b[0m\n",
        report.total_logs, report.errors_count, report.warnings_count, report.info_count, report.debug_count
    ));

    // Section 1: User Guidance
    out.push_str("\x1b[1;36m┃\x1b[0m \x1b[1;32m▶ FOR THE USER: What's Going Wrong & How to Fix It\x1b[0m                                     \x1b[1;36m┃\x1b[0m\n");
    if report.user_action_items.is_empty() {
        out.push_str("\x1b[1;36m┃\x1b[0m  \x1b[90m✓ Everything is running smoothly. No corrective actions required.\x1b[0m                    \x1b[1;36m┃\x1b[0m\n");
    } else {
        for (i, action) in report.user_action_items.iter().enumerate() {
            let num = format!("{}. ", i + 1);
            // CWE-150: hints are derived from log content (externally influenced);
            // scrub before the terminal dashboard sink.
            let action_clean = crate::sanitize::terminal_text_single_line(action);
            let display = safe_truncate_str(&action_clean, 80);
            out.push_str(&format!(
                "\x1b[1;36m┃\x1b[0m  \x1b[1m{}{:<81}\x1b[0m\x1b[1;36m┃\x1b[0m\n",
                num, display
            ));
        }
    }

    out.push_str("\x1b[1;36m┣━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━┫\x1b[0m\n");

    // Section 2: Developer Radar (Uprising Bugs)
    out.push_str("\x1b[1;36m┃\x1b[0m \x1b[1;35m▶ FOR DEVELOPERS: Bug Radar & Uprising Subsystem Anomaly Triage\x1b[0m                         \x1b[1;36m┃\x1b[0m\n");
    if report.uprising_bugs.is_empty() && report.developer_action_items.is_empty() {
        out.push_str("\x1b[1;36m┃\x1b[0m  \x1b[90m✓ Zero anomalies detected in animation, render, and platform subsystems.\x1b[0m            \x1b[1;36m┃\x1b[0m\n");
    } else {
        for bug in &report.uprising_bugs {
            let threat_color = match bug.threat_level.as_str() {
                "HIGH" => "\x1b[1;31m",
                "MEDIUM" => "\x1b[1;33m",
                _ => "\x1b[1;34m",
            };
            out.push_str(&format!(
                "\x1b[1;36m┃\x1b[0m  • \x1b[1m{}\x1b[0m (Subsystem: \x1b[36m{}\x1b[0m | Threat: {}{}\x1b[0m | Count: {})\x1b[1;36m\n",
                crate::sanitize::terminal_text_single_line(&bug.pattern),
                crate::sanitize::terminal_text_single_line(&bug.subsystem),
                threat_color,
                crate::sanitize::terminal_text_single_line(&bug.threat_level),
                bug.frequency
            ));
            out.push_str(&format!(
                "\x1b[1;36m┃\x1b[0m    \x1b[90m↳ Code Fix: {}\x1b[0m\x1b[1;36m\n",
                crate::sanitize::terminal_text_single_line(&bug.suggested_fix)
            ));
        }
        for (i, dev_hint) in report.developer_action_items.iter().enumerate() {
            let num = format!("  [{}] ", i + 1);
            out.push_str(&format!(
                "\x1b[1;36m┃\x1b[0m  \x1b[33m{}{}\x1b[0m\n",
                num,
                crate::sanitize::terminal_text_single_line(dev_hint)
            ));
        }
    }

    // Section 3: GitHub Community Feedback & Bug Reporting Triage
    out.push_str("\x1b[1;36m┣━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━┫\x1b[0m\n");
    out.push_str("\x1b[1;36m┃\x1b[0m \x1b[1;33m▶ MAINTAINER SUPPORT & GITHUB ISSUE TRIAGE\x1b[0m                                             \x1b[1;36m┃\x1b[0m\n");
    if report.errors_count > 0 || !report.uprising_bugs.is_empty() {
        out.push_str("\x1b[1;36m┃\x1b[0m  \x1b[1;31m🐛 Found a Bug or Unexpected Behavior?\x1b[0m                                                \x1b[1;36m┃\x1b[0m\n");
        out.push_str("\x1b[1;36m┃\x1b[0m     Please open an issue on GitHub tagged with \x1b[1;31m[bug]\x1b[0m (label: 'bug'):                     \x1b[1;36m┃\x1b[0m\n");
        out.push_str("\x1b[1;36m┃\x1b[0m     \x1b[4;36mhttps://github.com/HKDevLoops/Forgum/issues/new?template=bug_report.md&labels=bug\x1b[0m     \x1b[1;36m┃\x1b[0m\n");
        out.push_str("\x1b[1;36m┃\x1b[0m     \x1b[90mTip: Attach the diagnostic block above or 'forgum log -o' to assist the maintainer.\x1b[0m    \x1b[1;36m┃\x1b[0m\n");
    } else {
        out.push_str("\x1b[1;36m┃\x1b[0m  \x1b[1;32m💡 Have Feedback, Praise, or Feature Ideas?\x1b[0m                                              \x1b[1;36m┃\x1b[0m\n");
        out.push_str("\x1b[1;36m┃\x1b[0m     We'd love to hear from you! Open an issue with tag \x1b[1;32m[feedback]\x1b[0m (label: 'feedback'):    \x1b[1;36m┃\x1b[0m\n");
        out.push_str("\x1b[1;36m┃\x1b[0m     \x1b[4;36mhttps://github.com/HKDevLoops/Forgum/issues/new?template=feature_request.md&labels=feedback\x1b[0m\x1b[1;36m┃\x1b[0m\n");
        out.push_str("\x1b[1;36m┃\x1b[0m     \x1b[90mYour feedback directly motivates the maintainer and team to keep improving Forgum!\x1b[0m     \x1b[1;36m┃\x1b[0m\n");
    }

    out.push_str("\x1b[1;36m┗━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━┛\x1b[0m\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_level_ordering() {
        assert!(LogLevel::Error > LogLevel::Warn);
        assert!(LogLevel::Warn > LogLevel::Info);
        assert!(LogLevel::Info > LogLevel::Debug);
        assert!(LogLevel::Debug > LogLevel::Trace);
    }

    #[test]
    fn format_log_table_renders_entries() {
        let entries = vec![
            LogEntry {
                timestamp: "2026-08-20T11:00:00.123Z".into(),
                level: "INFO".into(),
                target: "engine::core".into(),
                message: "Daemon initialized in background overlay".into(),
                user_hint: None,
                developer_hint: None,
            },
            LogEntry {
                timestamp: "2026-08-20T11:00:01.456Z".into(),
                level: "ERROR".into(),
                target: "engine::config".into(),
                message: "Multiple conflicting configs found".into(),
                user_hint: None,
                developer_hint: None,
            },
        ];
        let table = format_log_table(&entries);
        assert!(table.contains("engine::core"));
        assert!(table.contains("Multiple conflicting"));
    }

    #[test]
    fn format_diagnostic_report_strips_terminal_injection_from_hints() {
        use crate::sanitize::test_helpers::{assert_no_osc52_payload, poisoned};
        let report = DiagnosticReport {
            total_logs: 1,
            errors_count: 1,
            warnings_count: 0,
            info_count: 0,
            debug_count: 0,
            active_issues: vec![],
            uprising_bugs: vec![BugAnomaly {
                pattern: poisoned("frame desync"),
                subsystem: poisoned("renderer"),
                threat_level: poisoned("HIGH"),
                frequency: 3,
                suggested_fix: poisoned("clamp delta"),
            }],
            user_action_items: vec![poisoned("restart the daemon")],
            developer_action_items: vec![poisoned("audit the scheduler")],
        };
        let out = format_diagnostic_report(&report);
        assert_no_osc52_payload(&out);
        assert!(out.contains("frame desync"));
        assert!(out.contains("restart the daemon"));
        assert!(out.contains("audit the scheduler"));
    }

    #[test]
    fn format_log_table_neutralizes_osc52_and_newline_forgery() {
        use crate::sanitize::test_helpers::{assert_no_osc52_payload, OSC52_FIXTURE};
        let entries = vec![LogEntry {
            timestamp: format!("2026-08-20T11:00:00{OSC52_FIXTURE}"),
            level: format!("INFO{OSC52_FIXTURE}"),
            target: format!("tgt{OSC52_FIXTURE}\nFORGEDROW"),
            message: format!("hello{OSC52_FIXTURE}\nFORGEDLOG"),
            user_hint: None,
            developer_hint: None,
        }];
        let table = format_log_table(&entries);
        // The table legitimately emits its own ANSI styling, but no raw
        // OSC 52 payload may pass through, and the forged second line
        // must not appear at the start of a line.
        assert_no_osc52_payload(&table);
        assert!(!table.contains("\nFORGEDLOG"), "{table:?}");
        assert!(!table.contains("\nFORGEDROW"), "{table:?}");
        assert!(table.contains("FORGEDLOG"));
    }

    #[test]
    fn diagnose_logs_detects_uprising_bugs_and_remediations() {
        let entries = vec![
            LogEntry {
                timestamp: "2026-08-20T11:00:00.123Z".into(),
                level: "WARN".into(),
                target: "engine::dna".into(),
                message: "Animations.json deserialization failed for corrupted entry".into(),
                user_hint: None,
                developer_hint: None,
            },
            LogEntry {
                timestamp: "2026-08-20T11:00:01.456Z".into(),
                level: "ERROR".into(),
                target: "engine::cow".into(),
                message: "Missing cow template file: pegasus.cow not found".into(),
                user_hint: Some("Verify animal name with `forgum list animals`".into()),
                developer_hint: Some("Check `cow.rs::load_cow`".into()),
            },
        ];

        let diag = diagnose_logs(&entries);
        assert_eq!(diag.total_logs, 2);
        assert_eq!(diag.errors_count, 1);
        assert_eq!(diag.warnings_count, 1);
        assert!(!diag.uprising_bugs.is_empty());
        assert!(!diag.user_action_items.is_empty());
        assert!(!diag.developer_action_items.is_empty());

        let report = format_diagnostic_report(&diag);
        assert!(report.contains("FORGUM INTELLIGENT LOG DIAGNOSTICS"));
        assert!(report.contains("FOR THE USER"));
        assert!(report.contains("FOR DEVELOPERS"));
        assert!(report.contains("Mascot Art Lookup Failure"));
    }

    #[test]
    fn test_rotate_log_file_multi_generation() {
        let temp_dir = tempfile::tempdir().expect("tempdir");
        let log_file = temp_dir.path().join("forgum.log");

        // Write 100 bytes to log_file
        fs::write(&log_file, vec![b'A'; 100]).expect("write");

        // Threshold is 50 bytes, max 3 generations
        rotate_log_file(&log_file, 50, 3);
        assert!(!log_file.exists());
        assert!(temp_dir.path().join("forgum.log.1").exists());
        assert_eq!(
            fs::read(temp_dir.path().join("forgum.log.1"))
                .unwrap()
                .len(),
            100
        );

        // Write again to log_file
        fs::write(&log_file, vec![b'B'; 100]).expect("write B");
        rotate_log_file(&log_file, 50, 3);
        assert!(temp_dir.path().join("forgum.log.2").exists());
        assert_eq!(
            fs::read(temp_dir.path().join("forgum.log.2")).unwrap()[0],
            b'A'
        );
        assert_eq!(
            fs::read(temp_dir.path().join("forgum.log.1")).unwrap()[0],
            b'B'
        );

        // Write a 3rd time
        fs::write(&log_file, vec![b'C'; 100]).expect("write C");
        rotate_log_file(&log_file, 50, 3);
        assert!(temp_dir.path().join("forgum.log.3").exists());
        assert_eq!(
            fs::read(temp_dir.path().join("forgum.log.3")).unwrap()[0],
            b'A'
        );

        // Write a 4th time: .3 (original A) should be evicted because max_generations is 3
        fs::write(&log_file, vec![b'D'; 100]).expect("write D");
        rotate_log_file(&log_file, 50, 3);
        assert!(!temp_dir.path().join("forgum.log.4").exists());
        assert_eq!(
            fs::read(temp_dir.path().join("forgum.log.1")).unwrap()[0],
            b'D'
        );
        assert_eq!(
            fs::read(temp_dir.path().join("forgum.log.2")).unwrap()[0],
            b'C'
        );
        assert_eq!(
            fs::read(temp_dir.path().join("forgum.log.3")).unwrap()[0],
            b'B'
        );
    }

    #[test]
    fn test_safe_truncate_str_unicode_boundaries() {
        // Multi-byte emoji: 🐄 is 4 bytes: F0 9F 90 84
        let cow_str = "A 🐄 in the pasture";
        // Byte 3 is inside the emoji (bytes 2..6)
        let truncated = safe_truncate_str(cow_str, 3);
        assert_eq!(truncated, "A ");
        assert!(cow_str.is_char_boundary(truncated.len()));

        // Slicing exactly at boundary
        let truncated_exact = safe_truncate_str(cow_str, 6);
        assert_eq!(truncated_exact, "A 🐄");

        // Chinese multi-byte characters (3 bytes each)
        let cjk = "龙牛羊";
        let trunc_cjk = safe_truncate_str(cjk, 4);
        assert_eq!(trunc_cjk, "龙");
    }
}
