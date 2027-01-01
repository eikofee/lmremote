//! Envoi d'un fichier avec prise en charge de Range (nécessaire pour avancer dans une vidéo).
use axum::{
    body::Body,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

pub const EXTENSIONS: &[(&str, &str)] = &[
    ("png", "image/png"), ("jpg", "image/jpeg"), ("jpeg", "image/jpeg"), ("webp", "image/webp"),
    ("gif", "image/gif"), ("mp4", "video/mp4"), ("webm", "video/webm"), ("wav", "audio/wav"),
    ("mp3", "audio/mpeg"), ("flac", "audio/flac"),
];

pub fn content_type(path: &std::path::Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_lowercase();
    EXTENSIONS.iter().find(|(e, _)| *e == ext).map(|(_, t)| *t)
}

fn pct(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Les médias s'affichent dans la page ; tout le reste est servi en pièce jointe (jamais interprété).
pub async fn serve(headers: &HeaderMap, path: &std::path::Path, download: bool) -> Response {
    let known = content_type(path);
    let ctype = known.unwrap_or("application/octet-stream");
    let attach = download || known.is_none();
    let Ok(mut file) = tokio::fs::File::open(path).await else { return crate::guard::error(StatusCode::NOT_FOUND, "Introuvable") };
    let Ok(size) = file.metadata().await.map(|m| m.len()) else { return crate::guard::error(StatusCode::NOT_FOUND, "Introuvable") };
    let (mut start, mut end, mut code) = (0u64, size.saturating_sub(1), StatusCode::OK);
    if let Some(r) = headers.get(header::RANGE).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("bytes=")) {
        let (a, b) = r.split_once('-').unwrap_or((r, ""));
        match (a.parse::<u64>(), b.parse::<u64>()) {
            (Ok(a), Ok(b)) => { start = a; end = b.min(size.saturating_sub(1)); }
            (Ok(a), Err(_)) => start = a,
            (Err(_), Ok(n)) => start = size.saturating_sub(n),
            _ => return crate::guard::error(StatusCode::RANGE_NOT_SATISFIABLE, "Plage invalide"),
        }
        if start > end || start >= size {
            return crate::guard::error(StatusCode::RANGE_NOT_SATISFIABLE, "Plage invalide");
        }
        code = StatusCode::PARTIAL_CONTENT;
    }
    if file.seek(std::io::SeekFrom::Start(start)).await.is_err() {
        return crate::guard::error(StatusCode::INTERNAL_SERVER_ERROR, "Lecture impossible");
    }
    let len = if size == 0 { 0 } else { end - start + 1 };
    let body = Body::from_stream(ReaderStream::new(file.take(len)));
    let mut res = (code, [(header::CONTENT_TYPE, ctype.to_string()), (header::CONTENT_LENGTH, len.to_string()),
                          (header::ACCEPT_RANGES, "bytes".to_string())], body).into_response();
    if attach {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        res.headers_mut().insert(header::CONTENT_DISPOSITION, format!("attachment; filename*=UTF-8''{}", pct(&name)).parse().unwrap());
    }
    if code == StatusCode::PARTIAL_CONTENT {
        res.headers_mut().insert(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}").parse().unwrap());
    }
    res
}
