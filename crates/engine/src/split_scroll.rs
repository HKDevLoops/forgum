//! Dynamic geometry, terminal area reservation, and DECSTBM split-scroll margin management.
//!
//! Provides dynamic row and column reservation based on mascot anatomy, viewport dimensions,
//! and prompt headroom invariants.

use std::io::Write;

use crate::protocol::SceneConfig;

/// Canonicalize a raw `split_mode` value (CLI, config file, or TUI) to the
/// single vocabulary the engine dispatches on.
///
/// Canonical values: `auto`, `decstbm`, `bounded`, `native`, `precmd`,
/// `disabled`. Historical aliases are folded in so old configs and TUI
/// cycles keep working: `seamless` -> `decstbm`, `precmd-fallback` /
/// `precmd_fallback` -> `precmd`, `native-api` / `native_split` /
/// `native-split` -> `native`. Unknown values return `None`.
#[must_use]
pub fn canonical_split_mode(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "auto" => Some("auto"),
        "decstbm" | "seamless" => Some("decstbm"),
        "bounded" => Some("bounded"),
        "native" | "native-api" | "native_split" | "native-split" => Some("native"),
        "precmd" | "precmd-fallback" | "precmd_fallback" => Some("precmd"),
        "disabled" => Some("disabled"),
        _ => None,
    }
}

/// Normalize an optional raw `split_mode` to its canonical string form.
/// `None`/empty/`none` normalize to `None` (engine default = auto behavior).
#[must_use]
pub fn normalize_split_mode_value(raw: Option<&str>) -> Option<String> {
    let raw = raw?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        return None;
    }
    canonical_split_mode(trimmed).map(str::to_string)
}

/// How a render invocation should be dispatched given the effective scene.
/// SINGLE source of truth for `banner` + `split_mode` routing in the runner:
/// config-file values land in `SceneConfig` (via `build_scene_config`), so
/// dispatching on the scene alone makes both CLI flags and config keys real.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitDispatch {
    /// Full-screen foreground loop.
    Foreground,
    /// Inline banner loop (no alternate screen). Selected by `banner = true`
    /// in config/CLI, or `split_mode = "precmd"` (prompt-redraw fallback).
    Banner,
    /// Native multiplexer pane split (tmux/wezterm/wt.exe via platform plan).
    Native,
    /// Background loop with DECSTBM margins (split-scroll).
    Background,
}

/// Resolve the render dispatch for a scene. Precedence:
/// banner/precmd > disabled > native > decstbm/bounded/background > foreground.
///
/// R-2: an explicit `split_mode = "native"` selects the native split on
/// its own (config-file or CLI) — it no longer also requires
/// `split_scroll`/`background`/`reserve_rows`/`split_ratio`/
/// `shell_attach_mode = "split"`. If the native pane cannot be spawned,
/// the runner's final dispatch maps `Native` to the DECSTBM background
/// loop, matching the "falling back to standard DECSTBM split" message.
#[must_use]
pub fn resolve_split_dispatch(config: &SceneConfig) -> SplitDispatch {
    let mode = config.split_mode.as_deref().and_then(canonical_split_mode);
    if config.banner || mode == Some("precmd") {
        return SplitDispatch::Banner;
    }
    if mode == Some("disabled") {
        return if config.background {
            SplitDispatch::Background
        } else {
            SplitDispatch::Foreground
        };
    }
    if mode == Some("native") {
        return SplitDispatch::Native;
    }
    if config.background
        || config.split_scroll
        || mode == Some("decstbm")
        || mode == Some("bounded")
    {
        return SplitDispatch::Background;
    }
    SplitDispatch::Foreground
}

/// Strip every `--split-mode` flag (both `--split-mode value` and
/// `--split-mode=value` forms) from an argv tail, for native-split
/// child forwarding (R-3). The child must not re-enter native-split
/// spawning, and the flag's value must not leak as a stray positional
/// (message text). A bare token `"native"` that is not a flag value is
/// user text and is preserved.
#[must_use]
pub fn strip_split_mode_flag(args: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len());
    let mut iter = args.iter().peekable();
    while let Some(arg) = iter.next() {
        if arg == "--split-mode" {
            let _ = iter.next(); // consume its value, whatever form it takes
            continue;
        }
        if arg.starts_with("--split-mode=") {
            continue;
        }
        out.push(arg.clone());
    }
    out
}

/// Format the DECSTBM escape sequence to set scroll margins between `top` and `bottom` (1-indexed).
#[inline]
#[must_use]
pub fn format_decstbm(top: usize, bottom: usize) -> String {
    format!("\x1b[{top};{bottom}r")
}

/// Format the DECSTBM reset sequence to restore full-screen scroll margins.
#[inline]
#[must_use]
pub const fn format_reset_decstbm() -> &'static str {
    "\x1b[r"
}

/// Format the line clear sequence with cursor save/restore.
#[inline]
#[must_use]
pub fn format_clear_line(row: usize) -> String {
    format!("\x1b7\x1b[{row};1H\x1b[2K\x1b8")
}

/// Emit DECSTBM scroll margins to `out` with cursor preservation.
pub fn set_decstbm_margins<W: Write>(
    out: &mut W,
    top: usize,
    bottom: usize,
) -> std::io::Result<()> {
    write!(out, "\x1b7\x1b[{top};{bottom}r\x1b8")?;
    out.flush()
}

/// Reset DECSTBM scroll margins to full screen.
pub fn reset_decstbm_margins<W: Write>(out: &mut W) -> std::io::Result<()> {
    write!(out, "\x1b[r")?;
    out.flush()
}

/// Compute reserved rows and columns based on terminal resolution,
/// mascot height, mascot width, config overrides, and dynamic reservation sizing.
pub fn compute_reserved_dimensions_with_cols(
    total_cols: usize,
    total_rows: usize,
    mascot_lines: usize,
    mascot_cols: usize,
    config: &SceneConfig,
) -> (usize, usize) {
    let bounded_split =
        config.split_mode.as_deref().and_then(canonical_split_mode) == Some("bounded");
    let cols = if let Some(rc) = config.reserve_cols {
        (rc as usize).min(total_cols).max(20)
    } else if bounded_split && mascot_cols > 0 {
        // Clamped to mascot width + padding when bounded split is desired
        (mascot_cols + 4).clamp(20, total_cols.max(20))
    } else {
        total_cols.max(20)
    };

    let raw_rows = if let Some(rr) = config.reserve_rows {
        rr as usize
    } else if let Some(ratio) = config.split_ratio {
        let clamped_ratio = ratio.clamp(0.10, 0.75);
        ((total_rows as f32) * clamped_ratio).round() as usize
    } else {
        // Automatic dynamic row reservation: allocate full height required by mascot lines
        mascot_lines
    };

    // Guarantee user gets at least 4 prompt rows in unreserved area if total_rows allows
    let max_safe_rows = total_rows.saturating_sub(4).max(1);
    let rows = raw_rows.min(max_safe_rows).max(1);

    (cols, rows)
}

/// Compute reserved rows and columns based on terminal resolution,
/// mascot height, config overrides, and dynamic reservation sizing.
pub fn compute_reserved_dimensions(
    total_cols: usize,
    total_rows: usize,
    mascot_lines: usize,
    config: &SceneConfig,
) -> (usize, usize) {
    compute_reserved_dimensions_with_cols(total_cols, total_rows, mascot_lines, 0, config)
}

/// Lifecycle state of the split-overlay guard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitOverlayState {
    Active,
    Suspended,
}

/// Guard managing DECSTBM split-overlay margin lifecycle and background editor isolation.
///
/// Invariants:
/// 1. When an interactive editor or command (nvim, vim, emacs, nano, etc.) takes the
///    foreground in the terminal, DECSTBM margins are immediately reset to full screen
///    (`\x1b[r`) and split overlay rendering is suspended (0 bytes written to tty).
/// 2. When the parent shell returns to the foreground, DECSTBM margins are re-asserted,
///    the reserved banner area is cleared, and a full frame redraw is signaled.
#[derive(Debug)]
pub struct SplitOverlayGuard {
    parent_pid: Option<u32>,
    top_margin: usize,
    bottom_margin: usize,
    overlay_rows: usize,
    pub state: SplitOverlayState,
    last_check: std::time::Instant,
    just_resumed: bool,
    check_interval: std::time::Duration,
}

impl SplitOverlayGuard {
    pub fn new(
        parent_pid: Option<u32>,
        top_margin: usize,
        bottom_margin: usize,
        overlay_rows: usize,
    ) -> Self {
        Self {
            parent_pid,
            top_margin,
            bottom_margin,
            overlay_rows,
            state: SplitOverlayState::Active,
            last_check: std::time::Instant::now() - std::time::Duration::from_millis(100),
            just_resumed: false,
            check_interval: std::time::Duration::from_millis(20),
        }
    }

    pub fn update_dimensions(
        &mut self,
        top_margin: usize,
        bottom_margin: usize,
        overlay_rows: usize,
    ) {
        self.top_margin = top_margin;
        self.bottom_margin = bottom_margin;
        self.overlay_rows = overlay_rows;
    }

    /// Force the next `should_render` call to immediately re-evaluate the foreground process check.
    pub fn force_check(&mut self) {
        self.last_check = std::time::Instant::now() - self.check_interval;
    }

    /// Check if the split overlay should write output to the terminal.
    ///
    /// Returns `true` if overlay rendering should proceed.
    /// Returns `false` if overlay rendering is suspended due to an active editor/command.
    pub fn should_render<W: Write>(&mut self, out: &mut W) -> bool {
        let now = std::time::Instant::now();
        if now.duration_since(self.last_check) >= self.check_interval {
            self.last_check = now;
            let is_fg = forgum_platform::is_parent_shell_in_foreground(self.parent_pid);

            match self.state {
                SplitOverlayState::Active => {
                    if !is_fg {
                        // Shell lost foreground to an interactive editor/command!
                        // Unconditionally reset DECSTBM margins so the editor has full screen.
                        let _ = out.write_all(b"\x1b[r\x1b[?6l\x1b[?69l\x1b[0m\x1b[?25h");
                        let _ = out.flush();
                        self.state = SplitOverlayState::Suspended;
                        self.just_resumed = false;
                        return false;
                    }
                }
                SplitOverlayState::Suspended => {
                    if is_fg {
                        // Shell returned to foreground!
                        // Re-assert DECSTBM margins with cursor save/restore.
                        let _ = out.write_all(
                            format!(
                                "\x1b7\x1b[?6l\x1b[{};{}r\x1b8",
                                self.top_margin, self.bottom_margin
                            )
                            .as_bytes(),
                        );
                        // Clear the reserved banner area including separator row (VIS-006)
                        let clear_limit = self.top_margin.saturating_sub(1).max(self.overlay_rows);
                        for y in 1..=clear_limit {
                            let _ =
                                out.write_all(format!("\x1b7\x1b[{y};1H\x1b[2K\x1b8").as_bytes());
                        }
                        let _ = out.flush();
                        self.state = SplitOverlayState::Active;
                        self.just_resumed = true;
                        return true;
                    } else {
                        return false;
                    }
                }
            }
        }

        self.state == SplitOverlayState::Active
    }

    /// Buffered form of [`Self::should_render`] for presenter mode (R-4):
    /// margin resets/re-asserts and clears are appended to `buf` instead of
    /// being written (and flushed) straight to the tty, so the caller can
    /// splice them into the single-writer DEC 2026 frame prefix — exactly
    /// one DEC pair per frame, overlay writes inside it. State transitions
    /// and the return value are identical to `should_render`; when it
    /// returns `false` the bytes in `buf` (a suspend transition's margin
    /// reset) still must be emitted by the caller, e.g. as a prefix-only
    /// presenter frame.
    pub fn should_render_buffered(&mut self, buf: &mut Vec<u8>) -> bool {
        self.should_render(buf)
    }

    /// Returns `true` once if the guard just transitioned from `Suspended` to `Active`,
    /// indicating that the caller should perform a full damage repaint.
    pub fn take_just_resumed(&mut self) -> bool {
        let r = self.just_resumed;
        self.just_resumed = false;
        r
    }

    pub fn is_suspended(&self) -> bool {
        self.state == SplitOverlayState::Suspended
    }
}

impl Drop for SplitOverlayGuard {
    fn drop(&mut self) {
        // Unconditionally reset DECSTBM scroll margins, origin mode, and DECSLRM on drop
        // ensuring margins are restored even if the thread panics or terminates abruptly.
        let mut stdout = std::io::stdout();
        let _ = stdout.write_all(b"\x1b[r\x1b[?6l\x1b[?69l\x1b[0m\x1b[?25h");
        let _ = stdout.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decstbm_formatting_sequences() {
        assert_eq!(format_decstbm(11, 40), "\x1b[11;40r");
        assert_eq!(format_reset_decstbm(), "\x1b[r");
        assert_eq!(format_clear_line(12), "\x1b7\x1b[12;1H\x1b[2K\x1b8");
    }

    #[test]
    fn compute_reserved_dimensions_basic() {
        let config = SceneConfig::default();
        let (cols, rows) = compute_reserved_dimensions(80, 24, 10, &config);
        assert_eq!(cols, 80);
        assert_eq!(rows, 10);
    }

    #[test]
    fn compute_reserved_dimensions_small_panes_30x30_and_15x15() {
        let config = SceneConfig::default();
        // 30x30 pane
        let (cols30, rows30) = compute_reserved_dimensions(30, 30, 8, &config);
        assert_eq!(cols30, 30);
        assert_eq!(rows30, 8);

        // 15x15 micro pane with 6 mascot lines (minimum boundary clamped to 20 columns)
        let (cols15, rows15) = compute_reserved_dimensions(15, 15, 6, &config);
        assert_eq!(cols15, 20);
        assert_eq!(rows15, 6);
    }

    #[test]
    fn split_mode_canonicalization_aliases() {
        assert_eq!(canonical_split_mode("seamless"), Some("decstbm"));
        assert_eq!(canonical_split_mode("precmd-fallback"), Some("precmd"));
        assert_eq!(canonical_split_mode("native-api"), Some("native"));
        assert_eq!(canonical_split_mode(" BOUNDED "), Some("bounded"));
        assert_eq!(canonical_split_mode("bogus"), None);
        assert_eq!(
            normalize_split_mode_value(Some("auto")).as_deref(),
            Some("auto")
        );
        assert_eq!(normalize_split_mode_value(Some("none")), None);
        assert_eq!(normalize_split_mode_value(None), None);
    }

    #[test]
    fn split_dispatch_banner_from_config_and_modes() {
        let cfg = SceneConfig {
            banner: true,
            ..Default::default()
        };
        assert_eq!(resolve_split_dispatch(&cfg), SplitDispatch::Banner);

        let cfg = SceneConfig {
            split_mode: Some("precmd".into()),
            ..Default::default()
        };
        assert_eq!(resolve_split_dispatch(&cfg), SplitDispatch::Banner);

        let mut cfg = SceneConfig {
            split_mode: Some("disabled".into()),
            ..Default::default()
        };
        cfg.split_scroll = true;
        assert_eq!(resolve_split_dispatch(&cfg), SplitDispatch::Foreground);

        let cfg = SceneConfig {
            split_mode: Some("decstbm".into()),
            ..Default::default()
        };
        assert_eq!(resolve_split_dispatch(&cfg), SplitDispatch::Background);

        let mut cfg = SceneConfig {
            split_mode: Some("native".into()),
            ..Default::default()
        };
        cfg.split_scroll = true;
        assert_eq!(resolve_split_dispatch(&cfg), SplitDispatch::Native);

        // R-2: config-only native (no other split flag) is not dead.
        let cfg = SceneConfig {
            split_mode: Some("native".into()),
            ..Default::default()
        };
        assert_eq!(resolve_split_dispatch(&cfg), SplitDispatch::Native);

        assert_eq!(
            resolve_split_dispatch(&SceneConfig::default()),
            SplitDispatch::Foreground
        );
    }

    #[test]
    fn strip_split_mode_flag_handles_all_forms() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // `--split-mode=native` must not survive (child would re-spawn).
        assert_eq!(
            strip_split_mode_flag(&args(&["render", "--split-mode=native", "hi"])),
            args(&["render", "hi"])
        );
        // Value forms are consumed, never leaked as positionals.
        assert_eq!(
            strip_split_mode_flag(&args(&["--split-mode", "native-api", "hi"])),
            args(&["hi"])
        );
        assert_eq!(
            strip_split_mode_flag(&args(&["--split-mode", "decstbm", "hi"])),
            args(&["hi"])
        );
        // A bare "native" user-text token is preserved.
        assert_eq!(
            strip_split_mode_flag(&args(&["render", "native", "hi"])),
            args(&["render", "native", "hi"])
        );
        // Trailing flag with no value does not panic.
        assert_eq!(
            strip_split_mode_flag(&args(&["render", "--split-mode"])),
            args(&["render"])
        );
    }

    #[test]
    fn bounded_split_alias_bounds_columns() {
        let config = SceneConfig {
            split_mode: Some("bounded".into()),
            ..Default::default()
        };
        let (cols, _) = compute_reserved_dimensions_with_cols(120, 40, 10, 30, &config);
        assert_eq!(cols, 34);
    }

    #[test]
    fn split_overlay_writes_buffer_inside_presenter_frame() {
        // R-4: on a Suspended -> Active transition the guard's margin
        // re-assert + clears must land INSIDE the presenter's single DEC
        // 2026 pair (via the frame prefix), never written before it.
        // A `None` parent pid is always "shell in foreground", so the
        // transition is deterministic on every platform.
        let mut guard = SplitOverlayGuard::new(None, 11, 24, 10);
        guard.state = SplitOverlayState::Suspended;
        guard.force_check();

        let mut prefix: Vec<u8> = Vec::new();
        assert!(guard.should_render_buffered(&mut prefix));
        assert_eq!(guard.state, SplitOverlayState::Active);
        let margins: &[u8] = b"\x1b[11;24r";
        assert!(
            prefix.windows(margins.len()).any(|w| w == margins),
            "buffered guard writes must re-assert DECSTBM margins: {prefix:?}"
        );
        assert!(
            !prefix
                .windows(b"\x1b[?2026h".len())
                .any(|w| w == b"\x1b[?2026h"),
            "guard bytes must not carry DEC markers of their own"
        );

        use crate::framebuffer::{Cell as FbCell, Color, FrameBuffer};
        use crate::renderer::Dec2026Presenter;
        let mut fb = FrameBuffer::new(10, 5);
        let _ = fb.set(1, 1, FbCell::new('X', Color::WHITE));
        let mut out: Vec<u8> = Vec::new();
        Dec2026Presenter::new()
            .present_frame(&mut out, &prefix, &fb.back, fb.cols(), &[(1, 1)])
            .unwrap();
        let s = String::from_utf8(out).unwrap();
        assert!(
            s.starts_with("\x1b[?2026h\x1b7\x1b[?6l\x1b[11;24r"),
            "overlay writes inside the DEC pair, right after begin: {s}"
        );
        assert!(s.ends_with("\x1b[?2026l"), "frame closes DEC sync: {s}");
        assert_eq!(
            s.matches("\x1b[?2026h").count(),
            1,
            "exactly one begin: {s}"
        );
        assert_eq!(s.matches("\x1b[?2026l").count(), 1, "exactly one end: {s}");
        assert!(s.contains('X'), "damage follows the overlay prefix: {s}");
        assert!(guard.take_just_resumed(), "resume signals full repaint");

        // Steady-state Active guard buffers nothing.
        let mut steady = SplitOverlayGuard::new(None, 11, 24, 10);
        steady.force_check();
        let mut empty: Vec<u8> = Vec::new();
        assert!(steady.should_render_buffered(&mut empty));
        assert!(empty.is_empty());
    }
}
