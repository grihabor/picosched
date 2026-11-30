mod exec;
mod store;

use std::os::unix::net::UnixListener;

use picosched_http::{self as http, Request, Response};
use picosched_json as json;
use store::{Job, Store};
use uuid::Uuid;

const DEFAULT_SOCKET: &str = "/tmp/picosched.sock";
const DEFAULT_DB: &str = "picosched.redb";

fn main() {
    let socket_path = std::env::var("PICOSCHED_SOCKET").unwrap_or_else(|_| DEFAULT_SOCKET.into());
    let db_path = std::env::var("PICOSCHED_DB").unwrap_or_else(|_| DEFAULT_DB.into());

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

    println!("picosched listening on {socket_path} (db: {db_path})");

    http::serve(listener, move |req| route(&store, req));
}

fn route(store: &Store, req: &Request) -> Response {
    let path = req.path.split('?').next().unwrap_or(&req.path);
    match (req.method.as_str(), path) {
        ("POST", "/jobs") => submit_job(store, req),
        ("GET", "/jobs") => list_jobs(store),
        ("GET", p) if p.starts_with("/jobs/") => {
            let id = &p["/jobs/".len()..];
            get_job(store, id)
        }
        _ => error(404, "Not Found", "not found"),
    }
}

fn submit_job(store: &Store, req: &Request) -> Response {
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

    if let Err(e) = store.insert_job(&id, &command, exec::PENDING) {
        return error(500, "Internal Server Error", &format!("storage error: {e}"));
    }

    exec::spawn(store.clone(), id.clone(), command);

    Response::json(
        201,
        "Created",
        json::object_to_string(&[("id", &id)]),
    )
}

fn get_job(store: &Store, id: &str) -> Response {
    match store.get_job(id) {
        Ok(Some(job)) => Response::json(200, "OK", job_to_json(&job)),
        Ok(None) => error(404, "Not Found", "job not found"),
        Err(e) => error(500, "Internal Server Error", &format!("storage error: {e}")),
    }
}

fn list_jobs(store: &Store) -> Response {
    match store.list_jobs() {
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
