//! Inventory fetch: one `list_containers` plus targeted `inspect_container`
//! calls for containers that are new, changed state, were flagged by an
//! event, or failed inspection last cycle. Inspect detail overlays the list
//! record (list stays authoritative for status text and ports); a failed
//! inspect never blanks a container — the list record is kept and the id is
//! returned for a retry next cycle.

use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use futures_util::future::join_all;

use crate::{
    app::state::{ContainerId, Health},
    engine::{ContainerInfo, Engine, EngineError},
};

/// Defensive ceiling on one inventory. list is already materialised by the
/// adapter; this keeps a pathological engine from growing collector state
/// without bound. Far above any realistic single-host count.
pub const MAX_INVENTORY: usize = 1_024;

/// Concurrent inspect ceiling (same bound as the stats sweep).
pub const MAX_INSPECT_IN_FLIGHT: usize = 8;

pub struct InventoryOutcome {
    /// Merged records, in list order.
    pub containers: Vec<ContainerInfo>,
    /// Ids whose inspect failed with a retryable error.
    pub retry_inspect: HashSet<ContainerId>,
}

/// Fetches and merges the full inventory. `Err` only for list-level failures;
/// per-container inspect failures degrade to the list record.
pub async fn fetch_inventory(
    engine: &dyn Engine,
    known: &HashMap<ContainerId, ContainerInfo>,
    inspect_needed: &HashSet<ContainerId>,
    timeout: Duration,
) -> Result<InventoryOutcome, EngineError> {
    let mut listed = match tokio::time::timeout(timeout, engine.list_containers()).await {
        Ok(result) => result?,
        Err(_) => return Err(EngineError::Timeout),
    };
    listed.truncate(MAX_INVENTORY);

    let candidates: Vec<usize> = listed
        .iter()
        .enumerate()
        .filter(|(_, info)| needs_inspect(info, known, inspect_needed))
        .map(|(index, _)| index)
        .collect();

    let mut retry_inspect = HashSet::new();
    let mut gone: HashSet<ContainerId> = HashSet::new();
    let mut inspected: HashMap<ContainerId, ContainerInfo> = HashMap::new();

    for chunk in candidates.chunks(MAX_INSPECT_IN_FLIGHT) {
        let futures = chunk.iter().map(|&index| {
            let id = listed[index].id.clone();
            async move {
                let result =
                    tokio::time::timeout(timeout, engine.inspect_container(&id)).await;
                (index, id, result)
            }
        });
        for (index, id, result) in join_all(futures).await {
            let _ = index;
            match result {
                Ok(Ok(info)) => {
                    inspected.insert(id, info);
                }
                Ok(Err(EngineError::NotFound(_))) => {
                    // Vanished between list and inspect; drop the stale record.
                    gone.insert(id);
                }
                Ok(Err(_)) | Err(_) => {
                    retry_inspect.insert(id);
                }
            }
        }
    }

    let mut containers = Vec::with_capacity(listed.len());
    for info in listed {
        if gone.contains(&info.id) {
            continue;
        }
        match inspected.get(&info.id) {
            Some(detail) => containers.push(merge(info, detail.clone())),
            None => containers.push(info),
        }
    }

    Ok(InventoryOutcome {
        containers,
        retry_inspect,
    })
}

fn needs_inspect(
    info: &ContainerInfo,
    known: &HashMap<ContainerId, ContainerInfo>,
    inspect_needed: &HashSet<ContainerId>,
) -> bool {
    if inspect_needed.contains(&info.id) {
        return true;
    }
    match known.get(&info.id) {
        None => true,
        Some(previous) => previous.state != info.state,
    }
}

/// Overlays inspect detail on the list record. List wins for `status`,
/// `ports`, and name/image when present (its summary text is fresher);
/// inspect wins for lifecycle fields. Health: an inspect `Unavailable`
/// never erases a list hint; any real inspect value is authoritative.
pub fn merge(mut list: ContainerInfo, detail: ContainerInfo) -> ContainerInfo {
    list.state = detail.state;
    if detail.health != Health::Unavailable {
        list.health = detail.health;
    }
    if detail.created_at_ms.is_some() {
        list.created_at_ms = detail.created_at_ms;
    }
    list.started_at_ms = detail.started_at_ms;
    list.finished_at_ms = detail.finished_at_ms;
    list.restart_count = detail.restart_count;
    list.exit_code = detail.exit_code;
    list.oom_killed = detail.oom_killed;
    list.mem_limit = detail.mem_limit;
    if list.name.is_empty() {
        list.name = detail.name;
    }
    if list.image.is_empty() {
        list.image = detail.image;
    }
    if list.compose_project.is_none() {
        list.compose_project = detail.compose_project;
    }
    list
}
