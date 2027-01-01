//! Protections communes sans mot de passe : filtre du Host (DNS rebinding), JSON obligatoire
//! sur les POST (CSRF), liste de réseaux autorisés, en-têtes de sécurité.
use axum::{
    extract::{ConnectInfo, Request, State},
    http::{header, HeaderValue, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use serde_json::json;
use std::{net::{IpAddr, SocketAddr}, sync::Arc};

pub struct Guard {
    nets: Vec<(u128, u32)>, // (adresse IPv6 ou IPv4 mappée, longueur du préfixe sur 128 bits)
}

fn to_u128(ip: IpAddr) -> u128 {
    match ip.to_canonical() {
        IpAddr::V4(v) => (0xffffu128 << 32) | u32::from(v) as u128,
        IpAddr::V6(v) => u128::from(v),
    }
}

impl Guard {
    /// "192.168.1.0/24, 100.64.0.0/10" ; vide : aucune restriction.
    pub fn new(allow: &str) -> Result<Arc<Guard>, String> {
        let mut nets = vec![];
        for part in allow.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            let (addr, bits) = part.split_once('/').unwrap_or((part, ""));
            let ip: IpAddr = addr.parse().map_err(|_| format!("ALLOW_FROM invalide : {part}"))?;
            let max = if ip.to_canonical().is_ipv4() { 32 } else { 128 };
            let bits: u32 = if bits.is_empty() { max } else { bits.parse().map_err(|_| format!("ALLOW_FROM invalide : {part}"))? };
            if bits > max {
                return Err(format!("ALLOW_FROM invalide : {part}"));
            }
            nets.push((to_u128(ip), bits + 128 - max));
        }
        Ok(Arc::new(Guard { nets }))
    }

    pub fn client_allowed(&self, ip: IpAddr) -> bool {
        if self.nets.is_empty() {
            return true;
        }
        let a = to_u128(ip);
        self.nets.iter().any(|&(n, p)| p == 0 || (a ^ n) >> (128 - p) == 0)
    }
}

pub fn allowed_host(header: &str) -> bool {
    let name = if let Some(rest) = header.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else if header.matches(':').count() == 1 {
        header.split(':').next().unwrap_or("")
    } else {
        header
    };
    let name = name.trim_end_matches('.').to_lowercase();
    (!name.is_empty() && !name.contains('.') && !name.contains(':'))
        || name == "host.docker.internal"
        || name.ends_with(".ts.net")
        || name.ends_with(".local")
        || name.parse::<IpAddr>().is_ok()
}

pub fn error(code: StatusCode, msg: &str) -> Response {
    (code, [(header::CONTENT_TYPE, "application/json")], json!({ "error": msg }).to_string()).into_response()
}

pub async fn layer(State(g): State<Arc<Guard>>, ConnectInfo(addr): ConnectInfo<SocketAddr>, req: Request, next: Next) -> Response {
    if !g.client_allowed(addr.ip()) {
        return error(StatusCode::FORBIDDEN, "Client non autorisé");
    }
    let host = req.headers().get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
    if !allowed_host(host) {
        return error(StatusCode::FORBIDDEN, "Nom d'hôte refusé");
    }
    if req.method() == Method::POST {
        let ok = req.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok())
            .map_or(false, |v| v.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case("application/json"));
        if !ok {
            return error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "JSON attendu");
        }
    }
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    if h.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).map_or(false, |v| v.starts_with("text/html")) {
        h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(
            "default-src 'self'; style-src 'self' 'unsafe-inline'; script-src 'self' 'unsafe-inline'; img-src 'self' data: blob:"));
    }
    res
}
