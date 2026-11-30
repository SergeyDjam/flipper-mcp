use crate::error::{FlipperError, Result};
use std::sync::atomic::{AtomicU32, Ordering};

pub struct RpcSession {
    next_id: AtomicU32,
}

impl RpcSession {
    pub fn new() -> Self {
        Self {
            next_id: AtomicU32::new(1),
        }
    }

    pub fn next_command_id(&self) -> u32 {
        self.next_id.fetch_add(1, Ordering::SeqCst)
    }

    pub fn reset(&self) {
        self.next_id.store(1, Ordering::SeqCst);
    }

    pub fn validate_response(&self, expected_id: u32, actual_id: u32) -> Result<()> {
        if expected_id != actual_id {
            return Err(FlipperError::Rpc(format!(
                "command_id mismatch: expected {expected_id}, got {actual_id}"
            )));
        }
        Ok(())
    }
}

impl Default for RpcSession {
    fn default() -> Self {
        Self::new()
    }
}
