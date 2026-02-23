//! Event emission abstraction.
//!
//! Decouples domain logic from any specific event transport (Tauri, etc.).
//! Domain code emits events via `EventEmitter`; the application layer
//! provides a concrete implementation.

use std::sync::Arc;

/// Sends named events with JSON payloads to the frontend.
pub trait EventEmit: Send + Sync {
    fn emit(&self, event: &str, payload: serde_json::Value);
}

/// Shared, cloneable event emitter.
pub type EventEmitter = Arc<dyn EventEmit>;

/// Blanket implementation: any matching closure is an `EventEmit`.
impl<F: Fn(&str, serde_json::Value) + Send + Sync> EventEmit for F {
    fn emit(&self, event: &str, payload: serde_json::Value) {
        self(event, payload);
    }
}

impl dyn EventEmit + '_ {
    /// Serialize `payload` and emit; logs an error if serialization fails.
    pub fn emit_serialized<T: serde::Serialize>(&self, event: &str, payload: &T) {
        match serde_json::to_value(payload) {
            Ok(v) => self.emit(event, v),
            Err(e) => log::error!("Failed to serialize payload for event {event}: {e}"),
        }
    }
}
