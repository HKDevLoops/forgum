use crate::color;
use crate::cow;
use crate::fortune;

#[allow(dead_code)]
pub(crate) fn strip_ansi(s: &str) -> String {
    crate::sanitize::terminal_text(s)
}

#[allow(dead_code)]
pub(crate) fn visible_length(s: &str) -> usize {
    strip_ansi(s).len()
}

pub fn render_status_line(max_len: usize) -> String {
    let data = match forgum_platform::data_dir() {
        Ok(d) => d,
        Err(_) => return String::new(),
    };

    let fortune_text = fortune::random_fortune(&data).unwrap_or_default();

    let cow_text = cow::load_cow("default", &data, "oo", "U", "\\\\");

    let composed = cow::compose_scene(&cow_text, &fortune_text);

    let flat: String = composed
        .chars()
        .map(|c| if c == '\n' { ' ' } else { c })
        .collect();

    let truncated: String = flat.chars().take(max_len).collect();

    let mut result = String::with_capacity(truncated.len() * 20);
    for (i, ch) in truncated.chars().enumerate() {
        let (r, g, b) = color::lolcat_color(i as f32, 0.0, 0.0, 0.0);
        use std::fmt::Write;
        let _ = write!(result, "\x1b[38;2;{r};{g};{b}m{ch}");
    }
    result.push_str("\x1b[0m");

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_ansi_neutralizes_osc52() {
        use crate::sanitize::test_helpers::{assert_no_terminal_injection, OSC52_FIXTURE};
        let out = strip_ansi(&format!("safe{OSC52_FIXTURE}"));
        assert_no_terminal_injection(&out);
    }

    #[test]
    fn strip_ansi_removes_sequences() {
        let input = "\x1b[38;2;255;0;0mhello\x1b[0m";
        assert_eq!(strip_ansi(input), "hello");
    }

    #[test]
    fn strip_ansi_plain_text_passthrough() {
        assert_eq!(strip_ansi("hello world"), "hello world");
    }

    #[test]
    fn strip_ansi_empty_string() {
        assert_eq!(strip_ansi(""), "");
    }

    #[test]
    fn strip_ansi_multiple_sequences() {
        let input = "\x1b[31mred\x1b[0m normal \x1b[32mgreen\x1b[0m";
        assert_eq!(strip_ansi(input), "red normal green");
    }

    #[test]
    fn visible_length_counts_only_text() {
        let input = "\x1b[38;2;255;0;0mhi\x1b[0m";
        assert_eq!(visible_length(input), 2);
    }

    #[test]
    fn visible_length_plain_text() {
        assert_eq!(visible_length("hello"), 5);
    }

    #[test]
    fn visible_length_empty() {
        assert_eq!(visible_length(""), 0);
    }

    #[test]
    fn render_status_line_output_non_empty() {
        let result = render_status_line(200);
        assert!(!result.is_empty(), "output should not be empty");
    }

    #[test]
    fn render_status_line_contains_ansi_escapes() {
        let result = render_status_line(200);
        assert!(
            result.contains("\x1b["),
            "output should contain ANSI escape sequences"
        );
    }

    #[test]
    fn render_status_line_ends_with_reset() {
        let result = render_status_line(200);
        assert!(
            result.ends_with("\x1b[0m"),
            "output should end with ANSI reset sequence"
        );
    }

    #[test]
    fn render_status_line_visible_length_within_max() {
        let max_len = 40;
        let result = render_status_line(max_len);
        let vis_len = visible_length(&result);
        assert!(
            vis_len <= max_len,
            "visible length {} should be <= max_len {}",
            vis_len,
            max_len
        );
    }

    #[test]
    fn strip_ansi_unterminated_sequence() {
        let input = "\x1b[31mhello";
        assert_eq!(strip_ansi(input), "hello");
    }

    #[test]
    fn visible_length_only_ansi_sequences() {
        let input = "\x1b[31m\x1b[32m\x1b[0m";
        assert_eq!(visible_length(input), 0);
    }

    #[test]
    fn strip_ansi_csi_non_color_cursor_and_screen_codes() {
        let input = "\x1b[2J\x1b[HHello \x1b[12;34HCow!\x1b[?25h";
        assert_eq!(strip_ansi(input), "Hello Cow!");
    }

    #[test]
    fn strip_ansi_osc_clipboard_and_hyperlink_injection() {
        let input =
            "Safe \x1b]52;c;c3RlYWw=\x07Mascot \x1b]8;;http://evil.com\x1b\\Link\x1b]8;;\x1b\\!";
        assert_eq!(strip_ansi(input), "Safe Mascot Link!");
    }

    #[test]
    fn strip_ansi_c1_control_codes_and_terminal_reset() {
        let input = "\u{009B}2J\u{009D}0;Hacked Title\x07\x1bcMascot";
        assert_eq!(strip_ansi(input), "Mascot");
    }

    #[test]
    fn strip_ansi_dec_modes_and_bidi() {
        let input = "\x1b[?1049h\x1b[?25lNormal \u{202E}Reversed\u{202C} End";
        assert_eq!(strip_ansi(input), "Normal Reversed End");
    }
}
