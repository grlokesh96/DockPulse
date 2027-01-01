//! DockPulse library target. The binary in `main.rs` is a thin shell around this crate,
//! so tests and the demo can exercise the same reducer and renderer without a TTY.
#![forbid(unsafe_code)]

pub mod actions;
pub mod app;
pub mod check;
pub mod cli;
pub mod clock;
pub mod config;
pub mod collect;
pub mod demo;
pub mod diag;
pub mod engine;
pub mod logs;
pub mod error;
pub mod metrics;
pub mod record;
pub mod report;
pub mod replay;
pub mod sanitize;
pub mod terminal;
pub mod ui;
