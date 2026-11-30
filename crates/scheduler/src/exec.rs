use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use crate::store::Store;

/// Job status strings persisted in the `job_statuses` table.
pub const PENDING: &str = "pending";
pub const RUNNING: &str = "running";

/// A status is terminal once the command is no longer pending or running.
pub fn is_terminal(status: &str) -> bool {
    status != PENDING && status != RUNNING
}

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

/// Follow a job's output like `tail -f`, writing newly appended bytes to `out`
/// until the job reaches a terminal status. Bytes are forwarded verbatim, so a
/// job's carriage-return progress UI renders in place on the client's terminal.
pub fn stream_output(
    store: &Store,
    storage_dir: &Path,
    id: &str,
    stream: Stream,
    out: &mut dyn Write,
) -> std::io::Result<()> {
    let path = output_path(storage_dir, id, stream);
    let mut pos: u64 = 0;
    let mut buf = [0u8; 4096];

    loop {
        // Drain whatever has been appended since we last read.
        let mut progressed = false;
        if let Ok(mut f) = File::open(&path) {
            f.seek(SeekFrom::Start(pos))?;
            loop {
                let n = f.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                out.write_all(&buf[..n])?;
                pos += n as u64;
                progressed = true;
            }
            if progressed {
                out.flush()?;
            }
        }

        // Stop once the job has finished. The command's output is written
        // synchronously before the terminal status is set, so by the time we
        // observe a terminal status everything is already on disk -- but we
        // loop one more time above on the next detection to be safe.
        let done = match store.get_job(id) {
            Ok(Some(job)) => is_terminal(&job.status),
            _ => true,
        };
        if done {
            // Final drain to catch anything written between the last read and
            // the status flip.
            if let Ok(mut f) = File::open(&path) {
                f.seek(SeekFrom::Start(pos))?;
                loop {
                    let n = f.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    out.write_all(&buf[..n])?;
                }
                out.flush()?;
            }
            return Ok(());
        }

        if !progressed {
            thread::sleep(Duration::from_millis(150));
        }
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

/// Run the command with stdout and stderr each attached to their own
/// pseudo-terminal, copying each pty's output into the matching job file.
/// Running under a tty makes interactive tools emit their live single-line
/// output, which we capture verbatim so clients can follow it. The two streams
/// use separate ptys so their bytes stay in separate files.
fn run(storage_dir: &Path, id: &str, command: &str) -> std::io::Result<std::process::ExitStatus> {
    let stdout_file = File::create(output_path(storage_dir, id, Stream::Stdout))?;
    let stderr_file = File::create(output_path(storage_dir, id, Stream::Stderr))?;

    let pty_out = Pty::open()?;
    let pty_err = Pty::open()?;

    // The child's stdout/stderr are the pty slaves. Stdio takes ownership of the
    // fd and closes the parent's copy after spawn; we dup so our Pty keeps its own.
    let child_stdout = pty_out.slave_stdio()?;
    let child_stderr = pty_err.slave_stdio()?;

    let mut cmd = Command::new("bash");
    cmd.arg("-c")
        .arg(command)
        .stdin(Stdio::null())
        .stdout(child_stdout)
        .stderr(child_stderr);

    // Start a new session so the ptys are terminals for the child; some tools
    // check this before enabling their interactive output.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }

    let mut child = cmd.spawn()?;

    // Close our copies of the slaves so the parent holds only the masters.
    pty_out.close_slave();
    pty_err.close_slave();

    // Copy each pty's output -> its file. The masters are made non-blocking and
    // driven with poll(): a closed slave does not always surface as a clean
    // EOF/EIO on the master, so instead of relying on that we treat child exit
    // (observed via try_wait) as the authoritative end, draining buffered output
    // from both masters first.
    let mut pumps = [
        Pump::new(pty_out.into_master_file(), stdout_file)?,
        Pump::new(pty_err.into_master_file(), stderr_file)?,
    ];
    let mut buf = [0u8; 4096];

    loop {
        // Block up to 100ms for readable data on either master (or until interrupted).
        let mut pfds = [
            libc::pollfd {
                fd: pumps[0].master.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: pumps[1].master.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let pr = unsafe { libc::poll(pfds.as_mut_ptr(), pfds.len() as libc::nfds_t, 100) };
        if pr < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }

        for pump in &mut pumps {
            pump.drain(&mut buf)?;
        }

        if let Some(status) = child.try_wait()? {
            // Child has exited; flush whatever remains in the pty buffers.
            for pump in &mut pumps {
                pump.drain(&mut buf)?;
            }
            return Ok(status);
        }
    }
}

/// Pairs a (non-blocking) pty master with the file its output is copied into.
struct Pump {
    master: File,
    out: File,
}

impl Pump {
    fn new(master: File, out: File) -> std::io::Result<Self> {
        set_nonblocking(master.as_raw_fd())?;
        Ok(Pump { master, out })
    }

    fn drain(&mut self, buf: &mut [u8]) -> std::io::Result<()> {
        drain_master(&mut self.master, &mut self.out, buf)
    }
}

/// Read all currently-available bytes from the (non-blocking) master into the
/// stdout file, returning once reading would block or the slave is gone.
fn drain_master(master: &mut File, out: &mut File, buf: &mut [u8]) -> std::io::Result<()> {
    loop {
        match master.read(buf) {
            Ok(0) => return Ok(()),
            Ok(n) => {
                out.write_all(&buf[..n])?;
                out.flush()?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            // Slave fully closed: nothing more to read.
            Err(e) if e.raw_os_error() == Some(libc::EIO) => return Ok(()),
            Err(e) => return Err(e),
        }
    }
}

/// A pseudo-terminal pair (master/slave) allocated with `openpty`.
struct Pty {
    master: RawFd,
    slave: RawFd,
}

impl Pty {
    fn open() -> std::io::Result<Self> {
        let mut master: RawFd = -1;
        let mut slave: RawFd = -1;
        // A generous window size avoids line wrapping in tools that format to
        // the terminal width.
        let winsize = libc::winsize {
            ws_row: 50,
            ws_col: 200,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let rc = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null(),
                &winsize,
            )
        };
        if rc != 0 {
            return Err(std::io::Error::last_os_error());
        }
        // Mark both ends close-on-exec so children don't inherit stray copies.
        // The child receives the slave only via an explicit dup wired to fd 1
        // (dup clears CLOEXEC); if the original master/slave leaked into the
        // child, the slave would never fully close and reads on the master
        // would block forever after the command exits.
        set_cloexec(master)?;
        set_cloexec(slave)?;
        Ok(Pty { master, slave })
    }

    /// A `Stdio` for the child's stdout, as a dup of the slave fd.
    fn slave_stdio(&self) -> std::io::Result<Stdio> {
        let dup = unsafe { libc::dup(self.slave) };
        if dup == -1 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(unsafe { Stdio::from_raw_fd(dup) })
    }

    fn close_slave(&self) {
        unsafe {
            libc::close(self.slave);
        }
    }

    fn into_master_file(self) -> File {
        let fd = self.master;
        std::mem::forget(self);
        unsafe { File::from_raw_fd(fd) }
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        unsafe {
            libc::close(self.master);
            libc::close(self.slave);
        }
    }
}

/// Set the close-on-exec flag on a file descriptor.
fn set_cloexec(fd: RawFd) -> std::io::Result<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags == -1 {
        return Err(std::io::Error::last_os_error());
    }
    if unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Put a file descriptor into non-blocking mode.
fn set_nonblocking(fd: RawFd) -> std::io::Result<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags == -1 {
        return Err(std::io::Error::last_os_error());
    }
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}
