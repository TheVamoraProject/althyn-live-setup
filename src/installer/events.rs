//! Progress protocol between the root helper and the UI: one JSON object per
//! line on the helper's stdout.

use serde::Serialize;
use std::io::Write;
use std::sync::Mutex;

#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// A job started. `percent` is overall progress (0..100).
    Step { index: usize, total: usize, name: String, percent: f32 },
    /// Overall progress moved inside the current job.
    Progress { percent: f32 },
    /// One line of log output (command, command output, note).
    Log { line: String },
    /// The queue stopped on an error.
    Error { message: String },
    /// Something is not right but the install goes on (shown on the final page).
    Warn { message: String },
    /// Sent right after `Error`: what state the machine is in and what to do next.
    Failure { stage: String, disk_modified: bool, hint: String },
    /// Everything finished.
    Done { reboot_recommended: bool },
}

/// Writes events to a sink (stdout for the helper) and mirrors log lines to a
/// log file.
pub struct Emitter {
    sink: Mutex<Box<dyn Write + Send>>,
    log: Mutex<Option<std::fs::File>>,
}

impl Emitter {
    pub fn new(sink: Box<dyn Write + Send>) -> Self {
        Emitter { sink: Mutex::new(sink), log: Mutex::new(None) }
    }

    pub fn stdout() -> Self {
        Self::new(Box::new(std::io::stdout()))
    }

    /// Mirror every log/step/error line into `path` (best effort).
    pub fn set_log_file(&self, path: &str) {
        if let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            *self.log.lock().unwrap() = Some(f);
        }
    }

    pub fn emit(&self, e: &Event) {
        if let Ok(line) = serde_json::to_string(e) {
            let mut s = self.sink.lock().unwrap();
            let _ = writeln!(s, "{line}");
            let _ = s.flush();
        }
        let text = match e {
            Event::Step { index, total, name, .. } => Some(format!("== [{}/{}] {}", index, total, name)),
            Event::Log { line } => Some(line.clone()),
            Event::Error { message } => Some(format!("ERROR: {message}")),
            Event::Warn { message } => Some(format!("WARNING: {message}")),
            Event::Failure { stage, disk_modified, hint } => Some(format!("FAILED at '{stage}' (disk modified: {disk_modified}). {hint}")),
            _ => None,
        };
        if let Some(t) = text {
            if let Some(f) = self.log.lock().unwrap().as_mut() {
                let _ = writeln!(f, "{t}");
            }
        }
    }

    pub fn log(&self, line: impl Into<String>) {
        self.emit(&Event::Log { line: line.into() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_serialize_as_tagged_json() {
        let s = serde_json::to_string(&Event::Progress { percent: 12.5 }).unwrap();
        assert_eq!(s, r#"{"event":"progress","percent":12.5}"#);
        let s = serde_json::to_string(&Event::Done { reboot_recommended: true }).unwrap();
        assert_eq!(s, r#"{"event":"done","reboot_recommended":true}"#);
    }
}
