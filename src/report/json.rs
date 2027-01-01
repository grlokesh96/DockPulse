//! `dockpulse.report/1` JSON rendering.
//!
//! Determinism: serde_json here is built without `preserve_order`, so
//! object keys are emitted in sorted order; arrays follow the summary's
//! sorted orders; percentages are rounded to 3 decimals (the Phase 06
//! `num_f32` convention) so `93.9` never becomes `93.90000262…`.
//! No timestamps or generated metadata beyond source data.

use serde_json::{Map, Value};

use super::{FindingSummary, Summary};

/// Rounds to 3 decimals and converts to a JSON number (`null` for
/// non-finite/absent). Integers stay integers via the `u64` overloads.
pub(crate) fn num_f64(value: f64) -> Value {
    let rounded = (value * 1_000.0).round() / 1_000.0;
    serde_json::Number::from_f64(rounded).map_or(Value::Null, Value::Number)
}

pub(crate) fn num_f32(value: Option<f32>) -> Value {
    match value {
        Some(v) => num_f64(f64::from(v)),
        None => Value::Null,
    }
}

fn num_mean(value: Option<f64>) -> Value {
    match value {
        Some(v) => num_f64(v),
        None => Value::Null,
    }
}

/// The JSON object for one finding group (shared by report and check).
pub(crate) fn finding_value(finding: &FindingSummary) -> Value {
    let mut evidence = Map::new();
    for (key, value) in &finding.evidence {
        evidence.insert(key.clone(), Value::String(value.clone()));
    }
    let mut obj = Map::new();
    obj.insert("rule".into(), Value::String(finding.rule.clone()));
    obj.insert(
        "severity".into(),
        Value::String(finding.severity.label().to_owned()),
    );
    obj.insert("subject".into(), Value::String(finding.subject.clone()));
    obj.insert("first_seen_ms".into(), Value::from(finding.first_seen_ms));
    obj.insert("last_seen_ms".into(), Value::from(finding.last_seen_ms));
    obj.insert("evidence".into(), Value::Object(evidence));
    Value::Object(obj)
}

/// Renders the full `dockpulse.report/1` document (pretty-printed,
/// trailing newline included).
pub fn render_json(summary: &Summary) -> String {
    let mut root = Map::new();
    root.insert("schema".into(), Value::String(summary.schema.to_owned()));
    root.insert(
        "tool_version".into(),
        Value::String(summary.tool_version.to_owned()),
    );

    let rec = &summary.recording;
    let mut recording = Map::new();
    recording.insert("schema".into(), Value::String(rec.schema.clone()));
    recording.insert(
        "tool_version".into(),
        Value::String(rec.tool_version.clone()),
    );
    recording.insert("recorded_at_ms".into(), Value::from(rec.recorded_at_ms));
    recording.insert("tick_ms".into(), Value::from(rec.tick_ms));
    recording.insert("duration_ms".into(), Value::from(rec.duration_ms));
    recording.insert("events".into(), Value::from(rec.events));
    recording.insert("first_seq".into(), Value::from(rec.first_seq));
    recording.insert("last_seq".into(), Value::from(rec.last_seq));
    root.insert("recording".into(), Value::Object(recording));

    let host = &summary.host;
    let mut host_obj = Map::new();
    host_obj.insert("samples".into(), Value::from(host.samples));
    host_obj.insert("peak_cpu_pct".into(), num_f32(host.peak_cpu_pct));
    host_obj.insert("mean_cpu_pct".into(), num_mean(host.mean_cpu_pct));
    host_obj.insert("peak_mem_pct".into(), num_f32(host.peak_mem_pct));
    host_obj.insert("mean_mem_pct".into(), num_mean(host.mean_mem_pct));
    host_obj.insert("peak_load1".into(), num_f32(host.peak_load1));
    root.insert("host".into(), Value::Object(host_obj));

    let containers: Vec<Value> = summary
        .containers
        .iter()
        .map(|c| {
            let mut obj = Map::new();
            obj.insert("id".into(), Value::String(c.id.clone()));
            obj.insert("name".into(), Value::String(c.name.clone()));
            obj.insert("image".into(), Value::String(c.image.clone()));
            obj.insert("samples".into(), Value::from(c.samples));
            obj.insert("peak_cpu_pct".into(), num_f32(c.peak_cpu_pct));
            obj.insert("mean_cpu_pct".into(), num_mean(c.mean_cpu_pct));
            obj.insert("peak_mem_pct".into(), num_f32(c.peak_mem_pct));
            obj.insert("mean_mem_pct".into(), num_mean(c.mean_mem_pct));
            obj.insert("restarts".into(), Value::from(c.restarts));
            obj.insert("oom_kills".into(), Value::from(c.oom_kills));
            Value::Object(obj)
        })
        .collect();
    root.insert("containers".into(), Value::Array(containers));

    let findings: Vec<Value> = summary.findings.iter().map(finding_value).collect();
    root.insert("findings".into(), Value::Array(findings));

    let gaps: Vec<Value> = summary
        .gaps
        .iter()
        .map(|g| {
            let mut obj = Map::new();
            obj.insert("after_seq".into(), Value::from(g.after_seq));
            obj.insert("before_seq".into(), Value::from(g.before_seq));
            obj.insert("missing".into(), Value::from(g.missing));
            Value::Object(obj)
        })
        .collect();
    root.insert("gaps".into(), Value::Array(gaps));
    root.insert(
        "completeness".into(),
        Value::String(summary.completeness.as_str().to_owned()),
    );

    let mut out = serde_json::to_string_pretty(&Value::Object(root))
        .expect("report value is always serialisable");
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diag::Severity;
    use crate::report::{
        Completeness, ContainerSummary, FindingSummary, HostSummary, RecordingMeta, Summary,
    };

    fn sample() -> Summary {
        Summary {
            schema: super::super::SCHEMA,
            tool_version: "0.1.0",
            recording: RecordingMeta {
                schema: "dockpulse.record/1".into(),
                tool_version: "0.1.0".into(),
                recorded_at_ms: 1_700_000_000_000,
                tick_ms: 1_000,
                duration_ms: 720_000,
                events: 3,
                first_seq: 1,
                last_seq: 3,
            },
            host: HostSummary {
                samples: 1,
                peak_cpu_pct: Some(40.0),
                mean_cpu_pct: Some(40.0),
                peak_mem_pct: Some(55.0),
                mean_mem_pct: Some(55.0),
                peak_load1: Some(1.6),
            },
            containers: vec![ContainerSummary {
                id: "5b1e0c3a9d21".into(),
                name: "api".into(),
                image: "app:2.4.1".into(),
                samples: 1,
                peak_cpu_pct: Some(22.0),
                mean_cpu_pct: None,
                peak_mem_pct: Some(93.9),
                mean_mem_pct: None,
                restarts: 0,
                oom_kills: 0,
            }],
            findings: vec![FindingSummary {
                rule: "D003".into(),
                severity: Severity::Warn,
                subject: "5b1e0c3a9d21".into(),
                first_seen_ms: 440_000,
                last_seen_ms: 509_000,
                evidence: vec![("mem_pct".into(), "93.9".into())],
            }],
            gaps: Vec::new(),
            completeness: Completeness::Complete,
        }
    }

    #[test]
    fn json_is_valid_and_contains_no_escape_bytes() {
        let out = render_json(&sample());
        assert!(!out.contains('\u{1b}'), "ANSI leaked into JSON:\n{out}");
        let parsed: Value = serde_json::from_str(&out).expect("valid JSON");
        assert_eq!(parsed["schema"], "dockpulse.report/1");
        assert_eq!(parsed["completeness"], "complete");
        assert_eq!(parsed["containers"][0]["peak_mem_pct"], 93.9);
        assert_eq!(parsed["containers"][0]["mean_cpu_pct"], Value::Null);
        assert_eq!(parsed["findings"][0]["evidence"]["mem_pct"], "93.9");
    }

    #[test]
    fn json_rendering_is_deterministic() {
        let summary = sample();
        assert_eq!(render_json(&summary), render_json(&summary));
    }
}
