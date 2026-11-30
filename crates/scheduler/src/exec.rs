use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;

use crate::store::Store;

/// Job status strings persisted in the `job_statuses` table.
pub const PENDING: &str = "pending";
pub const RUNNING: &str = "running";

/// Which output stream of a job to read.
#[derive(Clone, Copy)]
pub enum Stream {
    Stdout,
    Stderr,
}

impl Stream {
    fn extension(self) -> &'static str {
        match self {
            Stream::Stdout => "stdout",
            Stream::Stderr => "stderr",
        }
    }
}

fn output_path(storage_dir: &Path, id: &str, stream: Stream) -> PathBuf {
    storage_dir.join(format!("{id}.{}", stream.extension()))
}

/// Read a job's captured output from its file. A missing file (job accepted
/// but nothing written yet) is treated as empty output.
pub fn read_output(storage_dir: &Path, id: &str, stream: Stream) -> std::io::Result<Vec<u8>> {
    match std::fs::read(output_path(storage_dir, id, stream)) {
        Ok(bytes) => Ok(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

/// Spawn a background thread that runs the job's bash command with its
/// stdout/stderr redirected to files, updating status across the lifecycle.
pub fn spawn(store: Store, storage_dir: PathBuf, id: String, command: String) {
    thread::spawn(move || {
        if let Err(e) = store.set_status(&id, RUNNING) {
            eprintln!("picosched: failed to set running status for {id}: {e}");
            return;
        }

        let status = match run(&storage_dir, &id, &command) {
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

/// Open the output files and run the command with its fds redirected into them.
fn run(storage_dir: &Path, id: &str, command: &str) -> std::io::Result<std::process::ExitStatus> {
    let stdout = File::create(output_path(storage_dir, id, Stream::Stdout))?;
    let stderr = File::create(output_path(storage_dir, id, Stream::Stderr))?;

    Command::new("bash")
        .arg("-c")
        .arg(command)
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr))
        .status()
}
