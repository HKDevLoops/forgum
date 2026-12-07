//! Single CWE-150 sanitization boundary for externally-controlled terminal text.
//!
//! Every engine path that emits CLI arguments, mascot/cow names, fortune text,
//! config-file string fields, cwd/git-derived data, or TUI input must pass the
//! value through [`terminal_text`] before it reaches a terminal sink.
//!
//! The implementation delegates to `forgum_platform::strip_ansi_and_controls`,
//! which owns the audited VT state machine. That helper strips:
//! - OSC sequences (`\x1b]...(\x07|\x1b\\|\u{009C})`, including OSC 52 clipboard
//!   writes and OSC 8 hyperlink spoofing),
//! - CSI sequences (both `\x1b[` and C1 `\u{009B}`),
//! - DCS/APC/PM/SOS (`\x1b[P_X^]` and C1 `\u{0090}\u{0098}\u{009E}\u{009F}`),
//! - two-byte escape sequences,
//! - C0 controls (except tab and newline), DEL (`0x7F`), and C1 controls
//!   (`0x80..=0x9F`),
//! - Trojan Source BiDi overrides, BOM markers and NUL bytes.
//!
//! Keeping exactly one sanitizer in the workspace avoids two state machines
//! drifting apart; this module is the only engine-level entry point.

/// Sanitize externally-controlled text before it is written to a terminal.
#[must_use]
pub fn terminal_text(s: &str) -> String {
    forgum_platform::strip_ansi_and_controls(s)
}

/// Owned-string convenience wrapper for [`terminal_text`].
#[must_use]
pub fn terminal_text_owned(s: String) -> String {
    if s.is_empty() {
        return s;
    }
    terminal_text(&s)
}

/// Sanitize text destined for a single-line sink (table cell, log line,
/// status message, enum/name/path field).
///
/// [`terminal_text`] preserves `\n`/`\t` because speech bubbles are
/// multi-line; in a single-line sink a newline forges extra rows/log
/// lines, and a tab breaks column alignment. This variant additionally
/// maps `\n`, `\r`, `\t`, U+2028 and U+2029 to a single space and removes
/// bidi marks (U+200E/U+200F/U+061C) that can visually reorder a field.
#[must_use]
pub fn terminal_text_single_line(s: &str) -> String {
    let cleaned = terminal_text(s);
    let mut out = String::with_capacity(cleaned.len());
    for ch in cleaned.chars() {
        match ch {
            '\n' | '\r' | '\t' | '\u{2028}' | '\u{2029}' => out.push(' '),
            '\u{200e}' | '\u{200f}' | '\u{061c}' => {}
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod test_helpers {
    /// Raw OSC 52 clipboard-write payload used as the regression fixture.
    pub(crate) const OSC52_FIXTURE: &str = "\x1b]52;c;RVZFU0FGRQ==\x07";

    /// Assert that `out` carries no terminal escape/control payload.
    pub(crate) fn assert_no_terminal_injection(out: &str) {
        assert!(!out.contains('\x1b'), "ESC survived: {out:?}");
        assert!(!out.contains('\x07'), "BEL survived: {out:?}");
        assert!(!out.contains("]52;"), "OSC 52 payload survived: {out:?}");
        assert!(
            !out.chars()
                .any(|c| ((c as u32) < 0x20 && c != '\n' && c != '\t')
                    || (0x7f..=0x9f).contains(&(c as u32))),
            "control character survived: {out:?}"
        );
    }

    /// Assert that `out` carries no raw OSC 52 clipboard payload. Use for sinks
    /// that legitimately emit their own ANSI styling (CSI) but must never pass
    /// through an externally-controlled OSC 52 sequence.
    pub(crate) fn assert_no_osc52_payload(out: &str) {
        assert!(!out.contains('\x07'), "BEL survived: {out:?}");
        assert!(!out.contains("]52;"), "OSC 52 payload survived: {out:?}");
    }

    /// Stricter variant for single-line sinks: additionally forbids
    /// `\n`/`\r`/`\t`, line/paragraph separators, and bidi marks, which
    /// [`assert_no_terminal_injection`] permits for multi-line bubbles.
    pub(crate) fn assert_no_singleline_injection(out: &str) {
        assert_no_terminal_injection(out);
        assert!(
            !out.chars().any(|c| {
                matches!(
                    c,
                    '\n' | '\r'
                        | '\t'
                        | '\u{2028}'
                        | '\u{2029}'
                        | '\u{200e}'
                        | '\u{200f}'
                        | '\u{061c}'
                )
            }),
            "single-line break/bidi mark forging survived: {out:?}"
        );
    }

    /// Wrap `value` in surrounding plaintext and return the raw fixture text
    /// used by per-entry-point tests.
    pub(crate) fn poisoned(value: &str) -> String {
        format!("{value}{OSC52_FIXTURE}")
    }
}
#[cfg(test)]
mod tests {
    use super::test_helpers::{assert_no_terminal_injection, OSC52_FIXTURE};
    use super::*;

    #[test]
    fn strips_raw_osc52_clipboard_payload() {
        let input = format!("before {OSC52_FIXTURE} after");
        let out = terminal_text(&input);
        assert_no_terminal_injection(&out);
        assert_eq!(out, "before  after");
    }

    #[test]
    fn strips_c1_osc_and_csi_variants() {
        let input = "a\u{009D}52;c;RVZFU0FGRQ==\u{009C}b\u{009B}31mc";
        let out = terminal_text(input);
        assert_no_terminal_injection(&out);
        assert_eq!(out, "abc");
    }

    #[test]
    fn strips_c0_del_and_c1_controls_but_keeps_tab_newline() {
        let input = "keep\ttab\nline\u{0000}\u{0008}\u{007F}\u{0085}\u{009B}";
        let out = terminal_text(input);
        assert_eq!(out, "keep\ttab\nline");
    }

    #[test]
    fn plain_text_passes_through_unchanged() {
        assert_eq!(terminal_text("Mascot says hi 🐄"), "Mascot says hi 🐄");
    }

    #[test]
    fn single_line_variant_strips_newlines_tabs_and_bidi_marks() {
        use super::test_helpers::assert_no_singleline_injection;
        let input = format!("a\nb\rc\td\u{2028}e\u{200f}f{OSC52_FIXTURE}");
        let out = terminal_text_single_line(&input);
        assert_no_singleline_injection(&out);
        assert_eq!(out, "a b c d ef");
    }
}
