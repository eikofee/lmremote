//! Mode hub (NAS) : réveille le PC (Wake on LAN) et relaie son agent quand il répond.
use crate::guard::{self, error};
use axum::{
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, Request, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Router,
};
use serde::Deserialize;
use serde_json::json;
use std::{net::SocketAddr, path::PathBuf, sync::{Arc, Mutex}, time::{Duration, Instant}};
use tokio::net::TcpStream;

#[derive(Deserialize, Clone)]
struct Pc {
    host: String,
    agent_port: u16,
    mac: String,
    #[serde(default = "broadcast")]
    broadcast: String,
    #[serde(default = "nine")]
    wol_port: u16,
    #[serde(default = "timeout")]
    wake_timeout: u64,
}
fn broadcast() -> String { "255.255.255.255".into() }
fn nine() -> u16 { 9 }
fn timeout() -> u64 { 240 }

#[derive(Deserialize)]
struct Config {
    port: Option<u16>,
    pc: Pc,
}

struct Hub {
    path: PathBuf,
    wake_sent: Mutex<Option<Instant>>,
    http: reqwest::Client,
}

impl Hub {
    /// Relu à chaque appel : inutile de redémarrer après une modification.
    fn config(&self) -> Result<Config, String> {
        let t = std::fs::read_to_string(&self.path).map_err(|e| format!("{} : {e}", self.path.display()))?;
        serde_json::from_str(t.trim_start_matches('\u{feff}')).map_err(|e| format!("hub.json : {e}"))
    }

    async fn state(&self, pc: &Pc) -> &'static str {
        let up = tokio::time::timeout(Duration::from_millis(500), TcpStream::connect((pc.host.as_str(), pc.agent_port))).await;
        if matches!(up, Ok(Ok(_))) { return "on"; }
        match *self.wake_sent.lock().unwrap() {
            Some(t) if t.elapsed() < Duration::from_secs(pc.wake_timeout) => "waking",
            _ => "off",
        }
    }
}

/// Paquet magique : 6 × 0xFF puis 16 × l'adresse MAC.
pub fn magic_packet(mac: &str) -> Result<Vec<u8>, String> {
    let hex: String = mac.chars().filter(|c| *c != ':' && *c != '-').collect();
    if hex.len() != 12 || !hex.chars().all(|c| c.is_ascii_hexdigit()) { return Err("Adresse MAC invalide".into()); }
    let raw: Vec<u8> = (0..6).map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap()).collect();
    let mut p = vec![0xff; 6];
    for _ in 0..16 { p.extend(&raw); }
    Ok(p)
}

type S = State<Arc<Hub>>;

fn fail(msg: String) -> Response { error(StatusCode::INTERNAL_SERVER_ERROR, &msg) }

async fn state(State(h): S) -> Response {
    match h.config() {
        Ok(c) => (StatusCode::OK, [(header::CONTENT_TYPE, "application/json")], json!({"state": h.state(&c.pc).await}).to_string()).into_response(),
        Err(e) => fail(e),
    }
}

async fn wake(State(h): S) -> Response {
    let c = match h.config() { Ok(c) => c, Err(e) => return fail(e) };
    if h.state(&c.pc).await == "on" { return error(StatusCode::CONFLICT, "Le PC est déjà allumé"); }
    let sent = magic_packet(&c.pc.mac).and_then(|p| {
        let s = std::net::UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
        s.set_broadcast(true).map_err(|e| e.to_string())?;
        s.send_to(&p, (c.pc.broadcast.as_str(), c.pc.wol_port)).map_err(|e| e.to_string())
    });
    match sent {
        Ok(_) => { *h.wake_sent.lock().unwrap() = Some(Instant::now()); (StatusCode::OK, [(header::CONTENT_TYPE, "application/json")], "{}").into_response() }
        Err(e) => fail(e),
    }
}

const HOP: &[&str] = &["connection", "keep-alive", "transfer-encoding", "upgrade", "proxy-authenticate",
    "proxy-authorization", "te", "trailers", "host"];

/// Tout le reste : relais vers l'agent si le PC est allumé, page de réveil sinon.
async fn fallback(State(h): S, req: Request) -> Response {
    let c = match h.config() { Ok(c) => c, Err(e) => return fail(e) };
    if h.state(&c.pc).await != "on" {
        if req.method() == axum::http::Method::GET && req.uri().path() == "/" {
            return ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], include_str!("../ui/wake.html")).into_response();
        }
        return error(StatusCode::SERVICE_UNAVAILABLE, "PC éteint");
    }
    let (parts, body) = req.into_parts();
    let Ok(body): Result<Bytes, _> = axum::body::to_bytes(body, 40_000_000).await else {
        return error(StatusCode::PAYLOAD_TOO_LARGE, "Requête trop volumineuse");
    };
    let url = format!("http://{}:{}{}", c.pc.host, c.pc.agent_port, parts.uri.path_and_query().map_or("/", |p| p.as_str()));
    let mut headers = HeaderMap::new();
    for (k, v) in &parts.headers {
        if !HOP.contains(&k.as_str()) { headers.append(k.clone(), v.clone()); }
    }
    headers.insert(header::HOST, format!("{}:{}", c.pc.host, c.pc.agent_port).parse().unwrap());
    // Relais en flux : SSE, Range et gros fichiers passent sans être mis en mémoire.
    match h.http.request(parts.method, url).headers(headers).body(body).send().await {
        Ok(r) => {
            let mut res = Response::builder().status(r.status());
            for (k, v) in r.headers() {
                if !HOP.contains(&k.as_str()) { res = res.header(k, v); }
            }
            res.body(Body::from_stream(r.bytes_stream())).unwrap()
        }
        Err(e) => error(StatusCode::BAD_GATEWAY, &format!("Agent injoignable : {e}")),
    }
}

pub async fn run(dir: PathBuf) -> Result<(), String> {
    let path = std::env::var_os("HUB_CONFIG").map(PathBuf::from).unwrap_or(dir.join("hub.json"));
    if !path.exists() { // premier lancement : copie de l'exemple, jamais écrasé ensuite
        let _ = std::fs::write(&path, include_str!("../hub.example.json"));
    }
    let hub = Arc::new(Hub { path, wake_sent: Mutex::new(None),
        http: reqwest::Client::builder().connect_timeout(Duration::from_secs(5)).build().unwrap() });
    let port = crate::env_or("PORT", &hub.config().ok().and_then(|c| c.port).unwrap_or(8766).to_string());
    let g = guard::Guard::new(&crate::env_or("ALLOW_FROM", ""))?;
    let router = Router::new()
        .route("/api/hub/state", get(state))
        .route("/api/hub/wake", post(wake))
        .fallback(fallback)
        .layer(DefaultBodyLimit::max(40_000_000))
        .layer(axum::middleware::from_fn_with_state(g, guard::layer))
        .with_state(hub);
    let addr = format!("{}:{port}", crate::env_or("HOST", "0.0.0.0"));
    let listener = tokio::net::TcpListener::bind(&addr).await.map_err(|e| format!("{addr} : {e}"))?;
    println!("hub : http://{}", listener.local_addr().map_err(|e| e.to_string())?);
    axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>()).await.map_err(|e| e.to_string())
}
