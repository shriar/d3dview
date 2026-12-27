//! Cancellation + progress plumbing shared by the reader and derived-metric code.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

use crate::types::D3dError;

#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProgressEvent {
    pub stage: String,
    pub fraction: f32,
}

pub type ProgressCallback = Arc<dyn Fn(ProgressEvent) + Send + Sync>;

/// Options for `read_ugrid`: optional cancellation token + progress callback (≥10 Hz friendly).
#[derive(Clone, Default)]
pub struct ReadOptions {
    pub cancel: Option<CancelToken>,
    pub progress: Option<ProgressCallback>,
}

impl ReadOptions {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn with_cancel(mut self, token: CancelToken) -> Self {
        self.cancel = Some(token);
        self
    }
    pub fn with_progress<F>(mut self, f: F) -> Self
    where
        F: Fn(ProgressEvent) + Send + Sync + 'static,
    {
        self.progress = Some(Arc::new(f));
        self
    }
    pub fn emit(&self, stage: &str, fraction: f32) {
        if let Some(cb) = &self.progress {
            cb(ProgressEvent {
                stage: stage.to_string(),
                fraction: fraction.clamp(0.0, 1.0),
            });
        }
    }
    pub fn cancelled(&self) -> bool {
        self.cancel.as_ref().is_some_and(|c| c.is_cancelled())
    }
    pub fn check_cancel(&self) -> Result<(), D3dError> {
        if self.cancelled() {
            Err(D3dError::Timeout("operation cancelled".into()))
        } else {
            Ok(())
        }
    }
    /// Checks cancellation every `stride` iterations while looping over `i`.
    pub fn check_periodic(&self, i: usize, stride: usize) -> Result<(), D3dError> {
        if i.is_multiple_of(stride) {
            self.check_cancel()?;
        }
        Ok(())
    }
}
