//! Log view filtering: case-insensitive substring search plus stdout/stderr
//! selection. Filtering is a pure view over the ring — it never mutates or
//! copies stored lines; the reducer precomputes matching indices whenever
//! the store or filter changes, so rendering never re-filters per frame.

use super::{LogLine, LogStreamKind};

/// The active log-view filter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogFilter {
    /// Lowercased query; empty matches everything.
    query_lower: String,
    pub show_stdout: bool,
    pub show_stderr: bool,
}

impl Default for LogFilter {
    fn default() -> Self {
        Self {
            query_lower: String::new(),
            show_stdout: true,
            show_stderr: true,
        }
    }
}

impl LogFilter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn query(&self) -> &str {
        &self.query_lower
    }

    pub fn has_query(&self) -> bool {
        !self.query_lower.is_empty()
    }

    /// Sets the query (stored lowercased for case-insensitive matching).
    pub fn set_query(&mut self, query: &str) {
        self.query_lower = query.to_lowercase();
    }

    pub fn clear_query(&mut self) {
        self.query_lower.clear();
    }

    /// True when `line` passes the stream selection and the substring query.
    pub fn matches(&self, line: &LogLine) -> bool {
        match line.stream {
            LogStreamKind::Stdout if !self.show_stdout => return false,
            LogStreamKind::Stderr if !self.show_stderr => return false,
            _ => {}
        }
        if self.query_lower.is_empty() {
            return true;
        }
        line.text.to_lowercase().contains(&self.query_lower)
    }

    /// True when the line's text contains the query (search navigation).
    pub fn text_matches(&self, line: &LogLine) -> bool {
        !self.query_lower.is_empty()
            && line.text.to_lowercase().contains(&self.query_lower)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{app::state::ContainerId, clock::TickMs};
    use std::sync::Arc;

    fn line(text: &str, stream: LogStreamKind) -> LogLine {
        LogLine {
            at: TickMs::default(),
            source_ts: None,
            container: ContainerId::new("aabbccdd"),
            stream,
            text: Arc::from(text),
            truncated: false,
        }
    }

    #[test]
    fn filter_is_case_insensitive_substring() {
        let mut filter = LogFilter::new();
        filter.set_query("ERR");
        assert!(filter.matches(&line("an error occurred", LogStreamKind::Stdout)));
        assert!(filter.matches(&line("ERRORS galore", LogStreamKind::Stderr)));
        assert!(!filter.matches(&line("all good", LogStreamKind::Stdout)));
    }

    #[test]
    fn empty_query_returns_all() {
        let filter = LogFilter::new();
        assert!(filter.matches(&line("anything", LogStreamKind::Stdout)));
        assert!(filter.matches(&line("", LogStreamKind::Stderr)));
    }

    #[test]
    fn stream_selection_hides_stdout_or_stderr() {
        let mut filter = LogFilter::new();
        filter.show_stdout = false;
        assert!(!filter.matches(&line("out", LogStreamKind::Stdout)));
        assert!(filter.matches(&line("err", LogStreamKind::Stderr)));
        filter.show_stdout = true;
        filter.show_stderr = false;
        assert!(filter.matches(&line("out", LogStreamKind::Stdout)));
        assert!(!filter.matches(&line("err", LogStreamKind::Stderr)));
    }
}
