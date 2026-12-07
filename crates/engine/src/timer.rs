use std::time::Instant;

#[derive(Debug)]
pub struct TimerResult {
    pub command: String,
    pub duration_secs: f64,
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

pub fn run_timer(cmd: &[String]) -> TimerResult {
    let start = Instant::now();
    let output = forgum_platform::execute_command_with_shell_fallback(cmd)
        .map(|o| {
            (
                String::from_utf8_lossy(&o.stdout).to_string(),
                String::from_utf8_lossy(&o.stderr).to_string(),
                o.status.code().unwrap_or(-1),
            )
        })
        .unwrap_or_else(|e| (String::new(), format!("Error: {}", e), -1));

    let duration = start.elapsed().as_secs_f64();

    TimerResult {
        command: cmd.join(" "),
        duration_secs: duration,
        exit_code: output.2,
        stdout: output.0,
        stderr: output.1,
    }
}

pub fn format_duration(secs: f64) -> String {
    if secs < 0.001 {
        format!("{:.0}μs", secs * 1_000_000.0)
    } else if secs < 1.0 {
        format!("{:.1}ms", secs * 1_000.0)
    } else if secs < 60.0 {
        format!("{:.2}s", secs)
    } else {
        let mins = secs as u64 / 60;
        let remaining = secs - (mins as f64 * 60.0);
        format!("{}m {:.1}s", mins, remaining)
    }
}

pub fn render_timer_cow(result: &TimerResult) -> String {
    // CWE-150: the command string is argv-derived; scrub it before the cow box.
    let command = crate::sanitize::terminal_text_single_line(&result.command);
    let duration_str = format_duration(result.duration_secs);
    let status_symbol = if result.exit_code == 0 { "✓" } else { "✗" };

    let max_cmd_len = 36;
    let mut display_cmd = String::new();
    let mut cur_w = 0;
    for ch in command.chars() {
        let cw = crate::cow::char_display_width(ch);
        if cur_w + cw > max_cmd_len {
            display_cmd.push_str("...");
            break;
        }
        display_cmd.push(ch);
        cur_w += cw;
    }
    if display_cmd.is_empty() {
        display_cmd = command.clone();
    }

    let cmd_w = crate::cow::str_display_width(&display_cmd);
    let dur_w = crate::cow::str_display_width(&duration_str);
    let sym_w = crate::cow::str_display_width(status_symbol);

    let inner_width = 46.max(cmd_w + dur_w + sym_w + 8);
    let top_border = format!("  +{}+", "-".repeat(inner_width));
    let bottom_border = format!("  +{}+", "-".repeat(inner_width));
    let spaces_needed = inner_width.saturating_sub(sym_w + cmd_w + dur_w + 6);
    let padding = " ".repeat(spaces_needed);

    let status_line = format!("  |  {status_symbol} {display_cmd}{padding} {duration_str}  |");

    format!("{top_border}\n{status_line}\n{bottom_border}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_duration_microseconds() {
        assert_eq!(format_duration(0.0001), "100μs");
    }

    #[test]
    fn format_duration_milliseconds() {
        assert_eq!(format_duration(0.5), "500.0ms");
    }

    #[test]
    fn format_duration_seconds() {
        assert_eq!(format_duration(2.5), "2.50s");
    }

    #[test]
    fn format_duration_minutes() {
        assert_eq!(format_duration(90.0), "1m 30.0s");
    }

    #[test]
    fn format_duration_zero() {
        assert_eq!(format_duration(0.0), "0μs");
    }

    #[test]
    fn format_duration_boundary_1ms() {
        assert_eq!(format_duration(0.001), "1.0ms");
    }

    #[test]
    fn format_duration_boundary_1s() {
        assert_eq!(format_duration(1.0), "1.00s");
    }

    #[test]
    fn timer_cow_strips_terminal_injection_from_command() {
        use crate::sanitize::test_helpers::{assert_no_terminal_injection, poisoned};
        let result = TimerResult {
            command: poisoned("forgum --message hi"),
            duration_secs: 1.5,
            exit_code: 0,
            stdout: String::new(),
            stderr: String::new(),
        };
        let out = render_timer_cow(&result);
        assert_no_terminal_injection(&out);
        assert!(out.contains("forgum --message hi"));
    }

    #[test]
    fn format_duration_boundary_60s() {
        assert_eq!(format_duration(60.0), "1m 0.0s");
    }

    #[test]
    fn timer_cow_format() {
        let result = TimerResult {
            command: "cargo build".to_string(),
            duration_secs: 1.5,
            exit_code: 0,
            stdout: String::new(),
            stderr: String::new(),
        };
        let cow = render_timer_cow(&result);
        assert!(cow.contains("1.50s"));
        assert!(cow.contains("✓"));
    }

    #[test]
    fn timer_cow_failure_shows_cross() {
        let result = TimerResult {
            command: "cargo test".to_string(),
            duration_secs: 0.5,
            exit_code: 1,
            stdout: String::new(),
            stderr: String::new(),
        };
        let cow = render_timer_cow(&result);
        assert!(cow.contains("✗"));
    }
}
