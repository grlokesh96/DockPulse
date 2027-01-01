//! The terminal is an untrusted output sink. Strings that originate outside the
//! application (container names, log lines, engine text) pass through here before
//! they reach the state or the renderer.

use crate::{
    app::state::{ContainerRow, Finding, LogLine},
    metrics::HostSample,
};

/// Maximum characters kept from one externally sourced string.
pub const MAX_CHARS: usize = 256;

/// Replaces control characters and bidi overrides with `?` and truncates.
pub fn sanitize_text(input: &str) -> String {
    input
        .chars()
        .take(MAX_CHARS)
        .map(|c| {
            let bidi = matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
            if c.is_control() || bidi { '?' } else { c }
        })
        .collect()
}

pub fn sanitize_row(row: &ContainerRow) -> ContainerRow {
    let mut clean = row.clone();
    clean.name = sanitize_text(&row.name).into();
    clean.image = sanitize_text(&row.image).into();
    clean.status = sanitize_text(&row.status).into();
    clean
}

pub fn sanitize_line(line: &LogLine) -> LogLine {
    let mut clean = line.clone();
    clean.text = sanitize_text(&line.text).into();
    clean
}

/// Mount points, interface names, and OS strings come from the platform
/// (firmware, DHCP, mount tables) — untrusted like any external string.
pub fn sanitize_host(sample: &HostSample) -> HostSample {
    let mut clean = sample.clone();
    for mount in &mut clean.mounts {
        mount.name = sanitize_text(&mount.name).into();
        mount.mount_point = sanitize_text(&mount.mount_point).into();
    }
    for net in &mut clean.networks {
        net.name = sanitize_text(&net.name).into();
    }
    clean.os = clean.os.as_ref().map(|os| sanitize_text(os).into());
    clean.kernel = clean.kernel.as_ref().map(|k| sanitize_text(k).into());
    clean
}

pub fn sanitize_finding(finding: &Finding) -> Finding {
    let mut clean = finding.clone();
    clean.subject = sanitize_text(&finding.subject).into();
    clean.evidence = sanitize_text(&finding.evidence).into();
    clean
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_sequences_are_neutralised() {
        let clean = sanitize_text("ok\x1b[2J\x1b]0;title\x07end");
        assert!(!clean.chars().any(char::is_control), "{clean:?}");
        assert!(clean.starts_with("ok"));
        assert!(clean.ends_with("end"));
    }

    #[test]
    fn bidi_overrides_are_neutralised() {
        assert_eq!(sanitize_text("a\u{202E}b"), "a?b");
    }

    #[test]
    fn long_strings_are_truncated() {
        let long = "x".repeat(MAX_CHARS * 3);
        assert_eq!(sanitize_text(&long).chars().count(), MAX_CHARS);
    }
}
