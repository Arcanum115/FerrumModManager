//! Thread-safe progress, cancel flag and log shared between a worker thread and the UI.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

#[derive(Debug)]
pub struct Progress {
    pub total: AtomicU64,
    pub done: AtomicU64,
    pub cancel: AtomicBool,
    stage: Mutex<String>,
    log: Mutex<Vec<String>>,
    stage_started: Mutex<Instant>,
}

impl Default for Progress {
    fn default() -> Self {
        Self {
            total: AtomicU64::new(0),
            done: AtomicU64::new(0),
            cancel: AtomicBool::new(false),
            stage: Mutex::new(String::new()),
            log: Mutex::new(Vec::new()),
            stage_started: Mutex::new(Instant::now()),
        }
    }
}

impl Progress {
    pub fn new() -> Self {
        Self::default()
    }

    /// Start a new stage with a known total of bytes (or items).
    pub fn begin(&self, stage: impl Into<String>, total: u64) {
        *self.stage.lock().unwrap() = stage.into();
        self.total.store(total, Ordering::Relaxed);
        self.done.store(0, Ordering::Relaxed);
        *self.stage_started.lock().unwrap() = Instant::now();
    }

    pub fn add(&self, n: u64) {
        self.done.fetch_add(n, Ordering::Relaxed);
    }

    pub fn stage(&self) -> String {
        self.stage.lock().unwrap().clone()
    }

    pub fn fraction(&self) -> f32 {
        let t = self.total.load(Ordering::Relaxed);
        if t == 0 { 0.0 } else { (self.done.load(Ordering::Relaxed) as f64 / t as f64).min(1.0) as f32 }
    }

    /// Bytes per second for the current stage.
    pub fn rate(&self) -> f64 {
        let secs = self.stage_started.lock().unwrap().elapsed().as_secs_f64();
        if secs <= 0.0 { 0.0 } else { self.done.load(Ordering::Relaxed) as f64 / secs }
    }

    pub fn log(&self, line: impl Into<String>) {
        self.log.lock().unwrap().push(line.into());
    }

    /// Take the log lines written since the last call.
    pub fn drain_log(&self) -> Vec<String> {
        std::mem::take(&mut *self.log.lock().unwrap())
    }

    pub fn request_cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}
