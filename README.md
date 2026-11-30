# picosched

A tiny job scheduler server. It listens on a Unix domain socket and exposes a
small HTTP REST API to submit, query, and follow the output of bash commands.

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
| `PICOSCHED_DB`      | `picosched.redb`        | Path to the database file                     |
| `PICOSCHED_STORAGE` | `storage`               | Directory holding per-job stdout/stderr files |

```sh
PICOSCHED_SOCKET=/run/picosched.sock PICOSCHED_DB=/var/lib/picosched.redb \
  PICOSCHED_STORAGE=/var/lib/picosched \
  ./target/release/picosched
```

Interactive tools detect a TTY and emit their live, carriage-return-updated
output, which the `?follow` endpoint below renders in place on your terminal.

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
as it is produced, like `tail -f`. The connection stays open until the job
reaches a terminal status, then closes. Use `curl --no-buffer` so output is shown
incrementally:

```sh
curl --no-buffer --unix-socket /tmp/picosched.sock \
  "http://localhost/jobs/a38d8c15-33fb-42d1-bd00-4210ace78f7d/stdout?follow"
```

A command's live carriage-return progress line updates in place in your terminal.

#### Example: a live `tqdm` progress bar

Submit a job that renders a [`tqdm`](https://github.com/tqdm/tqdm) progress bar.
`uv run --with tqdm` pulls in the dependency on the fly, so nothing needs to be
installed first. The script below submits the job, extracts the returned id, then
follows `stderr` (where `tqdm` writes its bar) to watch it update in place:

```sh
SOCK=/tmp/picosched.sock
id=$(curl -s --unix-socket "$SOCK" -X POST http://localhost/jobs \
  -d '{"command":"uv run --with tqdm python -c \"import time\nfrom tqdm import tqdm\nfor _ in tqdm(range(100)):\n    time.sleep(0.05)\""}' \
  | jq -r .id)

curl --no-buffer -s --unix-socket "$SOCK" \
  "http://localhost/jobs/$id/stderr?follow"
```

```
 42%|████████████▌                 | 42/100 [00:02<00:02, 19.98it/s]
```

The bar advances on a single line, just as it would if you ran the command in
your own terminal.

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

Jobs are stored durably, so statuses survive a server restart.
