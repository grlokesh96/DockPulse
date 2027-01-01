//! Incident recording: bounded, offline, append-only JSON Lines
//! (ADR-0009, INCIDENT-REPLAY §2–§3). Submodules: `limits` (bounds +
//! path validation), `schema` (the frozen `/1` types), `writer`
//! (producer queue + blocking writer task).

pub mod limits;
pub mod schema;
pub mod writer;

use std::{
    fs::{File, OpenOptions},
    path::Path,
};

pub use schema::{
    ContainerStatBody, DroppedBody, EndBody, FindingBody, HeaderBody, HeaderHost,
    HeaderOptions, HostMetricBody, InventoryBody, InventoryContainer, LifecycleBody, LogBody,
    ParseError, RecordEnvelope, RecordEvent,
};
pub use writer::{
    EventSink, FileSink, FinaliseReason, RecordStart, RecordStats, Recorder, StdoutSink,
};

/// Failure to open a recording output. [`OpenError::message`] is safe to
/// print: it contains the user-supplied path and a generic reason, never
/// file contents or environment values.
#[derive(Debug)]
pub enum OpenError {
    ForbiddenPath,
    ParentMissing,
    AlreadyExists,
    Io(std::io::Error),
}

impl OpenError {
    pub fn message(&self, path: &Path) -> String {
        let shown = path.display();
        match self {
            Self::ForbiddenPath => {
                format!("refusing to record to {shown}: system paths (/proc, /sys, /dev) are not writable targets")
            }
            Self::ParentMissing => {
                format!("cannot record to {shown}: parent directory does not exist")
            }
            Self::AlreadyExists => {
                format!("refusing to overwrite {shown}: pass --force to replace it")
            }
            Self::Io(e) => format!("cannot open {shown} for recording: {e}"),
        }
    }
}

/// Validates (without creating) a recording target: forbidden system
/// paths and a missing parent directory are rejected here; existence is
/// checked at open time so `--force` semantics stay race-free.
pub fn validate_output_path(path: &Path) -> Result<(), OpenError> {
    if limits::is_forbidden_path(path) {
        return Err(OpenError::ForbiddenPath);
    }
    if !limits::parent_exists(path) {
        return Err(OpenError::ParentMissing);
    }
    Ok(())
}

/// Opens the recording file with owner-only (`0600`) permissions on Unix.
/// Without `force` the file must not exist (`create_new`); with `force`
/// an existing file is truncated and its permissions tightened to `0600`.
pub fn open_output(path: &Path, force: bool) -> Result<File, OpenError> {
    validate_output_path(path)?;
    let mut options = OpenOptions::new();
    options.write(true).create(true);
    if force {
        options.truncate(true);
    } else {
        options.create_new(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(path) {
        Ok(file) => {
            #[cfg(unix)]
            if force {
                use std::os::unix::fs::PermissionsExt;
                let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
            }
            Ok(file)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(OpenError::AlreadyExists)
        }
        Err(e) => Err(OpenError::Io(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn tempdir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "dockpulse-record-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn refuses_overwrite_without_force() {
        let dir = tempdir("overwrite");
        let path = dir.join("rec.jsonl");
        let _ = open_output(&path, false).unwrap();
        assert!(matches!(
            open_output(&path, false),
            Err(OpenError::AlreadyExists)
        ));
        assert!(open_output(&path, true).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn new_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempdir("mode");
        let path = dir.join("rec.jsonl");
        let _ = open_output(&path, false).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_parent_is_rejected() {
        let path = PathBuf::from("/nonexistent-dockpulse-dir/rec.jsonl");
        assert!(matches!(
            validate_output_path(&path),
            Err(OpenError::ParentMissing)
        ));
    }
}
