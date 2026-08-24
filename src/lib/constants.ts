// Mirrors MAX_LOG_LINES in src-tauri/src/domain/services/common.rs
export const MAX_LOG_LINES = 100;

export const MODE_STATUS_REFETCH_INTERVAL = 30_000;

// A Unit log read is one journalctl call inside the Machine over ssh, so the
// viewer polls rather than streams.
export const UNIT_LOGS_REFETCH_INTERVAL = 5_000;
