# Design

This document records the important design decisions behind picosched and the
reasoning behind them. For usage and examples, see the [README](README.md).

## Minimal dependencies

picosched aims to stay "pico". The whole project pulls in only four third-party
crates — `httparse`, `redb`, `uuid`, and `libc` — plus two local crates. There is
no web framework, no serde, no async runtime, and no pty wrapper crate. The
`json` crate has zero dependencies.

## Workspace split into three crates

The code is a Cargo workspace with three members, each with a single
responsibility:

- **`crates/json`** (`picosched-json`) — hand-rolled JSON parse/serialize.
- **`crates/http`** (`picosched-http`) — minimal synchronous HTTP/1.1 server over
  a Unix socket.
- **`crates/scheduler`** (`picosched`, the binary) — routing, job execution, and
  persistence, composing the two library crates.

The reusable transport/encoding layers (`http`, `json`) know nothing about jobs
and stay decoupled from the application logic.

## Hand-rolled JSON (no serde)

The API surface is tiny: requests carry only `{"command": "..."}` and responses
are flat objects of string fields. A full serde + derive stack would be overkill,
so `crates/json` implements a deliberately minimal layer that only supports flat
objects with string values. This keeps the crate at zero dependencies.

## Hand-rolled HTTP, with `httparse` for parsing

The accept loop and socket handling are hand-rolled, while request parsing is
delegated to `httparse` — a pragmatic middle ground rather than tokenizing HTTP by
hand. Responses are formatted manually and always use `Connection: close`.

## Transport: Unix domain socket, not TCP

The server binds a Unix domain socket rather than a TCP port. It is a local-only
control socket (clients use `curl --unix-socket`), which avoids network exposure
and authentication concerns.

## Concurrency: threads, no async

There is no async runtime. Concurrency is plain `std::thread`: one thread per
connection and one thread per running job. Follow requests keep their connection
thread open and poll for new output. This blocking, thread-per-task model is
simple and adequate for a low-concurrency "pico" scheduler.

## Running jobs under dual pseudo-terminals

Each job runs `bash -c <command>` with stdout and stderr each attached to their
own separate pseudo-terminal (pty):

- **Why ptys:** running under a TTY makes interactive tools (e.g. `tqdm` progress
  bars) emit their live, carriage-return-updated output, which is captured
  verbatim and can be replayed to a following client.
- **Why two separate ptys:** so stdout and stderr stay in separate files instead
  of being merged.

The child starts a new session (`setsid`) so the ptys become controlling
terminals, and file descriptors are handled carefully so the masters observe EOF
once the child exits. ptys are managed directly through `libc` rather than a
wrapper crate.

## Output storage: files on disk, not the database

Job output is written incrementally to per-job files in the storage directory
(`{id}.stdout` and `{id}.stderr`), flushed as the job runs. Keeping streaming
output on the filesystem lets endpoints reflect partial output while a job is
still running and keeps large output out of the database.

## Following output: `tail -f` by polling

The follow endpoint tracks a byte offset, repeatedly reads newly appended bytes,
and sleeps briefly when nothing new appeared. It stops after the job reaches a
terminal status, doing one final read to catch bytes written between the last read
and the status change. Bytes are forwarded verbatim so carriage-return progress
UIs render in place.

## Persistence: redb for metadata

Durable job metadata (command and status, keyed by id) is stored in redb, an
embedded pure-Rust key-value store. The store is cheaply shared across threads
behind an `Arc`, and statuses survive a server restart. Only metadata lives in
redb; output stays on the filesystem.

## Path-traversal safety

Output endpoints verify that the job id exists in the store before reading any
file, ensuring the server only reads files for server-generated ids and cannot be
coerced into reading arbitrary paths through the `/jobs/{id}/stdout` route.

## Configuration via environment variables

All paths (`PICOSCHED_SOCKET`, `PICOSCHED_DB`, `PICOSCHED_STORAGE`) are configured
through environment variables with sensible defaults. There are no config files or
CLI argument parsing — another minimalism choice.
