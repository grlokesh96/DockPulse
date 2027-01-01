//! Terminal-escape sanitization: the security core for untrusted log text.
//!
//! A single-pass byte scanner with an explicit state machine
//! (Ground / Escape / CSI / OSC / DCS-APC-PM-SOS string). It strips, rather
//! than replaces, escape sequences, so readable text survives intact while
//! nothing that reaches a terminal can move a cursor, retitle a window,
//! write a clipboard, or plant a hyperlink. Bytes ≥ 0x80 pass through except
//! encoded C1 controls (U+0080..=U+009F), which are dropped — including the
//! 8-bit introducers CSI (U+009B), OSC (U+009D), DCS (U+0090), PM (U+009E),
//! APC (U+009F) and ST (U+009C).
//!
//! Linearity: every input byte is visited a constant number of times; a
//! hostile megabyte input is handled in one pass with no backtracking.

use std::borrow::Cow;

const ESC: u8 = 0x1B;
const BEL: u8 = 0x07;

/// Scanner states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Normal text.
    Ground,
    /// Just consumed ESC; deciding which sequence this is.
    Escape,
    /// Inside ESC [ … final-byte.
    Csi,
    /// Inside ESC ] … (BEL or ST terminated).
    Osc,
    /// Inside ESC P / ESC _ / ESC ^ / ESC X … (ST terminated).
    Str,
    /// Inside OSC/Str immediately after an ESC: only `\` (ST) ends it;
    /// anything else aborts the string and is re-read as an escape.
    StrEsc,
    /// ESC followed by intermediate bytes (0x20..=0x2F), then one final.
    EscInter,
}

/// Removes terminal escape sequences and unsafe controls from `input`.
///
/// Kept verbatim: printable text (all Unicode), `\n` and `\t`. `\r\n`
/// normalizes to `\n`; a lone `\r` becomes `\n`. Bidi control characters
/// (U+202A..=U+202E, U+2066..=U+2069) are replaced with `?` so display
/// spoofing is visible rather than silent. Everything else control-like —
/// C0 except tab/newline, DEL, C1 — is dropped. Unterminated sequences at
/// end of input are dropped whole. The function is idempotent.
pub fn sanitize(input: &str) -> Cow<'_, str> {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut state = State::Ground;
    let mut i = 0usize;
    let mut changed = false;

    while i < bytes.len() {
        let b = bytes[i];
        match state {
            State::Ground => {
                match b {
                    ESC => {
                        changed = true;
                        state = State::Escape;
                        i += 1;
                    }
                    b'\n' => {
                        out.push(b'\n');
                        i += 1;
                    }
                    b'\t' => {
                        out.push(b'\t');
                        i += 1;
                    }
                    b'\r' => {
                        changed = true;
                        out.push(b'\n');
                        // Swallow the \n of a \r\n pair (normalized above).
                        i += if bytes.get(i + 1) == Some(&b'\n') {
                            2
                        } else {
                            1
                        };
                    }
                    0x00..=0x1F | 0x7F => {
                        changed = true;
                        i += 1;
                    }
                    0xC2 => {
                        // Two-byte UTF-8 lead: U+0080..=U+00BF.
                        match bytes.get(i + 1) {
                            Some(&next) if (0x80..=0x9F).contains(&next) => {
                                changed = true;
                                i += 2;
                                match next {
                                    0x9B => state = State::Csi,       // 8-bit CSI
                                    0x9D => state = State::Osc,       // 8-bit OSC
                                    0x90 | 0x9E | 0x9F => state = State::Str, // DCS/PM/APC
                                    _ => {}                           // plain C1: dropped
                                }
                            }
                            _ => {
                                out.push(b);
                                i += 1;
                            }
                        }
                    }
                    _ => {
                        // Ordinary byte (ASCII printable or UTF-8 lead /
                        // continuation). Bidi overrides are 3-byte UTF-8
                        // (E2 80 AA..AE / E2 81 A6..A9): intercept them.
                        if b == 0xE2
                            && matches!(bytes.get(i + 1), Some(&0x80) | Some(&0x81))
                            && matches!(
                                bytes.get(i + 2),
                                Some(0xAA..=0xAE) | Some(0xA6..=0xA9)
                            )
                        {
                            changed = true;
                            out.push(b'?');
                            i += 3;
                        } else {
                            out.push(b);
                            i += 1;
                        }
                    }
                }
            }
            State::Escape => match b {
                b'[' => {
                    state = State::Csi;
                    i += 1;
                }
                b']' => {
                    state = State::Osc;
                    i += 1;
                }
                b'P' | b'_' | b'^' | b'X' => {
                    state = State::Str;
                    i += 1;
                }
                0x20..=0x2F => {
                    state = State::EscInter;
                    i += 1;
                }
                ESC => {
                    i += 1; // stay in Escape; previous ESC was inert
                }
                0x30..=0x7E => {
                    state = State::Ground;
                    i += 1;
                }
                _ => {
                    // Abort the escape; reprocess this byte as ground text.
                    state = State::Ground;
                }
            },
            State::EscInter => match b {
                0x20..=0x2F => {
                    i += 1;
                }
                0x30..=0x7E => {
                    state = State::Ground;
                    i += 1;
                }
                ESC => {
                    state = State::Escape;
                    i += 1;
                }
                _ => {
                    state = State::Ground;
                }
            },
            State::Csi => match b {
                0x40..=0x7E => {
                    state = State::Ground;
                    i += 1;
                }
                0x30..=0x3F | 0x20..=0x2F => {
                    i += 1;
                }
                ESC => {
                    state = State::Escape;
                    i += 1;
                }
                _ => {
                    state = State::Ground;
                }
            },
            State::Osc => match b {
                BEL => {
                    state = State::Ground;
                    i += 1;
                }
                ESC => {
                    state = State::StrEsc;
                    i += 1;
                }
                0xC2 if matches!(bytes.get(i + 1), Some(&0x9C)) => {
                    state = State::Ground;
                    i += 2;
                }
                b'\n' => {
                    // Unterminated OSC: newline aborts it (kept as text).
                    state = State::Ground;
                }
                _ => {
                    i += 1;
                }
            },
            State::Str => match b {
                ESC => {
                    state = State::StrEsc;
                    i += 1;
                }
                0xC2 if matches!(bytes.get(i + 1), Some(&0x9C)) => {
                    state = State::Ground;
                    i += 2;
                }
                _ => {
                    i += 1;
                }
            },
            State::StrEsc => match b {
                b'\\' => {
                    state = State::Ground;
                    i += 1;
                }
                _ => {
                    // Not ST: the string is aborted and this byte starts a
                    // fresh escape interpretation.
                    state = State::Escape;
                }
            },
        }
    }

    if !changed {
        Cow::Borrowed(input)
    } else {
        // `out` only ever received whole UTF-8 units from a valid &str, so
        // it is valid UTF-8 by construction.
        Cow::Owned(String::from_utf8(out).expect("sanitizer preserves UTF-8 units"))
    }
}

/// Truncates `line` to at most `max_bytes`, cutting on a char boundary and
/// marking the omission with `… (+N bytes)` when there is room for the
/// marker. The result never exceeds `max_bytes`.
pub fn truncate_line(line: &str, max_bytes: usize) -> Cow<'_, str> {
    if line.len() <= max_bytes {
        return Cow::Borrowed(line);
    }
    if max_bytes == 0 {
        return Cow::Owned(String::new());
    }
    // Reserve room for the marker; its exact length depends on N's digits,
    // so reserve generously and shrink the kept prefix if needed.
    const MARKER_RESERVE: usize = 24;
    if max_bytes <= MARKER_RESERVE {
        let mut end = max_bytes;
        while end > 0 && !line.is_char_boundary(end) {
            end -= 1;
        }
        return Cow::Owned(line[..end].to_owned());
    }
    let mut keep = max_bytes - MARKER_RESERVE;
    while keep > 0 && !line.is_char_boundary(keep) {
        keep -= 1;
    }
    // The reserve covers any realistic digit count; loop defensively.
    let mut kept = keep;
    let mut text = String::with_capacity(max_bytes);
    loop {
        let marker = format!("… (+{} bytes)", line.len() - kept);
        if kept + marker.len() <= max_bytes {
            text.push_str(&line[..kept]);
            text.push_str(&marker);
            return Cow::Owned(text);
        }
        kept = kept.saturating_sub(8);
    }
}

/// Decodes bytes as UTF-8 lossily, returning the replacement-character
/// count so callers can surface `decode_errors` honestly.
pub fn decode_lossy(bytes: &[u8]) -> (String, usize) {
    let text = String::from_utf8_lossy(bytes);
    let produced = text.matches('\u{fffd}').count();
    // Legitimate U+FFFD sequences in the input decode to themselves and are
    // not errors.
    let legitimate = bytes
        .windows(3)
        .filter(|w| *w == [0xEF, 0xBF, 0xBD])
        .count();
    (text.into_owned(), produced.saturating_sub(legitimate))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_csi_color() {
        assert_eq!(sanitize("a\x1b[31mRED\x1b[0mb"), "aREDb");
        assert_eq!(sanitize("\x1b[1;2Hpos"), "pos");
        assert_eq!(sanitize("x\x1b[?25ly"), "xy");
    }

    #[test]
    fn strips_osc_52_clipboard() {
        let out = sanitize("before\x1b]52;c;cGFzc3dvcmQ=\x07after");
        assert_eq!(out, "beforeafter");
        assert!(!out.contains("cGFzc3dvcmQ"));
    }

    #[test]
    fn strips_osc_title_st_terminated() {
        assert_eq!(sanitize("a\x1b]0;title\x1b\\b"), "ab");
    }

    #[test]
    fn strips_dcs_and_apc() {
        assert_eq!(sanitize("a\x1bPz$rg\x1b\\b"), "ab");
        assert_eq!(sanitize("a\x1b_Gi=31;docs\x1b\\b"), "ab");
        assert_eq!(sanitize("a\x1b^pm data\x1b\\b"), "ab");
    }

    #[test]
    fn strips_8bit_csi_0x9b() {
        // U+009B CSI introducer, then parameter, then final byte.
        assert_eq!(sanitize("a\u{9b}2Jb"), "ab");
        // U+009D OSC with BEL terminator.
        assert_eq!(sanitize("a\u{9d}0;title\u{7}b"), "ab");
        // Plain C1 controls are dropped.
        assert_eq!(sanitize("a\u{85}b"), "ab");
        assert_eq!(sanitize("a\u{9c}b"), "ab", "lone ST dropped");
    }

    #[test]
    fn keeps_newline_and_tab_only() {
        assert_eq!(sanitize("a\nb\tc"), "a\nb\tc");
        assert_eq!(sanitize("a\x00\x01\x07\x08\x0b\x0c\x7fb"), "ab");
    }

    #[test]
    fn normalises_crlf() {
        assert_eq!(sanitize("a\r\nb"), "a\nb");
        assert_eq!(sanitize("a\rb"), "a\nb");
    }

    #[test]
    fn drops_nul_and_del() {
        assert_eq!(sanitize("\0a\0\x7f"), "a");
    }

    #[test]
    fn invalid_utf8_becomes_replacement_and_counts() {
        let (text, errors) = decode_lossy(b"ok \xff\xfe bad");
        assert_eq!(errors, 2);
        assert!(text.contains('\u{fffd}'));
        let (ok, zero) = decode_lossy("fine".as_bytes());
        assert_eq!(ok, "fine");
        assert_eq!(zero, 0);
        let (legit, zero) = decode_lossy("\u{fffd}".as_bytes());
        assert_eq!(legit, "\u{fffd}");
        assert_eq!(zero, 0, "a real U+FFFD in the input is not an error");
    }

    #[test]
    fn truncates_at_4kib_with_marker() {
        let long = "x".repeat(5_000);
        let cut = truncate_line(&long, 4_096);
        assert!(cut.len() <= 4_096, "len {}", cut.len());
        assert!(cut.contains("… (+"), "{cut}");
        assert!(cut.ends_with("bytes)"));
        let short = truncate_line("abc", 4_096);
        assert_eq!(short, "abc");
    }

    #[test]
    fn truncation_respects_char_boundaries() {
        let text = "é".repeat(3_000); // 2 bytes each
        let cut = truncate_line(&text, 100);
        assert!(cut.len() <= 100);
        assert!(cut.is_char_boundary(cut.len()));
    }

    #[test]
    fn sanitize_is_idempotent() {
        let hostile = "\x1b[31mred\x1b]52;c;evil\x07 \u{9b}2J plain\ttext\r\nend\x00";
        let once = sanitize(hostile).into_owned();
        assert_eq!(sanitize(&once).into_owned(), once);
    }

    #[test]
    fn incomplete_sequences_are_dropped() {
        assert_eq!(sanitize("abc\x1b["), "abc");
        assert_eq!(sanitize("abc\x1b"), "abc");
        assert_eq!(sanitize("abc\x1b]0;never closed"), "abc");
        assert_eq!(sanitize("abc\x1bPunterminated"), "abc");
    }

    #[test]
    fn oversized_and_repeated_sequences_stay_linear_and_safe() {
        let mut hostile = String::from("start ");
        for _ in 0..2_000 {
            hostile.push_str("\x1b[31m");
        }
        hostile.push_str(&"y".repeat(4_000));
        let out = sanitize(&hostile);
        assert_eq!(out, format!("start {}", "y".repeat(4_000)));
    }

    #[test]
    fn sanitize_is_linear_on_1mib_input() {
        let chunk = "plain log text \x1b[31mred\x1b[0m ";
        let mut big = String::with_capacity(1024 * 1024);
        while big.len() < 1024 * 1024 {
            big.push_str(chunk);
        }
        let started = std::time::Instant::now();
        let out = sanitize(&big);
        let elapsed = started.elapsed();
        assert!(!out.contains('\x1b'));
        assert!(
            elapsed < std::time::Duration::from_secs(2),
            "1 MiB sanitize took {elapsed:?} (must stay linear)"
        );
    }

    #[test]
    fn clean_text_is_borrowed() {
        assert!(matches!(sanitize("perfectly clean"), Cow::Borrowed(_)));
    }

    #[test]
    fn bidi_overrides_become_question_marks() {
        assert_eq!(sanitize("a\u{202e}b\u{2066}c"), "a?b?c");
    }
}
