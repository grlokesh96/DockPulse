//! DockPulse library target. The binary in `main.rs` is a thin shell around this crate,
//! so tests and the demo can exercise the same reducer and renderer without a TTY.
#![forbid(unsafe_code)]

pub mod actions;
pub mod app;
pub mod check;
pub mod cli;
pub mod clock;
pub mod collect;
pub mod config;
pub mod demo;
pub mod diag;
pub mod engine;
pub mod error;
pub mod logs;
pub mod metrics;
pub mod record;
pub mod replay;
pub mod report;
pub mod sanitize;
pub mod terminal;
pub mod ui;
