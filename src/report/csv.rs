//! RFC 4180 CSV rendering (hand-written; no `csv` crate).
//!
//! Layout (PRODUCT-REQUIREMENTS §6): a metrics section with header
//! `container,image,stat,value,unit`, then a findings section with
//! header `finding,rule,severity,subject,first_seen_ms,last_seen_ms,evidence`.
//! Lines end with `\n`. Cells containing `,`, `"`, `\n`, or `\r` are
//! quoted with internal quotes doubled. Cells starting with `=`, `+`,
//! `-`, or `@` get a leading `'` (spreadsheet formula-injection guard).

use super::Summary;

fn guard_formula(cell: &str) -> String {
    let mut chars = cell.chars();
    match chars.next() {
        Some('=' | '+' | '-' | '@') => format!("'{cell}"),
        _ => cell.to_owned(),
    }
}

fn escape(cell: &str) -> String {
    let guarded = guard_formula(cell);
    if guarded.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", guarded.replace('"', "\"\""))
    } else {
        guarded
    }
}

fn fmt_pct(value: Option<f32>) -> String {
    match value {
        Some(v) => format_value(f64::from(v)),
        None => String::new(),
    }
}

fn fmt_mean(value: Option<f64>) -> String {
    match value {
        Some(v) => format_value(v),
        None => String::new(),
    }
}

/// Consistent numeric formatting: 3-decimal rounding, trailing zeros
/// trimmed by `Display` (`45` not `45.0`, `93.9`, `0.125`).
fn format_value(value: f64) -> String {
    let rounded = (value * 1_000.0).round() / 1_000.0;
    format!("{rounded}")
}

fn row(cells: &[String]) -> String {
    let mut line = String::new();
    for (i, cell) in cells.iter().enumerate() {
        if i > 0 {
            line.push(',');
        }
        line.push_str(&escape(cell));
    }
    line.push('\n');
    line
}

/// Renders the full CSV document (metrics section, then findings).
pub fn render_csv(summary: &Summary) -> String {
    let mut out = String::new();
    out.push_str(&row(&[
        "container".into(),
        "image".into(),
        "stat".into(),
        "value".into(),
        "unit".into(),
    ]));
    for c in &summary.containers {
        let stats: [(&str, String, &str); 7] = [
            ("cpu_pct_peak", fmt_pct(c.peak_cpu_pct), "%"),
            ("cpu_pct_mean", fmt_mean(c.mean_cpu_pct), "%"),
            ("mem_pct_peak", fmt_pct(c.peak_mem_pct), "%"),
            ("mem_pct_mean", fmt_mean(c.mean_mem_pct), "%"),
            ("samples", c.samples.to_string(), "count"),
            ("restarts", c.restarts.to_string(), "count"),
            ("oom_kills", c.oom_kills.to_string(), "count"),
        ];
        for (stat, value, unit) in stats {
            out.push_str(&row(&[
                c.name.clone(),
                c.image.clone(),
                stat.to_owned(),
                value,
                unit.to_owned(),
            ]));
        }
    }

    out.push_str(&row(&[
        "finding".into(),
        "rule".into(),
        "severity".into(),
        "subject".into(),
        "first_seen_ms".into(),
        "last_seen_ms".into(),
        "evidence".into(),
    ]));
    for f in &summary.findings {
        let evidence = f
            .evidence
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(";");
        out.push_str(&row(&[
            "finding".into(),
            f.rule.clone(),
            f.severity.label().to_owned(),
            f.subject.clone(),
            f.first_seen_ms.to_string(),
            f.last_seen_ms.to_string(),
            evidence,
        ]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diag::Severity;
    use crate::report::{
        Completeness, ContainerSummary, FindingSummary, HostSummary, RecordingMeta, Summary,
    };

    fn summary_with(container: ContainerSummary, findings: Vec<FindingSummary>) -> Summary {
        Summary {
            schema: "dockpulse.report/1",
            tool_version: "0.1.0",
            recording: RecordingMeta {
                schema: "dockpulse.record/1".into(),
                tool_version: "0.1.0".into(),
                recorded_at_ms: 0,
                tick_ms: 1_000,
                duration_ms: 0,
                events: 0,
                first_seq: 1,
                last_seq: 0,
            },
            host: HostSummary::default(),
            containers: vec![container],
            findings,
            gaps: Vec::new(),
            completeness: Completeness::Complete,
        }
    }

    fn container(name: &str, image: &str) -> ContainerSummary {
        ContainerSummary {
            id: "5b1e0c3a9d21".into(),
            name: name.into(),
            image: image.into(),
            samples: 3,
            peak_cpu_pct: Some(30.0),
            mean_cpu_pct: Some(20.0),
            peak_mem_pct: Some(70.0),
            mean_mem_pct: Some(60.0),
            restarts: 2,
            oom_kills: 1,
        }
    }

    #[test]
    fn csv_has_header_rows_and_lf_endings() {
        let out = render_csv(&summary_with(container("api", "app:2.4.1"), Vec::new()));
        assert!(out.starts_with("container,image,stat,value,unit\n"));
        assert!(
            out.contains("\nfinding,rule,severity,subject,first_seen_ms,last_seen_ms,evidence\n")
        );
        assert!(!out.contains('\r'), "CRLF leaked into CSV");
        assert!(!out.contains('\u{1b}'));
        assert!(out.contains("api,app:2.4.1,cpu_pct_peak,30,%\n"));
        assert!(out.contains("api,app:2.4.1,oom_kills,1,count\n"));
    }

    #[test]
    fn csv_escapes_hostile_container_names() {
        let hostile = container("ev,\"il\"\nname", "im\"g,e");
        let out = render_csv(&summary_with(hostile, Vec::new()));
        // Quoted cell with doubled internal quotes and embedded newline.
        assert!(
            out.contains("\"ev,\"\"il\"\"\nname\""),
            "hostile name not RFC4180-escaped:\n{out}"
        );
        assert!(out.contains("\"im\"\"g,e\""));
    }

    #[test]
    fn csv_masks_formula_prefixes() {
        let hostile = container("=2+5", "-cmd");
        let out = render_csv(&summary_with(hostile, Vec::new()));
        assert!(out.contains("'=2+5"), "formula cell not masked:\n{out}");
        assert!(out.contains("'-cmd"), "formula cell not masked:\n{out}");
        // Benign values are untouched.
        let benign = render_csv(&summary_with(container("api", "app:1"), Vec::new()));
        assert!(!benign.contains("'api"));
    }

    #[test]
    fn csv_finding_rows_carry_evidence() {
        let finding = FindingSummary {
            rule: "D003".into(),
            severity: Severity::Warn,
            subject: "5b1e0c3a9d21".into(),
            first_seen_ms: 440_000,
            last_seen_ms: 509_000,
            evidence: vec![
                ("mem_pct".into(), "93.9".into()),
                ("mem_used".into(), "504365056".into()),
            ],
        };
        let out = render_csv(&summary_with(container("api", "app:1"), vec![finding]));
        assert!(
            out.contains(
                "finding,D003,warn,5b1e0c3a9d21,440000,509000,mem_pct=93.9;mem_used=504365056\n"
            ),
            "finding row malformed:\n{out}"
        );
    }

    #[test]
    fn csv_empty_dataset_has_headers_only() {
        let mut summary = summary_with(container("api", "app:1"), Vec::new());
        summary.containers.clear();
        let out = render_csv(&summary);
        assert_eq!(
            out,
            "container,image,stat,value,unit\nfinding,rule,severity,subject,first_seen_ms,last_seen_ms,evidence\n"
        );
    }
}
