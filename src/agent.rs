//! Mode agent (PC) : interface, chat LM Studio, services, veille/arrêt.
use crate::{chat::Chat, guard::{self, error}, media, power, services::Services};
use axum::{
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{sse::{Event, KeepAlive, Sse}, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use futures_util::{stream, Stream, StreamExt};
use serde_json::{json, Value};
use std::{convert::Infallible, net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};
use tokio_stream::wrappers::UnboundedReceiverStream;

struct App {
    chat: Arc<Chat>,
    services: Services,
    name: String,
    http: reqwest::Client,
    token: String,
}
type S = State<Arc<App>>;

const STATIC: &[(&str, &str, &[u8])] = &[
    ("chat.js", "text/javascript", include_bytes!("../ui/static/chat.js")),
    ("services.js", "text/javascript", include_bytes!("../ui/static/services.js")),
    ("power.js", "text/javascript", include_bytes!("../ui/static/power.js")),
    ("style.css", "text/css", include_bytes!("../ui/static/style.css")),
    ("marked.js", "text/javascript", include_bytes!("../ui/static/marked.js")),
    ("purify.js", "text/javascript", include_bytes!("../ui/static/purify.js")),
];

fn fail((code, msg): (u16, String)) -> Response {
    error(StatusCode::from_u16(code).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR), &msg)
}

fn ok() -> Response {
    (StatusCode::OK, [(header::CONTENT_TYPE, "application/json")], "{}").into_response()
}

fn json_reply(v: Value) -> Response {
    (StatusCode::OK, [(header::CONTENT_TYPE, "application/json")], v.to_string()).into_response()
}

async fn index() -> Response {
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], include_bytes!("../ui/index.html").as_slice()).into_response()
}

async fn static_file(Path(name): Path<String>) -> Response {
    match STATIC.iter().find(|(n, _, _)| *n == name) {
        Some((_, t, b)) => ([(header::CONTENT_TYPE, format!("{t}; charset=utf-8"))], *b).into_response(),
        None => error(StatusCode::NOT_FOUND, "Introuvable"),
    }
}

async fn manifest(State(a): S) -> Response {
    let l = a.services.listing().await;
    json_reply(json!({"name": a.name, "version": 3,
        "builtin": {"chat": true, "power": ["sleep", "shutdown"]}, "services": l["services"], "errors": l["errors"]}))
}

async fn power_route(Path(kind): Path<String>) -> Response {
    if power::run(&kind) { ok() } else { error(StatusCode::NOT_FOUND, "Action système inconnue") }
}

async fn services_list(State(a): S) -> Response { json_reply(a.services.listing().await) }

async fn service_status(State(a): S, Path(id): Path<String>) -> Response {
    a.services.status(&id).await.map(json_reply).unwrap_or_else(fail)
}

#[derive(serde::Deserialize)]
struct FilesQuery { folder: Option<usize>, path: Option<String>, dl: Option<String> }

async fn service_files(State(a): S, Path(id): Path<String>, Query(q): Query<FilesQuery>) -> Response {
    a.services.list(&id, q.folder.unwrap_or(0), q.path.as_deref().unwrap_or("")).await.map(json_reply).unwrap_or_else(fail)
}

#[derive(serde::Deserialize)]
struct FileOp { folder: usize, path: String, to: Option<String> }

async fn file_rename(State(a): S, Path(id): Path<String>, Json(b): Json<FileOp>) -> Response {
    a.services.rename(&id, b.folder, &b.path, b.to.as_deref().unwrap_or("")).await.map(|_| ok()).unwrap_or_else(fail)
}

async fn file_delete(State(a): S, Path(id): Path<String>, Json(b): Json<FileOp>) -> Response {
    a.services.delete(&id, b.folder, &b.path).await.map(|_| ok()).unwrap_or_else(fail)
}

async fn service_op(State(a): S, Path((id, op)): Path<(String, String)>) -> Response {
    let r = match op.as_str() {
        "start" => a.services.start(&id).await,
        "stop" => a.services.stop(&id).await,
        _ => return error(StatusCode::NOT_FOUND, "Introuvable"),
    };
    r.map(|_| ok()).unwrap_or_else(fail)
}

async fn download(State(a): S, headers: HeaderMap, Path((id, folder, name)): Path<(String, usize, String)>, Query(q): Query<FilesQuery>) -> Response {
    match a.services.file(&id, folder, &name).await {
        Ok(p) => media::serve(&headers, &p, q.dl.is_some()).await,
        Err(e) => fail(e),
    }
}

/// Relais simple vers l'API de LM Studio (modèles, chargement).
async fn lm(a: &App, method: reqwest::Method, path: &str, body: Option<Value>) -> Response {
    let mut req = a.http.request(method, format!("{}{path}", a.chat.lm_url));
    if let Some(b) = body { req = req.json(&b); }
    if !a.token.is_empty() { req = req.bearer_auth(&a.token); }
    match req.send().await {
        Ok(r) if r.status().is_success() => {
            let ctype = r.headers().get(header::CONTENT_TYPE).cloned();
            let bytes = r.bytes().await.unwrap_or_default();
            let mut res = (StatusCode::OK, bytes).into_response();
            res.headers_mut().insert(header::CONTENT_TYPE, ctype.unwrap_or(header::HeaderValue::from_static("application/json")));
            res
        }
        Ok(r) => { // un 401 de LM Studio ne doit pas redemander le mot de passe au navigateur
            let code = r.status().as_u16();
            let t = r.text().await.unwrap_or_default();
            error(StatusCode::BAD_GATEWAY, &format!("LM Studio {code} : {}", t.chars().take(500).collect::<String>()))
        }
        Err(e) => error(StatusCode::BAD_GATEWAY, &format!("LM Studio injoignable : {e}")),
    }
}

async fn models(State(a): S) -> Response { lm(&a, reqwest::Method::GET, "/api/v1/models", None).await }
async fn load(State(a): S, Json(b): Json<Value>) -> Response { lm(&a, reqwest::Method::POST, "/api/v1/models/load", Some(b)).await }
async fn unload(State(a): S, Json(b): Json<Value>) -> Response { lm(&a, reqwest::Method::POST, "/api/v1/models/unload", Some(b)).await }

async fn tools(State(a): S) -> Response { json_reply(a.chat.tools()) }
async fn chats(State(a): S) -> Response { json_reply(a.chat.listing()) }
async fn chat_get(State(a): S, Path(id): Path<String>) -> Response { a.chat.get(&id).map(json_reply).unwrap_or_else(fail) }
async fn chat_start(State(a): S, Json(b): Json<Value>) -> Response { a.chat.start(&b).await.map(|_| ok()).unwrap_or_else(fail) }
async fn chat_stop(State(a): S, Json(b): Json<Value>) -> Response {
    a.chat.stop(b["id"].as_str().unwrap_or(""));
    ok()
}
async fn chat_delete(State(a): S, Json(b): Json<Value>) -> Response {
    a.chat.delete(b["id"].as_str().unwrap_or("")).map(|_| ok()).unwrap_or_else(fail)
}

/// Réponse en cours puis ses événements. Se reconnecter reprend là où on en est.
async fn chat_stream(State(a): S, Path(id): Path<String>) -> Response {
    let ev = |v: Value| Ok::<_, Infallible>(Event::default().data(v.to_string()));
    let s: std::pin::Pin<Box<dyn Stream<Item = Result<Event, Infallible>> + Send>> = match a.chat.subscribe(&id) {
        Err(e) => return fail(e),
        Ok(None) => Box::pin(stream::iter([ev(json!({"type": "done"}))])),
        Ok(Some((answer, rx))) => Box::pin(
            stream::iter([ev(json!({"type": "snapshot", "message": answer}))])
                .chain(UnboundedReceiverStream::new(rx).map(ev))),
    };
    let mut res = Sse::new(s).keep_alive(KeepAlive::new().interval(Duration::from_secs(10))).into_response();
    res.headers_mut().insert("x-accel-buffering", header::HeaderValue::from_static("no"));
    res
}

pub async fn run(dir: PathBuf) -> Result<(), String> {
    let lm_url = crate::env_or("LM_URL", "http://127.0.0.1:1234").trim_end_matches('/').to_string();
    let token = crate::env_or("LM_API_TOKEN", "");
    let app = Arc::new(App {
        chat: Chat::new(&dir, lm_url, token.clone()),
        services: Services::new(&dir),
        name: crate::env_or("AGENT_NAME", "PC"),
        http: reqwest::Client::builder().connect_timeout(Duration::from_secs(10)).timeout(Duration::from_secs(600)).build().unwrap(),
        token,
    });
    // Mode « derrière le hub » : ALLOW_FROM=192.168.1.0/24
    let g = guard::Guard::new(&crate::env_or("ALLOW_FROM", ""))?;
    let router = Router::new()
        .route("/", get(index))
        .route("/static/{name}", get(static_file))
        .route("/api/manifest", get(manifest))
        .route("/api/power/{kind}", post(power_route))
        .route("/api/services", get(services_list))
        .route("/api/services/{id}/status", get(service_status))
        .route("/api/services/{id}/files", get(service_files))
        .route("/api/services/{id}/files/rename", post(file_rename))
        .route("/api/services/{id}/files/delete", post(file_delete))
        .route("/api/services/{id}/{op}", post(service_op))
        .route("/files/{id}/{folder}/{*name}", get(download))
        .route("/api/models", get(models))
        .route("/api/load", post(load))
        .route("/api/unload", post(unload))
        .route("/api/tools", get(tools))
        .route("/api/chats", get(chats))
        .route("/api/chats/{id}", get(chat_get))
        .route("/api/chats/{id}/stream", get(chat_stream))
        .route("/api/chat", post(chat_start))
        .route("/api/chat/stop", post(chat_stop))
        .route("/api/chats/delete", post(chat_delete))
        .layer(DefaultBodyLimit::max(40_000_000))
        .layer(axum::middleware::from_fn_with_state(g, guard::layer))
        .with_state(app);
    let addr = format!("{}:{}", crate::env_or("HOST", "0.0.0.0"), crate::env_or("PORT", "8765"));
    let listener = tokio::net::TcpListener::bind(&addr).await.map_err(|e| format!("{addr} : {e}"))?;
    println!("agent : http://{}", listener.local_addr().map_err(|e| e.to_string())?);
    axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>()).await.map_err(|e| e.to_string())
}
