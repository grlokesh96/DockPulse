//! Confirmation dialog content for guarded actions.
//!
//! The dialog always defaults to **Cancel** focused: confirming
//! takes a deliberate move (Tab/→/l/'y') plus Enter, so a stray
//! Enter can never execute an action. The lines shown are the exact
//! target snapshot from the planned request — name, full id, image,
//! current state, selected engine, and the literal API call that
//! will be sent. The renderer (`ui::overlays::actions`) only lays
//! these lines out; all wording lives here so tests pin it exactly.

use super::{ActionKind, ActionRequest};

/// Which dialog button is focused. `Cancel` is the default — always.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConfirmFocus {
    #[default]
    Cancel,
    Confirm,
}

impl ConfirmFocus {
    /// Toggles between the two buttons (Tab / arrow keys).
    pub const fn toggled(self) -> Self {
        match self {
            Self::Cancel => Self::Confirm,
            Self::Confirm => Self::Cancel,
        }
    }

    pub const fn is_confirm(self) -> bool {
        matches!(self, Self::Confirm)
    }
}

/// The verb line for the dialog title, e.g. "Restart container?".
pub fn title(kind: ActionKind) -> String {
    let verb = match kind {
        ActionKind::Start => "Start",
        ActionKind::Stop => "Stop",
        ActionKind::Restart => "Restart",
    };
    format!("{verb} container?")
}

/// The exact detail lines for the dialog body. Order is stable and
/// test-pinned: name, id, image, state, engine, API call.
pub fn dialog_lines(request: &ActionRequest, engine_label: &str) -> Vec<String> {
    vec![
        format!("name:   {}", request.name_or_id12()),
        format!("id:     {} ({})", request.id.0, short(&request.id)),
        format!("image:  {}", display_or_dash(&request.image)),
        format!("state:  {}", request.observed_state.label()),
        format!("engine: {}", engine_label),
        format!("call:   {}", request.kind.api_call(&request.id)),
    ]
}

/// Button captions, `[bracketed]` when focused. Cancel is listed
/// first to mirror the default focus.
pub fn buttons_line(focus: ConfirmFocus) -> String {
    let cancel = if focus.is_confirm() {
        " Cancel ".to_owned()
    } else {
        "[ Cancel ]".to_owned()
    };
    let confirm = if focus.is_confirm() {
        "[ Confirm ]".to_owned()
    } else {
        " Confirm ".to_owned()
    };
    format!("{cancel}   {confirm}")
}

fn display_or_dash(value: &str) -> &str {
    if value.trim().is_empty() { "-" } else { value }
}

fn short(id: &crate::app::state::ContainerId) -> String {
    crate::engine::short_id(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::state::{ContainerId, ContainerState};

    fn request() -> ActionRequest {
        ActionRequest {
            kind: ActionKind::Restart,
            id: ContainerId::new(
                "a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2",
            ),
            name: "db-cache".to_owned(),
            image: "postgres:15".to_owned(),
            observed_state: ContainerState::Running,
            expires_at_ms: 30_000,
        }
    }

    #[test]
    fn cancel_is_the_default_focus() {
        assert_eq!(ConfirmFocus::default(), ConfirmFocus::Cancel);
        assert!(!ConfirmFocus::default().is_confirm());
        assert_eq!(ConfirmFocus::Cancel.toggled(), ConfirmFocus::Confirm);
        assert_eq!(ConfirmFocus::Confirm.toggled(), ConfirmFocus::Cancel);
    }

    #[test]
    fn dialog_shows_exact_target_and_api_call() {
        let req = request();
        let lines = dialog_lines(&req, "podman unix:///run/podman/podman.sock");
        let joined = lines.join("\n");
        assert!(joined.contains("db-cache"), "{joined}");
        assert!(joined.contains(&*req.id.0), "{joined}");
        assert!(joined.contains("a1b2c3d4e5f6"), "{joined}");
        assert!(joined.contains("postgres:15"), "{joined}");
        assert!(joined.contains("running"), "{joined}");
        assert!(
            joined.contains("unix:///run/podman/podman.sock"),
            "{joined}"
        );
        assert!(
            joined.contains("POST /containers/a1b2c3d4e5f6/restart"),
            "{joined}"
        );
    }

    #[test]
    fn buttons_mark_cancel_focused_by_default() {
        let line = buttons_line(ConfirmFocus::Cancel);
        assert!(line.contains("[ Cancel ]"), "{line}");
        assert!(!line.contains("[ Confirm ]"), "{line}");
        let line = buttons_line(ConfirmFocus::Confirm);
        assert!(line.contains("[ Confirm ]"), "{line}");
    }

    #[test]
    fn api_call_is_exact_for_each_kind() {
        let id = ContainerId::new("a1b2c3d4e5f6a1b2c3d4e5f6");
        assert_eq!(
            ActionKind::Start.api_call(&id),
            "POST /containers/a1b2c3d4e5f6/start"
        );
        assert_eq!(
            ActionKind::Stop.api_call(&id),
            "POST /containers/a1b2c3d4e5f6/stop"
        );
        assert_eq!(
            ActionKind::Restart.api_call(&id),
            "POST /containers/a1b2c3d4e5f6/restart"
        );
    }
}
