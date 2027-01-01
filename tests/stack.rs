//! Agent et hub réels sur des ports libres, avec un faux LM Studio et un récepteur UDP.
//! Lancer : cargo test
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream, UdpSocket},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const BIN: &str = env!("CARGO_BIN_EXE_lmremote");
const MAC: &str = "AA:BB:CC:DD:EE:FF";

struct Proc(Child);
impl Drop for Proc {
    fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); }
}

fn free_port() -> u16 { TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port() }

fn tmpdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("lmremote-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn wait_port(port: u16) {
    for _ in 0..100 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() { return; }
        thread::sleep(Duration::from_millis(50));
    }
    panic!("serveur non démarré sur {port}");
}

/// Requête HTTP/1.0 brute (réponse lue jusqu'à la fermeture) : (code, en-têtes, corps).
fn http(port: u16, method: &str, path: &str, body: Option<&str>, extra: &str) -> (u16, String, Vec<u8>) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
    let b = body.unwrap_or("");
    let ctype = if method == "POST" { "Content-Type: application/json\r\n" } else { "" };
    write!(s, "{method} {path} HTTP/1.0\r\nHost: localhost\r\n{ctype}{extra}Content-Length: {}\r\n\r\n{b}", b.len()).unwrap();
    let mut raw = vec![];
    let _ = s.read_to_end(&mut raw);
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").expect("réponse sans en-têtes");
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let code = head.split(' ').nth(1).unwrap().parse().unwrap();
    (code, head, raw[split + 4..].to_vec())
}

fn get(port: u16, path: &str) -> (u16, String) {
    let (c, _, b) = http(port, "GET", path, None, "");
    (c, String::from_utf8_lossy(&b).into_owned())
}
fn post(port: u16, path: &str, body: &str) -> (u16, String) {
    let (c, _, b) = http(port, "POST", path, Some(body), "");
    (c, String::from_utf8_lossy(&b).into_owned())
}

fn agent(dir: &Path, port: u16, lm_port: u16, extra: &[(&str, &str)]) -> Proc {
    let mut c = Command::new(BIN);
    c.args(["agent", "--dir", dir.to_str().unwrap()])
        .env("HOST", "127.0.0.1").env("PORT", port.to_string())
        .env("LM_URL", format!("http://127.0.0.1:{lm_port}"))
        .env("MCP_JSON", dir.join("mcp.json")).env("LMREMOTE_DRY_RUN", "1")
        .stdout(Stdio::null());
    for (k, v) in extra { c.env(k, v); }
    let p = Proc(c.spawn().unwrap());
    wait_port(port);
    p
}

/// Faux LM Studio : /api/v1/chat en SSE lent ; /api/v1/models en JSON.
fn fake_lm() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    thread::spawn(move || {
        for s in l.incoming().flatten() {
            thread::spawn(move || {
                let mut s = s;
                let mut buf = vec![];
                let mut chunk = [0u8; 4096];
                loop { // en-têtes puis corps complet
                    let n = s.read(&mut chunk).unwrap_or(0);
                    if n == 0 { return; }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..p]).to_lowercase();
                        let len: usize = head.lines().find_map(|l| l.strip_prefix("content-length:")).map_or(0, |v| v.trim().parse().unwrap());
                        if buf.len() >= p + 4 + len { break; }
                    }
                }
                let req = String::from_utf8_lossy(&buf).into_owned();
                if req.starts_with("GET /api/v1/models") {
                    let _ = write!(s, "HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{{\"models\":[]}}");
                } else if req.starts_with("POST /api/v1/chat") {
                    let _ = write!(s, "HTTP/1.0 200 OK\r\nContent-Type: text/event-stream\r\n\r\n");
                    for ev in [
                        r#"{"type":"reasoning.delta","content":"Hmm. "}"#,
                        r#"{"type":"message.delta","content":"Bon"}"#,
                        r#"{"type":"message.delta","content":"jour"}"#,
                        r#"{"type":"chat.end","result":{"response_id":"r1","stats":{"tokens_per_second":12.5}}}"#,
                    ] {
                        thread::sleep(Duration::from_millis(150));
                        let _ = write!(s, "event: x\ndata: {ev}\n\n");
                        let _ = s.flush();
                    }
                } else {
                    let _ = write!(s, "HTTP/1.0 404 Not Found\r\n\r\n");
                }
            });
        }
    });
    port
}

#[test]
fn hub_wakes_pc_then_relays_agent() {
    let (agent_port, hub_port) = (free_port(), free_port());
    let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
    udp.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let hdir = tmpdir("hub");
    std::fs::write(hdir.join("hub.json"), format!(
        r#"{{"pc":{{"host":"127.0.0.1","agent_port":{agent_port},"mac":"{MAC}","broadcast":"127.0.0.1","wol_port":{}}}}}"#,
        udp.local_addr().unwrap().port())).unwrap();
    let _hub = Proc(Command::new(BIN).args(["hub", "--dir", hdir.to_str().unwrap()])
        .env("HOST", "127.0.0.1").env("PORT", hub_port.to_string()).stdout(Stdio::null()).spawn().unwrap());
    wait_port(hub_port);

    // PC éteint
    assert_eq!(get(hub_port, "/api/hub/state").1, r#"{"state":"off"}"#);
    assert!(get(hub_port, "/").1.contains("Réveiller"));
    assert_eq!(get(hub_port, "/api/manifest").0, 503);
    assert_eq!(http(hub_port, "POST", "/api/hub/wake", Some("{}"), "").0, 200);
    let mut packet = [0u8; 2048];
    let n = udp.recv(&mut packet).unwrap();
    let mut expected = vec![0xffu8; 6];
    for _ in 0..16 { expected.extend([0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF]); }
    assert_eq!(&packet[..n], &expected[..]);
    assert_eq!(get(hub_port, "/api/hub/state").1, r#"{"state":"waking"}"#);
    // sans Content-Type JSON : refusé (CSRF)
    let mut raw = TcpStream::connect(("127.0.0.1", hub_port)).unwrap();
    write!(raw, "POST /api/hub/wake HTTP/1.0\r\nHost: localhost\r\nContent-Type: text/plain\r\nContent-Length: 2\r\n\r\n{{}}").unwrap();
    let mut r = String::new();
    let _ = raw.read_to_string(&mut r);
    assert!(r.contains(" 415 "), "{r}");

    // PC allumé : l'agent démarre, le hub le relaie
    let lm = fake_lm();
    let adir = tmpdir("agent");
    std::fs::create_dir_all(adir.join("services")).unwrap();
    std::fs::write(adir.join("services/sleeper.json"), r#"{"name":"Sleeper","command":["sleep","60"]}"#).unwrap();
    std::fs::write(adir.join("services/casse.json"), "{ pas du json").unwrap();
    let out = adir.join("out");
    std::fs::create_dir_all(out.join("sub")).unwrap();
    std::fs::write(out.join("sub/a.png"), b"0123456789").unwrap();
    std::fs::write(out.join("secret.txt"), b"non").unwrap();
    std::fs::write(out.join("sub/c.png"), b"c").unwrap();
    let ro = adir.join("ro");
    std::fs::create_dir_all(&ro).unwrap();
    std::fs::write(ro.join("lisible.txt"), b"x").unwrap();
    std::fs::write(adir.join("services/gallery.json"), format!(
        r#"{{"command":["sleep","60"],"folders":[{{"name":"Out","path":{:?},"write":true}},{{"name":"RO","path":{:?}}}]}}"#,
        out.to_str().unwrap(), ro.to_str().unwrap())).unwrap();
    let _agent = agent(&adir, agent_port, lm, &[]);
    assert_eq!(get(hub_port, "/api/hub/state").1, r#"{"state":"on"}"#);
    assert!(get(hub_port, "/").1.contains("LM Remote"));
    let manifest = (get(hub_port, "/api/manifest").1,);
    assert!(manifest.0.contains(r#""power":["sleep","shutdown"]"#), "{}", manifest.0);
    assert!(manifest.0.contains(r#""id":"sleeper""#) && manifest.0.contains("casse.json"), "{}", manifest.0);

    // services
    assert_eq!(post(hub_port, "/api/services/sleeper/start", "{}").0, 200);
    assert!(get(hub_port, "/api/services/sleeper/status").1.contains(r#""state":"running""#));
    assert_eq!(post(hub_port, "/api/services/sleeper/start", "{}").0, 500); // déjà lancé
    assert_eq!(post(hub_port, "/api/services/sleeper/stop", "{}").0, 200);
    assert!(get(hub_port, "/api/services/sleeper/status").1.contains(r#""state":"stopped""#));
    assert_eq!(get(hub_port, "/api/services/inconnu/status").0, 404);
    assert_eq!(post(hub_port, "/api/power/nimporte", "{}").0, 404);
    assert_eq!(post(hub_port, "/api/power/sleep", "{}").0, 200);

    // explorateur : liste, Range, sorties de dossier interdites, renommer/supprimer limités au dossier en écriture
    let list = get(hub_port, "/api/services/gallery/files?folder=0").1;
    assert!(list.contains(r#""name":"sub""#) && list.contains("secret.txt"), "{list}");
    assert!(get(hub_port, "/api/services/gallery/files?folder=0&path=sub").1.contains("a.png"));
    let (c, head, body) = http(hub_port, "GET", "/files/gallery/0/sub/a.png", None, "Range: bytes=2-5\r\n");
    assert_eq!((c, body.as_slice()), (206, &b"2345"[..]));
    assert!(head.to_lowercase().contains("content-range: bytes 2-5/10"), "{head}");
    let (c, head, _) = http(hub_port, "GET", "/files/gallery/0/secret.txt", None, "");
    assert!(c == 200 && head.to_lowercase().contains("attachment"), "{head}"); // non-média : jamais affiché dans la page
    assert_eq!(get(hub_port, "/files/gallery/0/..%2Fservices%2Fsleeper.json").0, 404);
    assert!([400, 404].contains(&get(hub_port, "/files/gallery/0/%2E%2E/services/sleeper.json").0));
    assert_eq!(get(hub_port, "/api/services/gallery/files?folder=0&path=..").0, 404);
    assert_eq!(get(hub_port, "/api/services/gallery/files?folder=5").0, 404);
    let rename = |folder: u8, path: &str, to: &str| post(hub_port, "/api/services/gallery/files/rename", &format!(r#"{{"folder":{folder},"path":"{path}","to":"{to}"}}"#)).0;
    assert_eq!(rename(1, "lisible.txt", "autre.txt"), 403); // lecture seule
    assert_eq!(rename(0, "sub/a.png", "../evade.png"), 400);
    assert_eq!(rename(0, "sub/a.png", "c.png"), 409);
    assert_eq!(rename(0, "sub/a.png", "b.png"), 200);
    assert!(out.join("sub/b.png").exists() && !out.join("sub/a.png").exists());
    let delete = |folder: u8, path: &str| post(hub_port, "/api/services/gallery/files/delete", &format!(r#"{{"folder":{folder},"path":"{path}"}}"#)).0;
    assert_eq!(delete(1, "lisible.txt"), 403);
    assert_eq!(delete(0, "sub"), 500); // non vide : pas de suppression récursive
    assert_eq!(delete(0, ""), 403); // la racine
    assert_eq!(delete(0, "sub/b.png"), 200);
    assert_eq!(delete(0, "sub/c.png"), 200);
    assert_eq!(delete(0, "sub"), 200);
    assert!(ro.join("lisible.txt").exists());

    // chat via le hub : flux SSE puis historique
    assert!(get(hub_port, "/api/models").1.contains("models"));
    let id = "0123456789abcdef01234567";
    assert_eq!(post(hub_port, "/api/chat", &format!(r#"{{"id":"{id}","model":"m","text":"Salut"}}"#)).0, 200);
    let t = Instant::now();
    let stream = get(hub_port, &format!("/api/chats/{id}/stream")).1;
    assert!(stream.contains(r#""type":"snapshot""#) && stream.contains("reasoning.delta") && stream.contains(r#""type":"done""#), "{stream}");
    assert!(stream.contains("jour"), "{stream}");
    assert!(t.elapsed() < Duration::from_secs(10));
    thread::sleep(Duration::from_millis(200));
    let conv = get(hub_port, &format!("/api/chats/{id}")).1;
    assert!(conv.contains(r#""text":"Bonjour""#) && conv.contains(r#""busy":false"#), "{conv}");
    assert!(get(hub_port, "/api/chats").1.contains("Salut"));
    assert_eq!(post(hub_port, "/api/chats/delete", &format!(r#"{{"id":"{id}"}}"#)).0, 200);
    assert_eq!(get(hub_port, &format!("/api/chats/{id}")).0, 404);
}

#[test]
fn agent_refuses_clients_outside_allow_from() {
    let port = free_port();
    let d = tmpdir("allow");
    let _a = agent(&d, port, 1, &[("ALLOW_FROM", "10.0.0.0/8")]);
    assert_eq!(get(port, "/api/manifest").0, 403);
    let _b = { let p = free_port(); let a = agent(&d, p, 1, &[("ALLOW_FROM", "127.0.0.0/8, 10.0.0.0/8")]); assert_eq!(get(p, "/api/manifest").0, 200); a };
}

#[test]
fn agent_refuses_foreign_host_header() {
    let port = free_port();
    let d = tmpdir("host");
    let _a = agent(&d, port, 1, &[]);
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(s, "GET /api/manifest HTTP/1.0\r\nHost: evil.example.com\r\n\r\n").unwrap();
    let mut r = String::new(); let _ = s.read_to_string(&mut r);
    assert!(r.starts_with("HTTP/1.0 403") || r.starts_with("HTTP/1.1 403"), "{r}");
}
