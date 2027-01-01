//! Log stream lifecycle against MockEngine (Phase 04 Tasks 3+7): generation
//! tagging, cancellation, flood caps, rapid-switch hygiene. Daemon-free.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use dockpulse::{
    app::{
        event::{AppEvent, Effect},
        state::{AppState, ContainerId, ContainerRow, ContainerState, Health, Trend},
        update::update,
    },
    cli::{Mode, Settings},
    clock::ManualClock,
    engine::{ConnectionState, Engine, LogFeedChunk, LogStreamKind, mock::MockEngine},
    logs::{LogBatch, LogEndReason, LogLine, LogStreamManager, StreamKey, stream::run_log_stream},
    ui::theme::ThemeKind,
};

const ID: &str = "aabbccdd11223344";

fn container_id() -> ContainerId {
    ContainerId::new(ID)
}

fn stream_key(generation: u64) -> StreamKey {
    StreamKey {
        id: container_id(),
        epoch: 1,
        generation,
    }
}

fn chunk(kind: LogStreamKind, text: &str) -> LogFeedChunk {
    LogFeedChunk {
        kind,
        bytes: text.as_bytes().to_vec(),
    }
}

fn settings() -> Settings {
    Settings {
        mode: Mode::Monitor,
        theme: ThemeKind::Dark,
        ascii: false,
        alt_screen: true,
        refresh_ms: 1_000,
        docker_host: None,
        mouse: false,
        history_samples: 60,
        log_tail: 200,
        log_limits: dockpulse::logs::LogLimits::default(),
        diag: dockpulse::config::DiagConfig::default(),
        record: dockpulse::config::RecordConfig::default(),
        record_runtime: None,
        replay_runtime: None,
        demo_speed: None,
        allow_actions: false,
        engine: dockpulse::engine::discovery::EngineKind::Auto,
    }
}

/// Puts the state in the "viewing this container's logs" configuration so
/// the reducer's stream-target sync does not clear the store between
/// batches (connected engine, matching epoch, pinned container).
fn viewing_logs(state: &mut AppState, key: StreamKey) {
    state.engine_health.state = ConnectionState::Connected;
    state.engine_health.epoch = key.epoch;
    state.log_pinned = Some(key.id.clone());
    state.containers.reconcile(vec![row_for(&key.id)]);
    state.log_key = Some(key);
}

fn row_for(id: &ContainerId) -> ContainerRow {
    ContainerRow {
        id: id.clone(),
        name: Arc::from("web"),
        image: Arc::from("img:1"),
        project: None,
        state: ContainerState::Running,
        health: Health::None,
        cpu_pct: None,
        mem_used: None,
        mem_limit: None,
        mem_available: None,
        restarts: 0,
        uptime_ms: Some(1_000),
        exit_code: None,
        oom_killed: false,
        trend: Trend::Flat,
        status: Arc::from(""),
        created_at_ms: None,
        started_at_ms: None,
        finished_at_ms: None,
        net_rx_bps: None,
        net_tx_bps: None,
        blk_read_bps: None,
        blk_write_bps: None,
        net_rx_bytes: None,
        net_tx_bytes: None,
        blk_read_bytes: None,
        blk_write_bytes: None,
        blk_read_ops: None,
        blk_write_ops: None,
        stats_at_ms: None,
        stats_epoch: 0,
        stale: false,
    }
}


fn line(container: &ContainerId, text: &str) -> LogLine {
    LogLine::new(1_000, container.clone(), LogStreamKind::Stdout, text)
}

fn mock_engine(chunks: Vec<LogFeedChunk>, hang: bool) -> Arc<MockEngine> {
    let mock = Arc::new(MockEngine::new());
    if !chunks.is_empty() {
        mock.set_log_chunks(container_id(), chunks);
    }
    mock.set_log_hang(hang);
    mock
}

#[tokio::test]
async fn batch_carries_stream_key() {
    let mock = mock_engine(
        vec![
            chunk(LogStreamKind::Stdout, "one\n"),
            chunk(LogStreamKind::Stderr, "two\n"),
        ],
        false,
    );
    let engine: Arc<dyn Engine> = mock.clone();
    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    let key = stream_key(7);
    run_log_stream(
        engine,
        key.clone(),
        tx,
        Arc::new(AtomicBool::new(false)),
        10,
        Arc::new(ManualClock::new()),
    )
    .await;
    let mut texts = Vec::new();
    let mut ends = 0;
    while let Ok(event) = rx.try_recv() {
        match event {
            AppEvent::LogBatch(batch) => {
                assert_eq!(batch.key, key, "every batch carries the stream key");
                texts.extend(
                    batch
                        .lines
                        .iter()
                        .map(|l| (l.stream, l.text.to_string()))
                        .collect::<Vec<_>>(),
                );
            }
            AppEvent::LogStreamEnded { key: ended, reason } => {
                assert_eq!(ended, key);
                assert_eq!(reason, LogEndReason::Finished);
                ends += 1;
            }
            _ => {}
        }
    }
    assert_eq!(texts.len(), 2, "both lines delivered");
    assert_eq!(texts[0], (LogStreamKind::Stdout, "one".to_string()));
    assert_eq!(texts[1], (LogStreamKind::Stderr, "two".to_string()));
    assert_eq!(ends, 1, "exactly one end event");
}

#[test]
fn late_batches_from_previous_stream_are_discarded() {
    let mut state = AppState::new(settings());
    let current = stream_key(2);
    viewing_logs(&mut state, current.clone());
    let stale = stream_key(1);
    update(
        &mut state,
        AppEvent::LogBatch(LogBatch {
            key: stale,
            lines: vec![line(&container_id(), "from-old-stream")],
            dropped: 0,
            decode_errors: 0,
        }),
    );
    assert!(state.logs.is_empty(), "stale-generation batch discarded");
    update(
        &mut state,
        AppEvent::LogBatch(LogBatch {
            key: current,
            lines: vec![line(&container_id(), "from-current-stream")],
            dropped: 0,
            decode_errors: 0,
        }),
    );
    assert_eq!(state.logs.len(), 1, "current batch stored");
}

#[tokio::test]
async fn cancel_ends_task_within_250ms() {
    let mock = mock_engine(vec![chunk(LogStreamKind::Stdout, "hi\n")], true);
    let engine: Arc<dyn Engine> = mock.clone();
    let mut manager = LogStreamManager::with_engine(engine);
    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    let clock = Arc::new(ManualClock::new());
    let key = stream_key(1);
    manager
        .apply(
            &[Effect::StartLogs(key.clone())],
            &tx,
            10,
            clock.clone(),
        )
        .await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    let started = Instant::now();
    manager
        .apply(&[Effect::StopLogs(key.clone())], &tx, 10, clock)
        .await;
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_millis(250),
        "cancel+join took {elapsed:?}"
    );
    // Exactly one end event, reason Stopped, for this key.
    let mut saw_end = false;
    while let Ok(event) = rx.try_recv() {
        if let AppEvent::LogStreamEnded { key: ended, reason } = event {
            assert_eq!(ended, key);
            assert_eq!(reason, LogEndReason::Stopped);
            assert!(!saw_end, "duplicate end event");
            saw_end = true;
        }
    }
    assert!(saw_end, "end event emitted on stop");
}

#[tokio::test]
async fn stream_end_emits_single_event() {
    let mock = mock_engine(vec![chunk(LogStreamKind::Stdout, "x\npartial")], false);
    let engine: Arc<dyn Engine> = mock.clone();
    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    let key = stream_key(3);
    run_log_stream(
        engine,
        key.clone(),
        tx,
        Arc::new(AtomicBool::new(false)),
        10,
        Arc::new(ManualClock::new()),
    )
    .await;
    let mut end_count = 0;
    let mut lines = 0;
    while let Ok(event) = rx.try_recv() {
        match event {
            AppEvent::LogBatch(batch) => lines += batch.lines.len(),
            AppEvent::LogStreamEnded { .. } => end_count += 1,
            _ => {}
        }
    }
    assert_eq!(end_count, 1);
    assert_eq!(lines, 2, "complete line plus flushed partial");
}

#[tokio::test]
async fn no_events_after_stop() {
    let mock = mock_engine(vec![chunk(LogStreamKind::Stdout, "hi\n")], true);
    let engine: Arc<dyn Engine> = mock.clone();
    let mut manager = LogStreamManager::with_engine(engine);
    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    let clock = Arc::new(ManualClock::new());
    let key = stream_key(1);
    manager
        .apply(&[Effect::StartLogs(key.clone())], &tx, 10, clock.clone())
        .await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    manager
        .apply(&[Effect::StopLogs(key)], &tx, 10, clock)
        .await;
    manager.shutdown().await;
    // Drain everything currently queued, then prove silence.
    let mut ended = false;
    while let Ok(event) = rx.try_recv() {
        match event {
            AppEvent::LogStreamEnded { .. } => ended = true,
            AppEvent::LogBatch(_) => assert!(!ended, "batch arrived after end event"),
            _ => {}
        }
    }
    assert!(ended);
    let extra = tokio::time::timeout(Duration::from_millis(120), rx.recv()).await;
    assert!(extra.is_err(), "no events after stop, got {extra:?}");
}

#[test]
fn flood_keeps_line_count_and_bytes_under_caps() {
    let mut state = AppState::new(settings());
    let key = stream_key(1);
    viewing_logs(&mut state, key.clone());
    let id = container_id();
    for batch_no in 0..625 {
        // 625 batches x 16 lines = 10_000 lines through the reducer.
        let lines: Vec<LogLine> = (0..16)
            .map(|i| {
                line(
                    &id,
                    &format!("flood-line-{batch_no}-{i}-{}", "y".repeat(80)),
                )
            })
            .collect();
        update(
            &mut state,
            AppEvent::LogBatch(LogBatch {
                key: key.clone(),
                lines,
                dropped: if batch_no == 0 { 5 } else { 0 },
                decode_errors: if batch_no == 0 { 3 } else { 0 },
            }),
        );
    }
    assert_eq!(state.logs.len(), 500, "line cap binds");
    assert!(
        state.logs.bytes() <= 512 * 1024,
        "byte cap holds: {}",
        state.logs.bytes()
    );
    assert_eq!(state.logs.dropped(), 5, "producer drop accounting lands");
    assert_eq!(state.logs.decode_errors(), 3, "decode accounting lands");
}

#[tokio::test]
async fn rapid_switching_leaves_no_running_streams() {
    let mock = mock_engine(vec![chunk(LogStreamKind::Stdout, "tick\n")], true);
    let engine: Arc<dyn Engine> = mock.clone();
    let mut manager = LogStreamManager::with_engine(engine);
    let (tx, mut rx) = tokio::sync::mpsc::channel(512);
    let clock = Arc::new(ManualClock::new());
    let effects: Vec<Effect> = (1..=100u64)
        .map(|generation| Effect::StartLogs(stream_key(generation)))
        .collect();
    manager.apply(&effects, &tx, 10, clock.clone()).await;
    manager
        .apply(
            &[Effect::StopLogs(stream_key(100))],
            &tx,
            10,
            clock,
        )
        .await;
    manager.shutdown().await;
    assert!(manager.current_key().is_none(), "no stream left running");

    let mut ends: Vec<(u64, LogEndReason)> = Vec::new();
    while let Ok(event) = rx.try_recv() {
        if let AppEvent::LogStreamEnded { key, reason } = event {
            ends.push((key.generation, reason));
        }
    }
    assert_eq!(ends.len(), 100, "every started key ended exactly once: {ends:?}");
    for generation in 1..100u64 {
        assert!(
            ends.iter()
                .any(|(g, r)| *g == generation && *r == LogEndReason::Switched),
            "generation {generation} switched exactly once"
        );
    }
    assert!(
        ends.iter()
            .any(|(g, r)| *g == 100 && *r == LogEndReason::Stopped),
        "final key stopped"
    );
    let extra = tokio::time::timeout(Duration::from_millis(120), rx.recv()).await;
    assert!(extra.is_err(), "no straggler events after shutdown");
}

#[tokio::test]
async fn dropped_counter_increases_when_channel_is_full() {
    // Four chunks of 16 lines each, paced 120 ms apart into a 2-deep
    // channel: batches 1-2 fill it, batch 3 is dropped, batch 4 (sent
    // after the test drains batch 1) must carry dropped == 16.
    let mut chunks = Vec::new();
    for n in 0..4 {
        let mut text = String::new();
        for i in 0..16 {
            text.push_str(&format!("paced-{n}-{i}\n"));
        }
        chunks.push(chunk(LogStreamKind::Stdout, &text));
    }
    let mock = mock_engine(chunks, false);
    mock.set_log_delay(Duration::from_millis(120));
    let engine: Arc<dyn Engine> = mock.clone();
    let (tx, mut rx) = tokio::sync::mpsc::channel(2);
    let key = stream_key(1);
    let cancel = Arc::new(AtomicBool::new(false));
    let handle = tokio::spawn(run_log_stream(
        engine,
        key,
        tx,
        cancel.clone(),
        10,
        Arc::new(ManualClock::new()),
    ));
    tokio::time::sleep(Duration::from_millis(420)).await; // b1,b2 queued; b3 dropped
    let first = rx.recv().await.expect("batch 1");
    let AppEvent::LogBatch(first) = first else {
        panic!("expected batch, got {first:?}");
    };
    assert_eq!(first.dropped, 0);
    tokio::time::sleep(Duration::from_millis(200)).await; // b4 sent with the counter
    let mut batches = Vec::new();
    loop {
        match tokio::time::timeout(Duration::from_millis(400), rx.recv()).await {
            Ok(Some(AppEvent::LogBatch(batch))) => batches.push(batch),
            Ok(Some(_)) => break,
            _ => break,
        }
    }
    cancel.store(true, Ordering::Relaxed);
    let _ = handle.await;
    assert!(
        batches.iter().any(|b| b.dropped == 16),
        "a later batch carries the drop count: {:?}",
        batches.iter().map(|b| b.dropped).collect::<Vec<_>>()
    );
}
