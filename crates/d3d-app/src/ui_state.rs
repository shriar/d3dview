//! Transient UI state: non-blocking toast stack, modal error dialog with diagnostics,
//! in-app log ring buffer (never auto-pops Log panel), and canvas-only restore snapshot.

use std::collections::VecDeque;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const MAX_LOG_ENTRIES: usize = 500;
pub const MAX_VISIBLE_TOASTS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

impl LogLevel {
    pub fn label(self) -> &'static str {
        match self {
            LogLevel::Info => "INFO",
            LogLevel::Warn => "WARN",
            LogLevel::Error => "ERROR",
        }
    }
}

#[derive(Debug, Clone)]
pub struct LogEntry {
    pub level: LogLevel,
    pub timestamp: String,
    pub message: String,
}

pub struct AppLog {
    entries: VecDeque<LogEntry>,
    pub filter_info: bool,
    pub filter_warn: bool,
    pub filter_error: bool,
}

impl Default for AppLog {
    fn default() -> Self {
        Self {
            entries: VecDeque::with_capacity(64),
            filter_info: true,
            filter_warn: true,
            filter_error: true,
        }
    }
}

fn short_time() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let h = (secs / 3600) % 24;
    let m = (secs / 60) % 60;
    let s = secs % 60;
    format!("{h:02}:{m:02}:{s:02}Z")
}

impl AppLog {
    pub fn push(&mut self, level: LogLevel, message: impl Into<String>) {
        if self.entries.len() >= MAX_LOG_ENTRIES {
            self.entries.pop_front();
        }
        self.entries.push_back(LogEntry {
            level,
            timestamp: short_time(),
            message: message.into(),
        });
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn visible_entries(&self) -> impl Iterator<Item = &LogEntry> {
        self.entries.iter().filter(|e| match e.level {
            LogLevel::Info => self.filter_info,
            LogLevel::Warn => self.filter_warn,
            LogLevel::Error => self.filter_error,
        })
    }

    pub fn as_text(&self) -> String {
        self.entries
            .iter()
            .map(|e| format!("{} [{}] {}", e.timestamp, e.level.label(), e.message))
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn count(&self) -> usize {
        self.entries.len()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastAction {
    ViewLog,
}

#[derive(Debug, Clone)]
pub struct Toast {
    pub id: u64,
    pub level: LogLevel,
    pub message: String,
    pub action: Option<ToastAction>,
    pub created_at: Instant,
    pub ttl: Option<Duration>, // None = sticky (errors)
}

#[derive(Default)]
pub struct ToastQueue {
    next_id: u64,
    pub items: Vec<Toast>,
}

impl ToastQueue {
    pub fn push(
        &mut self,
        level: LogLevel,
        message: impl Into<String>,
        action: Option<ToastAction>,
    ) {
        let ttl = match level {
            LogLevel::Info => Some(Duration::from_secs(4)),
            LogLevel::Warn => Some(Duration::from_secs(7)),
            LogLevel::Error => None, // sticky per UX spec §8
        };
        let id = self.next_id;
        self.next_id += 1;
        self.items.push(Toast {
            id,
            level,
            message: message.into(),
            action,
            created_at: Instant::now(),
            ttl,
        });
        while self.items.len() > 10 {
            self.items.remove(0);
        }
    }

    pub fn dismiss(&mut self, id: u64) {
        self.items.retain(|t| t.id != id);
    }

    /// Expires finished toasts (skips hovered ones). Returns the shortest remaining wait
    /// so the app can schedule exactly one wake-up instead of busy-repainting.
    pub fn tick(&mut self, hovered_id: Option<u64>) -> Option<Duration> {
        let now = Instant::now();
        let mut next_wake: Option<Duration> = None;
        self.items.retain(|t| {
            let Some(ttl) = t.ttl else {
                return true;
            };
            if hovered_id == Some(t.id) {
                return true;
            }
            let elapsed = now.saturating_duration_since(t.created_at);
            if elapsed >= ttl {
                false
            } else {
                let rem = ttl - elapsed;
                next_wake = Some(next_wake.map_or(rem, |w| w.min(rem)));
                true
            }
        });
        next_wake
    }
}

#[derive(Debug, Clone)]
pub struct ErrorDialog {
    pub title: String,
    pub message: String,
    pub hint: String,
    pub diagnostics: String,
}

#[derive(Debug, Clone, Copy)]
pub struct SavedPanels {
    pub show_left: bool,
    pub show_right: bool,
    pub show_log: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_toasts_are_sticky_and_info_expires() {
        let mut q = ToastQueue::default();
        q.push(LogLevel::Error, "boom", Some(ToastAction::ViewLog));
        q.push(LogLevel::Info, "saved", None);
        assert_eq!(q.items.len(), 2);
        // Simulate expired info toast
        q.items[1].created_at = Instant::now() - Duration::from_secs(10);
        let wake = q.tick(None);
        assert!(wake.is_none());
        assert_eq!(q.items.len(), 1);
        assert_eq!(q.items[0].level, LogLevel::Error);
    }

    #[test]
    fn app_log_caps_at_max_entries() {
        let mut log = AppLog::default();
        for i in 0..(MAX_LOG_ENTRIES + 25) {
            log.push(LogLevel::Info, format!("msg {i}"));
        }
        assert_eq!(log.count(), MAX_LOG_ENTRIES);
    }
}
