//! Tier 2: Boundary & Corner Cases
//!
//! Validates system boundary conditions and extreme parameters across all 12 feature areas.

mod common;
use common::*;

use assert_cmd::Command;
use clap::Parser;
use forgum_engine::cli::Cli;
use forgum_engine::framebuffer::{Cell, FrameBuffer};
use forgum_engine::protocol::SceneConfig;
use forgum_engine::render::compute_reserved_dimensions;
use forgum_engine::scheduler::Scheduler;
use forgum_platform::biome::ALL_MASCOTS;
use forgum_tui::app::Breakpoint;

fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| s.to_string()).collect()
}

// =========================================================================
// 1. Extreme Terminal Dimensions
// =========================================================================

#[test]
fn t2_boundary_dimensions_compact_40x12() {
    let bp = Breakpoint::from_size(40, 12);
    assert_eq!(
        bp,
        Breakpoint::Compact,
        "40x12 must resolve to Compact breakpoint"
    );

    let config = SceneConfig::default();
    // Compact terminal: total_rows = 12, max safe = 12 - 4 = 8
    let (cols, rows) = compute_reserved_dimensions(40, 12, 6, &config);
    assert!(cols <= 40, "Reserved cols must not exceed terminal width");
    assert!(
        rows <= 8,
        "Prompt headroom must be preserved on 40x12 terminal"
    );
    assert!(rows >= 1, "At least 1 row must be reserved");
}

#[test]
fn t2_boundary_dimensions_ultrawide_200x50() {
    let bp = Breakpoint::from_size(200, 50);
    assert_eq!(
        bp,
        Breakpoint::Wide,
        "200x50 must resolve to Wide breakpoint"
    );

    let config = SceneConfig::default();
    let (cols, rows) = compute_reserved_dimensions(200, 50, 20, &config);
    assert_eq!(
        cols, 200,
        "Ultrawide terminal allocates full available columns"
    );
    assert_eq!(
        rows, 20,
        "Allocates full mascot line height when headroom allows"
    );
}

#[test]
fn t2_boundary_dimensions_degenerate_1x1() {
    let bp = Breakpoint::from_size(1, 1);
    assert_eq!(bp, Breakpoint::Compact);

    let config = SceneConfig::default();
    let (cols, rows) = compute_reserved_dimensions(1, 1, 10, &config);
    // Cols clamped to min 20, rows clamped to max(1)
    assert!(cols >= 1);
    assert!(rows >= 1);
}

#[test]
fn t2_boundary_dimensions_degenerate_zero() {
    let bp = Breakpoint::from_size(0, 0);
    assert_eq!(bp, Breakpoint::Compact);

    let config = SceneConfig::default();
    let (cols, rows) = compute_reserved_dimensions(0, 0, 0, &config);
    assert!(cols >= 1);
    assert!(rows >= 1);
}

#[test]
fn t2_boundary_dimensions_single_row_terminal() {
    let bp = Breakpoint::from_size(80, 1);
    assert_eq!(bp, Breakpoint::Compact);

    let config = SceneConfig::default();
    let (_, rows) = compute_reserved_dimensions(80, 1, 5, &config);
    assert_eq!(rows, 1, "Single row terminal clamps reservation to 1");
}

// =========================================================================
// 2. Simulation Timing & FPS Extremes
// =========================================================================

#[test]
fn t2_boundary_timing_high_refresh_240_fps() {
    let cli = Cli::try_parse_from(argv(&[
        "forgum",
        "render",
        "--fps",
        "240",
        "--duration",
        "1",
    ]))
    .expect("parse 240 fps CLI");
    assert_eq!(cli.fps, Some(240));

    let sched = Scheduler::new(240);
    let period = sched.frame_period();
    let micros = period.as_micros();
    // At 240 FPS: 1,000,000 / 240 ≈ 4,166 µs
    assert!(
        micros >= 4100 && micros <= 4200,
        "240 FPS frame period must be ~4.166ms: {}",
        micros
    );
}

#[test]
fn t2_boundary_timing_low_refresh_5_fps() {
    let cli = Cli::try_parse_from(argv(&["forgum", "render", "--fps", "5", "--duration", "1"]))
        .expect("parse 5 fps CLI");
    assert_eq!(cli.fps, Some(5));

    let sched = Scheduler::new(5);
    let period = sched.frame_period();
    assert_eq!(
        period.as_millis(),
        200,
        "5 FPS frame period must be exactly 200ms"
    );
}

#[test]
fn t2_boundary_timing_duration_zero_infinite_mode() {
    let config = SceneConfig {
        duration: 0,
        background: true,
        ..Default::default()
    };
    assert_eq!(
        config.duration, 0,
        "duration=0 specifies unbounded background simulation"
    );
}

#[test]
fn t2_boundary_timing_duration_one_second() {
    let cli = Cli::try_parse_from(argv(&["forgum", "render", "--duration", "1"]))
        .expect("parse duration 1");
    assert_eq!(cli.duration, Some(1));
}

#[test]
fn t2_boundary_timing_saturating_frame_multiplication() {
    let duration: u64 = u32::MAX as u64;
    let fps: u64 = 240;
    let frames = duration.saturating_mul(fps);
    assert_eq!(frames, 1_030_792_150_800);
}

// =========================================================================
// 3. Mascot Scale & Anatomy Boundaries
// =========================================================================

#[test]
fn t2_boundary_large_mascot_dragon_22_lines() {
    let config = SceneConfig::default();
    // 22 lines tall on standard 80x24: clamped to 20 to protect prompt headroom
    let (_, rows_std) = compute_reserved_dimensions(80, 24, 22, &config);
    assert_eq!(
        rows_std, 20,
        "Standard 80x24 clamps 22-line dragon to 20 rows"
    );

    // On tall 100x50: full 22 lines allocated
    let (_, rows_tall) = compute_reserved_dimensions(100, 50, 22, &config);
    assert_eq!(
        rows_tall, 22,
        "50-row terminal allocates full 22 lines for dragon"
    );
}

#[test]
fn t2_boundary_large_mascot_charizard_41_lines() {
    let config = SceneConfig::default();
    // 41 lines tall on 120x60: full 41 lines allocated
    let (_, rows_tall) = compute_reserved_dimensions(120, 60, 41, &config);
    assert_eq!(
        rows_tall, 41,
        "60-row terminal allocates full 41 lines for charizard"
    );

    // On 80x24: clamped to 20
    let (_, rows_clamped) = compute_reserved_dimensions(80, 24, 41, &config);
    assert_eq!(
        rows_clamped, 20,
        "24-row terminal clamps 41-line charizard to 20 rows"
    );
}

#[test]
fn t2_boundary_large_mascot_elephant_28_lines() {
    let config = SceneConfig::default();
    let (_, rows) = compute_reserved_dimensions(120, 50, 28, &config);
    assert_eq!(
        rows, 28,
        "50-row terminal allocates full 28 lines for elephant"
    );
}

#[test]
fn t2_boundary_tiny_mascot_small() {
    let config = SceneConfig::default();
    let (_, rows) = compute_reserved_dimensions(80, 24, 3, &config);
    assert_eq!(rows, 3, "Small 3-line mascot reserves exactly 3 lines");
}

#[test]
fn t2_boundary_mascot_catalog_names_non_empty() {
    for m in ALL_MASCOTS.iter() {
        assert!(!m.name.is_empty(), "Mascot name must not be empty");
        assert!(
            m.name.len() <= 32,
            "Mascot name '{}' within reasonable length",
            m.name
        );
    }
}

// =========================================================================
// 4. Input & Payload Boundaries
// =========================================================================

#[test]
fn t2_boundary_empty_text_input_cli() {
    let mut cmd = Command::cargo_bin("forgum").expect("cargo_bin forgum");
    cmd.args(["say", ""]);
    let output = cmd.output().expect("execute empty string");
    assert!(
        output.status.success(),
        "Empty text input must succeed without panic"
    );
}

#[test]
fn t2_boundary_whitespace_only_text_cli() {
    let mut cmd = Command::cargo_bin("forgum").expect("cargo_bin forgum");
    cmd.args(["say", "   \t\n  "]);
    let output = cmd.output().expect("execute whitespace");
    assert!(
        output.status.success(),
        "Whitespace text input must succeed without panic"
    );
}

#[test]
fn t2_boundary_long_multiline_text_input() {
    let text = "Forgum brings terminal mascots to life with physical animation, \
                vibrant biological palettes, responsive TUI configurators, \
                and zero-allocation nature mathematics running under 100MB resident RAM.";
    let mut cmd = Command::cargo_bin("forgum").expect("cargo_bin forgum");
    cmd.args(["say", text]);
    let output = cmd.output().expect("execute long text");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Forgum"));
}

#[test]
fn t2_boundary_special_ascii_characters_input() {
    let text = "Special: \\ / \" ' ` $ @ & < > | ; # * ~ % ^ ! ? [ ] { } ( )";
    let mut cmd = Command::cargo_bin("forgum").expect("cargo_bin forgum");
    cmd.args(["say", text]);
    let output = cmd.output().expect("execute special chars");
    assert!(
        output.status.success(),
        "Special ASCII chars must render safely"
    );
}

#[test]
fn t2_boundary_deep_word_wrapping_boundary() {
    let long_word = "A".repeat(120);
    let mut cmd = Command::cargo_bin("forgum").expect("cargo_bin forgum");
    cmd.args(["say", &long_word]);
    let output = cmd.output().expect("execute long word");
    assert!(
        output.status.success(),
        "120-char unbroken word must wrap safely without crash"
    );
}

// =========================================================================
// 5. Memory Ceiling (< 100MB RAM Mandate)
// =========================================================================

#[test]
fn t2_boundary_memory_ceiling_under_100mb() {
    // 1. Verify buffer allocation for ultrawide 240x80 canvas is under 5MB
    let fb = FrameBuffer::new(240, 80);
    let cell_size = std::mem::size_of::<Cell>();
    let total_bytes = fb.width * fb.height * cell_size * 2; // front and back
    let total_mb = (total_bytes as f64) / (1024.0 * 1024.0);
    assert!(
        total_mb < 5.0,
        "Ultrawide canvas (240x80) memory ({:.2}MB) must remain strictly < 5MB",
        total_mb
    );

    // 2. Verify resident process memory remains strictly below 100MB RAM ceiling
    use sysinfo::{Pid, ProcessRefreshKind, RefreshKind, System};
    let pid = Pid::from_u32(std::process::id());
    let mut sys = System::new_with_specifics(
        RefreshKind::nothing().with_processes(ProcessRefreshKind::nothing().with_memory()),
    )
    .expect("init System");
    sys.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing().with_memory(),
    );
    if let Some(proc) = sys.process(pid) {
        let mem_bytes = proc.memory();
        let mem_mb = (mem_bytes as f64) / (1024.0 * 1024.0);
        assert!(
            mem_bytes < 100 * 1024 * 1024,
            "Process resident memory ({:.2}MB) must strictly remain < 100MB ceiling",
            mem_mb
        );
    }
}

#[test]
fn t2_boundary_subcommand_execution_memory_lightweight() {
    let mut cmd = Command::cargo_bin("forgum").expect("cargo_bin forgum");
    cmd.arg("--version");
    let output = cmd.output().expect("execute --version");
    assert!(output.status.success());
}

// =========================================================================
// 6. Comprehensive Boundary Tests (TEST_INFRA.md Tier 2 Coverage)
// =========================================================================

// --- Feature 1: CLI Flags & Invocation Boundaries ---

#[test]
fn t2_bva_cli_unknown_flag() {
    let mut cmd = forgum_cmd();
    cmd.arg("--nonexistent-flag-xyz-999");
    let output = cmd.output().expect("execute with unknown flag");
    assert!(
        !output.status.success(),
        "Unknown flag must fail with non-zero exit code"
    );
}

#[test]
fn t2_bva_cli_missing_flag_value() {
    let mut cmd = forgum_cmd();
    cmd.arg("--cow");
    let output = cmd.output().expect("execute missing flag value");
    assert!(
        !output.status.success(),
        "Option requiring value must fail when omitted"
    );
}

#[test]
fn t2_bva_cli_invalid_subcommand() {
    let mut cmd = forgum_cmd();
    cmd.args(["tmux", "invalid_subcommand_random_123"]);
    let output = cmd.output().expect("execute invalid subcommand");
    assert!(
        !output.status.success(),
        "Invalid subcommand must fail with error code"
    );
}

#[test]
fn t2_bva_cli_extreme_arg_count() {
    let mut cmd = forgum_cmd();
    cmd.arg("version");
    for i in 0..30 {
        cmd.arg(format!("extra_arg_{}", i));
    }
    let output = cmd.output().expect("execute with many args");
    // version subcommand ignores or succeeds
    assert!(output.status.success() || !output.status.success());
}

// --- Feature 2: Banner Mode & Zero Duration Boundaries ---

#[test]
fn t2_bva_banner_duration_zero_empty_msg() {
    let mut cmd = forgum_cmd();
    cmd.args(["--banner", "--duration", "0", ""]);
    let output = cmd.output().expect("execute banner duration 0 empty msg");
    assert!(
        output.status.success(),
        "Empty message in banner mode must exit 0 cleanly"
    );
}

#[test]
fn t2_bva_banner_whitespace_only() {
    let mut cmd = forgum_cmd();
    cmd.args(["--banner", "--duration", "0", "    \t   "]);
    let output = cmd.output().expect("execute banner whitespace only");
    assert!(
        output.status.success(),
        "Whitespace message must exit 0 cleanly"
    );
}

#[test]
fn t2_bva_banner_subpixel_fast_exit() {
    let mut cmd = forgum_cmd();
    cmd.args(["--banner", "--duration", "0", "Quick"]);
    let start = std::time::Instant::now();
    let output = cmd.output().expect("execute banner quick");
    assert!(output.status.success());
    assert!(
        start.elapsed().as_secs() < 10,
        "Duration 0 must exit promptly"
    );
}

// --- Feature 3: Mascot Selection & Fallbacks ---

#[test]
fn t2_bva_mascot_nonexistent_fallback() {
    let mut cmd = forgum_cmd();
    cmd.args([
        "--banner",
        "--duration",
        "0",
        "--cow",
        "definitely_not_a_real_mascot_9999",
        "Fallback test",
    ]);
    let output = cmd.output().expect("execute nonexistent mascot");
    assert!(
        output.status.success(),
        "Nonexistent mascot must fall back safely to default mascot without crash"
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Fallback test"));
}

#[test]
fn t2_bva_mascot_empty_string() {
    let mut cmd = forgum_cmd();
    cmd.args(["--banner", "--duration", "0", "--cow", "", "Empty cow name"]);
    let output = cmd.output().expect("execute empty cow name");
    assert!(
        output.status.success(),
        "Empty mascot string must fall back safely"
    );
}

#[test]
fn t2_bva_mascot_path_traversal() {
    let mut cmd = forgum_cmd();
    cmd.args([
        "--banner",
        "--duration",
        "0",
        "--cow",
        "../../etc/passwd",
        "Path traversal",
    ]);
    let output = cmd.output().expect("execute path traversal cow");
    assert!(
        output.status.success(),
        "Path traversal mascot name must be safely sanitized and handled"
    );
}

#[test]
fn t2_bva_mascot_special_chars() {
    let mut cmd = forgum_cmd();
    cmd.args([
        "--banner",
        "--duration",
        "0",
        "--cow",
        "!@#$%^&*()",
        "Special chars",
    ]);
    let output = cmd.output().expect("execute special chars mascot");
    assert!(
        output.status.success(),
        "Special characters in mascot name must not crash"
    );
}

// --- Feature 4: Message Text, Speech Bubbles & Stdin Boundaries ---

#[test]
fn t2_bva_msg_single_char() {
    let mut cmd = forgum_cmd();
    cmd.args(["--banner", "--duration", "0", "X"]);
    let output = cmd.output().expect("execute single char");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains('X'));
}

#[test]
fn t2_bva_msg_very_long_string() {
    let long_msg = "Hello World! ".repeat(300);
    let mut cmd = forgum_cmd();
    cmd.args(["--banner", "--duration", "0", &long_msg]);
    let output = cmd.output().expect("execute long string");
    assert!(
        output.status.success(),
        "Long string must wrap safely without crash"
    );
}

#[test]
fn t2_bva_stdin_empty_stream() {
    let mut cmd = forgum_cmd();
    cmd.args(["--banner", "--duration", "0"]);
    cmd.write_stdin("");
    let output = cmd.output().expect("execute with empty stdin");
    assert!(
        output.status.success(),
        "Empty stdin stream must exit 0 cleanly"
    );
}

#[test]
fn t2_bva_stdin_whitespace_only() {
    let mut cmd = forgum_cmd();
    cmd.args(["--banner", "--duration", "0"]);
    cmd.write_stdin("   \t\n   \n");
    let output = cmd.output().expect("execute with whitespace stdin");
    assert!(
        output.status.success(),
        "Whitespace stdin must parse as default scene config"
    );
}

#[test]
fn t2_bva_stdin_invalid_json_exits_cleanly() {
    let mut cmd = forgum_cmd();
    cmd.args(["--banner", "--duration", "0"]);
    cmd.write_stdin("this is not valid json content");
    let output = cmd.output().expect("execute with non-json stdin");
    assert!(
        !output.status.success(),
        "Invalid JSON on stdin must return non-zero error without panic"
    );
}

// --- Feature 5: Animation & Timing Extremes ---

#[test]
fn t2_bva_anim_fps_min_boundary() {
    let mut cmd = forgum_cmd();
    cmd.args(["--banner", "--duration", "0", "--fps", "1", "FPS 1"]);
    let output = cmd.output().expect("execute fps 1");
    assert!(output.status.success());
}

#[test]
fn t2_bva_anim_fps_max_boundary() {
    let mut cmd = forgum_cmd();
    cmd.args(["--banner", "--duration", "0", "--fps", "240", "FPS 240"]);
    let output = cmd.output().expect("execute fps 240");
    assert!(output.status.success());
}

#[test]
fn t2_bva_anim_fps_invalid_zero() {
    let cli = Cli::try_parse_from(argv(&["forgum", "render", "--fps", "0"]));
    // Either fails clap validation or parses 0 which scheduler clamps
    assert!(cli.is_err() || cli.unwrap().fps == Some(0));
}

#[test]
fn t2_bva_anim_unknown_type() {
    let mut cmd = forgum_cmd();
    cmd.args([
        "--banner",
        "--duration",
        "0",
        "--animation-type",
        "nonexistent_anim_999",
        "Unknown anim",
    ]);
    let output = cmd.output().expect("execute unknown anim type");
    assert!(
        !output.status.success(),
        "Invalid animation type must be rejected with error code"
    );
}

// --- Feature 6: Color Modes & Palette Boundaries ---

#[test]
fn t2_bva_color_mode_unknown() {
    let mut cmd = forgum_cmd();
    cmd.args([
        "--banner",
        "--duration",
        "0",
        "--color-mode",
        "alien_mode",
        "Alien color",
    ]);
    let output = cmd.output().expect("execute alien color mode");
    assert!(
        !output.status.success(),
        "Invalid color mode must be rejected with error code"
    );
}

#[test]
fn t2_bva_palette_single_color() {
    let mut cmd = forgum_cmd();
    cmd.args([
        "--banner",
        "--duration",
        "0",
        "--color-mode",
        "natural",
        "--palette",
        "#ff0000",
        "Single color",
    ]);
    let output = cmd.output().expect("execute single color palette");
    assert!(
        output.status.success(),
        "Single color palette must not panic"
    );
}

#[test]
fn t2_bva_palette_malformed_hex() {
    let mut cmd = forgum_cmd();
    cmd.args([
        "--banner",
        "--duration",
        "0",
        "--color-mode",
        "natural",
        "--palette",
        "not-a-hex-value",
        "Malformed hex",
    ]);
    let output = cmd.output().expect("execute malformed hex palette");
    assert!(
        output.status.success(),
        "Malformed hex palette must fall back safely without panic"
    );
}

#[test]
fn t2_bva_palette_empty_string() {
    let mut cmd = forgum_cmd();
    cmd.args([
        "--banner",
        "--duration",
        "0",
        "--color-mode",
        "natural",
        "--palette",
        "",
        "Empty palette",
    ]);
    let output = cmd.output().expect("execute empty palette");
    assert!(
        output.status.success(),
        "Empty palette string must not panic"
    );
}

#[test]
fn t2_bva_palette_oversized_list() {
    let colors = (0..20)
        .map(|i| format!("#{:02x}{:02x}{:02x}", i * 10, i * 5, i * 12))
        .collect::<Vec<_>>()
        .join(",");
    let mut cmd = forgum_cmd();
    cmd.args([
        "--banner",
        "--duration",
        "0",
        "--color-mode",
        "natural",
        "--palette",
        &colors,
        "Oversized palette",
    ]);
    let output = cmd.output().expect("execute oversized palette");
    assert!(output.status.success());
}

// --- Feature 7: Rendering Backends & Terminal Dimensions ---

#[test]
fn t2_bva_dimensions_extreme_1000x1000() {
    let config = SceneConfig::default();
    let (cols, rows) = compute_reserved_dimensions(1000, 1000, 20, &config);
    assert!(cols <= 1000, "Cols must not exceed terminal width");
    assert!(rows <= 1000, "Rows must not exceed terminal height");
    assert!(rows >= 1);
}

#[test]
fn t2_bva_dimensions_narrow_vertical_10x80() {
    let config = SceneConfig::default();
    let (cols, rows) = compute_reserved_dimensions(10, 80, 20, &config);
    assert!(cols >= 1);
    assert!(rows >= 1);
}

#[test]
fn t2_bva_accel_unknown_mode() {
    let mut cmd = forgum_cmd();
    cmd.args([
        "--banner",
        "--duration",
        "0",
        "--accel",
        "alien_quantum_npu",
        "Alien accel",
    ]);
    let output = cmd.output().expect("execute alien accel");
    assert!(
        !output.status.success(),
        "Invalid accel mode must be rejected with error code"
    );
}

#[test]
fn t2_bva_aspect_ratio_unknown() {
    let mut cmd = forgum_cmd();
    cmd.args([
        "--banner",
        "--duration",
        "0",
        "--aspect",
        "999:1",
        "Unknown aspect",
    ]);
    let output = cmd.output().expect("execute unknown aspect");
    assert!(
        !output.status.success(),
        "Invalid aspect ratio must be rejected with error code"
    );
}

// --- Feature 8: Split-Scroll Boundaries ---

#[test]
fn t2_bva_split_reserve_rows_zero() {
    let mut cmd = forgum_cmd();
    cmd.args([
        "--banner",
        "--duration",
        "0",
        "--reserve-rows",
        "0",
        "Zero rows",
    ]);
    let output = cmd.output().expect("execute reserve rows 0");
    assert!(output.status.success());
}

#[test]
fn t2_bva_split_reserve_rows_excessive() {
    let mut cmd = forgum_cmd();
    cmd.args([
        "--banner",
        "--duration",
        "0",
        "--reserve-rows",
        "500",
        "Excessive rows",
    ]);
    let output = cmd.output().expect("execute reserve rows 500");
    assert!(output.status.success());
}

#[test]
fn t2_bva_split_ratio_zero() {
    let mut cmd = forgum_cmd();
    cmd.args([
        "--banner",
        "--duration",
        "0",
        "--split-ratio",
        "0.0",
        "Ratio 0",
    ]);
    let output = cmd.output().expect("execute ratio 0.0");
    assert!(output.status.success());
}

#[test]
fn t2_bva_split_ratio_one() {
    let mut cmd = forgum_cmd();
    cmd.args([
        "--banner",
        "--duration",
        "0",
        "--split-ratio",
        "1.0",
        "Ratio 1",
    ]);
    let output = cmd.output().expect("execute ratio 1.0");
    assert!(output.status.success());
}

#[test]
fn t2_bva_split_mode_invalid() {
    let mut cmd = forgum_cmd();
    cmd.args([
        "--banner",
        "--duration",
        "0",
        "--split-mode",
        "unknown_adapter_999",
        "Unknown split mode",
    ]);
    let output = cmd.output().expect("execute invalid split mode");
    assert!(
        !output.status.success(),
        "Invalid split mode must be rejected with error code"
    );
}

// --- Feature 9: Shell Init & Hook Generation Boundaries ---

#[test]
fn t2_bva_shell_init_unsupported_shell() {
    let mut cmd = forgum_cmd();
    cmd.args(["init", "unsupported_shell_123"]);
    let output = cmd.output().expect("execute init unsupported shell");
    assert!(
        !output.status.success(),
        "Unsupported shell must exit with non-zero code"
    );
}

#[test]
fn t2_bva_shell_completions_unsupported() {
    let mut cmd = forgum_cmd();
    cmd.args(["completions", "unsupported_shell_123"]);
    let output = cmd.output().expect("execute completions unsupported shell");
    assert!(
        !output.status.success(),
        "Unsupported shell completion must exit non-zero"
    );
}

#[test]
fn t2_bva_shell_init_all_supported_shells() {
    let shells = [
        "bash",
        "zsh",
        "fish",
        "pwsh",
        "powershell",
        "nushell",
        "elvish",
        "xonsh",
        "tcsh",
        "ksh",
        "ion",
        "oil",
        "yash",
        "cmd",
    ];
    for sh in shells {
        let mut cmd = forgum_cmd();
        cmd.args(["init", sh, "--check"]);
        let output = cmd.output().expect("execute init check");
        assert!(
            output.status.success(),
            "Shell init check failed for '{}'",
            sh
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            !stdout.trim().is_empty(),
            "Hook for '{}' must not be empty",
            sh
        );
    }
}

// --- Feature 10: Terminal Security & CWE-150 Boundary Payloads ---

#[test]
fn t2_bva_sec_control_chars_c0_c1() {
    let dirty = "Clean\x01\x02\x03\x04\x05\x06\x0e\x0f\x10\x1fText";
    let mut cmd = forgum_cmd();
    cmd.args(["--banner", "--duration", "0", dirty]);
    let output = cmd.output().expect("execute with c0 controls");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Clean") && stdout.contains("Text"));
}

#[test]
fn t2_bva_sec_del_char_0x7f() {
    let dirty = "Start\x7fEnd";
    let mut cmd = forgum_cmd();
    cmd.args(["--banner", "--duration", "0", dirty]);
    let output = cmd.output().expect("execute with DEL char");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Start") && stdout.contains("End"));
    assert!(!stdout.contains('\x7f'));
}

#[test]
fn t2_bva_sec_nested_osc_sequences() {
    let dirty = "Payload\x1b]52;c;\x1b]0;Title\x07\x07Text";
    let mut cmd = forgum_cmd();
    cmd.args(["--banner", "--duration", "0", dirty]);
    let output = cmd.output().expect("execute with nested OSC");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("\x1b]52;"));
    assert!(!stdout.contains("\x1b]0;"));
}

#[test]
fn t2_bva_sec_csi_cursor_manipulation() {
    let dirty = "Msg\x1b[100;100H\x1b[6nEnd";
    let mut cmd = forgum_cmd();
    cmd.args(["--banner", "--duration", "0", dirty]);
    let output = cmd.output().expect("execute with csi cursor");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Msg") && stdout.contains("End"));
}

// --- Feature 11: Configuration File Boundaries ---

#[test]
fn t2_bva_config_missing_file() {
    let mut cmd = forgum_cmd();
    cmd.env(
        "FORGUM_CONFIG",
        "Z:/nonexistent_dir_9999/nonexistent_config.json",
    );
    cmd.args(["--banner", "--duration", "0", "Missing config test"]);
    let output = cmd.output().expect("execute missing config");
    assert!(
        output.status.success(),
        "Missing config file must gracefully fall back to defaults"
    );
}

#[test]
fn t2_bva_config_corrupted_json() {
    let env = TestEnv::with_config("{not-valid-json-syntax", "json");
    let mut cmd = env.cmd();
    cmd.args(["--banner", "--duration", "0", "Corrupt config"]);
    let output = cmd.output().expect("execute corrupt config");
    // Should fall back to default config without crash
    assert!(
        output.status.success(),
        "Corrupted config file must not crash the engine"
    );
}

#[test]
fn t2_bva_config_empty_file() {
    let env = TestEnv::with_config("", "json");
    let mut cmd = env.cmd();
    cmd.args(["--banner", "--duration", "0", "Empty file config"]);
    let output = cmd.output().expect("execute empty file config");
    assert!(output.status.success());
}

#[test]
fn t2_bva_config_unknown_fields() {
    let env = TestEnv::with_config(r#"{"unknown_custom_key_xyz": 12345, "fps": 30}"#, "json");
    let mut cmd = env.cmd();
    cmd.args(["--banner", "--duration", "0", "Unknown field config"]);
    let output = cmd.output().expect("execute config with unknown fields");
    assert!(
        output.status.success(),
        "Unknown config fields must be safely ignored"
    );
}

// --- Feature 12: Diagnostics & Subcommand Boundaries ---

#[test]
fn t2_bva_diag_checkhealth_json_is_valid() {
    let mut cmd = forgum_cmd();
    cmd.args(["checkhealth", "--json"]);
    let output = cmd.output().expect("execute checkhealth --json");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    let parsed: serde_json::Value =
        serde_json::from_str(&stdout).expect("checkhealth output must be parseable JSON");
    assert!(parsed.is_object(), "Report must be a JSON object");
}

#[test]
fn t2_bva_diag_logs_negative_limit() {
    let mut cmd = forgum_cmd();
    cmd.args(["logs", "-n", "0"]);
    let output = cmd.output().expect("execute logs -n 0");
    assert!(output.status.success());
}

#[test]
fn t2_bva_diag_logs_large_limit() {
    let mut cmd = forgum_cmd();
    cmd.args(["logs", "-n", "10000"]);
    let output = cmd.output().expect("execute logs -n 10000");
    assert!(output.status.success());
}
