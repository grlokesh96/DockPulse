//! Human-readable report text: stable lines for terminals and tickets.
//! Not machine-parsed (use `--format json`/`csv` for automation).

use super::Summary;

fn pct(value: Option<f32>) -> String {
    match value {
        Some(v) => format!("{:.1}%", f64::from(v)),
        None => "-".to_owned(),
    }
}

fn mean(value: Option<f64>) -> String {
    match value {
        Some(v) => format!("{v:.1}%"),
        None => "-".to_owned(),
    }
}

/// Renders the text summary (trailing newline included).
pub fn render_text(summary: &Summary) -> String {
    let rec = &summary.recording;
    let mut out = String::new();
    out.push_str(&format!(
        "DockPulse report\n\
         recording: {} (tool {}, recorded_at_ms {})\n\
         duration: {} ms, events: {}, completeness: {}\n",
        rec.schema,
        rec.tool_version,
        rec.recorded_at_ms,
        rec.duration_ms,
        rec.events,
        summary.completeness.as_str(),
    ));

    let host = &summary.host;
    out.push_str(&format!(
        "host: {} samples, peak CPU {}, mean CPU {}, peak MEM {}, mean MEM {}, peak load1 {}\n",
        host.samples,
        pct(host.peak_cpu_pct),
        mean(host.mean_cpu_pct),
        pct(host.peak_mem_pct),
        mean(host.mean_mem_pct),
        match host.peak_load1 {
            Some(v) => format!("{v:.2}"),
            None => "-".to_owned(),
        },
    ));

    out.push_str("containers:\n");
    if summary.containers.is_empty() {
        out.push_str("  (none)\n");
    } else {
        for c in &summary.containers {
            out.push_str(&format!(
                "  {} ({}) [{}] samples {}, peak CPU {}, peak MEM {}, restarts {}, OOM kills {}\n",
                display_name(c),
                c.image,
                c.id,
                c.samples,
                pct(c.peak_cpu_pct),
                pct(c.peak_mem_pct),
                c.restarts,
                c.oom_kills,
            ));
        }
    }

    out.push_str("findings:\n");
    if summary.findings.is_empty() {
        out.push_str("  (none)\n");
    } else {
        for f in &summary.findings {
            out.push_str(&format!(
                "  {} {} {} first_seen {} ms, last_seen {} ms\n",
                f.severity.label(),
                f.rule,
                f.subject,
                f.first_seen_ms,
                f.last_seen_ms,
            ));
        }
    }

    if summary.gaps.is_empty() {
        out.push_str("gaps: none\n");
    } else {
        for g in &summary.gaps {
            out.push_str(&format!(
                "gap: after seq {}, {} missing, resumes at seq {}\n",
                g.after_seq, g.missing, g.before_seq,
            ));
        }
    }
    out
}

fn display_name(c: &super::ContainerSummary) -> &str {
    if c.name.is_empty() {
        &c.id
    } else {
        &c.name
    }
}

#[cfg(test)]
mod tests {
    use crate::diag::Severity;
    use crate::report::{
        Completeness, ContainerSummary, FindingSummary, HostSummary, RecordingMeta, Summary,
    };

    use super::render_text;

    #[test]
    fn text_format_is_human_readable_and_not_machine_parsed() {
        let summary = Summary {
            schema: "dockpulse.report/1",
            tool_version: "0.1.0",
            recording: RecordingMeta {
                schema: "dockpulse.record/1".into(),
                tool_version: "0.1.0".into(),
                recorded_at_ms: 1_700_000_000_000,
                tick_ms: 1_000,
                duration_ms: 720_000,
                events: 3_618,
                first_seq: 1,
                last_seq: 3_618,
            },
            host: HostSummary {
                samples: 721,
                peak_cpu_pct: Some(45.0),
                mean_cpu_pct: Some(41.2),
                peak_mem_pct: Some(71.0),
                mean_mem_pct: Some(65.0),
                peak_load1: Some(1.6),
            },
            containers: vec![ContainerSummary {
                id: "5b1e0c3a9d21".into(),
                name: "api".into(),
                image: "app:2.4.1".into(),
                samples: 721,
                peak_cpu_pct: Some(45.0),
                mean_cpu_pct: Some(30.0),
                peak_mem_pct: Some(97.0),
                mean_mem_pct: Some(60.0),
                restarts: 2,
                oom_kills: 1,
            }],
            findings: vec![FindingSummary {
                rule: "D005".into(),
                severity: Severity::Crit,
                subject: "5b1e0c3a9d21".into(),
                first_seen_ms: 510_000,
                last_seen_ms: 515_000,
                evidence: Vec::new(),
            }],
            gaps: Vec::new(),
            completeness: Completeness::Complete,
        };
        let out = render_text(&summary);
        assert!(out.contains("DockPulse report"));
        assert!(out.contains("api (app:2.4.1)"));
        assert!(out.contains("crit D005 5b1e0c3a9d21"));
        assert!(out.contains("gaps: none"));
        assert!(!out.contains('\u{1b}'));
        // Text must never look like JSON (it is not machine-parsed).
        assert!(!out.trim_start().starts_with('{'));
    }
}
