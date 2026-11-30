# picosched

A tiny job scheduler server. It listens on a Unix domain socket, exposes a small
HTTP REST API to submit and query jobs, runs each submitted bash command, and
persists everything in an embedded [redb](https://github.com/cberner/redb)
database.

## Build

```sh
cargo build --release
```

The binary is produced at `target/release/picosched`.

## Run

```sh
./target/release/picosched
```

On startup it prints the socket and database paths:

```
picosched listening on /tmp/picosched.sock (db: picosched.redb)
```

### Configuration

Both paths are configurable via environment variables:

| Variable            | Default                 | Description                                   |
| ------------------- | ----------------------- | --------------------------------------------- |
| `PICOSCHED_SOCKET`  | `/tmp/picosched.sock`   | Unix socket the server listens on             |
| `PICOSCHED_DB`      | `picosched.redb`        | Path to the redb database file                |
| `PICOSCHED_STORAGE` | `storage`               | Directory holding per-job stdout/stderr files |

```sh
PICOSCHED_SOCKET=/run/picosched.sock PICOSCHED_DB=/var/lib/picosched.redb \
  PICOSCHED_STORAGE=/var/lib/picosched \
  ./target/release/picosched
```

Each job's output is written to `<PICOSCHED_STORAGE>/<id>.stdout` and
`<id>.stderr` as it runs.

Commands run with their `stdout` and `stderr` each attached to its own
pseudo-terminal, so interactive tools detect a TTY and emit their live,
carriage-return-updated output. Those bytes are captured verbatim, which means
the `?follow` endpoint below renders in place on the client's terminal. The two
streams use separate ptys, so their output stays in separate files.

## API

The server speaks HTTP over the Unix socket. The examples below use
`curl --unix-socket`. All request and response bodies are JSON.

### Submit a job

Runs the given bash command and returns a generated job id (uuid4).

```sh
curl --unix-socket /tmp/picosched.sock -X POST http://localhost/jobs \
  -d '{"command":"echo hello && sleep 1"}'
```

```json
{ "id": "a38d8c15-33fb-42d1-bd00-4210ace78f7d" }
```

### Get job status

```sh
curl --unix-socket /tmp/picosched.sock \
  http://localhost/jobs/a38d8c15-33fb-42d1-bd00-4210ace78f7d
```

```json
{
  "id": "a38d8c15-33fb-42d1-bd00-4210ace78f7d",
  "command": "echo hello && sleep 1",
  "status": "completed"
}
```

Returns `404` if the id is unknown.

### List jobs

```sh
curl --unix-socket /tmp/picosched.sock http://localhost/jobs
```

```json
[
  {
    "id": "2f86284a-0dde-4f51-aa81-de20582b57ae",
    "command": "exit 3",
    "status": "failed (exit 3)"
  },
  {
    "id": "a38d8c15-33fb-42d1-bd00-4210ace78f7d",
    "command": "echo hello && sleep 1",
    "status": "completed"
  }
]
```

### Get job output

Returns the job's captured `stdout` (or `stderr`) as raw `text/plain`. Output is
streamed to disk as the job runs, so these endpoints reflect whatever has been
produced so far — you can poll them while the job is still `running`.

```sh
curl --unix-socket /tmp/picosched.sock \
  http://localhost/jobs/a38d8c15-33fb-42d1-bd00-4210ace78f7d/stdout

curl --unix-socket /tmp/picosched.sock \
  http://localhost/jobs/a38d8c15-33fb-42d1-bd00-4210ace78f7d/stderr
```

```
hello
```

Returns `404` if the id is unknown, and an empty body if nothing has been
written yet.

### Follow job output (streaming)

Add `?follow` (or `?follow=1`) to the `stdout`/`stderr` endpoint to stream output
as it is produced, like `tail -f`. The connection stays open and emits newly
appended bytes until the job reaches a terminal status, then closes. Use
`curl --no-buffer` so output is shown incrementally:

```sh
curl --no-buffer --unix-socket /tmp/picosched.sock \
  "http://localhost/jobs/a38d8c15-33fb-42d1-bd00-4210ace78f7d/stdout?follow"
```

Because jobs run under a pseudo-terminal (see above), a command's live
carriage-return progress line is forwarded verbatim and updates in place in your
terminal.

## Job statuses

A job moves through the following statuses:

| Status             | Meaning                                         |
| ------------------ | ----------------------------------------------- |
| `pending`          | Accepted, not yet started                       |
| `running`          | Command is executing                            |
| `completed`        | Command exited with code 0                      |
| `failed (exit N)`  | Command exited with non-zero code `N`           |
| `failed (signal)`  | Command was terminated by a signal              |
| `failed (spawn error: ...)` | Command could not be started           |

Jobs are stored durably, so statuses survive a server restart (a job that was
still `running` when the server stopped will remain in that state).
