//! Terminal capability detection.
//!
//! Determines what the current terminal can render: truecolor (24-bit),
//! 256-color, or basic 8-color. Used by the color module to pick the right
//! escape-sequence flavor.

use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

/// Color depth tiers we can target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorLevel {
    /// Basic 8 colors (CGA-era palette).
    Ansi8,
    /// 256-color palette (xterm-256color).
    Ansi256,
    /// 24-bit truecolor (modern terminals: kitty, Alacritty, iTerm2, Windows Terminal).
    TrueColor,
}

impl ColorLevel {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ansi8 => "ansi8",
            Self::Ansi256 => "ansi256",
            Self::TrueColor => "truecolor",
        }
    }
}

/// Graphics protocol a terminal may support.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphicsCaps {
    /// No graphics protocol.
    None,
    /// DEC Sixel (`\x1bP...`).
    Sixel,
    /// Kitty graphics protocol (`\x1b_G...`).
    Kitty,
}

/// Known terminal emulator types and environments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalEmulator {
    /// Microsoft Windows Terminal (wt.exe) with ConPTY.
    WindowsTerminal,
    /// WezTerm terminal emulator (wezterm-gui / wezterm cli).
    WezTerm,
    /// Kitty GPU-accelerated terminal emulator.
    Kitty,
    /// Alacritty GPU-accelerated VT-standard terminal emulator.
    Alacritty,
    /// Ghostty GPU-accelerated VT-standard terminal emulator.
    Ghostty,
    /// iTerm2 macOS terminal emulator.
    ITerm2,
    /// Foot Wayland-native terminal emulator.
    Foot,
    /// GNOME Terminal and VTE-based terminals (Tilix, Terminator, XFCE Terminal, Guake).
    Vte,
    /// KDE Konsole and Qt-based terminals (Yakuake).
    Konsole,
    /// Traditional X11 / VT terminals (xterm).
    XTerm,
    /// Unicode rxvt (urxvt).
    Urxvt,
    /// MinTTY (Git Bash / Cygwin / MSYS2).
    Mintty,
    /// Apple macOS default Terminal.app.
    AppleTerminal,
    /// Legacy Windows Console Host (conhost.exe without modern ConPTY / VT margins).
    ConHost,
    /// Linux Virtual Console (Kernel VT driver / FBDev `/dev/tty1-6`).
    LinuxConsole,
    /// Headless serial console or hypervisor terminal.
    SerialConsole,
    /// Non-interactive or dumb terminal (`TERM=dumb`, raw pipe).
    Dumb,
    /// Generic ANSI/VT-compatible terminal emulator.
    GenericVt,
}

impl TerminalEmulator {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::WindowsTerminal => "Windows Terminal",
            Self::WezTerm => "WezTerm",
            Self::Kitty => "Kitty",
            Self::Alacritty => "Alacritty",
            Self::Ghostty => "Ghostty",
            Self::ITerm2 => "iTerm2",
            Self::Foot => "Foot",
            Self::Vte => "VTE (GNOME Terminal/Tilix)",
            Self::Konsole => "Konsole",
            Self::XTerm => "XTerm",
            Self::Urxvt => "urxvt",
            Self::Mintty => "Mintty",
            Self::AppleTerminal => "Apple Terminal",
            Self::ConHost => "Legacy Windows ConHost",
            Self::LinuxConsole => "Linux Virtual Console (TTY)",
            Self::SerialConsole => "Serial/Hypervisor Console",
            Self::Dumb => "Dumb / Non-TTY",
            Self::GenericVt => "Generic VT",
        }
    }

    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::WindowsTerminal => "windows_terminal",
            Self::WezTerm => "wezterm",
            Self::Kitty => "kitty",
            Self::Alacritty => "alacritty",
            Self::Ghostty => "ghostty",
            Self::ITerm2 => "iterm2",
            Self::Foot => "foot",
            Self::Vte => "vte",
            Self::Konsole => "konsole",
            Self::XTerm => "xterm",
            Self::Urxvt => "urxvt",
            Self::Mintty => "mintty",
            Self::AppleTerminal => "apple_terminal",
            Self::ConHost => "conhost",
            Self::LinuxConsole => "linux_console",
            Self::SerialConsole => "serial_console",
            Self::Dumb => "dumb",
            Self::GenericVt => "generic_vt",
        }
    }

    /// Whether this terminal honors DEC Set Top and Bottom Margins (`\x1b[top;bottom r`).
    #[must_use]
    pub const fn supports_decstbm(self) -> bool {
        match self {
            Self::WindowsTerminal
            | Self::WezTerm
            | Self::Kitty
            | Self::Alacritty
            | Self::Ghostty
            | Self::ITerm2
            | Self::Foot
            | Self::Vte
            | Self::Konsole
            | Self::XTerm
            | Self::Urxvt
            | Self::Mintty
            | Self::AppleTerminal
            | Self::GenericVt => true,
            Self::ConHost | Self::LinuxConsole | Self::SerialConsole | Self::Dumb => false,
        }
    }

    /// Whether this terminal supports DEC Set Left and Right Margins (`\x1b[?69h` + `\x1b[left;right s`).
    #[must_use]
    pub const fn supports_decslrm(self) -> bool {
        matches!(
            self,
            Self::WezTerm
                | Self::Alacritty
                | Self::Ghostty
                | Self::ITerm2
                | Self::Foot
                | Self::XTerm
        )
    }

    /// Whether this terminal honors DEC 2026 synchronized updates (`\x1b[?2026h`).
    #[must_use]
    pub const fn supports_sync_updates(self) -> bool {
        matches!(
            self,
            Self::WindowsTerminal
                | Self::WezTerm
                | Self::Kitty
                | Self::Ghostty
                | Self::ITerm2
                | Self::Foot
                | Self::Alacritty
                | Self::ConHost
        )
    }

    /// Whether an external native split-pane API or CLI command exists for this emulator.
    #[must_use]
    pub const fn native_split_available(self) -> bool {
        matches!(
            self,
            Self::WindowsTerminal | Self::WezTerm | Self::Kitty | Self::ITerm2
        )
    }

    /// Whether this terminal natively supports 24-bit TrueColor RGB.
    #[must_use]
    pub const fn supports_truecolor(self) -> bool {
        match self {
            Self::WindowsTerminal
            | Self::WezTerm
            | Self::Kitty
            | Self::Ghostty
            | Self::Alacritty
            | Self::Foot
            | Self::ITerm2
            | Self::Mintty
            | Self::Vte
            | Self::Konsole => true,
            Self::ConHost | Self::LinuxConsole | Self::SerialConsole | Self::Dumb => false,
            Self::AppleTerminal | Self::Urxvt | Self::XTerm | Self::GenericVt => false,
        }
    }

    /// Known hardware, virtualization, or firmware limitation notes.
    #[must_use]
    pub const fn limitation_notes(self) -> Option<&'static str> {
        match self {
            Self::ConHost => Some(
                "Legacy Windows ConHost lacks DECSTBM scroll isolation; use Windows Terminal or precmd fallback.",
            ),
            Self::LinuxConsole => Some(
                "Linux Virtual Console (Kernel VT) does not support DECSTBM scroll isolation; banner or precmd redraw recommended.",
            ),
            Self::SerialConsole => Some(
                "Serial / Hypervisor console detected; high-latency or minimal VT support.",
            ),
            Self::Dumb => Some(
                "Dumb terminal or raw pipe; cursor positioning and margins disabled.",
            ),
            _ => None,
        }
    }

    /// Recommended split shell adapter mode for this terminal.
    #[must_use]
    pub const fn recommended_split_mode(self) -> SplitMode {
        if !self.supports_decstbm() {
            if matches!(self, Self::Dumb) {
                SplitMode::Disabled
            } else {
                SplitMode::PrecmdFallback
            }
        } else {
            SplitMode::Decstbm
        }
    }
}

/// Split shell execution adapter modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SplitMode {
    /// Seamless single-pane simultaneous execution (DECSTBM hardware margin scroll region).
    Seamless,
    /// Mode 1: Pure DECSTBM margin split (Standard for Alacritty, Ghostty, Foot, VTE, Konsole, XTerm, Mintty, macOS Terminal, modern Windows Terminal).
    Decstbm,
    /// Mode 2: Native Multiplexer / Terminal API split (tmux, zellij, wezterm cli, kitty remote, wt.exe).
    NativeApi,
    /// Mode 3: Dynamic Shell Precmd Redraw Fallback (for terminals lacking DECSTBM like legacy ConHost, Linux TTY, VMs).
    PrecmdFallback,
    /// Mode 4: Plain text / banner fallback (unsupported / dumb / pipes).
    Disabled,
}

impl SplitMode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Seamless => "seamless",
            Self::Decstbm => "decstbm",
            Self::NativeApi => "native_api",
            Self::PrecmdFallback => "precmd_fallback",
            Self::Disabled => "disabled",
        }
    }

    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "seamless" => Some(Self::Seamless),
            "decstbm" => Some(Self::Decstbm),
            "native" | "native_api" => Some(Self::NativeApi),
            "precmd" | "precmd_fallback" => Some(Self::PrecmdFallback),
            "disabled" | "none" => Some(Self::Disabled),
            _ => None,
        }
    }
}

/// Native split pane execution plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeSplitPlan {
    pub target: &'static str,
    pub program: String,
    pub args: Vec<String>,
    pub explanation: &'static str,
}

/// Quote one argument for the POSIX shell that iTerm2 uses to run a
/// split-pane command, so argument boundaries survive and no argument can
/// inject shell syntax.
fn shell_quote_arg(arg: &str) -> String {
    if !arg.is_empty()
        && arg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:=@%+".contains(c))
    {
        return arg.to_string();
    }
    format!("'{}'", arg.replace('\'', "'\\''"))
}

/// Escape text for embedding inside an AppleScript double-quoted literal:
/// backslashes and quotes must be escaped, and control characters are
/// dropped so a payload can never terminate the literal (CWE-78, W-03).
fn applescript_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars().filter(|c| !c.is_control()) {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c => out.push(c),
        }
    }
    out
}

/// Plan a native multiplexer or terminal split pane command.
pub fn plan_native_split(
    emulator: TerminalEmulator,
    mux: &crate::mux::Mux,
    rows: usize,
    ratio: f32,
    forgum_args: &[String],
) -> Option<NativeSplitPlan> {
    // 1. Multiplexers take precedence when active
    match mux {
        crate::mux::Mux::Tmux { .. } => {
            let mut args = vec![
                "split-window".to_string(),
                "-b".to_string(),
                "-v".to_string(),
                "-l".to_string(),
                rows.max(1).to_string(),
            ];
            args.extend_from_slice(forgum_args);
            return Some(NativeSplitPlan {
                target: "tmux",
                program: "tmux".to_string(),
                args,
                explanation: "Creates a native tmux split pane docked above the current pane",
            });
        }
        crate::mux::Mux::Zellij { .. } => {
            let mut args = vec![
                "action".to_string(),
                "new-pane".to_string(),
                "-d".to_string(),
                "up".to_string(),
                "--".to_string(),
            ];
            args.extend_from_slice(forgum_args);
            return Some(NativeSplitPlan {
                target: "zellij",
                program: "zellij".to_string(),
                args,
                explanation: "Creates a native Zellij pane docked upward",
            });
        }
        crate::mux::Mux::WezTerm { .. } => {
            let percent = ((ratio.clamp(0.1, 0.8)) * 100.0).round() as u32;
            let mut args = vec![
                "cli".to_string(),
                "split-pane".to_string(),
                "--top".to_string(),
                "--percent".to_string(),
                percent.to_string(),
                "--".to_string(),
            ];
            args.extend_from_slice(forgum_args);
            return Some(NativeSplitPlan {
                target: "wezterm",
                program: "wezterm".to_string(),
                args,
                explanation: "Creates a native WezTerm top pane via wezterm cli",
            });
        }
        _ => {}
    }

    // 2. Terminal emulator native split APIs
    match emulator {
        TerminalEmulator::WezTerm => {
            let percent = ((ratio.clamp(0.1, 0.8)) * 100.0).round() as u32;
            let mut args = vec![
                "cli".to_string(),
                "split-pane".to_string(),
                "--top".to_string(),
                "--percent".to_string(),
                percent.to_string(),
                "--".to_string(),
            ];
            args.extend_from_slice(forgum_args);
            Some(NativeSplitPlan {
                target: "wezterm",
                program: "wezterm".to_string(),
                args,
                explanation: "Creates a native WezTerm top pane via wezterm cli",
            })
        }
        TerminalEmulator::Kitty => {
            let percent = ((ratio.clamp(0.1, 0.8)) * 100.0).round() as u32;
            let mut args = vec![
                "@".to_string(),
                "launch".to_string(),
                "--location=hsplit".to_string(),
                format!("--bias={percent}"),
            ];
            args.extend_from_slice(forgum_args);
            Some(NativeSplitPlan {
                target: "kitty",
                program: "kitty".to_string(),
                args,
                explanation: "Creates a native Kitty horizontal split via kitty remote control",
            })
        }
        TerminalEmulator::WindowsTerminal => {
            // When running inside WSL, Windows Terminal hosts the Linux session via ConPTY.
            // Spawning `wt.exe` directly from WSL attempts to execute Windows binaries on the host PATH,
            // failing with ERROR_FILE_NOT_FOUND (0x80070002).
            // Furthermore, Windows Terminal has native hardware DECSTBM scroll margin support.
            // In WSL, returning None allows the runner to use the seamless in-terminal DECSTBM split.
            if is_wsl() {
                return None;
            }
            let mut args = vec![
                "-w".to_string(),
                "0".to_string(),
                "sp".to_string(),
                "-H".to_string(),
                "-s".to_string(),
                format!("{:.2}", ratio.clamp(0.1, 0.8)),
            ];
            args.extend_from_slice(forgum_args);
            Some(NativeSplitPlan {
                target: "windows_terminal",
                program: "wt.exe".to_string(),
                args,
                explanation:
                    "Creates a native Windows Terminal horizontal split pane via wt.exe CLI",
            })
        }
        TerminalEmulator::ITerm2 => {
            // W-03: quote each forwarded argument for the shell and escape the
            // whole command for AppleScript - never interpolate raw text.
            let cmd = forgum_args
                .iter()
                .map(|a| shell_quote_arg(a))
                .collect::<Vec<_>>()
                .join(" ");
            let script = format!(
                "tell application \"iTerm2\" to tell current session of current window to split horizontally with default profile command \"{}\"",
                applescript_escape(&cmd)
            );
            Some(NativeSplitPlan {
                target: "iterm2",
                program: "osascript".to_string(),
                args: vec!["-e".to_string(), script],
                explanation: "Creates a native iTerm2 horizontal split pane via AppleScript",
            })
        }
        _ => None,
    }
}

/// Check if the process is running inside Windows Subsystem for Linux (WSL).
#[must_use]
pub fn is_wsl() -> bool {
    if std::env::var_os("WSL_DISTRO_NAME").is_some() || std::env::var_os("WSL_INTEROP").is_some() {
        return true;
    }
    if let Ok(v) = std::fs::read_to_string("/proc/version") {
        let lower = v.to_ascii_lowercase();
        if lower.contains("microsoft") || lower.contains("wsl") {
            return true;
        }
    }
    false
}

/// Detect the terminal emulator identity from the process environment.
#[must_use]
pub fn detect_terminal_emulator() -> TerminalEmulator {
    // Windows Terminal
    if std::env::var_os("WT_SESSION").is_some() || std::env::var_os("WT_PROFILE_ID").is_some() {
        return TerminalEmulator::WindowsTerminal;
    }

    // WezTerm
    if std::env::var_os("WEZTERM_PANE").is_some()
        || std::env::var_os("WEZTERM_EXECUTABLE").is_some()
        || std::env::var_os("WEZTERM_UNIX_SOCKET").is_some()
    {
        return TerminalEmulator::WezTerm;
    }

    // Kitty
    if std::env::var_os("KITTY_WINDOW_ID").is_some() || std::env::var_os("KITTY_PID").is_some() {
        return TerminalEmulator::Kitty;
    }

    // Ghostty
    if std::env::var_os("GHOSTTY_RESOURCES_DIR").is_some() {
        return TerminalEmulator::Ghostty;
    }

    // Alacritty
    if std::env::var_os("ALACRITTY_LOG").is_some()
        || std::env::var_os("ALACRITTY_WINDOW_ID").is_some()
        || std::env::var_os("ALACRITTY_SOCKET").is_some()
    {
        return TerminalEmulator::Alacritty;
    }

    // Foot
    if std::env::var_os("FOOT_SERVER_SOCKET").is_some() {
        return TerminalEmulator::Foot;
    }

    // iTerm2
    if std::env::var_os("ITERM_SESSION_ID").is_some() {
        return TerminalEmulator::ITerm2;
    }

    // Mintty
    if std::env::var_os("MINTTY_SHORTCUT").is_some() {
        return TerminalEmulator::Mintty;
    }

    // VTE-based (GNOME Terminal, Tilix, Terminator, XFCE Terminal)
    if std::env::var_os("VTE_VERSION").is_some()
        || std::env::var_os("TILIX_ID").is_some()
        || std::env::var_os("TERMINATOR_UUID").is_some()
    {
        return TerminalEmulator::Vte;
    }

    // Konsole / Yakuake
    if std::env::var_os("KONSOLE_VERSION").is_some()
        || std::env::var_os("KONSOLE_DBUS_SERVICE").is_some()
        || std::env::var_os("KONSOLE_DBUS_SESSION").is_some()
    {
        return TerminalEmulator::Konsole;
    }

    // Urxvt
    if std::env::var_os("RXVT_SOCKET").is_some() {
        return TerminalEmulator::Urxvt;
    }

    // XTerm
    if std::env::var_os("XTERM_VERSION").is_some() {
        return TerminalEmulator::XTerm;
    }

    // Check TERM_PROGRAM
    if let Ok(tp) = std::env::var("TERM_PROGRAM") {
        let tp_lower = tp.to_ascii_lowercase();
        match tp_lower.as_str() {
            "wezterm" => return TerminalEmulator::WezTerm,
            "kitty" => return TerminalEmulator::Kitty,
            "ghostty" => return TerminalEmulator::Ghostty,
            "alacritty" => return TerminalEmulator::Alacritty,
            "foot" => return TerminalEmulator::Foot,
            "iterm.app" | "iterm2" => return TerminalEmulator::ITerm2,
            "mintty" => return TerminalEmulator::Mintty,
            "apple_terminal" => return TerminalEmulator::AppleTerminal,
            "vscode" => return TerminalEmulator::GenericVt,
            _ => {}
        }
    }

    // Check TERM
    if let Ok(term) = std::env::var("TERM") {
        let term_lower = term.to_ascii_lowercase();
        if term_lower == "dumb" {
            return TerminalEmulator::Dumb;
        }
        if term_lower == "linux" {
            return TerminalEmulator::LinuxConsole;
        }
        if term_lower.contains("ghostty") {
            return TerminalEmulator::Ghostty;
        }
        if term_lower.contains("kitty") {
            return TerminalEmulator::Kitty;
        }
        if term_lower.contains("alacritty") {
            return TerminalEmulator::Alacritty;
        }
        if term_lower.contains("foot") {
            return TerminalEmulator::Foot;
        }
        if term_lower.contains("rxvt") {
            return TerminalEmulator::Urxvt;
        }
        if term_lower == "xterm" || term_lower.contains("xterm") {
            return TerminalEmulator::XTerm;
        }
        if matches!(
            term_lower.as_str(),
            "vt100" | "vt102" | "vt220" | "serial" | "cons25"
        ) {
            return TerminalEmulator::SerialConsole;
        }
    }

    // Fallback for Windows: if on Windows OS and no modern terminal matched, it's legacy ConHost
    if cfg!(windows) || std::env::consts::OS == "windows" {
        return TerminalEmulator::ConHost;
    }

    TerminalEmulator::GenericVt
}

/// Detected remote session transport (SSH, RDP, Mosh, etc.)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteSessionType {
    None,
    Ssh,
    Rdp,
    Mosh,
}

impl RemoteSessionType {
    #[must_use]
    pub const fn is_remote(self) -> bool {
        !matches!(self, Self::None)
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::None => "Local Console",
            Self::Ssh => "SSH Remote Session",
            Self::Rdp => "RDP / Remote Desktop",
            Self::Mosh => "Mosh Remote Session",
        }
    }
}

/// Detect if current process is running in a remote session (SSH, RDP/RDC, Mosh).
#[must_use]
pub fn detect_remote_session() -> RemoteSessionType {
    if std::env::var_os("SSH_CLIENT").is_some()
        || std::env::var_os("SSH_TTY").is_some()
        || std::env::var_os("SSH_CONNECTION").is_some()
    {
        return RemoteSessionType::Ssh;
    }
    if std::env::var_os("MOSH_SERVER").is_some() {
        return RemoteSessionType::Mosh;
    }
    if let Ok(session) = std::env::var("SESSIONNAME") {
        if session.starts_with("RDP-") || session.to_uppercase().contains("RDP") {
            return RemoteSessionType::Rdp;
        }
    }
    if std::env::var_os("CLIENTNAME").is_some() || std::env::var_os("XRDP_SESSION").is_some() {
        return RemoteSessionType::Rdp;
    }
    RemoteSessionType::None
}

#[must_use]
pub fn is_remote_session() -> bool {
    detect_remote_session().is_remote()
}

/// Standard terminal display aspect ratios based on visual proportion (1 char cell ≈ 1:2 w:h).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AspectRatioFormat {
    /// Ultra-wide panoramic terminals (≥ 21:9 visual aspect, W/H ≥ 4.2).
    UltraWide21x9,
    /// Standard widescreen monitors (16:9 visual aspect, 3.3 ≤ W/H < 4.2).
    Widescreen16x9,
    /// Modern laptop & productivity displays (16:10 visual aspect, 2.9 ≤ W/H < 3.3).
    Tall16x10,
    /// Classic terminal & square-ish displays (4:3 visual aspect, 2.3 ≤ W/H < 2.9).
    Standard4x3,
    /// Square split panes or tiled windows (1:1 visual aspect, 1.7 ≤ W/H < 2.3).
    Square1x1,
    /// Tall vertical splits or mobile/narrow columns (< 1:1 visual aspect, W/H < 1.7 or W < 55).
    NarrowVertical,
}

impl AspectRatioFormat {
    /// Derive the visual aspect ratio format from terminal dimensions (columns × rows).
    ///
    /// Because standard monospace terminal fonts have an approximate 1:2 glyph aspect ratio
    /// (each character cell is roughly twice as tall as it is wide), the visual aspect ratio is:
    /// `visual_ar = cols / (2.0 * rows)`.
    #[must_use]
    pub fn from_dimensions(cols: u16, rows: u16) -> Self {
        if cols < 15 || rows < 4 {
            return Self::NarrowVertical;
        }

        let visual_ar = (cols as f32) / (2.0 * (rows.max(1) as f32));

        if visual_ar >= 2.10 {
            Self::UltraWide21x9
        } else if visual_ar >= 1.65 {
            Self::Widescreen16x9
        } else if visual_ar >= 1.45 {
            Self::Tall16x10
        } else if visual_ar >= 1.15 {
            Self::Standard4x3
        } else if visual_ar >= 0.85 {
            Self::Square1x1
        } else {
            Self::NarrowVertical
        }
    }

    /// Calculate the viewport scaling ratio relative to a standard 80x24 terminal (1.0 = 100%).
    /// Supports small desktop panes (e.g. 30x30, 20x20, down to 15x15) and panoramic viewports.
    /// Clamped between 0.15 (15%) and 2.50 (250%).
    #[must_use]
    pub fn viewport_scaling_ratio(cols: u16, rows: u16) -> f32 {
        if cols == 0 || rows == 0 {
            return 0.15;
        }
        let area_ratio = ((cols as f32) * (rows as f32)) / (80.0 * 24.0);
        let linear_ratio =
            ((cols as f32 / 80.0).min(rows as f32 / 24.0) * 0.5) + (area_ratio.sqrt() * 0.5);
        linear_ratio.clamp(0.15, 2.50)
    }

    /// Calculate the viewport scaling percentage relative to standard terminal (15% .. 250%).
    #[must_use]
    pub fn viewport_scaling_percentage(cols: u16, rows: u16) -> u32 {
        (Self::viewport_scaling_ratio(cols, rows) * 100.0).round() as u32
    }

    /// True if the terminal is a micro-pane (<= 35 cols or <= 30 rows).
    #[must_use]
    pub fn is_micro_pane(cols: u16, rows: u16) -> bool {
        cols <= 35 || rows <= 30
    }

    /// True if the terminal is a nano-pane (<= 20 cols or <= 16 rows, down to 15x15).
    #[must_use]
    pub fn is_nano_pane(cols: u16, rows: u16) -> bool {
        cols <= 20 || rows <= 16
    }

    /// Human-readable display label.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::UltraWide21x9 => "21:9 UltraWide",
            Self::Widescreen16x9 => "16:9 Widescreen",
            Self::Tall16x10 => "16:10 Golden",
            Self::Standard4x3 => "4:3 Classic",
            Self::Square1x1 => "1:1 Square",
            Self::NarrowVertical => "Narrow / Vertical",
        }
    }

    /// Short standard canonical string key.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UltraWide21x9 => "21:9",
            Self::Widescreen16x9 => "16:9",
            Self::Tall16x10 => "16:10",
            Self::Standard4x3 => "4:3",
            Self::Square1x1 => "1:1",
            Self::NarrowVertical => "narrow",
        }
    }

    /// Mathematical peak density multiplier for procedural mountain generation.
    ///
    /// Wider panoramic viewports pack more mountain peaks to prevent stretched ridges,
    /// while narrower/taller formats use fewer, broader crests.
    #[must_use]
    pub fn peak_density_multiplier(self) -> f32 {
        match self {
            Self::UltraWide21x9 => 1.40,
            Self::Widescreen16x9 => 1.00,
            Self::Tall16x10 => 0.85,
            Self::Standard4x3 => 0.70,
            Self::Square1x1 => 0.55,
            Self::NarrowVertical => 0.40,
        }
    }

    /// Normalized default horizon position fraction from viewport top (0.0 = top, 1.0 = bottom).
    ///
    /// In square and tall 4:3 / 16:10 viewports, positioning the horizon closer to the center-bottom
    /// prevents empty subsurface deadspace while giving ample vertical altitude to alpine peaks.
    #[must_use]
    pub fn default_horizon_fraction(self) -> f32 {
        match self {
            Self::UltraWide21x9 => 0.82,
            Self::Widescreen16x9 => 0.76,
            Self::Tall16x10 => 0.72,
            Self::Standard4x3 => 0.68,
            Self::Square1x1 => 0.62,
            Self::NarrowVertical => 0.55,
        }
    }

    /// Mountain amplitude multiplier for vertical mountain height scaling.
    ///
    /// Taller windows (1:1, 4:3, 16:10) have more vertical sky headroom above the horizon,
    /// permitting taller, more dramatic mountain crests.
    #[must_use]
    pub fn mountain_amplitude_multiplier(self) -> f32 {
        match self {
            Self::UltraWide21x9 => 0.75,
            Self::Widescreen16x9 => 1.00,
            Self::Tall16x10 => 1.15,
            Self::Standard4x3 => 1.30,
            Self::Square1x1 => 1.45,
            Self::NarrowVertical => 1.10,
        }
    }

    /// Theoretical visual aspect ratio (width / height) in physical display units.
    #[must_use]
    pub fn visual_aspect_ratio(self) -> f32 {
        match self {
            Self::UltraWide21x9 => 21.0 / 9.0,
            Self::Widescreen16x9 => 16.0 / 9.0,
            Self::Tall16x10 => 16.0 / 10.0,
            Self::Standard4x3 => 4.0 / 3.0,
            Self::Square1x1 => 1.0,
            Self::NarrowVertical => 0.6,
        }
    }
}

/// Cached terminal capability snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalCapabilities {
    pub color: ColorLevel,
    pub width: u16,
    pub height: u16,
    pub is_tty: bool,
    /// Whether the terminal honors DEC 2026 synchronized updates. Conservative (false) by default.
    pub sync: bool,
    /// Graphics protocol the terminal is believed to support. Default None.
    pub graphics: GraphicsCaps,
    /// Detected terminal emulator identity.
    pub emulator: TerminalEmulator,
    /// Recommended split shell adapter mode.
    pub split_mode: SplitMode,
}

impl TerminalCapabilities {
    /// Visual aspect ratio classification of the current terminal viewport.
    #[must_use]
    pub fn aspect_ratio(&self) -> AspectRatioFormat {
        AspectRatioFormat::from_dimensions(self.width, self.height)
    }

    /// Scaling ratio of this terminal viewport relative to standard 80x24 (1.0 = 100%).
    #[must_use]
    pub fn scaling_ratio(&self) -> f32 {
        AspectRatioFormat::viewport_scaling_ratio(self.width, self.height)
    }

    /// Scaling percentage of this terminal viewport (e.g. 100% for 80x24, 40% for 30x30, 20% for 15x15).
    #[must_use]
    pub fn scaling_percentage(&self) -> u32 {
        AspectRatioFormat::viewport_scaling_percentage(self.width, self.height)
    }

    /// True if the terminal is a micro-pane (<= 35 cols or <= 30 rows).
    #[must_use]
    pub fn is_micro_pane(&self) -> bool {
        AspectRatioFormat::is_micro_pane(self.width, self.height)
    }

    /// True if the terminal is a nano-pane (<= 20 cols or <= 16 rows, down to 15x15).
    #[must_use]
    pub fn is_nano_pane(&self) -> bool {
        AspectRatioFormat::is_nano_pane(self.width, self.height)
    }

    /// Force a fresh probe (overrides the cached result for this call only).
    pub fn probe() -> Self {
        let (width, height) = terminal_size();
        let color = detect_color_level();
        let is_tty = is_stdout_tty();
        // Graphics detection first: when a sixel/kitty backend is in
        // play the presenter is vetoed and the DECRQM probe would be
        // wasted (and would consume stdin). `detect_sync_support()` applies
        // the same veto internally; the explicit check keeps the veto
        // visible at this call site.
        let graphics = detect_graphics_cap();
        let sync = detect_sync_support();
        let emulator = detect_terminal_emulator();
        let has_term = is_tty || has_controlling_terminal();
        let split_mode = if !has_term {
            SplitMode::Disabled
        } else {
            emulator.recommended_split_mode()
        };
        Self {
            color,
            width,
            height,
            is_tty,
            sync,
            graphics,
            emulator,
            split_mode,
        }
    }
}

/// Process-wide cached capabilities. Recomputed once per process; users who
/// need to re-probe (e.g., after a resize) call [`TerminalCapabilities::probe`].
static CAPABILITIES: OnceLock<TerminalCapabilities> = OnceLock::new();

/// Return the cached capabilities (initializing on first call).
#[must_use]
pub fn detect_capabilities() -> TerminalCapabilities {
    CAPABILITIES
        .get_or_init(TerminalCapabilities::probe)
        .to_owned()
}

/// Query the controlling terminal dimensions directly from `CONOUT$` (Windows)
/// or `/dev/tty` (Unix). This is essential for background daemons or processes
/// spawned with stdout redirected, ensuring they detect the true terminal size
/// instead of falling back to 80x24.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn query_controlling_terminal_size() -> Option<(u16, u16)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Console::{
        GetConsoleScreenBufferInfo, CONSOLE_SCREEN_BUFFER_INFO,
    };
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("CONOUT$")
        .ok()?;
    let handle = file.as_raw_handle() as windows_sys::Win32::Foundation::HANDLE;
    unsafe {
        let mut csbi: CONSOLE_SCREEN_BUFFER_INFO = std::mem::zeroed();
        if GetConsoleScreenBufferInfo(handle, &mut csbi) != 0 {
            let w = (csbi.srWindow.Right - csbi.srWindow.Left + 1) as u16;
            let h = (csbi.srWindow.Bottom - csbi.srWindow.Top + 1) as u16;
            if w > 0 && h > 0 {
                return Some((w, h));
            }
        }
    }
    None
}

#[cfg(unix)]
#[allow(unsafe_code)]
pub fn query_controlling_terminal_size() -> Option<(u16, u16)> {
    use std::os::unix::io::AsRawFd;
    let file = std::fs::File::open("/dev/tty").ok()?;
    unsafe {
        let mut ws: libc::winsize = std::mem::zeroed();
        if libc::ioctl(file.as_raw_fd(), libc::TIOCGWINSZ, &mut ws) == 0
            && ws.ws_col > 0
            && ws.ws_row > 0
        {
            return Some((ws.ws_col, ws.ws_row));
        }
    }
    None
}

#[cfg(not(any(windows, unix)))]
pub fn query_controlling_terminal_size() -> Option<(u16, u16)> {
    None
}

/// Check if a controlling terminal is available (via CONOUT$ on Windows or /dev/tty on Unix).
#[must_use]
pub fn has_controlling_terminal() -> bool {
    #[cfg(windows)]
    {
        std::fs::OpenOptions::new()
            .write(true)
            .open("CONOUT$")
            .is_ok()
    }
    #[cfg(unix)]
    {
        std::path::Path::new("/dev/tty").exists()
    }
    #[cfg(not(any(windows, unix)))]
    {
        false
    }
}

/// Probes whether the current terminal and environment support UTF-8 encoding.
#[must_use]
pub fn detect_utf8_support() -> bool {
    #[cfg(windows)]
    {
        if std::env::var("WT_SESSION").is_ok()
            || std::env::var("WEZTERM_PANE").is_ok()
            || std::env::var("ALACRITTY_LOG").is_ok()
            || std::env::var("GHOSTTY_RESOURCES_DIR").is_ok()
            || std::env::var("ConEmuPID").is_ok()
        {
            return true;
        }
        for var in &["LC_ALL", "LC_CTYPE", "LANG"] {
            if let Ok(val) = std::env::var(var) {
                let lower = val.to_ascii_lowercase();
                if lower.contains("utf-8") || lower.contains("utf8") {
                    return true;
                }
            }
        }
        #[allow(unsafe_code)]
        let cp = unsafe { windows_sys::Win32::System::Console::GetConsoleOutputCP() };
        cp == 65001
    }
    #[cfg(unix)]
    {
        for var in &["LC_ALL", "LC_CTYPE", "LANG"] {
            if let Ok(val) = std::env::var(var) {
                let lower = val.to_ascii_lowercase();
                if lower.contains("utf-8") || lower.contains("utf8") {
                    return true;
                }
            }
        }
        if std::env::var("TERM_PROGRAM").is_ok()
            || std::env::var("COLORTERM").is_ok()
            || std::env::var("KITTY_WINDOW_ID").is_ok()
        {
            return true;
        }
        // Modern Unix environments default to UTF-8
        true
    }
    #[cfg(not(any(windows, unix)))]
    {
        true
    }
}

/// Read terminal size from stdout or controlling terminal. Falls back to (80, 24) on error.
#[must_use]
pub fn terminal_size() -> (u16, u16) {
    if let Ok((w, h)) = crossterm::terminal::size() {
        if w > 0 && h > 0 {
            return (w, h);
        }
    }
    if let Some((w, h)) = query_controlling_terminal_size() {
        return (w, h);
    }
    (80, 24)
}

#[must_use]
pub fn is_stdout_tty() -> bool {
    crossterm::tty::IsTty::is_tty(&std::io::stdout())
}

#[must_use]
pub fn is_stdin_tty() -> bool {
    crossterm::tty::IsTty::is_tty(&std::io::stdin())
}

/// Detect the color level supported by the current terminal.
///
/// Detection order:
/// 1. `COLORTERM=truecolor` or `=24bit` → [`ColorLevel::TrueColor`].
/// 2. `TERM` contains `256color` → [`ColorLevel::Ansi256`].
/// 3. `TERM` is unset or `dumb` → [`ColorLevel::Ansi8`].
/// 4. Fallback: [`ColorLevel::Ansi8`].
#[must_use]
pub fn detect_color_level() -> ColorLevel {
    if let Ok(ct) = std::env::var("COLORTERM") {
        let ct = ct.to_ascii_lowercase();
        if ct == "truecolor" || ct == "24bit" {
            return ColorLevel::TrueColor;
        }
    }
    // Check known emulator capabilities (Windows Terminal, WezTerm, Ghostty, Alacritty, Kitty, Foot, iTerm2, etc.)
    if detect_terminal_emulator().supports_truecolor() {
        return ColorLevel::TrueColor;
    }
    if let Ok(tp) = std::env::var("TERM_PROGRAM") {
        match tp.to_ascii_lowercase().as_str() {
            "vscode" | "tabby" | "warp" | "hyper" => return ColorLevel::TrueColor,
            _ => {}
        }
    }
    if let Ok(term) = std::env::var("TERM") {
        let term = term.to_ascii_lowercase();
        if term.contains("truecolor") || term.contains("24bit") {
            return ColorLevel::TrueColor;
        }
        if term.contains("256color") || term.contains("256-color") {
            return ColorLevel::Ansi256;
        }
        if term == "dumb" || term.is_empty() {
            return ColorLevel::Ansi8;
        }
    }
    ColorLevel::Ansi256 // reasonable default for modern Linux/macOS
}

/// Whether the terminal is believed to support DEC 2026 synchronized updates.
///
/// Probe-verified only: the legacy path consults the same process-cached
/// DECRQM probe as the presenter (probe must report
/// [`Dec2026ProbeResult::Supported`]) and the multiplexer veto must not
/// block sync. A terminal that never answered the DECRQM query — the
/// common conpty/winpty/minimal-emulator case this probe exists for —
/// gets no DEC markers, no matter what its `TERM_PROGRAM` claims.
#[must_use]
pub fn detect_sync_support() -> bool {
    if !is_stdout_tty() && !has_controlling_terminal() {
        return false;
    }
    // Graphics veto first: a sixel/kitty backend owns the terminal's
    // escape stream, and the DECRQM query would race it (and consume
    // stdin the graphics layer owns). This lives HERE, not only at the
    // call sites, so every entry point (per-frame legacy wrap, banner /
    // overlay factories, capability probe) inherits it.
    if graphics_vetoes_sync_probe(detect_graphics_cap()) {
        return false;
    }
    // Multiplexer veto next: it costs nothing and avoids emitting the
    // DECRQM query at all inside tmux/Zellij without passthrough.
    if MuxSyncEvidence::from_env().blocks_sync() {
        return false;
    }
    probe_dec2026_sync_cached() == Dec2026ProbeResult::Supported
}

/// Best-effort detection of a graphics protocol the terminal understands.
///
/// Mirrors the env-hint logic used by the Sixel/Kitty backend, but returns a
/// cfg-free enum instead of the (feature-gated) `Protocol`. Errs toward
/// [`GraphicsCaps::None`] so the default ANSI path is never regressed.
///
/// Review round 1 (MED-1): when a graphics backend is present, the DECRQM
/// sync probe must be skipped entirely — the reply would race the graphics
/// protocol's own escape traffic and consume stdin bytes the graphics layer
/// owns. The veto decision is extracted as [`graphics_vetoes_sync_probe`]
/// (unit-tested); the probe itself stays in `detect_sync_support`.
#[must_use]
pub fn detect_graphics_cap() -> GraphicsCaps {
    let term = std::env::var("TERM")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let term_program = std::env::var("TERM_PROGRAM")
        .unwrap_or_default()
        .to_ascii_lowercase();

    if term.contains("sixel")
        || term_program.contains("mlterm")
        || term_program.contains("foot")
        || term_program.contains("wezterm")
        || term_program.contains("tabby")
    {
        return GraphicsCaps::Sixel;
    }
    if term_program.contains("kitty")
        || term.contains("kitty")
        || std::env::var_os("KITTY_WINDOW_ID").is_some()
    {
        return GraphicsCaps::Kitty;
    }
    GraphicsCaps::None
}

/// Review round 1 (MED-1): true when a graphics backend is present, meaning
/// the DECRQM sync probe must be skipped entirely. Pure decision, unit-tested.
fn graphics_vetoes_sync_probe(graphics: GraphicsCaps) -> bool {
    graphics != GraphicsCaps::None
}

/// Runtime gate for the synchronized-update escape sequences.
///
/// Combines the conservative capability probe into a single bool the engine can
/// branch on at runtime (no `#[cfg]` required in `engine/src`).
#[must_use]
pub fn terminal_supports_sync() -> bool {
    detect_sync_support()
}

/// Outcome of probing DEC Mode 2026 synchronized output via DECRQM
/// (`CSI ?2026 $p` → `CSI ?2026 ; Pv $y`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dec2026ProbeResult {
    /// Terminal answered Pv=1 or Pv=2 (mode set or reset): DEC 2026 supported.
    Supported,
    /// Terminal answered Pv=0 (or any value other than 1/2), or the bytes
    /// received by the deadline contained no framed DECRQM response.
    Unsupported,
    /// No response bytes arrived before the deadline (dead/slow terminal).
    Timeout,
}

impl Dec2026ProbeResult {
    #[must_use]
    pub const fn is_supported(self) -> bool {
        matches!(self, Self::Supported)
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Supported => "supported",
            Self::Unsupported => "unsupported",
            Self::Timeout => "timeout",
        }
    }
}

/// Startup budget for the DECRQM probe. Kept short so a dead terminal can
/// never block startup: expiry is treated as "unsupported" and the legacy
/// presenter path is used silently.
pub const DEC2026_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(100);

/// DECRQM request for private Mode 2026: `CSI ? 2026 $ p`.
pub const DECRQM_2026_QUERY: &[u8] = b"\x1b[?2026$p";

/// Scan `bytes` for the first framed DECRQM response to Mode 2026:
/// `ESC [ ? 2026 ; <digit> $ y` (the `$p` terminator is also accepted for
/// terminals that echo the request form). Returns `None` until a complete
/// framed sequence has been seen — trailing garbage is ignored, but an
/// unframed digit alone never counts as a response.
/// Scan `bytes` for a framed DECRQM response to Mode 2026:
/// `ESC [ ? 2026 ; <digit> $ y` (the `$p` terminator is also accepted for
/// terminals that echo the request form).
///
/// Scanning is sequential and returns the LAST complete frame in the
/// buffer; a malformed candidate does not stop the scan — a later valid
/// frame still wins (MEDIUM from review round 2). An incomplete trailing
/// frame (prefix present but fewer than the required trailing bytes)
/// ends the scan and is treated as "not yet arrived".
///
/// Delivery semantics: `run_dec2026_probe_loop*` returns as soon as ANY
/// complete frame is observed in the accumulated buffer — whichever
/// frame completes first ends the probe. A later divergent reply in a
/// subsequent chunk is therefore not observed; that is inherent to
/// answering-then-stopping and is documented here honestly.
fn scan_decrqm_2026_response(bytes: &[u8]) -> Option<Dec2026ProbeResult> {
    const PREFIX: &[u8] = b"\x1b[?2026;";
    let mut decision = None;
    let mut idx = 0;
    while idx + PREFIX.len() + 3 <= bytes.len() {
        let offset = match bytes[idx..].windows(PREFIX.len()).position(|w| w == PREFIX) {
            Some(o) => o,
            None => break,
        };
        let fs = idx + offset;
        if fs + PREFIX.len() + 3 > bytes.len() {
            // Incomplete trailing frame: stop and wait for more bytes.
            break;
        }
        let digit = bytes[fs + PREFIX.len()];
        let dollar = bytes[fs + PREFIX.len() + 1];
        let final_byte = bytes[fs + PREFIX.len() + 2];
        if dollar == b'$' && (final_byte == b'y' || final_byte == b'p') {
            decision = Some(match digit {
                b'1' | b'2' => Dec2026ProbeResult::Supported,
                _ => Dec2026ProbeResult::Unsupported,
            });
            // Keep scanning for a later frame; the last one wins.
            idx = fs + PREFIX.len() + 3;
        } else {
            // Malformed candidate: skip this ESC and keep looking.
            idx = fs + 1;
        }
    }
    decision
}

/// Parse a (possibly streamed) DECRQM Mode 2026 response buffer.
///
/// Pv=1/2 → [`Dec2026ProbeResult::Supported`]; Pv=0 (or any other framed
/// value), empty input, incomplete sequences, and plain garbage →
/// [`Dec2026ProbeResult::Unsupported`]. Pure and allocation-free so the
/// probe loop can call it on every chunk until the deadline.
#[must_use]
pub fn parse_decrqm_2026_response(bytes: &[u8]) -> Dec2026ProbeResult {
    scan_decrqm_2026_response(bytes).unwrap_or(Dec2026ProbeResult::Unsupported)
}

/// Multiplexer environment evidence relevant to DEC 2026 sync.
///
/// tmux gained native Mode 2026 support only after 3.6a and Zellij has no
/// DCS passthrough, so inside either multiplexer the probe answer alone is
/// not trusted: sync stays off unless passthrough is positively evidenced.
/// The environment cannot prove a tmux version, hence the conservative
/// default — an explicit `FORGUM_TMUX_PASSTHROUGH=1`-style opt-in (or the
/// generic `TMUX_PASSTHROUGH`) is the evidence that re-enables it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MuxSyncEvidence {
    pub in_tmux: bool,
    pub in_zellij: bool,
    pub tmux_passthrough: bool,
    pub zellij_passthrough: bool,
}

impl MuxSyncEvidence {
    #[must_use]
    pub fn from_env() -> Self {
        Self::from_vars(|key| std::env::var(key).ok())
    }

    /// Build evidence from an injected variable lookup (pure; unit-testable
    /// without mutating the process environment).
    #[must_use]
    pub fn from_vars<F>(get: F) -> Self
    where
        F: Fn(&str) -> Option<String>,
    {
        let present = |key: &str| get(key).is_some_and(|v| !v.is_empty());
        let truthy = |key: &str| {
            get(key).is_some_and(|v| {
                matches!(
                    v.trim().to_ascii_lowercase().as_str(),
                    "1" | "true" | "yes" | "on"
                )
            })
        };
        Self {
            in_tmux: present("TMUX"),
            in_zellij: present("ZELLIJ")
                || present("ZELLIJ_SESSION_NAME")
                || present("ZELLIJ_PANE_ID"),
            tmux_passthrough: truthy("FORGUM_TMUX_PASSTHROUGH") || truthy("TMUX_PASSTHROUGH"),
            zellij_passthrough: truthy("FORGUM_ZELLIJ_PASSTHROUGH") || truthy("ZELLIJ_PASSTHROUGH"),
        }
    }

    /// Whether the multiplexer evidence blocks DEC 2026 presenter use even
    /// when the probe answered "supported".
    #[must_use]
    pub const fn blocks_sync(self) -> bool {
        (self.in_tmux && !self.tmux_passthrough) || (self.in_zellij && !self.zellij_passthrough)
    }
}

/// Pure auto-enable decision: the presenter is enabled iff the DECRQM probe
/// supported DEC 2026 *and* the multiplexer evidence does not block it.
/// Timeout/unsupported never enable (legacy path is the fallback).
#[must_use]
pub const fn dec2026_presenter_should_enable(
    probe: Dec2026ProbeResult,
    env: MuxSyncEvidence,
) -> bool {
    probe.is_supported() && !env.blocks_sync()
}

static DEC2026_PROBE: OnceLock<Dec2026ProbeResult> = OnceLock::new();

/// Process-cached DECRQM probe result (the probe runs at most once per
/// process, no matter how many render loops start renderers).
#[must_use]
pub fn probe_dec2026_sync_cached() -> Dec2026ProbeResult {
    *DEC2026_PROBE.get_or_init(|| probe_dec2026_sync(DEC2026_PROBE_TIMEOUT))
}

/// Auto-enable decision for the live environment: cached probe + current
/// multiplexer evidence.
#[must_use]
pub fn dec2026_presenter_should_enable_current() -> bool {
    let mux = MuxSyncEvidence::from_env();
    // Skip the probe entirely when multiplexer evidence already vetoes
    // sync: probing would consume stdin (type-ahead) for a result the
    // decision cannot use.
    if mux.blocks_sync() {
        return false;
    }
    dec2026_presenter_should_enable(probe_dec2026_sync_cached(), mux)
}

/// Probe DEC 2026 support with a bounded DECRQM round-trip.
///
/// Safety contract (never blocks startup on a dead terminal):
/// - No-op (→ `Unsupported`, zero bytes written) unless both stdin and
///   stdout are ttys and `TERM` is not `dumb` — piped output, test
///   harnesses, and detached daemons are never polluted or read from.
/// - The terminal is put into a raw-ish input mode for the probe window
///   only, restoring the *exact* saved termios/console mode on drop
///   (an already-raw caller therefore sees no mode change net-net).
/// - Waiting is bounded by `timeout`; worst-case teardown adds up to
///   `DEC2026_READER_JOIN_BOUND` (250 ms) on top of it in the pathological
///   wedged-reader case, so the absolute startup worst case is ~350 ms.
///   Expiry with no bytes is
///   [`Dec2026ProbeResult::Timeout`], garbage without a framed response
///   is [`Dec2026ProbeResult::Unsupported`]. On Windows the read runs on
///   a dedicated reader thread feeding an mpsc channel (see
///   `run_dec2026_probe_loop_threaded`): `PeekNamedPipe` blocks on PTY
///   console-input handles, so no read is ever issued from the probing
///   thread itself and the deadline is enforced with `recv_timeout`.
pub fn probe_dec2026_sync(timeout: std::time::Duration) -> Dec2026ProbeResult {
    use std::io::Write as _;
    use std::time::Instant;

    if timeout.is_zero() || !is_stdout_tty() || !is_stdin_tty() {
        return Dec2026ProbeResult::Unsupported;
    }
    if std::env::var("TERM")
        .map(|t| t.eq_ignore_ascii_case("dumb"))
        .unwrap_or(false)
    {
        return Dec2026ProbeResult::Unsupported;
    }
    // Never race a type-ahead buffer: if the console already holds
    // unread input, probing could interleave with (and consume) bytes
    // the shell or the user owns. Skip the probe instead.
    if console_input_pending() {
        return Dec2026ProbeResult::Unsupported;
    }
    let Some(_mode) = ProbeInputMode::acquire() else {
        return Dec2026ProbeResult::Unsupported;
    };
    {
        let mut stdout = std::io::stdout().lock();
        if stdout.write_all(DECRQM_2026_QUERY).is_err() || stdout.flush().is_err() {
            return Dec2026ProbeResult::Unsupported;
        }
    }
    let deadline = Instant::now() + timeout;
    // Windows (PTY/conpty): the reader thread owns the blocking
    // `ReadFile`; this thread only waits on the channel until the
    // deadline and then cancels + joins the reader on every exit
    // path, so a terminal that never answers cannot hang startup.
    #[cfg(windows)]
    let result = {
        let (result, _reader_joined) =
            run_dec2026_probe_loop_threaded(deadline, read_chunk_windows_wait);
        result
    };
    #[cfg(unix)]
    let result = run_dec2026_probe_loop(deadline, read_available_within);
    #[cfg(not(any(windows, unix)))]
    let result = Dec2026ProbeResult::Unsupported;
    result
}

/// Cap the probe accumulation buffer without ever cutting through a
/// framed DECRQM reply: drop everything before the last ESC byte (a
/// reply always starts with ESC), or everything when no ESC is present.
fn trim_accumulated_keep_last_frame(accumulated: &mut Vec<u8>) {
    const MAX: usize = 1024;
    if accumulated.len() <= MAX {
        return;
    }
    // Safe to call only when the scanner found no complete frame.
    // Keep from the last ESC (in-flight partial frame); if there is no
    // ESC or the buffer is still over MAX, hard-cap to the last MAX.
    match accumulated.iter().rposition(|&b| b == 0x1b) {
        Some(0) | None => {
            let excess = accumulated.len() - MAX;
            accumulated.drain(..excess);
        }
        Some(keep) => {
            accumulated.drain(..keep);
            if accumulated.len() > MAX {
                let excess = accumulated.len() - MAX;
                accumulated.drain(..excess);
            }
        }
    }
}

/// Probe read loop, generic over the chunk reader so tests can inject an
/// always-empty reader. Used by the Unix `poll` path (and other
/// non-Windows platforms), where an in-band bounded read cannot block
/// past the deadline; Windows uses [`run_dec2026_probe_loop_threaded`].
///
/// Reader contract: `Some(n > 0)` fills `buf[..n]`; `Some(0)` means "no
/// data right now" (the loop sleeps briefly and polls again until the
/// deadline); `None` means no more data will arrive before the deadline
/// (deadline passed, peek/read error) and the loop stops immediately. The
/// deadline is re-checked every iteration, so even a reader that keeps
/// returning `Some(0)` terminates with [`Dec2026ProbeResult::Timeout`]
/// instead of hanging startup — the Windows regression this guards.
#[cfg_attr(all(windows, not(test)), allow(dead_code))]
fn run_dec2026_probe_loop<F>(
    deadline: std::time::Instant,
    mut read_available: F,
) -> Dec2026ProbeResult
where
    F: FnMut(std::time::Instant, &mut [u8]) -> Option<usize>,
{
    let mut accumulated: Vec<u8> = Vec::with_capacity(64);
    loop {
        if let Some(result) = scan_decrqm_2026_response(&accumulated) {
            return result;
        }
        // Scan found no complete frame: any bytes before the last ESC are
        // guaranteed garbage, so trimming them cannot destroy a frame.
        trim_accumulated_keep_last_frame(&mut accumulated);
        if std::time::Instant::now() >= deadline {
            break;
        }
        let mut buf = [0u8; 64];
        match read_available(deadline, &mut buf) {
            Some(0) => std::thread::sleep(std::time::Duration::from_millis(1)),
            Some(n) => {
                let n = n.min(buf.len());
                if n == 0 {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                    continue;
                }
                accumulated.extend_from_slice(&buf[..n]);
                // The buffer is trimmed at the top of the next loop
                // iteration, after the scan that follows this append —
                // never between append and scan, so a frame completed by
                // this chunk is still visible to the scanner.
            }
            None => break,
        }
    }
    if let Some(result) = scan_decrqm_2026_response(&accumulated) {
        return result;
    }
    if accumulated.is_empty() {
        Dec2026ProbeResult::Timeout
    } else {
        Dec2026ProbeResult::Unsupported
    }
}

/// How long the probe waits, after the stop flag is set, for the reader
/// thread to finish before detaching it. The Windows reader observes the
/// flag within ~10 ms (it waits on the console handle in 10 ms slices and
/// re-checks the flag each iteration), so this bound is belt-and-braces —
/// reaching it means the thread is wedged inside a kernel call, and a
/// detached-but-exited-on-wake thread is the only fallback.
#[cfg(any(windows, test))]
const DEC2026_READER_JOIN_BOUND: std::time::Duration = std::time::Duration::from_millis(250);

/// Probe loop on a dedicated reader thread — the Windows path.
///
/// `PeekNamedPipe` (and any main-thread read) can block indefinitely on
/// PTY console-input handles (winpty/conpty), so the deadline was never
/// reached and startup hung. Here the reader thread performs the
/// blocking reads (`read_chunk`: `Some(n > 0)` = `n` bytes in `buf`,
/// `Some(0)` = nothing right now, `None` = no more data will arrive) and
/// forwards each chunk over an mpsc channel; the probing thread blocks
/// only in `recv_timeout` until `deadline` and applies the same
/// scan/decision logic as [`run_dec2026_probe_loop`].
///
/// On EVERY exit path (supported / unsupported / timeout / reader end)
/// the reader is stopped via [`stop_dec2026_reader_thread`]: the stop
/// flag is set and the reader is joined within [`DEC2026_READER_JOIN_BOUND`].
/// The Windows reader never sits inside an uninterruptible blocking
/// `ReadFile` — it waits on the console handle with `WaitForSingleObject`
/// in 10 ms slices and only reads when the OS reports input pending, so a
/// set stop flag is observed within ~10 ms and no byte is consumed after
/// it. The `stop` flag is also passed to `read_chunk`; each iteration
/// re-checks it before waiting or reading.
#[cfg(any(windows, test))]
fn run_dec2026_probe_loop_threaded<F>(
    deadline: std::time::Instant,
    mut read_chunk: F,
) -> (Dec2026ProbeResult, bool)
where
    F: FnMut(&mut [u8], &std::sync::atomic::AtomicBool) -> Option<usize> + Send + 'static,
{
    use std::sync::atomic::{AtomicBool, Ordering};

    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    let reader_stop = std::sync::Arc::clone(&stop);
    let spawned = std::thread::Builder::new()
        .name("forgum-dec2026-reader".to_string())
        .spawn(move || {
            let mut buf = [0u8; 64];
            loop {
                if reader_stop.load(Ordering::SeqCst) {
                    break;
                }
                match read_chunk(&mut buf, &reader_stop) {
                    Some(0) => std::thread::sleep(std::time::Duration::from_millis(1)),
                    Some(n) => {
                        let n = n.min(buf.len());
                        if n == 0 {
                            std::thread::sleep(std::time::Duration::from_millis(1));
                            continue;
                        }
                        // A closed channel means the probing thread has
                        // exited the loop and is stopping this reader.
                        if tx.send(buf[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                    None => break,
                }
            }
        });
    let handle = match spawned {
        Ok(handle) => handle,
        // No reader was spawned, so there is nothing to join.
        Err(_) => return (Dec2026ProbeResult::Unsupported, false),
    };

    let mut accumulated: Vec<u8> = Vec::with_capacity(64);
    let result = loop {
        if let Some(result) = scan_decrqm_2026_response(&accumulated) {
            break result;
        }
        // No complete frame in buffer: dropping pre-ESC garbage is safe.
        trim_accumulated_keep_last_frame(&mut accumulated);
        let now = std::time::Instant::now();
        if now >= deadline {
            break decision_for_threaded_probe(&accumulated);
        }
        match rx.recv_timeout(deadline - now) {
            Ok(chunk) => {
                accumulated.extend_from_slice(&chunk);
                // Trim happens at the top of the next loop iteration,
                // after the scan — never between append and scan.
            }
            // Timeout: deadline reached with the reader still blocked.
            // Disconnected: reader ended (error / no more data) early.
            Err(_) => break decision_for_threaded_probe(&accumulated),
        }
    };

    let joined = stop_dec2026_reader_thread(handle, &stop);
    (result, joined)
}

/// Final threaded-probe decision once the loop can no longer wait:
/// a framed reply anywhere in the accumulated bytes wins; no bytes at
/// all is a timeout; anything else is unsupported.
#[cfg(any(windows, test))]
fn decision_for_threaded_probe(accumulated: &[u8]) -> Dec2026ProbeResult {
    if let Some(result) = scan_decrqm_2026_response(accumulated) {
        return result;
    }
    if accumulated.is_empty() {
        Dec2026ProbeResult::Timeout
    } else {
        Dec2026ProbeResult::Unsupported
    }
}

/// Stop the probe reader thread: set the cooperative stop flag, then
/// join within [`DEC2026_READER_JOIN_BOUND`]. The Windows reader waits
/// on the console handle in 10 ms slices and re-checks the flag each
/// slice, so it observes the stop within ~10 ms — far inside the bound.
/// Returns `true` iff the join completed; on bound expiry the handle is
/// dropped (detached), which is only reachable if the thread is wedged
/// inside a kernel call the wait cannot interrupt.
#[cfg(any(windows, test))]
fn stop_dec2026_reader_thread(
    handle: std::thread::JoinHandle<()>,
    stop: &std::sync::atomic::AtomicBool,
) -> bool {
    use std::sync::atomic::Ordering;

    stop.store(true, Ordering::SeqCst);
    let join_deadline = std::time::Instant::now() + DEC2026_READER_JOIN_BOUND;
    while !handle.is_finished() {
        if std::time::Instant::now() >= join_deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    handle.join().is_ok()
}

/// Raw-ish stdin mode held only for the probe window; restores the exact
/// saved mode on drop.
#[cfg(unix)]
struct ProbeInputMode {
    saved: libc::termios,
}

#[cfg(unix)]
impl ProbeInputMode {
    #[allow(unsafe_code)]
    fn acquire() -> Option<Self> {
        use std::os::unix::io::AsRawFd;
        let fd = std::io::stdin().as_raw_fd();
        let mut saved: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(fd, &mut saved) } != 0 {
            return None;
        }
        let mut raw = saved;
        raw.c_iflag &= !(libc::BRKINT | libc::ICRNL | libc::INPCK | libc::ISTRIP | libc::IXON);
        raw.c_oflag &= !libc::OPOST;
        raw.c_cflag |= libc::CS8;
        raw.c_lflag &= !(libc::ECHO | libc::ICANON | libc::IEXTEN | libc::ISIG);
        raw.c_cc[libc::VMIN] = 0;
        raw.c_cc[libc::VTIME] = 1;
        if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &raw) } != 0 {
            return None;
        }
        Some(Self { saved })
    }
}

#[cfg(unix)]
impl Drop for ProbeInputMode {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        use std::os::unix::io::AsRawFd;
        let fd = std::io::stdin().as_raw_fd();
        unsafe {
            libc::tcsetattr(fd, libc::TCSANOW, &self.saved);
        }
    }
}

/// On Windows, check whether the console input buffer already holds
/// events before the probe writes its query. If the user (or anything
/// else) left bytes pending, the probe would race them into the same
/// buffer; skip the probe entirely instead of risking swallowing input
/// that the shell owns. This is the guard for the "probe must never eat
/// type-ahead" invariant on the only platform where we can cheaply ask.
/// Returns `true` when input is pending (caller must skip the probe).
#[cfg(windows)]
#[allow(unsafe_code)]
fn console_input_pending() -> bool {
    use windows_sys::Win32::System::Console::{
        GetNumberOfConsoleInputEvents, GetStdHandle, STD_INPUT_HANDLE,
    };

    let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    let mut events: u32 = 0;
    // SAFETY: `handle` is the process console input handle; `events` is a
    // valid out-pointer for a single u32. On any failure we report "no
    // pending input" and let the probe proceed — the wait/poll reader
    // still can't block past the deadline.
    let ok = unsafe { GetNumberOfConsoleInputEvents(handle, &mut events) };
    ok != 0 && events > 0
}

/// Unix equivalent of the Windows pending-input guard: `poll(stdin, 0)`
/// returns immediately with POLLIN set when input is already queued —
/// the probe must not race the user's type-ahead.
#[cfg(unix)]
fn console_input_pending() -> bool {
    stdin_readable_within(std::time::Duration::ZERO)
}

/// Non-Unix, non-Windows targets (e.g. bare-metal/embedded): no cheap
/// pending-input query exists, so fail safe and report "input pending"
/// — the probe is skipped rather than risking stdin consumption.
#[cfg(not(any(windows, unix)))]
fn console_input_pending() -> bool {
    true
}

#[cfg(windows)]
struct ProbeInputMode {
    saved_mode: u32,
}

#[cfg(windows)]
impl ProbeInputMode {
    #[allow(unsafe_code)]
    fn acquire() -> Option<Self> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::Console::{
            GetConsoleMode, SetConsoleMode, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT,
            ENABLE_PROCESSED_INPUT, ENABLE_VIRTUAL_TERMINAL_INPUT,
        };
        let handle = std::io::stdin().as_raw_handle() as windows_sys::Win32::Foundation::HANDLE;
        let mut saved_mode: u32 = 0;
        if unsafe { GetConsoleMode(handle, &mut saved_mode) } == 0 {
            return None;
        }
        let probe_mode = (saved_mode | ENABLE_VIRTUAL_TERMINAL_INPUT)
            & !(ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT);
        if unsafe { SetConsoleMode(handle, probe_mode) } == 0 {
            return None;
        }
        Some(Self { saved_mode })
    }
}

#[cfg(windows)]
impl Drop for ProbeInputMode {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::Console::SetConsoleMode;
        let handle = std::io::stdin().as_raw_handle() as windows_sys::Win32::Foundation::HANDLE;
        unsafe {
            SetConsoleMode(handle, self.saved_mode);
        }
    }
}

#[cfg(not(any(unix, windows)))]
struct ProbeInputMode;

#[cfg(not(any(unix, windows)))]
impl ProbeInputMode {
    fn acquire() -> Option<Self> {
        None
    }
}

#[cfg(unix)]
#[allow(unsafe_code)]
fn stdin_readable_within(timeout: std::time::Duration) -> bool {
    use std::os::unix::io::AsRawFd;
    let fd = std::io::stdin().as_raw_fd();
    let mut pfd = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let ms = i32::try_from(timeout.as_millis()).unwrap_or(i32::MAX);
    let ret = unsafe { libc::poll(&mut pfd, 1, ms) };
    ret > 0 && (pfd.revents & libc::POLLIN) != 0
}

/// Outcome of one bounded wait for input readiness on Windows.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WaitOutcome {
    /// The console reports input pending; the caller may read without blocking.
    Signaled,
    /// No input yet; the caller re-checks the stop flag and waits again.
    Pending,
    /// The wait primitive itself failed; give up.
    Failed,
}

/// Core of the Windows reader loop, factored out so it is testable on
/// any platform. `wait` must be non-blocking (bounded by the console
/// slice) and return [`WaitOutcome::Signaled`] only when bytes are
/// actually readable. The stop flag is checked BEFORE every wait and
/// before every read, so a `Signaled` that races a stop still exits
/// without touching the console — no byte is consumed after the reader
/// is asked to stop.
///
/// Accepted residual race (round-3 review LOW-2): a stop set *after* the
/// final pre-read check but before `ReadFile` entry can still consume one
/// chunk. The window is a few instructions and the chunk is discarded by
/// the caller's stop handling; closing it would require locking the
/// console handle against the stopping thread, which the OS does not
/// offer. Documented, not eliminated.
#[cfg(any(windows, test))]
fn wait_then_read<W, R>(
    stop: &std::sync::atomic::AtomicBool,
    wait: &mut W,
    read: &mut R,
    buf: &mut [u8],
) -> Option<usize>
where
    W: FnMut() -> WaitOutcome,
    R: FnMut(&mut [u8]) -> Option<usize>,
{
    loop {
        if stop.load(std::sync::atomic::Ordering::SeqCst) {
            return None;
        }
        match wait() {
            WaitOutcome::Signaled => {
                // The wait returned with input ready, but the probing
                // thread may have set `stop` in the meantime — never
                // consume a byte after stop was requested.
                if stop.load(std::sync::atomic::Ordering::SeqCst) {
                    return None;
                }
                return read(buf);
            }
            WaitOutcome::Pending => {}
            WaitOutcome::Failed => return None,
        }
    }
}

/// Unix probe read: `poll` first, then a read already bounded by the
/// probe termios (`VMIN=0`/`VTIME=1`), so this can never block past the
/// deadline by more than one VTIME tick. Unchanged behaviour.
#[cfg(unix)]
fn read_available_within(deadline: std::time::Instant, buf: &mut [u8]) -> Option<usize> {
    let remaining = deadline.saturating_duration_since(std::time::Instant::now());
    if remaining.is_zero() || !stdin_readable_within(remaining) {
        return None;
    }
    std::io::Read::read(&mut std::io::stdin().lock(), buf).ok()
}

/// Windows probe read chunk: wait for pending console input with
/// `WaitForSingleObject` in 10 ms slices (console input handles are
/// waitable) and only call `ReadFile` once the OS reports input pending.
/// Unlike a straight blocking `ReadFile`, this can never sit past the
/// stop flag: each slice re-checks `stop` and the find-then-read race is
/// at most one 10 ms slice. `ReadConsoleInput`-class bytes arrive attached
/// to key events; `ReadFile` on the console input handle returns them
/// raw, which is what the DECRQM scan expects.
///
/// Called only from the dedicated reader thread spawned by
/// `run_dec2026_probe_loop_threaded`; the probing thread applies the
/// deadline via the channel timeout and joins this reader on every exit
/// path, so no reader is left behind to consume future keystrokes.
#[cfg(windows)]
#[allow(unsafe_code)]
fn read_chunk_windows_wait(buf: &mut [u8], stop: &std::sync::atomic::AtomicBool) -> Option<usize> {
    use windows_sys::Win32::Foundation::{INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows_sys::Win32::Storage::FileSystem::ReadFile;
    use windows_sys::Win32::System::Console::{GetStdHandle, STD_INPUT_HANDLE};
    use windows_sys::Win32::System::Threading::WaitForSingleObject;

    if buf.is_empty() {
        return None;
    }
    let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    if handle == INVALID_HANDLE_VALUE {
        return None;
    }
    let wait = || unsafe {
        match WaitForSingleObject(handle, 10) {
            WAIT_OBJECT_0 => WaitOutcome::Signaled,
            WAIT_TIMEOUT => WaitOutcome::Pending,
            _ => WaitOutcome::Failed,
        }
    };
    let read = |out: &mut [u8]| {
        let mut n: u32 = 0;
        // SAFETY: `out` is a valid writable buffer of `out.len()` bytes;
        // `n` is a valid out-pointer; `handle` is the process console
        // input handle owned by the reader thread for this call only.
        let ok = unsafe {
            ReadFile(
                handle,
                out.as_mut_ptr(),
                out.len() as u32,
                &mut n,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 || n == 0 {
            None
        } else {
            Some(n as usize)
        }
    };
    wait_then_read(stop, &mut { wait }, &mut { read }, buf)
}

#[cfg(not(any(unix, windows)))]
fn read_available_within(_deadline: std::time::Instant, _buf: &mut [u8]) -> Option<usize> {
    None
}

/// Return the row reserved for the prompt. The engine never writes to rows
/// at or below this index in background mode.
#[must_use]
pub fn overlay_height(total_rows: u16) -> u16 {
    // Reserve the bottom 3 rows (typical prompt height). Floor of 1 row so
    // even a 1-row terminal gets a visible overlay.
    total_rows.saturating_sub(3).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    // `cargo test` runs the unit tests of one binary in parallel by
    // default, on threads that share the *process-wide* env. Tests
    // below mutate `TERM` and `TERM_PROGRAM`. Without this mutex a
    // sibling test running on another worker thread racing the same
    // mutation exposes non-deterministic state at the assert site
    // (CI log: "left: None, right: Kitty" under `cargo test --workspace`
    // because a `set_var("TERM_PROGRAM", "WezTerm")` somewhere else
    // interleaved with our `set_var("TERM_PROGRAM", "kitty")`).
    //
    // The lock is process-global; only the env-mutating tests take it.
    // Tests that don't touch env run as before and stay parallel.
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn size_fallback_sane() {
        let (w, h) = terminal_size();
        assert!(w > 0 && w <= 1000);
        assert!(h > 0 && h <= 1000);
    }

    #[test]
    fn overlay_height_clamps() {
        assert_eq!(overlay_height(40), 37);
        assert_eq!(overlay_height(3), 1);
        assert_eq!(overlay_height(1), 1);
        assert_eq!(overlay_height(0), 1);
    }

    #[test]
    fn color_level_strings() {
        assert_eq!(ColorLevel::Ansi8.as_str(), "ansi8");
        assert_eq!(ColorLevel::Ansi256.as_str(), "ansi256");
        assert_eq!(ColorLevel::TrueColor.as_str(), "truecolor");
    }

    #[test]
    fn detect_is_stable() {
        // Just make sure it doesn't panic.
        let _ = detect_color_level();
    }

    #[test]
    fn capabilities_struct_has_sync_and_graphics_fields() {
        let caps = TerminalCapabilities::probe();
        // Type checks: sync is a bool, graphics is GraphicsCaps.
        let _: bool = caps.sync;
        let _: GraphicsCaps = caps.graphics;
    }

    #[test]
    fn detect_sync_support_conservative_fallback() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let saved_wt_session = std::env::var_os("WT_SESSION");
        let saved_wt_profile = std::env::var_os("WT_PROFILE_ID");
        let saved_tp = std::env::var_os("TERM_PROGRAM");
        let saved_term = std::env::var_os("TERM");

        // No allowlisted program and no tty-ish env → conservative false.
        std::env::remove_var("TERM_PROGRAM");
        std::env::remove_var("WT_SESSION");
        std::env::remove_var("WT_PROFILE_ID");
        std::env::set_var("TERM", "dumb");

        // TERM=dumb: the probe short-circuits to Unsupported regardless
        // of any allowlisted program, so sync stays off — even for an
        // allowlisted emulator name, because only a positive DECRQM
        // answer enables markers.
        std::env::set_var("TERM_PROGRAM", "WezTerm");
        assert!(!detect_sync_support());

        // Restore environment
        if let Some(v) = saved_wt_session {
            std::env::set_var("WT_SESSION", v);
        } else {
            std::env::remove_var("WT_SESSION");
        }
        if let Some(v) = saved_wt_profile {
            std::env::set_var("WT_PROFILE_ID", v);
        } else {
            std::env::remove_var("WT_PROFILE_ID");
        }
        if let Some(v) = saved_tp {
            std::env::set_var("TERM_PROGRAM", v);
        } else {
            std::env::remove_var("TERM_PROGRAM");
        }
        if let Some(v) = saved_term {
            std::env::set_var("TERM", v);
        } else {
            std::env::remove_var("TERM");
        }
    }

    #[test]
    fn detect_graphics_cap_kitty_and_sixel() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        std::env::remove_var("TERM");
        std::env::remove_var("TERM_PROGRAM");
        assert_eq!(detect_graphics_cap(), GraphicsCaps::None);

        std::env::set_var("TERM_PROGRAM", "kitty");
        assert_eq!(detect_graphics_cap(), GraphicsCaps::Kitty);
        std::env::remove_var("TERM_PROGRAM");

        std::env::set_var("TERM", "sixel");
        assert_eq!(detect_graphics_cap(), GraphicsCaps::Sixel);
        std::env::remove_var("TERM");
    }

    #[test]
    fn graphics_backend_vetoes_sync_probe() {
        // Review round 1 (MED-1): any detected graphics backend must veto
        // the DECRQM probe (and hence render_sync's synchronized-output
        // path); only a graphics-free terminal may probe.
        assert!(graphics_vetoes_sync_probe(GraphicsCaps::Sixel));
        assert!(graphics_vetoes_sync_probe(GraphicsCaps::Kitty));
        assert!(!graphics_vetoes_sync_probe(GraphicsCaps::None));
    }

    #[test]
    fn probe_populates_sync_and_graphics() {
        let caps = TerminalCapabilities::probe();
        let _: bool = caps.sync;
        let _: GraphicsCaps = caps.graphics;
        let _: TerminalEmulator = caps.emulator;
        let _: SplitMode = caps.split_mode;
    }

    #[test]
    fn terminal_emulator_names_and_ids() {
        let emulators = [
            (
                TerminalEmulator::WindowsTerminal,
                "Windows Terminal",
                "windows_terminal",
            ),
            (TerminalEmulator::WezTerm, "WezTerm", "wezterm"),
            (TerminalEmulator::Kitty, "Kitty", "kitty"),
            (TerminalEmulator::Alacritty, "Alacritty", "alacritty"),
            (TerminalEmulator::Ghostty, "Ghostty", "ghostty"),
            (TerminalEmulator::ITerm2, "iTerm2", "iterm2"),
            (TerminalEmulator::Foot, "Foot", "foot"),
            (TerminalEmulator::Vte, "VTE (GNOME Terminal/Tilix)", "vte"),
            (TerminalEmulator::Konsole, "Konsole", "konsole"),
            (TerminalEmulator::XTerm, "XTerm", "xterm"),
            (TerminalEmulator::Urxvt, "urxvt", "urxvt"),
            (TerminalEmulator::Mintty, "Mintty", "mintty"),
            (
                TerminalEmulator::AppleTerminal,
                "Apple Terminal",
                "apple_terminal",
            ),
            (
                TerminalEmulator::ConHost,
                "Legacy Windows ConHost",
                "conhost",
            ),
            (
                TerminalEmulator::LinuxConsole,
                "Linux Virtual Console (TTY)",
                "linux_console",
            ),
            (
                TerminalEmulator::SerialConsole,
                "Serial/Hypervisor Console",
                "serial_console",
            ),
            (TerminalEmulator::Dumb, "Dumb / Non-TTY", "dumb"),
            (TerminalEmulator::GenericVt, "Generic VT", "generic_vt"),
        ];

        for (emu, name, id) in emulators {
            assert_eq!(emu.name(), name);
            assert_eq!(emu.id(), id);
        }
    }

    #[test]
    fn terminal_emulator_decstbm_and_split_modes() {
        // Modern terminals support DECSTBM and default to Decstbm mode
        assert!(TerminalEmulator::WindowsTerminal.supports_decstbm());
        assert_eq!(
            TerminalEmulator::WindowsTerminal.recommended_split_mode(),
            SplitMode::Decstbm
        );

        assert!(TerminalEmulator::WezTerm.supports_decstbm());
        assert!(TerminalEmulator::WezTerm.supports_decslrm());
        assert!(TerminalEmulator::WezTerm.native_split_available());

        assert!(TerminalEmulator::Kitty.supports_decstbm());
        assert!(TerminalEmulator::Kitty.native_split_available());

        assert!(TerminalEmulator::Alacritty.supports_decstbm());
        assert!(TerminalEmulator::Ghostty.supports_decstbm());
        assert!(TerminalEmulator::Foot.supports_decstbm());
        assert!(TerminalEmulator::Vte.supports_decstbm());
        assert!(TerminalEmulator::Konsole.supports_decstbm());
        assert!(TerminalEmulator::ITerm2.supports_decstbm());

        // Hardware / legacy limitations
        assert!(!TerminalEmulator::ConHost.supports_decstbm());
        assert_eq!(
            TerminalEmulator::ConHost.recommended_split_mode(),
            SplitMode::PrecmdFallback
        );
        assert!(TerminalEmulator::ConHost.limitation_notes().is_some());

        assert!(!TerminalEmulator::LinuxConsole.supports_decstbm());
        assert_eq!(
            TerminalEmulator::LinuxConsole.recommended_split_mode(),
            SplitMode::PrecmdFallback
        );
        assert!(TerminalEmulator::LinuxConsole.limitation_notes().is_some());

        assert!(!TerminalEmulator::Dumb.supports_decstbm());
        assert_eq!(
            TerminalEmulator::Dumb.recommended_split_mode(),
            SplitMode::Disabled
        );
    }

    #[test]
    fn iterm2_plan_escapes_shell_and_applescript_metacharacters() {
        // W-03: an argument carrying `"` must not terminate the AppleScript
        // literal, and arguments with spaces must keep their boundaries.
        let args = vec![
            "/usr/local/bin/forgum".to_string(),
            "--text".to_string(),
            "x\"; do shell script \"touch /tmp/pwned\"; --".to_string(),
            "hello world".to_string(),
        ];
        let plan = plan_native_split(
            TerminalEmulator::ITerm2,
            &crate::mux::Mux::None,
            10,
            0.35,
            &args,
        )
        .expect("iTerm2 plan");
        let script = plan.args.join(" ");
        assert!(
            !script.contains("x\"; do shell script"),
            "raw quote leaked: {script}"
        );
        assert!(
            script.contains("\\\"touch /tmp/pwned\\\""),
            "payload not escaped: {script}"
        );
        assert!(
            script.contains("'hello world'"),
            "argument boundary lost: {script}"
        );
    }

    #[test]
    fn plan_native_split_multiplexers_and_apis() {
        let no_mux = crate::mux::Mux::None;
        let tmux_mux = crate::mux::Mux::Tmux {
            pane: "%1".into(),
            session: "dev".into(),
        };
        let zellij_mux = crate::mux::Mux::Zellij { tab: "main".into() };

        let args = vec![
            "render".to_string(),
            "--animal".to_string(),
            "tux".to_string(),
        ];

        // Tmux plan
        let plan_tmux = plan_native_split(TerminalEmulator::GenericVt, &tmux_mux, 12, 0.35, &args);
        assert!(plan_tmux.is_some());
        let p_tmux = plan_tmux.unwrap();
        assert_eq!(p_tmux.target, "tmux");
        assert_eq!(p_tmux.program, "tmux");
        assert!(p_tmux.args.contains(&"split-window".to_string()));
        assert!(p_tmux.args.contains(&"12".to_string()));

        // Zellij plan
        let plan_zellij =
            plan_native_split(TerminalEmulator::GenericVt, &zellij_mux, 12, 0.35, &args);
        assert!(plan_zellij.is_some());
        let p_zellij = plan_zellij.unwrap();
        assert_eq!(p_zellij.target, "zellij");
        assert_eq!(p_zellij.program, "zellij");

        // WezTerm plan
        let plan_wez = plan_native_split(TerminalEmulator::WezTerm, &no_mux, 10, 0.30, &args);
        assert!(plan_wez.is_some());
        let p_wez = plan_wez.unwrap();
        assert_eq!(p_wez.target, "wezterm");
        assert_eq!(p_wez.program, "wezterm");
        assert!(p_wez.args.contains(&"split-pane".to_string()));
        assert!(p_wez.args.contains(&"30".to_string()));

        // Kitty plan
        let plan_kitty = plan_native_split(TerminalEmulator::Kitty, &no_mux, 10, 0.25, &args);
        assert!(plan_kitty.is_some());
        let p_kitty = plan_kitty.unwrap();
        assert_eq!(p_kitty.target, "kitty");
        assert_eq!(p_kitty.program, "kitty");
        assert!(p_kitty.args.contains(&"--bias=25".to_string()));

        // Windows Terminal plan
        let plan_wt =
            plan_native_split(TerminalEmulator::WindowsTerminal, &no_mux, 10, 0.35, &args);
        if is_wsl() {
            assert!(plan_wt.is_none());
        } else {
            assert!(plan_wt.is_some());
            let p_wt = plan_wt.unwrap();
            assert_eq!(p_wt.target, "windows_terminal");
            assert_eq!(p_wt.program, "wt.exe");
            assert!(p_wt.args.contains(&"sp".to_string()));
        }

        // Alacritty has no native split API (pure VT)
        let plan_alacritty =
            plan_native_split(TerminalEmulator::Alacritty, &no_mux, 10, 0.35, &args);
        assert!(plan_alacritty.is_none());
    }

    #[test]
    fn detect_terminal_emulator_environment_variables() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());

        // Helper to clear common emulator indicators
        let clear_vars = || {
            std::env::remove_var("WT_SESSION");
            std::env::remove_var("WT_PROFILE_ID");
            std::env::remove_var("WEZTERM_PANE");
            std::env::remove_var("WEZTERM_EXECUTABLE");
            std::env::remove_var("WEZTERM_UNIX_SOCKET");
            std::env::remove_var("KITTY_WINDOW_ID");
            std::env::remove_var("KITTY_PID");
            std::env::remove_var("GHOSTTY_RESOURCES_DIR");
            std::env::remove_var("ALACRITTY_LOG");
            std::env::remove_var("ALACRITTY_WINDOW_ID");
            std::env::remove_var("ALACRITTY_SOCKET");
            std::env::remove_var("FOOT_SERVER_SOCKET");
            std::env::remove_var("ITERM_SESSION_ID");
            std::env::remove_var("MINTTY_SHORTCUT");
            std::env::remove_var("VTE_VERSION");
            std::env::remove_var("TILIX_ID");
            std::env::remove_var("TERMINATOR_UUID");
            std::env::remove_var("KONSOLE_VERSION");
            std::env::remove_var("KONSOLE_DBUS_SERVICE");
            std::env::remove_var("RXVT_SOCKET");
            std::env::remove_var("XTERM_VERSION");
            std::env::remove_var("TERM_PROGRAM");
            std::env::remove_var("TERM");
        };

        clear_vars();
        std::env::set_var("WT_SESSION", "9876-uuid");
        assert_eq!(
            detect_terminal_emulator(),
            TerminalEmulator::WindowsTerminal
        );

        clear_vars();
        std::env::set_var("WEZTERM_PANE", "3");
        assert_eq!(detect_terminal_emulator(), TerminalEmulator::WezTerm);

        clear_vars();
        std::env::set_var("KITTY_WINDOW_ID", "1");
        assert_eq!(detect_terminal_emulator(), TerminalEmulator::Kitty);

        clear_vars();
        std::env::set_var("GHOSTTY_RESOURCES_DIR", "/usr/share/ghostty");
        assert_eq!(detect_terminal_emulator(), TerminalEmulator::Ghostty);

        clear_vars();
        std::env::set_var("ALACRITTY_LOG", "/tmp/alacritty.log");
        assert_eq!(detect_terminal_emulator(), TerminalEmulator::Alacritty);

        clear_vars();
        std::env::set_var("FOOT_SERVER_SOCKET", "/run/user/1000/foot.sock");
        assert_eq!(detect_terminal_emulator(), TerminalEmulator::Foot);

        clear_vars();
        std::env::set_var("ITERM_SESSION_ID", "w0t0p0:...");
        assert_eq!(detect_terminal_emulator(), TerminalEmulator::ITerm2);

        clear_vars();
        std::env::set_var("VTE_VERSION", "7600");
        assert_eq!(detect_terminal_emulator(), TerminalEmulator::Vte);

        clear_vars();
        std::env::set_var("KONSOLE_VERSION", "230800");
        assert_eq!(detect_terminal_emulator(), TerminalEmulator::Konsole);

        clear_vars();
        std::env::set_var("TERM", "linux");
        assert_eq!(detect_terminal_emulator(), TerminalEmulator::LinuxConsole);

        clear_vars();
        std::env::set_var("TERM", "dumb");
        assert_eq!(detect_terminal_emulator(), TerminalEmulator::Dumb);

        clear_vars();
        std::env::set_var("TERM", "vt100");
        assert_eq!(detect_terminal_emulator(), TerminalEmulator::SerialConsole);

        clear_vars();
    }

    #[test]
    fn test_aspect_ratio_classification_and_metrics() {
        // UltraWide 21:9 (e.g. 210 cols x 40 rows => visual AR = 210 / 80 = 2.625)
        let uw = AspectRatioFormat::from_dimensions(210, 40);
        assert_eq!(uw, AspectRatioFormat::UltraWide21x9);
        assert_eq!(uw.as_str(), "21:9");
        assert_eq!(uw.display_name(), "21:9 UltraWide");
        assert!(uw.peak_density_multiplier() >= 1.3);
        assert!(uw.default_horizon_fraction() >= 0.8);
        assert!(uw.mountain_amplitude_multiplier() <= 0.85);

        // Widescreen 16:9 (e.g. 120 cols x 34 rows => visual AR = 120 / 68 = 1.764)
        let ws = AspectRatioFormat::from_dimensions(120, 34);
        assert_eq!(ws, AspectRatioFormat::Widescreen16x9);
        assert_eq!(ws.as_str(), "16:9");
        assert_eq!(ws.display_name(), "16:9 Widescreen");
        assert_eq!(ws.peak_density_multiplier(), 1.0);
        assert_eq!(ws.mountain_amplitude_multiplier(), 1.0);

        // Tall 16:10 (e.g. 100 cols x 32 rows => visual AR = 100 / 64 = 1.562)
        let t10 = AspectRatioFormat::from_dimensions(100, 32);
        assert_eq!(t10, AspectRatioFormat::Tall16x10);
        assert_eq!(t10.as_str(), "16:10");
        assert_eq!(t10.display_name(), "16:10 Golden");
        assert!(t10.mountain_amplitude_multiplier() > 1.0);

        // Classic 4:3 (e.g. 80 cols x 30 rows => visual AR = 80 / 60 = 1.333)
        let c43 = AspectRatioFormat::from_dimensions(80, 30);
        assert_eq!(c43, AspectRatioFormat::Standard4x3);
        assert_eq!(c43.as_str(), "4:3");
        assert_eq!(c43.display_name(), "4:3 Classic");
        assert!(c43.mountain_amplitude_multiplier() > 1.2);

        // Square 1:1 (e.g. 80 cols x 42 rows => visual AR = 80 / 84 = 0.952)
        let sq = AspectRatioFormat::from_dimensions(80, 42);
        assert_eq!(sq, AspectRatioFormat::Square1x1);
        assert_eq!(sq.as_str(), "1:1");
        assert_eq!(sq.display_name(), "1:1 Square");
        assert!(sq.mountain_amplitude_multiplier() >= 1.4);

        // Narrow vertical / small splits (e.g. 50 cols x 30 rows or 60 cols x 60 rows => visual AR = 60 / 120 = 0.5)
        let narrow_w = AspectRatioFormat::from_dimensions(50, 30);
        assert_eq!(narrow_w, AspectRatioFormat::NarrowVertical);
        let narrow_ratio = AspectRatioFormat::from_dimensions(60, 60);
        assert_eq!(narrow_ratio, AspectRatioFormat::NarrowVertical);
        assert_eq!(narrow_w.as_str(), "narrow");
        assert_eq!(narrow_w.display_name(), "Narrow / Vertical");

        // Micro-pane and Nano-pane scaling verification (30x30 down to 15x15)
        assert!(AspectRatioFormat::is_micro_pane(30, 30));
        assert!(AspectRatioFormat::is_micro_pane(20, 20));
        assert!(AspectRatioFormat::is_nano_pane(15, 15));
        assert!(AspectRatioFormat::is_nano_pane(20, 16));

        // Scaling percentages
        let scale_80x24 = AspectRatioFormat::viewport_scaling_percentage(80, 24);
        assert_eq!(scale_80x24, 100);

        let scale_30x30 = AspectRatioFormat::viewport_scaling_percentage(30, 30);
        assert!((40..=80).contains(&scale_30x30));

        let scale_15x15 = AspectRatioFormat::viewport_scaling_percentage(15, 15);
        assert!((15..=40).contains(&scale_15x15));

        // 30x15 small split pane: visual AR = 30 / (2 * 15) = 1.0 (Square)
        let square_30x15 = AspectRatioFormat::from_dimensions(30, 15);
        assert_eq!(square_30x15, AspectRatioFormat::Square1x1);

        // 15x15 micro pane: visual AR = 15 / (2 * 15) = 0.5 (NarrowVertical)
        let micro_15x15 = AspectRatioFormat::from_dimensions(15, 15);
        assert_eq!(micro_15x15, AspectRatioFormat::NarrowVertical);
    }

    #[test]
    fn decrqm_parser_supported_values_1_and_2() {
        assert_eq!(
            parse_decrqm_2026_response(b"\x1b[?2026;1$y"),
            Dec2026ProbeResult::Supported
        );
        assert_eq!(
            parse_decrqm_2026_response(b"\x1b[?2026;2$y"),
            Dec2026ProbeResult::Supported
        );
        // Leading keystroke garbage before the framed reply is skipped.
        assert_eq!(
            parse_decrqm_2026_response(b"ab\x1b[?2026;1$y"),
            Dec2026ProbeResult::Supported
        );
    }

    #[test]
    fn decrqm_parser_unsupported_zero_and_garbage() {
        assert_eq!(
            parse_decrqm_2026_response(b"\x1b[?2026;0$y"),
            Dec2026ProbeResult::Unsupported
        );
        // Empty (timeout-shaped), incomplete, unframed, and plain garbage
        // input never count as support.
        for garbage in [
            &b""[..],
            b"hello",
            b"\x1b[?2026;",
            b"\x1b[?2026;1",
            b"\x1b[?2026$ybad",
            b"1",
        ] {
            assert_eq!(
                parse_decrqm_2026_response(garbage),
                Dec2026ProbeResult::Unsupported,
                "garbage input must be unsupported: {garbage:?}"
            );
        }
    }

    #[test]
    fn dec2026_presenter_decision_is_pure_probe_plus_env() {
        let none = MuxSyncEvidence::default();
        let tmux = MuxSyncEvidence {
            in_tmux: true,
            ..MuxSyncEvidence::default()
        };
        let zellij = MuxSyncEvidence {
            in_zellij: true,
            ..MuxSyncEvidence::default()
        };
        // Supported + no blocking mux => enable.
        assert!(dec2026_presenter_should_enable(
            Dec2026ProbeResult::Supported,
            none
        ));
        // Inside tmux/zellij without passthrough evidence => never enable,
        // even when the probe answered supported (conservative env gate).
        assert!(!dec2026_presenter_should_enable(
            Dec2026ProbeResult::Supported,
            tmux
        ));
        assert!(!dec2026_presenter_should_enable(
            Dec2026ProbeResult::Supported,
            zellij
        ));
        // Positive passthrough evidence lifts the mux block.
        assert!(dec2026_presenter_should_enable(
            Dec2026ProbeResult::Supported,
            MuxSyncEvidence {
                tmux_passthrough: true,
                ..tmux
            }
        ));
        assert!(dec2026_presenter_should_enable(
            Dec2026ProbeResult::Supported,
            MuxSyncEvidence {
                zellij_passthrough: true,
                ..zellij
            }
        ));
        // Unsupported / Timeout never enable, mux or not.
        for probe in [Dec2026ProbeResult::Unsupported, Dec2026ProbeResult::Timeout] {
            assert!(!dec2026_presenter_should_enable(probe, none));
            assert!(!dec2026_presenter_should_enable(probe, tmux));
        }
    }

    #[test]
    fn mux_sync_evidence_from_vars() {
        let from_pairs = |pairs: &[(&str, &str)]| {
            MuxSyncEvidence::from_vars(|key| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, v)| (*v).to_string())
            })
        };
        let tmux = from_pairs(&[("TMUX", "/tmp/tmux-1000/default,1,0")]);
        assert!(tmux.in_tmux && tmux.blocks_sync());
        let tmux_pt = from_pairs(&[
            ("TMUX", "/tmp/tmux-1000/default,1,0"),
            ("FORGUM_TMUX_PASSTHROUGH", "1"),
        ]);
        assert!(tmux_pt.in_tmux && tmux_pt.tmux_passthrough && !tmux_pt.blocks_sync());
        let zellij = from_pairs(&[("ZELLIJ_SESSION_NAME", "main")]);
        assert!(zellij.in_zellij && zellij.blocks_sync());
        assert_eq!(from_pairs(&[]), MuxSyncEvidence::default());
    }

    #[test]
    fn dec2026_presenter_should_enable_current_respects_mux_veto() {
        // Presenter selection veto order at the live entry point: mux
        // evidence that blocks sync must short-circuit to `false` without a
        // probe being able to flip the decision (a supported probe answer
        // is overridden by the veto). Uses the process env, so serialized
        // with the other env-mutating tests via ENV_LOCK.
        let _guard = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let saved_tmux = std::env::var_os("TMUX");
        let saved_tp = std::env::var_os("TMUX_PASSTHROUGH");
        let saved_ftp = std::env::var_os("FORGUM_TMUX_PASSTHROUGH");
        let saved_zellij = std::env::var_os("ZELLIJ");
        let saved_zellij_session = std::env::var_os("ZELLIJ_SESSION_NAME");
        let saved_zellij_pane = std::env::var_os("ZELLIJ_PANE_ID");
        let saved_zp = std::env::var_os("ZELLIJ_PASSTHROUGH");
        let saved_fzp = std::env::var_os("FORGUM_ZELLIJ_PASSTHROUGH");

        // tmux without passthrough evidence -> veto, probe unreachable.
        std::env::set_var("TMUX", "/tmp/tmux-1000/default,1,0");
        std::env::remove_var("TMUX_PASSTHROUGH");
        std::env::remove_var("FORGUM_TMUX_PASSTHROUGH");
        std::env::remove_var("ZELLIJ");
        std::env::remove_var("ZELLIJ_SESSION_NAME");
        std::env::remove_var("ZELLIJ_PANE_ID");
        assert!(
            !dec2026_presenter_should_enable_current(),
            "mux veto must win regardless of probe outcome"
        );

        // zellij without passthrough evidence -> veto as well.
        std::env::remove_var("TMUX");
        std::env::set_var("ZELLIJ_SESSION_NAME", "t");
        std::env::remove_var("ZELLIJ_PASSTHROUGH");
        std::env::remove_var("FORGUM_ZELLIJ_PASSTHROUGH");
        assert!(
            !dec2026_presenter_should_enable_current(),
            "zellij veto must win regardless of probe outcome"
        );

        let restore = |key: &str, val: Option<std::ffi::OsString>| match val {
            Some(v) => std::env::set_var(key, v),
            None => std::env::remove_var(key),
        };
        restore("TMUX", saved_tmux);
        restore("TMUX_PASSTHROUGH", saved_tp);
        restore("FORGUM_TMUX_PASSTHROUGH", saved_ftp);
        restore("ZELLIJ", saved_zellij);
        restore("ZELLIJ_SESSION_NAME", saved_zellij_session);
        restore("ZELLIJ_PANE_ID", saved_zellij_pane);
        restore("ZELLIJ_PASSTHROUGH", saved_zp);
        restore("FORGUM_ZELLIJ_PASSTHROUGH", saved_fzp);
    }

    #[test]
    fn dec2026_probe_timeout_budget_is_short() {
        assert_eq!(DEC2026_PROBE_TIMEOUT, std::time::Duration::from_millis(100));
        assert_eq!(DECRQM_2026_QUERY, b"\x1b[?2026$p");
    }

    #[test]
    fn dec2026_probe_loop_always_empty_reader_times_out_bounded() {
        // Regression (Windows startup hang): an injected reader that
        // never yields bytes — the terminal-never-answers-DECRQM shape —
        // must return Timeout at the deadline within bounded wall time,
        // never hang in a blocking read.
        let timeout = std::time::Duration::from_millis(60);
        let start = std::time::Instant::now();
        let deadline = start + timeout;
        let result = run_dec2026_probe_loop(deadline, |_deadline, _buf| Some(0));
        let elapsed = start.elapsed();
        assert_eq!(result, Dec2026ProbeResult::Timeout);
        assert!(
            elapsed < std::time::Duration::from_secs(2),
            "always-empty reader must time out bounded, took {elapsed:?}"
        );
        assert!(
            elapsed >= timeout,
            "probe loop must wait until the deadline, took {elapsed:?}"
        );
    }

    #[test]
    fn dec2026_probe_loop_injected_supported_and_garbage_readers() {
        // A framed supported reply from the injected reader is detected.
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(200);
        let start = std::time::Instant::now();
        let result = run_dec2026_probe_loop(deadline, |_deadline, buf| {
            let reply = b"\x1b[?2026;1$y";
            buf[..reply.len()].copy_from_slice(reply);
            Some(reply.len())
        });
        assert_eq!(result, Dec2026ProbeResult::Supported);
        assert!(
            start.elapsed() < std::time::Duration::from_secs(2),
            "supported reply must return promptly"
        );

        // Garbage bytes followed by no more data is Unsupported, not Timeout.
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(200);
        let mut delivered = false;
        let result = run_dec2026_probe_loop(deadline, move |_deadline, buf| {
            if delivered {
                return None;
            }
            delivered = true;
            buf[..5].copy_from_slice(b"hello");
            Some(5)
        });
        assert_eq!(result, Dec2026ProbeResult::Unsupported);
    }

    #[test]
    fn dec2026_threaded_probe_blocking_reader_times_out_and_is_joined() {
        // Regression (PTY startup hang): the reader blocks for up to 5s
        // (sleep ticks modelling a blocking ReadFile on a terminal that
        // never answers DECRQM). With a 100ms deadline the threaded loop
        // must still return Timeout in <2s — the deadline is enforced by
        // recv_timeout, never by waiting for the reader — AND the reader
        // thread must be stopped and joined (no leaked thread left
        // consuming input). The reader polls the stop flag between sleep
        // ticks, modelling how CancelSynchronousIo aborts the real
        // Windows ReadFile; uncancelled, it would block the full 5s.
        let timeout = std::time::Duration::from_millis(100);
        let start = std::time::Instant::now();
        let deadline = start + timeout;
        let (result, joined) = run_dec2026_probe_loop_threaded(deadline, |_buf, stop| {
            let block_start = std::time::Instant::now();
            while block_start.elapsed() < std::time::Duration::from_secs(5) {
                if stop.load(std::sync::atomic::Ordering::SeqCst) {
                    return None;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Some(0)
        });
        let elapsed = start.elapsed();
        assert_eq!(result, Dec2026ProbeResult::Timeout);
        assert!(
            elapsed < std::time::Duration::from_secs(2),
            "blocking reader must not hold the probe past its deadline, took {elapsed:?}"
        );
        assert!(
            elapsed >= std::time::Duration::from_millis(90),
            "probe must wait until the deadline, took {elapsed:?}"
        );
        assert!(
            joined,
            "reader thread must be joined on the timeout exit path"
        );
    }

    #[test]
    fn dec2026_threaded_probe_supported_and_garbage_readers_are_joined() {
        // Supported reply on the first chunk, then the reader blocks in
        // its next read: the loop must return as soon as the framed
        // reply is scanned and still stop + join the reader.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let start = std::time::Instant::now();
        let mut calls = 0usize;
        let (result, joined) = run_dec2026_probe_loop_threaded(deadline, move |buf, stop| {
            calls += 1;
            if calls == 1 {
                let reply = b"\x1b[?2026;1$y";
                buf[..reply.len()].copy_from_slice(reply);
                return Some(reply.len());
            }
            // Block in the next read until stopped (the shape of a
            // pending ReadFile after the reply chunk).
            while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            None
        });
        assert_eq!(result, Dec2026ProbeResult::Supported);
        assert!(
            start.elapsed() < std::time::Duration::from_secs(2),
            "supported reply must return promptly"
        );
        assert!(
            joined,
            "reader thread must be joined on the supported exit path"
        );

        // Garbage bytes then reader end: Unsupported (not Timeout), and
        // the already-exited reader joins cleanly on this exit path too.
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(200);
        let mut delivered = false;
        let (result, joined) = run_dec2026_probe_loop_threaded(deadline, move |buf, _stop| {
            if delivered {
                return None;
            }
            delivered = true;
            buf[..5].copy_from_slice(b"hello");
            Some(5)
        });
        assert_eq!(result, Dec2026ProbeResult::Unsupported);
        assert!(
            joined,
            "reader thread must be joined on the reader-end exit path"
        );
    }

    #[test]
    fn wait_then_read_never_reads_after_stop_is_set() {
        use std::sync::atomic::AtomicBool;
        let stop = AtomicBool::new(true); // stop already set
        let mut read_called = false;
        let r = wait_then_read(
            &stop,
            &mut || WaitOutcome::Signaled,
            &mut |_| {
                read_called = true;
                Some(1)
            },
            &mut [0u8; 8],
        );
        assert_eq!(r, None);
        assert!(!read_called, "read must not run once stop is set");
    }

    #[test]
    fn wait_then_read_returns_reader_result_when_signaled() {
        use std::sync::atomic::AtomicBool;
        let stop = AtomicBool::new(false);
        let r = wait_then_read(
            &stop,
            &mut || WaitOutcome::Signaled,
            &mut |buf| {
                buf[0] = 0x1b;
                Some(1)
            },
            &mut [0u8; 8],
        );
        assert_eq!(r, Some(1));
    }

    #[test]
    fn wait_then_read_fails_closed_on_wait_failure() {
        use std::sync::atomic::AtomicBool;
        let stop = AtomicBool::new(false);
        let r = wait_then_read(
            &stop,
            &mut || WaitOutcome::Failed,
            &mut |_| Some(1),
            &mut [0u8; 8],
        );
        assert_eq!(r, None);
    }

    #[test]
    fn scan_prefers_last_complete_frame_and_ignores_stale_prefix() {
        // Stale complete frame followed by the real one: the real one wins.
        let bytes = b"\x1b[?2026;1$y noise \x1b[?2026;0$y";
        assert_eq!(
            scan_decrqm_2026_response(bytes),
            Some(Dec2026ProbeResult::Unsupported)
        );
        let bytes2 = b"\x1b[?2026;0$y trailing \x1b[?2026;2$y";
        assert_eq!(
            scan_decrqm_2026_response(bytes2),
            Some(Dec2026ProbeResult::Supported)
        );
        // Incomplete trailing frame: earlier complete frame still wins.
        let bytes3 = b"\x1b[?2026;2$y then-garbage \x1b[?2026;";
        assert_eq!(
            scan_decrqm_2026_response(bytes3),
            Some(Dec2026ProbeResult::Supported)
        );
        // Garbage with no frame at all.
        assert_eq!(scan_decrqm_2026_response(b"hello world"), None);
    }

    #[test]
    fn wait_then_read_never_reads_when_stop_set_during_signaled_wait() {
        use std::sync::atomic::AtomicBool;
        let stop = AtomicBool::new(false);
        let mut read_called = false;
        let mut wait_calls = 0usize;
        let r = wait_then_read(
            &stop,
            &mut || {
                wait_calls += 1;
                if wait_calls == 1 {
                    // Simulate the probing thread setting stop while the
                    // console wait was completing — the reader must NOT
                    // touch the console after this.
                    stop.store(true, std::sync::atomic::Ordering::SeqCst);
                    WaitOutcome::Signaled
                } else {
                    WaitOutcome::Pending
                }
            },
            &mut |_| {
                read_called = true;
                Some(1)
            },
            &mut [0u8; 8],
        );
        assert_eq!(r, None);
        assert!(!read_called, "read must not run once stop is set mid-wait");
    }

    #[test]
    fn trim_keeps_last_escape_and_enforces_hard_cap() {
        // Garbage + partial frame tail: everything before the last ESC
        // (the in-flight partial frame) is garbage and must be dropped.
        let mut buf = vec![b'x'; 2000];
        buf.extend_from_slice(&[0x1b, b'[', b'?', b'2', b'0']);
        super::trim_accumulated_keep_last_frame(&mut buf);
        assert_eq!(buf, vec![0x1b, b'[', b'?', b'2', b'0']);

        // No ESC at all over MAX: oldest bytes dropped, hard cap enforced.
        let mut big = vec![b'a'; 5000];
        super::trim_accumulated_keep_last_frame(&mut big);
        assert_eq!(big.len(), 1024);

        // ESC at index 0: the hard cap still wins — keep the newest 1024
        // bytes (the leading ESC is lost, which is fine: a partial frame
        // longer than 1024 bytes is unrecoverable anyway).
        let mut esc_first = vec![0x1b];
        esc_first.extend_from_slice(&[b'b'; 5000]);
        super::trim_accumulated_keep_last_frame(&mut esc_first);
        assert_eq!(esc_first.len(), 1024);
        assert_eq!(esc_first[0], b'b');
    }

    #[test]
    fn scan_skips_malformed_frame_and_finds_later_valid_one() {
        // Malformed terminator at the first candidate; the second frame is valid.
        assert_eq!(
            scan_decrqm_2026_response(b"\x1b[?2026;1$x\x1b[?2026;2$y"),
            Some(Dec2026ProbeResult::Supported)
        );
        // Malformed candidate followed by a non-frame tail: no frame found.
        assert_eq!(scan_decrqm_2026_response(b"\x1b[?2026;1$x hello"), None);
        // Split across chunks: incomplete tail returns None (keep waiting).
        assert_eq!(scan_decrqm_2026_response(b"\x1b[?2026;1"), None);
        // Last complete frame wins within one buffer.
        assert_eq!(
            scan_decrqm_2026_response(b"\x1b[?2026;0$y \x1b[?2026;1$y"),
            Some(Dec2026ProbeResult::Supported)
        );
    }

    #[test]
    fn dec2026_probe_bails_without_tty_and_never_blocks() {
        let start = std::time::Instant::now();
        let result = probe_dec2026_sync(std::time::Duration::from_millis(10));
        assert!(
            start.elapsed() < std::time::Duration::from_secs(2),
            "probe must never block startup"
        );
        if !is_stdout_tty() || !is_stdin_tty() {
            // Piped harness: zero bytes are written or read; the result is
            // a silent Unsupported (legacy fallback), never a hang.
            assert_eq!(result, Dec2026ProbeResult::Unsupported);
        }
    }
}
