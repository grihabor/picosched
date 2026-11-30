mod exec;
mod store;

use std::os::unix::net::UnixListener;
use std::path::PathBuf;

use exec::Stream;
use picosched_http::{self as http, Reply, Request, Response};
use picosched_json as json;
use store::{Job, Store};
use uuid::Uuid;

const DEFAULT_SOCKET: &str = "/tmp/picosched.sock";
const DEFAULT_DB: &str = "picosched.redb";
const DEFAULT_STORAGE: &str = "storage";

struct App {
    store: Store,
    storage_dir: PathBuf,
}

fn main() {
    let socket_path = std::env::var("PICOSCHED_SOCKET").unwrap_or_else(|_| DEFAULT_SOCKET.into());
    let db_path = std::env::var("PICOSCHED_DB").unwrap_or_else(|_| DEFAULT_DB.into());
    let storage_dir =
        PathBuf::from(std::env::var("PICOSCHED_STORAGE").unwrap_or_else(|_| DEFAULT_STORAGE.into()));

    if let Err(e) = std::fs::create_dir_all(&storage_dir) {
        eprintln!(
            "picosched: failed to create storage dir {}: {e}",
            storage_dir.display()
        );
        std::process::exit(1);
    }

    let store = match Store::open(&db_path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("picosched: failed to open database {db_path}: {e}");
            std::process::exit(1);
        }
    };

    // Remove any stale socket file from a previous run.
    let _ = std::fs::remove_file(&socket_path);
    let listener = match UnixListener::bind(&socket_path) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("picosched: failed to bind {socket_path}: {e}");
            std::process::exit(1);
        }
    };

    println!(
        "picosched listening on {socket_path} (db: {db_path}, storage: {})",
        storage_dir.display()
    );

    let app = App { store, storage_dir };
    http::serve(listener, move |req| route(&app, req));
}

fn route(app: &App, req: &Request) -> Reply {
    let (path, query) = match req.path.split_once('?') {
        Some((p, q)) => (p, q),
        None => (req.path.as_str(), ""),
    };
    match (req.method.as_str(), path) {
        ("POST", "/jobs") => submit_job(app, req).into(),
        ("GET", "/jobs") => list_jobs(app).into(),
        ("GET", p) if p.starts_with("/jobs/") => {
            let rest = &p["/jobs/".len()..];
            match rest.split_once('/') {
                None => get_job(app, rest).into(),
                Some((id, "stdout")) => output_reply(app, id, Stream::Stdout, wants_follow(query)),
                Some((id, "stderr")) => output_reply(app, id, Stream::Stderr, wants_follow(query)),
                Some(_) => error(404, "Not Found", "not found").into(),
            }
        }
        _ => error(404, "Not Found", "not found").into(),
    }
}

/// True if the query string requests following, e.g. `?follow`, `?follow=1`.
fn wants_follow(query: &str) -> bool {
    query.split('&').any(|kv| {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        k == "follow" && v != "0" && v != "false"
    })
}

fn submit_job(app: &App, req: &Request) -> Response {
    let body = match std::str::from_utf8(&req.body) {
        Ok(b) => b,
        Err(_) => return error(400, "Bad Request", "body must be utf-8"),
    };

    let fields = match json::parse_object(body) {
        Ok(f) => f,
        Err(e) => return error(400, "Bad Request", &format!("invalid json: {e}")),
    };

    let command = match fields.get("command") {
        Some(c) if !c.is_empty() => c.clone(),
        _ => return error(400, "Bad Request", "missing 'command' field"),
    };

    let id = Uuid::new_v4().to_string();

    if let Err(e) = app.store.insert_job(&id, &command, exec::PENDING) {
        return error(500, "Internal Server Error", &format!("storage error: {e}"));
    }

    exec::spawn(
        app.store.clone(),
        app.storage_dir.clone(),
        id.clone(),
        command,
    );

    Response::json(201, "Created", json::object_to_string(&[("id", &id)]))
}

fn get_job(app: &App, id: &str) -> Response {
    match app.store.get_job(id) {
        Ok(Some(job)) => Response::json(200, "OK", job_to_json(&job)),
        Ok(None) => error(404, "Not Found", "job not found"),
        Err(e) => error(500, "Internal Server Error", &format!("storage error: {e}")),
    }
}

fn output_reply(app: &App, id: &str, stream: Stream, follow: bool) -> Reply {
    // Verify the job exists first: returns 404 for unknown ids and ensures we
    // only ever read files for server-generated ids (no path traversal).
    match app.store.get_job(id) {
        Ok(Some(_)) => {}
        Ok(None) => return error(404, "Not Found", "job not found").into(),
        Err(e) => {
            return error(500, "Internal Server Error", &format!("storage error: {e}")).into();
        }
    }

    if follow {
        // Stream newly appended output until the job finishes.
        let store = app.store.clone();
        let storage_dir = app.storage_dir.clone();
        let id = id.to_string();
        return Reply::Stream(Box::new(move |w| {
            exec::stream_output(&store, &storage_dir, &id, stream, w)
        }));
    }

    match exec::read_output(&app.storage_dir, id, stream) {
        Ok(bytes) => Response::text(200, "OK", bytes).into(),
        Err(e) => error(500, "Internal Server Error", &format!("io error: {e}")).into(),
    }
}

fn list_jobs(app: &App) -> Response {
    match app.store.list_jobs() {
        Ok(jobs) => {
            let objects: Vec<String> = jobs.iter().map(job_to_json).collect();
            Response::json(200, "OK", json::array_to_string(&objects))
        }
        Err(e) => error(500, "Internal Server Error", &format!("storage error: {e}")),
    }
}

fn job_to_json(job: &Job) -> String {
    json::object_to_string(&[
        ("id", job.id.as_str()),
        ("command", job.command.as_str()),
        ("status", job.status.as_str()),
    ])
}

fn error(status: u16, reason: &'static str, message: &str) -> Response {
    Response::json(status, reason, json::object_to_string(&[("error", message)]))
}
