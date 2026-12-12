//! Render loops — foreground (own screen) and background (above prompt).
//!
//! **The fixes for BUG-B1, BUG-B2, BUG-T1, BUG-T2, BUG-D7** live here.
//!
//! Invariants:
//! 1. The background loop **never** calls `event::poll` or `event::read`.
//!    (CI-grep enforced by `tests/no_input_reads.rs`.)
//! 2. `duration=0` means "run forever (until signal or control socket)".
//!    (BUG-B2 fix.)
//! 3. Frame counting uses `u64` and `saturating_mul` so it can't overflow.
//!    (BUG-D7 fix.)
//! 4. Signals flip a shared `ShutdownFlag` checked at the top of each loop.
//!    (BUG-T1 fix.)
//! 5. RAII guards (`RawModeGuard`, `AltScreenGuard`, `CursorShowGuard`)
//!    restore terminal state on every exit path including panic.
//!    (BUG-T2 fix.)

use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use forgum_platform::{
    AltScreenGuard, CursorShowGuard, OutputHandle, RawModeGuard, ShutdownFlag, SignalGuard,
    TerminalCapabilities,
};

use crate::control_socket::ControlCmd;
use crate::dna::CowDna;
use crate::effects;
use crate::protocol::SceneConfig;

/// Maximum time we'll sleep in one go.
#[allow(dead_code)]
const MAX_SLEEP: Duration = Duration::from_millis(50);

/// Minimum terminal dimensions for animation. Below this (or in pipes), we print static text.
/// Supports micro-panes (30x30, 20x20) and nano-panes down to at least 15x15.
const MIN_COLS: u16 = 15;
const MIN_ROWS: u16 = 4;

/// Number of rows reserved for the prompt (never render here). Used for
/// computing overlay bounds in background mode.
const PROMPT_GUARD: u16 = 3;

#[allow(dead_code)]
const _PROMPT_GUARD: u16 = PROMPT_GUARD; // keep for Phase 2 overlay region math

/// Run the foreground render loop. Owns the alternate screen; exits on
/// `q`/Esc/`SIGINT`/`SIGTERM`/`SIGHUP` or when `duration` elapses.
///
/// If `composed_text` is provided, it's used directly as the cow art
/// (pre-composed with speech bubble by the cow module). Otherwise falls
/// back to the Phase 0 static cow rendering.
#[allow(clippy::too_many_arguments)]
pub fn render_loop_foreground(
    out: OutputHandle,
    config: SceneConfig,
    shutdown: ShutdownFlag,
    composed_text: Option<&str>,
    cow_dna: CowDna,
    instance_id: u32,
    data_dir: PathBuf,
    cmd_rx: &Option<crossbeam_channel::Receiver<ControlCmd>>,
) -> Result<(), Box<dyn std::error::Error>> {
    let _signals = SignalGuard::install(shutdown.clone())?;

    let caps = TerminalCapabilities::probe();
    let (cols, rows) = (caps.width.max(1), caps.height.max(1));

    let cow_display = composed_text.unwrap_or(&config.text);

    // Tiny-terminal or non-tty pipe guard: print static text and complete requested duration.
    if cols < MIN_COLS
        || rows < MIN_ROWS
        || !forgum_platform::is_stdout_tty()
        || !forgum_platform::is_stdin_tty()
    {
        let cow_text = if composed_text.is_some() {
            cow_display.to_string()
        } else if cow_display.is_empty() {
            effects::default_cow_text().to_string()
        } else {
            format!("{}\n{}", effects::default_cow_text(), cow_display)
        };
        println!("{}", crate::sanitize::terminal_text(&cow_text));
        if config.duration > 0 {
            let start = std::time::Instant::now();
            let limit = std::time::Duration::from_secs(config.duration as u64);
            while !shutdown.is_shutdown() && start.elapsed() < limit {
                let rem = limit.saturating_sub(start.elapsed());
                std::thread::sleep(std::time::Duration::from_millis(10).min(rem));
            }
        }
        return Ok(());
    }

    let _raw = RawModeGuard::acquire()?;
    let _alt = AltScreenGuard::acquire()?;
    let _cur = CursorShowGuard::acquire()?;
    let _timer = forgum_platform::TimerResolutionGuard::acquire();

    let max_frames = compute_max_frames(config.duration, config.fps);

    let exit_result = crate::engine_core::run_engine(
        out,
        config,
        shutdown,
        composed_text,
        cow_dna,
        instance_id,
        data_dir,
        cmd_rx,
        max_frames,
        // Foreground loop owns the screen and input; the background loop
        // (render_loop_background) never reads input.
        true,
    );

    // Drop screen guards to restore the primary terminal screen
    drop(_cur);
    drop(_alt);
    drop(_raw);

    match exit_result {
        Ok(final_text) => {
            // Leave the latest active composed mascot (thought bubble + cow) in the terminal scrollback
            if !final_text.is_empty() {
                println!("\n{}\n", crate::sanitize::terminal_text(&final_text));
            }
            Ok(())
        }
        Err(e) => Err(e),
    }
}

/// Run the background render loop. Does **not** own the alternate screen or
/// raw mode. Does **not** read input. Exits on signal or when `duration`
/// elapses. With `duration=0`, runs forever.
#[allow(clippy::too_many_arguments)]
pub fn render_loop_background(
    out: OutputHandle,
    mut config: SceneConfig,
    shutdown: ShutdownFlag,
    composed_text: Option<&str>,
    cow_dna: CowDna,
    instance_id: u32,
    data_dir: PathBuf,
    cmd_rx: &Option<crossbeam_channel::Receiver<ControlCmd>>,
) -> Result<(), Box<dyn std::error::Error>> {
    let _signals = SignalGuard::install(shutdown.clone())?;

    let caps = TerminalCapabilities::probe();
    let (cols, rows) = (caps.width.max(1), caps.height.max(1));

    let cow_display = composed_text.unwrap_or(&config.text);

    // Tiny-terminal guard: print static text and exit.
    if cols < MIN_COLS || rows < MIN_ROWS {
        let cow_text = if composed_text.is_some() {
            cow_display.to_string()
        } else if cow_display.is_empty() {
            effects::default_cow_text().to_string()
        } else {
            format!("{}\n{}", effects::default_cow_text(), cow_display)
        };
        println!("{}", crate::sanitize::terminal_text(&cow_text));
        return Ok(());
    }

    // Split Shell Overhaul:
    // Check whether the detected emulator supports hardware DECSTBM scroll margins.
    // If split mode is enabled, but the emulator lacks DECSTBM (e.g. legacy ConHost,
    // Linux Virtual Console, dumb terminals), automatically fall back to Mode 3
    // (Dynamic Shell Precmd Redraw / Banner) to prevent terminal display corruption.
    // I-R3: canonicalize first (`seamless` -> `decstbm`, `bounded` included).
    let canonical_split = config
        .split_mode
        .as_deref()
        .and_then(crate::split_scroll::canonical_split_mode);
    let is_split_requested = config.split_scroll
        || config.shell_attach_mode == "split"
        || matches!(canonical_split, Some("decstbm") | Some("bounded"));

    if is_split_requested && !caps.emulator.supports_decstbm() {
        crate::log_warn!(
            "render",
            "Terminal '{}' does not support DECSTBM margins ({:?}). Gracefully downgrading to Mode 3 (Dynamic Precmd Fallback).",
            caps.emulator.name(),
            caps.emulator.limitation_notes()
        );
        config.split_scroll = false;
    }

    // Notice: In overlay background mode, we do NOT hide the cursor so the shell prompt
    // cursor remains completely visible and interactive.
    let _timer = forgum_platform::TimerResolutionGuard::acquire();
    let max_frames = compute_max_frames(config.duration, config.fps);

    let cow_foot = effects::find_cow_foot_y(cow_display);
    let line_count = (cow_foot + 4).max(cow_display.lines().count() + 3).max(6);
    let mascot_cols = cow_display
        .lines()
        .map(crate::cow::str_display_width)
        .max()
        .unwrap_or(0);
    let (overlay_cols, overlay_rows) = compute_reserved_dimensions_with_cols(
        cols as usize,
        rows as usize,
        line_count,
        mascot_cols,
        &config,
    );

    // Update daemon state with the exact reserved rows so shell prompt hooks
    // and split-clear commands know precisely where the shell partition begins!
    let session_id = forgum_platform::detect_session_id();
    let socket_path = forgum_platform::control_socket_path(&session_id);
    let _ = crate::daemon::write_daemon_state(
        instance_id,
        overlay_rows as u16,
        overlay_cols as u16,
        &socket_path,
    );

    crate::engine_core::run_engine_overlay(
        out,
        config,
        shutdown,
        composed_text,
        cow_dna,
        instance_id,
        data_dir,
        cmd_rx,
        max_frames,
        overlay_rows,
        overlay_cols,
        forgum_platform::parent_pid(),
    )
}

/// Legacy fixed row allocation constant, preserved for backward compatibility.
/// Dynamic reservation now dynamically determines required rows directly from mascot anatomy.
#[deprecated(
    note = "Removed in favor of dynamic automatic row reservation based on mascot anatomy"
)]
pub const FIXED_SPLIT_ANIM_ROWS: usize = 10;

pub use crate::split_scroll::{compute_reserved_dimensions, compute_reserved_dimensions_with_cols};

/// Run the banner render loop. Renders inline directly in the terminal scrollback
/// without taking over the screen or clearing history, and positions the cursor
/// cleanly below the finished mascot for the prompt.
#[allow(clippy::too_many_arguments)]
pub fn render_loop_banner(
    mut out: OutputHandle,
    config: SceneConfig,
    shutdown: ShutdownFlag,
    composed_text: Option<&str>,
    cow_dna: CowDna,
    instance_id: u32,
    data_dir: PathBuf,
    cmd_rx: &Option<crossbeam_channel::Receiver<ControlCmd>>,
) -> Result<(), Box<dyn std::error::Error>> {
    let _signals = SignalGuard::install(shutdown.clone())?;

    let caps = TerminalCapabilities::probe();
    let (cols, rows) = (caps.width.max(1), caps.height.max(1));

    let cow_display = composed_text.unwrap_or(&config.text);

    // Tiny-terminal or non-tty pipe guard: print static text and complete requested duration.
    if cols < MIN_COLS || rows < MIN_ROWS || !crossterm::tty::IsTty::is_tty(&std::io::stdout()) {
        let cow_text = if composed_text.is_some() {
            cow_display.to_string()
        } else if cow_display.is_empty() {
            effects::default_cow_text().to_string()
        } else {
            format!("{}\n{}", effects::default_cow_text(), cow_display)
        };
        println!("{}", crate::sanitize::terminal_text(&cow_text));
        if config.duration > 0 {
            let start = std::time::Instant::now();
            let limit = std::time::Duration::from_secs(config.duration as u64);
            while !shutdown.is_shutdown() && start.elapsed() < limit {
                let rem = limit.saturating_sub(start.elapsed());
                std::thread::sleep(std::time::Duration::from_millis(10).min(rem));
            }
        }
        return Ok(());
    }

    let _cur = CursorShowGuard::acquire()?;
    let _timer = forgum_platform::TimerResolutionGuard::acquire();

    let cow_foot = effects::find_cow_foot_y(cow_display);
    let line_count = (cow_foot + 4).max(cow_display.lines().count() + 3).max(6);
    let banner_rows = line_count.min((rows as usize).saturating_sub(1)).max(1);

    let max_frames = if config.duration == 0 {
        1 // Fastfetch-style static banner burst: render 1 frame and terminate cleanly in <10ms
    } else {
        compute_max_frames(config.duration, config.fps)
    };

    // Reserve space inline: print banner_rows newlines, then move up and save origin
    for _ in 0..banner_rows {
        let _ = out.write_all(b"\n");
    }
    let _ = out.write_all(format!("\x1b[{}A\r\x1b7", banner_rows).as_bytes());
    let _ = out.flush();

    crate::engine_core::run_engine_banner(
        out,
        config,
        shutdown,
        composed_text,
        cow_dna,
        instance_id,
        data_dir,
        cmd_rx,
        max_frames,
        banner_rows,
    )
}

fn compute_max_frames(duration_secs: u32, fps: u16) -> u64 {
    // BUG-D7: u64 + saturating_mul to avoid overflow on huge inputs.
    if duration_secs == 0 {
        0 // 0 means "infinite"
    } else {
        (u64::from(duration_secs)).saturating_mul(u64::from(fps.max(1)))
    }
}

/// RAII guard that emits `begin_sync()` immediately and `end_sync()` on drop,
/// so a DEC 2026 synchronized-update block is always closed — even if rendering
/// panics or returns an error — and the terminal is never left in sync mode.
#[allow(dead_code)]
struct SyncGuard<'a, W: Write> {
    out: &'a mut W,
    end: &'static str,
}

#[allow(dead_code)]
impl<'a, W: Write> SyncGuard<'a, W> {
    fn begin(out: &'a mut W, rend: &dyn crate::renderer::Renderer) -> Self {
        let _ = out.write_all(rend.begin_sync().as_bytes());
        Self {
            out,
            end: rend.end_sync(),
        }
    }

    fn out_mut(&mut self) -> &mut W {
        self.out
    }
}

impl<'a, W: Write> Drop for SyncGuard<'a, W> {
    fn drop(&mut self) {
        let _ = self.out.write_all(self.end.as_bytes());
    }
}

#[allow(dead_code)]
fn sleep_interruptible(period: Duration, shutdown: &ShutdownFlag) {
    let mut remaining = period;
    while !remaining.is_zero() {
        if shutdown.is_shutdown() {
            return;
        }
        let chunk = remaining.min(MAX_SLEEP);
        std::thread::sleep(chunk);
        remaining = remaining.saturating_sub(chunk);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_max_frames_zero_is_infinite() {
        assert_eq!(compute_max_frames(0, 30), 0);
        assert_eq!(compute_max_frames(0, 0), 0);
    }

    #[test]
    fn compute_max_frames_seconds_times_fps() {
        assert_eq!(compute_max_frames(2, 30), 60);
        assert_eq!(compute_max_frames(1, 60), 60);
    }

    #[test]
    fn compute_max_frames_does_not_overflow() {
        // u32::MAX * 60 would overflow u32; must stay u64.
        let frames = compute_max_frames(u32::MAX, 60);
        assert!(frames > 0);
        assert!(frames < u64::MAX);
    }

    #[test]
    fn fps_zero_does_not_divide_by_zero() {
        let frames = compute_max_frames(5, 0);
        assert_eq!(frames, 5); // fps clamped to 1 → 5 frames
    }
}
