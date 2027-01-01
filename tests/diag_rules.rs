//! Phase 05 rule tests: deterministic engine behaviour for D001–D010
//! (PRD §5 thresholds), tracker/cooldown semantics, purity, identity.

use std::sync::Arc;

use dockpulse::{
    app::state::ContainerId,
    config::DiagConfig,
    diag::{
        ContainerFeed, ContainerSample, DiagEngine, DiagInputs, Evidence, FindingDelta, HealthObs,
        HostFeed, MountSample, Observedness, RuleId, Severity, Subject,
    },
    engine::{LifecycleAction, LifecycleEvent},
};

fn cfg() -> DiagConfig {
    DiagConfig::default()
}

fn cid(s: &str) -> ContainerId {
    ContainerId::new(s)
}

fn sample(at_ms: u64) -> ContainerSample {
    ContainerSample {
        at_ms,
        running: true,
        ..Default::default()
    }
}

fn feed(
    engine: &mut DiagEngine,
    cfg: &DiagConfig,
    id: &ContainerId,
    samples: Vec<ContainerSample>,
    now: u64,
) -> Vec<FindingDelta> {
    let present_running = samples.last().is_some_and(|s| s.running);
    let inputs = DiagInputs {
        containers: vec![ContainerFeed {
            id: id.clone(),
            name: Arc::from("svc"),
            samples,
            present_running,
        }],
        ..Default::default()
    };
    engine.evaluate(&inputs, cfg, now)
}

fn feed_events(
    engine: &mut DiagEngine,
    cfg: &DiagConfig,
    id: &ContainerId,
    events: Vec<LifecycleEvent>,
    now: u64,
) -> Vec<FindingDelta> {
    let inputs = DiagInputs {
        containers: vec![ContainerFeed {
            id: id.clone(),
            name: Arc::from("svc"),
            samples: Vec::new(),
            present_running: false,
        }],
        events,
        ..Default::default()
    };
    engine.evaluate(&inputs, cfg, now)
}

fn event(
    id: &ContainerId,
    action: LifecycleAction,
    exit_code: Option<i32>,
    oom: bool,
) -> LifecycleEvent {
    LifecycleEvent {
        epoch: 1,
        id: id.clone(),
        action,
        exit_code,
        oom_killed: oom,
        at_unix_ms: Some(1_000),
    }
}

fn opened(deltas: &[FindingDelta], rule: RuleId) -> Vec<&dockpulse::diag::Finding> {
    deltas
        .iter()
        .filter_map(|d| match d {
            FindingDelta::Opened(f) if f.rule == rule => Some(f),
            _ => None,
        })
        .collect()
}

const MIB: u64 = 1024 * 1024;
const LIMIT: u64 = 512 * MIB;

fn mem_sample(at_ms: u64, pct: f32) -> ContainerSample {
    let used = (LIMIT as f64 * f64::from(pct) / 100.0) as u64;
    ContainerSample {
        at_ms,
        mem_pct: Some(pct),
        mem_used: Some(used),
        mem_limit: Some(LIMIT),
        ..sample(at_ms)
    }
}

#[test]
fn exit_137_without_oom_flag_is_info_not_crit() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let id = cid("aaaa00001111");
    let deltas = feed_events(
        &mut engine,
        &cfg,
        &id,
        vec![event(&id, LifecycleAction::Died, Some(137), false)],
        10_000,
    );
    let findings = opened(&deltas, RuleId::D005);
    assert_eq!(findings.len(), 1, "{deltas:?}");
    assert_eq!(findings[0].severity, Severity::Info);
    assert_eq!(findings[0].observedness, Observedness::Suspected);
    assert!(
        findings[0].evidence.snippet().contains("possible signal"),
        "{}",
        findings[0].evidence.snippet()
    );
    assert!(opened(&deltas, RuleId::D008).is_empty(), "{deltas:?}");
    assert!(
        engine
            .open_findings()
            .iter()
            .all(|f| f.severity != Severity::Crit)
    );
}

#[test]
fn oom_flag_produces_crit_observed() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let id = cid("aaaa00001111");
    let deltas = feed_events(
        &mut engine,
        &cfg,
        &id,
        vec![event(&id, LifecycleAction::Died, Some(137), true)],
        10_000,
    );
    let findings = opened(&deltas, RuleId::D005);
    assert_eq!(findings.len(), 1, "{deltas:?}");
    assert_eq!(findings[0].severity, Severity::Crit);
    assert_eq!(findings[0].observedness, Observedness::Observed);
    assert_eq!(findings[0].evidence.get("oom_killed"), Some("true"));
}

#[test]
fn oomkilled_action_without_flag_is_still_engine_evidence() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let id = cid("aaaa00001111");
    let deltas = feed_events(
        &mut engine,
        &cfg,
        &id,
        vec![event(&id, LifecycleAction::OomKilled, None, false)],
        10_000,
    );
    let findings = opened(&deltas, RuleId::D005);
    assert_eq!(findings.len(), 1, "{deltas:?}");
    assert_eq!(findings[0].severity, Severity::Crit);
}

#[test]
fn non_zero_exit_without_oom_is_d008() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let id = cid("aaaa00001111");
    let deltas = feed_events(
        &mut engine,
        &cfg,
        &id,
        vec![event(&id, LifecycleAction::Died, Some(1), false)],
        10_000,
    );
    let findings = opened(&deltas, RuleId::D008);
    assert_eq!(findings.len(), 1, "{deltas:?}");
    assert_eq!(findings[0].severity, Severity::Warn);
    assert_eq!(findings[0].evidence.get("exit_code"), Some("1"));
    assert!(opened(&deltas, RuleId::D005).is_empty());
}

#[test]
fn zero_exit_is_not_a_finding() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let id = cid("aaaa00001111");
    let deltas = feed_events(
        &mut engine,
        &cfg,
        &id,
        vec![event(&id, LifecycleAction::Died, Some(0), false)],
        10_000,
    );
    assert!(deltas.is_empty(), "{deltas:?}");
}

#[test]
fn d005_recovers_when_container_restarts_healthy() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let id = cid("aaaa00001111");
    feed_events(
        &mut engine,
        &cfg,
        &id,
        vec![event(&id, LifecycleAction::Died, Some(137), true)],
        10_000,
    );
    assert_eq!(engine.open_findings().len(), 1);
    let healthy = ContainerSample {
        health: HealthObs::Healthy,
        ..sample(20_000)
    };
    let deltas = feed(&mut engine, &cfg, &id, vec![healthy], 20_000);
    assert!(
        deltas
            .iter()
            .any(|d| matches!(d, FindingDelta::Resolved(RuleId::D005, _))),
        "{deltas:?}"
    );
    assert!(engine.open_findings().is_empty());
}

#[test]
fn d008_recovers_after_running_60s() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let id = cid("aaaa00001111");
    feed_events(
        &mut engine,
        &cfg,
        &id,
        vec![event(&id, LifecycleAction::Died, Some(2), false)],
        10_000,
    );
    // First running sample seeds the recovery clock at 20 s.
    feed(&mut engine, &cfg, &id, vec![sample(20_000)], 20_000);
    // 30 s later: still running, not yet 60 s.
    let deltas = feed(&mut engine, &cfg, &id, vec![sample(50_000)], 50_000);
    assert!(
        !deltas
            .iter()
            .any(|d| matches!(d, FindingDelta::Resolved(RuleId::D008, _))),
        "{deltas:?}"
    );
    // Past 60 s of running: resolves.
    let deltas = feed(&mut engine, &cfg, &id, vec![sample(81_000)], 81_000);
    assert!(
        deltas
            .iter()
            .any(|d| matches!(d, FindingDelta::Resolved(RuleId::D008, _))),
        "{deltas:?}"
    );
}

#[test]
fn d001_fires_after_20_sustained_samples() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let id = cid("aaaa00001111");
    let samples: Vec<_> = (0..20)
        .map(|i| ContainerSample {
            cpu_pct: Some(95.0),
            ..sample(i * 1_000)
        })
        .collect();
    let deltas = feed(&mut engine, &cfg, &id, samples, 19_000);
    let findings = opened(&deltas, RuleId::D001);
    assert_eq!(findings.len(), 1, "{deltas:?}");
    assert_eq!(findings[0].severity, Severity::Warn);
    assert_eq!(findings[0].subject, Subject::Container(id));
}

#[test]
fn d001_ignores_short_spike() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let id = cid("aaaa00001111");
    let mut samples: Vec<_> = (0..5)
        .map(|i| ContainerSample {
            cpu_pct: Some(99.0),
            ..sample(i * 1_000)
        })
        .collect();
    samples.extend((5..25).map(|i| ContainerSample {
        cpu_pct: Some(10.0),
        ..sample(i * 1_000)
    }));
    let deltas = feed(&mut engine, &cfg, &id, samples, 24_000);
    assert!(opened(&deltas, RuleId::D001).is_empty(), "{deltas:?}");
    assert!(engine.open_findings().is_empty());
}

#[test]
fn d001_recovers_after_10_samples_below_70() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let id = cid("aaaa00001111");
    let hot: Vec<_> = (0..20)
        .map(|i| ContainerSample {
            cpu_pct: Some(95.0),
            ..sample(i * 1_000)
        })
        .collect();
    feed(&mut engine, &cfg, &id, hot, 19_000);
    assert_eq!(engine.open_findings().len(), 1);
    let cool: Vec<_> = (20..30)
        .map(|i| ContainerSample {
            cpu_pct: Some(50.0),
            ..sample(i * 1_000)
        })
        .collect();
    let deltas = feed(&mut engine, &cfg, &id, cool, 29_000);
    assert!(
        deltas
            .iter()
            .any(|d| matches!(d, FindingDelta::Resolved(RuleId::D001, _))),
        "{deltas:?}"
    );
}

#[test]
fn d002_fires_on_host_saturation() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let feeds: Vec<_> = (0..20)
        .map(|i| HostFeed {
            at_ms: i * 1_000,
            cpu_pct: Some(93.0),
            mounts: Vec::new(),
            stale: false,
        })
        .collect();
    let inputs = DiagInputs {
        host: feeds,
        ..Default::default()
    };
    let deltas = engine.evaluate(&inputs, &cfg, 19_000);
    let findings = opened(&deltas, RuleId::D002);
    assert_eq!(findings.len(), 1, "{deltas:?}");
    assert_eq!(findings[0].subject, Subject::Host);
}

#[test]
fn d003_skips_unlimited_memory() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let id = cid("aaaa00001111");
    let samples: Vec<_> = (0..15)
        .map(|i| {
            let at = i * 1_000;
            ContainerSample {
                mem_pct: Some(97.0),
                mem_used: Some(900 * MIB),
                mem_limit: None,
                ..sample(at)
            }
        })
        .collect();
    let deltas = feed(&mut engine, &cfg, &id, samples, 14_000);
    assert!(opened(&deltas, RuleId::D003).is_empty(), "{deltas:?}");
}

#[test]
fn d003_escalates_to_crit_at_95() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let id = cid("aaaa00001111");
    let warm: Vec<_> = (0..10).map(|i| mem_sample(i * 1_000, 88.0)).collect();
    let deltas = feed(&mut engine, &cfg, &id, warm, 9_000);
    let findings = opened(&deltas, RuleId::D003);
    assert_eq!(findings.len(), 1, "{deltas:?}");
    assert_eq!(findings[0].severity, Severity::Warn);

    let hot: Vec<_> = (10..13).map(|i| mem_sample(i * 1_000, 96.0)).collect();
    let deltas = feed(&mut engine, &cfg, &id, hot, 12_000);
    assert!(
        deltas.iter().any(|d| matches!(
            d,
            FindingDelta::Updated(f) if f.rule == RuleId::D003 && f.severity == Severity::Crit
        )),
        "{deltas:?}"
    );
    assert_eq!(
        engine.open_findings()[0].severity,
        Severity::Crit,
        "{:?}",
        engine.open_findings()
    );
}

#[test]
fn flapping_metric_produces_single_finding() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let id = cid("aaaa00001111");
    let mut all: Vec<FindingDelta> = Vec::new();
    // Breach to open.
    let warm: Vec<_> = (0..10).map(|i| mem_sample(i * 1_000, 88.0)).collect();
    all.extend(feed(&mut engine, &cfg, &id, warm, 9_000));
    // Flap between 84 (not breach, not clear) and 87 (breach).
    for i in 10..30 {
        let pct = if i % 2 == 0 { 84.0 } else { 87.0 };
        all.extend(feed(
            &mut engine,
            &cfg,
            &id,
            vec![mem_sample(i * 1_000, pct)],
            i * 1_000,
        ));
    }
    let opens = opened(&all, RuleId::D003);
    assert_eq!(opens.len(), 1, "{all:?}");
    assert_eq!(engine.open_findings().len(), 1);
    assert!(engine.open_findings()[0].occurrences > 1);
}

#[test]
fn cooldown_suppresses_reopen() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let id = cid("aaaa00001111");
    let warm: Vec<_> = (0..10).map(|i| mem_sample(i * 1_000, 90.0)).collect();
    feed(&mut engine, &cfg, &id, warm, 9_000);
    let cool: Vec<_> = (10..20).map(|i| mem_sample(i * 1_000, 60.0)).collect();
    let deltas = feed(&mut engine, &cfg, &id, cool, 19_000);
    assert!(
        deltas
            .iter()
            .any(|d| matches!(d, FindingDelta::Resolved(RuleId::D003, _))),
        "{deltas:?}"
    );
    // Immediate re-breach inside the 120 s cooldown: suppressed.
    let again: Vec<_> = (20..30).map(|i| mem_sample(i * 1_000, 90.0)).collect();
    let deltas = feed(&mut engine, &cfg, &id, again, 29_000);
    assert!(opened(&deltas, RuleId::D003).is_empty(), "{deltas:?}");
    // After cooldown (resolved at 19 s + 120 s = 139 s), breach reopens.
    let later: Vec<_> = (140..150).map(|i| mem_sample(i * 1_000, 90.0)).collect();
    let deltas = feed(&mut engine, &cfg, &id, later, 149_000);
    assert_eq!(opened(&deltas, RuleId::D003).len(), 1, "{deltas:?}");
}

fn leak_samples() -> Vec<ContainerSample> {
    // 31 samples, 10 s apart: 100 -> 400 MiB linear (limit 512 MiB).
    (0..=30)
        .map(|i| {
            let at = i * 10_000;
            let used = (100 + 10 * i) * MIB;
            ContainerSample {
                at_ms: at,
                mem_pct: Some(used as f32 * 100.0 / LIMIT as f32),
                mem_used: Some(used),
                mem_limit: Some(LIMIT),
                ..sample(at)
            }
        })
        .collect()
}

#[test]
fn monotone_growth_over_window_is_a_suspected_leak() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let id = cid("aaaa00001111");
    let mut all = Vec::new();
    for s in leak_samples() {
        let at = s.at_ms;
        all.extend(feed(&mut engine, &cfg, &id, vec![s], at));
    }
    let findings = opened(&all, RuleId::D004);
    assert_eq!(findings.len(), 1, "{all:?}");
    assert_eq!(findings[0].severity, Severity::Info);
    assert_eq!(findings[0].observedness, Observedness::Suspected);
    let growth: f64 = findings[0]
        .evidence
        .get("growth_pct")
        .expect("growth_pct evidence")
        .parse()
        .expect("numeric growth");
    assert!(growth >= 25.0, "growth {growth}");
    assert!(
        (290_000..=300_000).contains(&findings[0].first_seen_ms),
        "first_seen {}",
        findings[0].first_seen_ms
    );
}

#[test]
fn step_increase_is_not_a_leak() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let id = cid("aaaa00001111");
    let mut all = Vec::new();
    for i in 0..=30u64 {
        let at = i * 10_000;
        let used = if i < 15 { 100 * MIB } else { 400 * MIB };
        let s = ContainerSample {
            at_ms: at,
            mem_pct: Some(used as f32 * 100.0 / LIMIT as f32),
            mem_used: Some(used),
            mem_limit: Some(LIMIT),
            ..sample(at)
        };
        all.extend(feed(&mut engine, &cfg, &id, vec![s], at));
    }
    assert!(opened(&all, RuleId::D004).is_empty(), "{all:?}");
}

#[test]
fn leak_requires_mem_limit_to_be_meaningful() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let id = cid("aaaa00001111");
    let mut all = Vec::new();
    for mut s in leak_samples() {
        s.mem_limit = None;
        let at = s.at_ms;
        all.extend(feed(&mut engine, &cfg, &id, vec![s], at));
    }
    assert!(opened(&all, RuleId::D004).is_empty(), "{all:?}");
}

#[test]
fn leak_recovers_when_growth_stops_and_usage_drops() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let id = cid("aaaa00001111");
    for s in leak_samples() {
        let at = s.at_ms;
        feed(&mut engine, &cfg, &id, vec![s], at);
    }
    assert!(
        engine
            .open_findings()
            .iter()
            .any(|f| f.rule == RuleId::D004)
    );
    // Usage drops to 310 MiB (<= 80 % of 400 peak) and stays flat.
    let mut resolved = false;
    for i in 31..=42u64 {
        let at = i * 10_000;
        let s = ContainerSample {
            at_ms: at,
            mem_pct: Some(310.0 * MIB as f32 * 100.0 / LIMIT as f32),
            mem_used: Some(310 * MIB),
            mem_limit: Some(LIMIT),
            ..sample(at)
        };
        let deltas = feed(&mut engine, &cfg, &id, vec![s], at);
        resolved |= deltas
            .iter()
            .any(|d| matches!(d, FindingDelta::Resolved(RuleId::D004, _)));
    }
    assert!(resolved, "D004 should resolve after drop + flat");
    assert!(
        engine
            .open_findings()
            .iter()
            .all(|f| f.rule != RuleId::D004)
    );
}

#[test]
fn leak_escalates_to_warn_under_pressure() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let id = cid("aaaa00001111");
    for s in leak_samples() {
        let at = s.at_ms;
        feed(&mut engine, &cfg, &id, vec![s], at);
    }
    // Keep growing into >= 85 % of limit.
    let mut escalated = false;
    for i in 31..=36u64 {
        let at = i * 10_000;
        let used = (400 + (i - 30) * 8) * MIB; // 408..448 MiB (79%..87.5%)
        let s = ContainerSample {
            at_ms: at,
            mem_pct: Some(used as f32 * 100.0 / LIMIT as f32),
            mem_used: Some(used),
            mem_limit: Some(LIMIT),
            ..sample(at)
        };
        let deltas = feed(&mut engine, &cfg, &id, vec![s], at);
        escalated |= deltas.iter().any(|d| {
            matches!(
                d,
                FindingDelta::Updated(f) if f.rule == RuleId::D004 && f.severity == Severity::Warn
            )
        });
    }
    assert!(escalated, "D004 should escalate to warn at >= 85%");
}

fn restart_sample(at_ms: u64, restarts: u64) -> ContainerSample {
    ContainerSample {
        restarts: Some(restarts),
        ..sample(at_ms)
    }
}

#[test]
fn three_restarts_in_10min_fires_d006() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let id = cid("aaaa00001111");
    let mut all = Vec::new();
    for (at, count) in [(0, 0), (60_000, 1), (120_000, 2), (180_000, 3)] {
        all.extend(feed(
            &mut engine,
            &cfg,
            &id,
            vec![restart_sample(at, count)],
            at,
        ));
    }
    let findings = opened(&all, RuleId::D006);
    assert_eq!(findings.len(), 1, "{all:?}");
    assert_eq!(findings[0].severity, Severity::Warn);
    assert_eq!(findings[0].evidence.get("restarts_in_window"), Some("3"));
}

#[test]
fn restart_after_cooldown_reopens() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let id = cid("aaaa00001111");
    for (at, count) in [(0, 0), (10_000, 1), (20_000, 2), (30_000, 3)] {
        feed(&mut engine, &cfg, &id, vec![restart_sample(at, count)], at);
    }
    assert!(
        engine
            .open_findings()
            .iter()
            .any(|f| f.rule == RuleId::D006)
    );
    // At 640 s the trailing window no longer holds 3 restarts: resolves,
    // cooldown runs to 940 s.
    let deltas = feed(
        &mut engine,
        &cfg,
        &id,
        vec![restart_sample(640_000, 3)],
        640_000,
    );
    assert!(
        deltas
            .iter()
            .any(|d| matches!(d, FindingDelta::Resolved(RuleId::D006, _))),
        "{deltas:?}"
    );
    // Three more restarts after cooldown reopen.
    let mut all = Vec::new();
    for (at, count) in [(950_000, 4), (960_000, 5), (970_000, 6)] {
        all.extend(feed(
            &mut engine,
            &cfg,
            &id,
            vec![restart_sample(at, count)],
            at,
        ));
    }
    assert_eq!(opened(&all, RuleId::D006).len(), 1, "{all:?}");
}

#[test]
fn unhealthy_for_3_observations_fires_d007() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let id = cid("aaaa00001111");
    let samples: Vec<_> = (0..3)
        .map(|i| ContainerSample {
            health: HealthObs::Unhealthy,
            ..sample(i * 1_000)
        })
        .collect();
    let deltas = feed(&mut engine, &cfg, &id, samples, 2_000);
    let findings = opened(&deltas, RuleId::D007);
    assert_eq!(findings.len(), 1, "{deltas:?}");
    assert_eq!(findings[0].severity, Severity::Warn);
}

#[test]
fn health_recovers_after_3_healthy() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let id = cid("aaaa00001111");
    let bad: Vec<_> = (0..3)
        .map(|i| ContainerSample {
            health: HealthObs::Unhealthy,
            ..sample(i * 1_000)
        })
        .collect();
    feed(&mut engine, &cfg, &id, bad, 2_000);
    let good: Vec<_> = (3..6)
        .map(|i| ContainerSample {
            health: HealthObs::Healthy,
            ..sample(i * 1_000)
        })
        .collect();
    let deltas = feed(&mut engine, &cfg, &id, good, 5_000);
    assert!(
        deltas
            .iter()
            .any(|d| matches!(d, FindingDelta::Resolved(RuleId::D007, _))),
        "{deltas:?}"
    );
    assert!(engine.open_findings().is_empty());
}

#[test]
fn unknown_health_neither_breaches_nor_resets_streak() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let id = cid("aaaa00001111");
    let seq = [
        HealthObs::Unhealthy,
        HealthObs::Unknown,
        HealthObs::Unhealthy,
        HealthObs::Unknown,
        HealthObs::Unhealthy,
    ];
    let samples: Vec<_> = seq
        .iter()
        .enumerate()
        .map(|(i, h)| ContainerSample {
            health: *h,
            ..sample(i as u64 * 1_000)
        })
        .collect();
    let deltas = feed(&mut engine, &cfg, &id, samples, 4_000);
    assert_eq!(opened(&deltas, RuleId::D007).len(), 1, "{deltas:?}");
}

#[test]
fn disk_over_95_is_crit_d009() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let feeds: Vec<_> = (0..5)
        .map(|i| HostFeed {
            at_ms: i * 1_000,
            cpu_pct: None,
            mounts: vec![MountSample {
                mount_point: Arc::from("/data"),
                name: Arc::from("sdb1"),
                used_pct: Some(96.0),
            }],
            stale: false,
        })
        .collect();
    let inputs = DiagInputs {
        host: feeds,
        ..Default::default()
    };
    let deltas = engine.evaluate(&inputs, &cfg, 4_000);
    let findings = opened(&deltas, RuleId::D009);
    assert_eq!(findings.len(), 1, "{deltas:?}");
    assert_eq!(findings[0].severity, Severity::Crit);
    assert_eq!(findings[0].evidence.get("mount_point"), Some("/data"));
}

#[test]
fn disk_warn_at_85_and_unknown_never_fires() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let mk = |pct: Option<f32>| {
        (0..6)
            .map(|i| HostFeed {
                at_ms: i * 1_000,
                cpu_pct: None,
                mounts: vec![MountSample {
                    mount_point: Arc::from("/"),
                    name: Arc::from("sda1"),
                    used_pct: pct,
                }],
                stale: false,
            })
            .collect::<Vec<_>>()
    };
    let deltas = engine.evaluate(
        &DiagInputs {
            host: mk(None),
            ..Default::default()
        },
        &cfg,
        5_000,
    );
    assert!(opened(&deltas, RuleId::D009).is_empty(), "{deltas:?}");
    let deltas = engine.evaluate(
        &DiagInputs {
            host: mk(Some(87.0)),
            ..Default::default()
        },
        &cfg,
        11_000,
    );
    let findings = opened(&deltas, RuleId::D009);
    assert_eq!(findings.len(), 1, "{deltas:?}");
    assert_eq!(findings[0].severity, Severity::Warn);
}

fn underutilized_samples() -> Vec<ContainerSample> {
    (0..60)
        .map(|i| {
            let at = i * 30_000;
            ContainerSample {
                cpu_pct: Some(1.0),
                mem_pct: Some(5.0),
                mem_limit: Some(LIMIT),
                mem_used: Some(LIMIT / 20),
                ..sample(at)
            }
        })
        .collect()
}

#[test]
fn underutilized_is_info_and_opt_in() {
    let cfg = DiagConfig {
        enabled_rules: vec!["D010".to_owned()],
        ..DiagConfig::default()
    };
    assert!(cfg.rule_enabled("D010"));
    let mut engine = DiagEngine::new();
    let id = cid("aaaa00001111");
    let mut all = Vec::new();
    for s in underutilized_samples() {
        let at = s.at_ms;
        all.extend(feed(&mut engine, &cfg, &id, vec![s], at));
    }
    let findings = opened(&all, RuleId::D010);
    assert_eq!(findings.len(), 1, "{all:?}");
    assert_eq!(findings[0].severity, Severity::Info);
    assert_eq!(findings[0].observedness, Observedness::Suspected);
}

#[test]
fn d010_disabled_by_default() {
    let cfg = cfg();
    assert!(!cfg.rule_enabled("D010"));
    assert!(cfg.rule_enabled("D001"));
    let mut engine = DiagEngine::new();
    let id = cid("aaaa00001111");
    let mut all = Vec::new();
    for s in underutilized_samples() {
        let at = s.at_ms;
        all.extend(feed(&mut engine, &cfg, &id, vec![s], at));
    }
    assert!(opened(&all, RuleId::D010).is_empty(), "{all:?}");
}

#[test]
fn unavailable_metric_never_triggers_a_rule() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let id = cid("aaaa00001111");
    // Everything unknown, running: no rule may fire.
    let samples: Vec<_> = (0..50).map(|i| sample(i * 1_000)).collect();
    let deltas = feed(&mut engine, &cfg, &id, samples, 49_000);
    assert!(opened(&deltas, RuleId::D001).is_empty());
    assert!(engine.open_findings().is_empty(), "{deltas:?}");

    // Stale samples with extreme values are presence-only.
    let stale: Vec<_> = (50..80)
        .map(|i| ContainerSample {
            cpu_pct: Some(99.0),
            mem_pct: Some(99.0),
            stale: true,
            ..sample(i * 1_000)
        })
        .collect();
    let deltas = feed(&mut engine, &cfg, &id, stale, 79_000);
    assert!(engine.open_findings().is_empty(), "{deltas:?}");
}

#[test]
fn tracker_table_is_capped() {
    let cfg = DiagConfig {
        trackers_max: 8,
        ..DiagConfig::default()
    };
    let mut engine = DiagEngine::new();
    for n in 0..20u32 {
        let id = cid(&format!("container{n:02}"));
        feed(
            &mut engine,
            &cfg,
            &id,
            vec![ContainerSample {
                cpu_pct: Some(95.0),
                ..sample(0)
            }],
            0,
        );
        assert!(
            engine.tracker_count() <= 8,
            "tracker count {} exceeds cap",
            engine.tracker_count()
        );
    }
}

#[test]
fn evaluation_is_pure_and_repeatable() {
    let scripted = |engine: &mut DiagEngine| -> Vec<String> {
        let cfg = cfg();
        let id = cid("aaaa00001111");
        let mut log = Vec::new();
        let hot: Vec<_> = (0..20)
            .map(|i| ContainerSample {
                cpu_pct: Some(95.0),
                ..sample(i * 1_000)
            })
            .collect();
        log.push(format!("{:?}", feed(engine, &cfg, &id, hot, 19_000)));
        let ev = vec![event(&id, LifecycleAction::Died, Some(137), true)];
        log.push(format!("{:?}", feed_events(engine, &cfg, &id, ev, 20_000)));
        log
    };
    let mut a = DiagEngine::new();
    let mut b = DiagEngine::new();
    assert_eq!(scripted(&mut a), scripted(&mut b));

    // Re-evaluating identical inputs on the same engine is a no-op.
    let cfg = cfg();
    let id = cid("aaaa00001111");
    let mut engine = DiagEngine::new();
    let inputs = DiagInputs {
        containers: vec![ContainerFeed {
            id: id.clone(),
            name: Arc::from("svc"),
            samples: (0..20)
                .map(|i| ContainerSample {
                    cpu_pct: Some(95.0),
                    ..sample(i * 1_000)
                })
                .collect(),
            present_running: true,
        }],
        ..Default::default()
    };
    let first = engine.evaluate(&inputs, &cfg, 19_000);
    assert_eq!(opened(&first, RuleId::D001).len(), 1);
    let second = engine.evaluate(&inputs, &cfg, 19_000);
    assert!(
        second.is_empty(),
        "repeat evaluate must be a no-op: {second:?}"
    );
}

#[test]
fn resolved_findings_are_removed_from_the_panel() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let id = cid("aaaa00001111");
    let warm: Vec<_> = (0..10).map(|i| mem_sample(i * 1_000, 90.0)).collect();
    feed(&mut engine, &cfg, &id, warm, 9_000);
    assert_eq!(engine.open_findings().len(), 1);
    let cool: Vec<_> = (10..20).map(|i| mem_sample(i * 1_000, 50.0)).collect();
    feed(&mut engine, &cfg, &id, cool, 19_000);
    assert!(engine.open_findings().is_empty());
}

#[test]
fn resolved_findings_stay_in_the_timeline() {
    use dockpulse::diag::TimelineKind;
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let id = cid("aaaa00001111");
    let warm: Vec<_> = (0..10).map(|i| mem_sample(i * 1_000, 90.0)).collect();
    feed(&mut engine, &cfg, &id, warm, 9_000);
    let cool: Vec<_> = (10..20).map(|i| mem_sample(i * 1_000, 50.0)).collect();
    feed(&mut engine, &cfg, &id, cool, 19_000);
    let kinds: Vec<TimelineKind> = engine.timeline().iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        vec![TimelineKind::Opened, TimelineKind::Resolved],
        "{kinds:?}"
    );
    // Timeline remains time-ordered.
    let times: Vec<u64> = engine.timeline().iter().map(|e| e.at_ms).collect();
    assert!(times.windows(2).all(|w| w[0] <= w[1]), "{times:?}");
}

#[test]
fn container_recreation_isolates_findings_by_id_not_name() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let name: Arc<str> = Arc::from("api");
    let first = cid("aaaa11112222");
    let second = cid("bbbb33334444");
    let warm: Vec<_> = (0..10).map(|i| mem_sample(i * 1_000, 92.0)).collect();
    let inputs = DiagInputs {
        containers: vec![ContainerFeed {
            id: first.clone(),
            name: name.clone(),
            samples: warm,
            present_running: true,
        }],
        ..Default::default()
    };
    engine.evaluate(&inputs, &cfg, 9_000);
    assert_eq!(engine.open_findings().len(), 1);

    // The old container is gone; a same-named recreation is a new subject.
    let healthy: Vec<_> = (10..15).map(|i| mem_sample(i * 1_000, 40.0)).collect();
    let inputs = DiagInputs {
        containers: vec![ContainerFeed {
            id: second.clone(),
            name,
            samples: healthy,
            present_running: true,
        }],
        ..Default::default()
    };
    let deltas = engine.evaluate(&inputs, &cfg, 14_000);
    assert!(
        deltas
            .iter()
            .any(|d| matches!(d, FindingDelta::Resolved(RuleId::D003, s) if *s == Subject::Container(first.clone()))),
        "{deltas:?}"
    );
    assert!(engine.open_findings().is_empty());
    assert_eq!(engine.worst_open_for(&second), None);
}

#[test]
fn evidence_is_bounded() {
    let mut ev = Evidence::new();
    for i in 0..12 {
        ev.push(&format!("k{i}"), "x".repeat(100));
    }
    assert_eq!(ev.len(), 8);
    for (_, v) in ev.pairs() {
        assert!(v.chars().count() <= 64);
    }
    assert_eq!(ev.get("k9"), None);
}

#[test]
fn rule_enablement_semantics() {
    let default = DiagConfig::default();
    assert!(default.rule_enabled("d001"));
    assert!(!default.rule_enabled("D010"));

    let only = DiagConfig {
        enabled_rules: vec!["d003".to_owned()],
        ..DiagConfig::default()
    };
    assert!(only.rule_enabled("D003"));
    assert!(!only.rule_enabled("D001"));
    assert!(!only.rule_enabled("D010"));

    let off = DiagConfig {
        enabled: false,
        ..DiagConfig::default()
    };
    assert!(!off.rule_enabled("D001"));

    // Disabled engine emits nothing.
    let id = cid("aaaa00001111");
    let mut engine = DiagEngine::new();
    let deltas = feed_events(
        &mut engine,
        &off,
        &id,
        vec![event(&id, LifecycleAction::Died, Some(137), true)],
        1_000,
    );
    assert!(deltas.is_empty());
}

#[test]
fn disabled_rule_stays_silent() {
    let cfg = DiagConfig {
        enabled_rules: vec!["D002".to_owned()],
        ..DiagConfig::default()
    };
    let mut engine = DiagEngine::new();
    let id = cid("aaaa00001111");
    let samples: Vec<_> = (0..25)
        .map(|i| ContainerSample {
            cpu_pct: Some(99.0),
            ..sample(i * 1_000)
        })
        .collect();
    let deltas = feed(&mut engine, &cfg, &id, samples, 24_000);
    assert!(opened(&deltas, RuleId::D001).is_empty(), "{deltas:?}");
}

#[test]
fn worst_open_for_picks_highest_severity() {
    let (mut engine, cfg) = (DiagEngine::new(), cfg());
    let id = cid("aaaa00001111");
    let cpu: Vec<_> = (0..20)
        .map(|i| ContainerSample {
            cpu_pct: Some(95.0),
            ..sample(i * 1_000)
        })
        .collect();
    feed(&mut engine, &cfg, &id, cpu, 19_000);
    assert_eq!(engine.worst_open_for(&id), Some(Severity::Warn));
    let mem: Vec<_> = (20..30)
        .map(|i| {
            let mut s = mem_sample(i * 1_000, 97.0);
            s.mem_pct = Some(97.0);
            s
        })
        .collect();
    feed(&mut engine, &cfg, &id, mem, 29_000);
    assert_eq!(engine.worst_open_for(&id), Some(Severity::Crit));
    assert_eq!(engine.worst_open_for(&cid("zzzz99998888")), None);
}
