use std::process::Command;
use std::thread;

use crate::store::Store;

/// Job status strings persisted in the `job_statuses` table.
pub const PENDING: &str = "pending";
pub const RUNNING: &str = "running";

/// Spawn a background thread that runs the job's bash command and
/// updates its status in the store across the lifecycle.
pub fn spawn(store: Store, id: String, command: String) {
    thread::spawn(move || {
        if let Err(e) = store.set_status(&id, RUNNING) {
            eprintln!("picosched: failed to set running status for {id}: {e}");
            return;
        }

        let result = Command::new("bash").arg("-c").arg(&command).status();

        let status = match result {
            Ok(exit) if exit.success() => "completed".to_string(),
            Ok(exit) => match exit.code() {
                Some(code) => format!("failed (exit {code})"),
                None => "failed (signal)".to_string(),
            },
            Err(e) => format!("failed (spawn error: {e})"),
        };

        if let Err(e) = store.set_status(&id, &status) {
            eprintln!("picosched: failed to set final status for {id}: {e}");
        }
    });
}
