//! Sanitizer corpus against the public API (Phase 04 Task 1): hostile
//! escape sequences must never survive into stored/rendered text.

use dockpulse::logs::sanitize::{decode_lossy, sanitize, truncate_line};

#[test]
fn strips_csi_color() {
    assert_eq!(sanitize("\u{1b}[31mred\u{1b}[0m plain"), "red plain");
}

#[test]
fn strips_osc_52_clipboard() {
    assert_eq!(sanitize("\u{1b}]52;c;aGVsbG8=\u{7}visible"), "visible");
}

#[test]
fn sanitizer_strips_osc_52_and_dcs() {
    let osc = sanitize("\u{1b}]52;p;AAAA\u{7}keep-osc");
    assert_eq!(osc, "keep-osc");
    let dcs = sanitize("\u{1b}P1$r\"q\u{1b}\\keep-dcs");
    assert_eq!(dcs, "keep-dcs");
    let apc = sanitize("\u{1b}_Gdata\u{1b}\\keep-apc");
    assert_eq!(apc, "keep-apc");
}

#[test]
fn strips_dcs_and_apc() {
    assert_eq!(sanitize("a\u{1b}Pz$rb\u{1b}\\b"), "ab");
    assert_eq!(sanitize("a\u{1b}_Gi=1payload\u{1b}\\b"), "ab");
    assert_eq!(sanitize("a\u{1b}^pm-payload\u{1b}\\b"), "ab");
}

#[test]
fn strips_8bit_csi_0x9b() {
    assert_eq!(sanitize("x\u{9b}31mred\u{9b}0my"), "xredy");
    assert_eq!(
        sanitize("x\u{9d}52;c;evil\u{9c}y"),
        "xy",
        "8-bit OSC closed by ST"
    );
}

#[test]
fn keeps_newline_and_tab_only() {
    assert_eq!(sanitize("a\tb\nc"), "a\tb\nc");
    assert_eq!(sanitize("a\u{7}b\u{b}c\u{c}d"), "abcd");
}

#[test]
fn normalises_crlf() {
    assert_eq!(sanitize("a\r\nb\rc\n"), "a\nb\nc\n");
}

#[test]
fn drops_nul() {
    assert_eq!(sanitize("a\0b\u{7f}c"), "abc");
}

#[test]
fn invalid_utf8_becomes_replacement_and_counts() {
    let (decoded, errors) = decode_lossy(b"ok \xff\xfe end");
    assert!(errors >= 2, "replacements counted: {errors}");
    assert!(decoded.contains('\u{fffd}'));
    assert!(decoded.starts_with("ok "));
    assert!(decoded.ends_with(" end"));
}

#[test]
fn truncates_at_4kib_with_marker() {
    let line = "x".repeat(5_000);
    let out = truncate_line(&line, 4_102);
    assert!(out.len() <= 4_102, "within cap: {}", out.len());
    assert!(
        out.contains("(+"),
        "marker present: ...{}",
        &out[out.len() - 24..]
    );
    assert!(out.starts_with("xxxx"));
}

#[test]
fn sanitize_is_idempotent() {
    let hostile = "\u{1b}[1;31mALERT\u{1b}]8;;http://evil\u{7}link\u{9b}0m\u{202e}end";
    let once = sanitize(hostile);
    let twice = sanitize(&once);
    assert_eq!(once, twice);
    assert!(!once.contains('\u{1b}'));
    assert!(!once.contains('\u{202e}'));
}

#[test]
fn sanitize_is_linear_on_1mib_input() {
    // Loosely timed: the corpus guards super-linear regressions (Phase 09
    // measures the >50 MiB/s target properly).
    let mut input = String::with_capacity(1024 * 1024);
    while input.len() < 1024 * 1024 {
        input.push_str("plain log line with \u{1b}[32mgreen\u{1b}[0m text\n");
    }
    let start = std::time::Instant::now();
    let out = sanitize(&input);
    let elapsed = start.elapsed();
    assert!(!out.contains('\u{1b}'));
    assert!(
        elapsed < std::time::Duration::from_secs(2),
        "1 MiB sanitized in {elapsed:?}"
    );
}

#[test]
fn hostile_fixture_has_no_escape_survivors() {
    let bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/logs/hostile.bin"
    ))
    .expect("fixture readable");
    let (decoded, errors) = decode_lossy(&bytes);
    assert!(errors > 0, "invalid UTF-8 counted");
    for line in decoded.lines() {
        let clean = sanitize(line);
        assert!(!clean.contains('\u{1b}'), "ESC survived in: {clean:?}");
        assert!(
            !clean.contains('\u{9b}'),
            "8-bit CSI survived in: {clean:?}"
        );
        assert!(
            !clean.contains('\u{9d}'),
            "8-bit OSC survived in: {clean:?}"
        );
        assert!(!clean.contains('\0'), "NUL survived in: {clean:?}");
    }
    let all = sanitize(&decoded);
    for expected in ["red-alert", "after-osc", "after-dcs", "after-apc", "tail"] {
        assert!(all.contains(expected), "payload {expected} survives");
    }
    assert!(!all.contains("52;c"), "clipboard payload stripped: {all:?}");
}
