//! Services : un fichier JSON par service dans le dossier `services/`.
//! Le navigateur n'envoie jamais qu'un identifiant : toute commande vient de ces fichiers.
use crate::media;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::HashMap, path::{Path, PathBuf}, process::Stdio, time::Duration};
use tokio::{io::AsyncReadExt, net::TcpStream, process::{Child, Command}, sync::Mutex};

#[derive(Deserialize, Clone, Debug)]
pub struct Health {
    pub host: Option<String>,
    pub port: u16,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Service {
    #[serde(default)]
    pub id: String,
    pub name: Option<String>,
    pub cwd: Option<String>,
    pub command: Vec<String>,
    pub health: Option<Health>,
    pub url: Option<String>,
    pub output: Option<String>,
    pub stop: Option<Vec<String>>,
    #[serde(default)]
    pub oneshot: bool,
    #[serde(default)]
    pub confirm: bool,
}

pub struct Services {
    dir: PathBuf,
    logs: PathBuf,
    procs: Mutex<HashMap<String, Child>>,
}

pub type Res<T> = Result<T, (u16, String)>;

impl Services {
    pub fn new(base: &Path) -> Services {
        let dir = base.join("services");
        if !dir.exists() {
            // premier lancement : copie de l'exemple, jamais écrasé ensuite
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(dir.join("comfyui.json"), include_str!("../services.example/comfyui.json"));
        }
        Services { dir, logs: base.join("logs"), procs: Mutex::new(HashMap::new()) }
    }

    /// Relu à chaque appel : inutile de redémarrer après une modification.
    /// Un fichier illisible n'empêche pas les autres ; il est signalé dans les erreurs.
    pub fn load(&self) -> (Vec<Service>, Vec<String>) {
        let (mut ok, mut errors) = (vec![], vec![]);
        let mut files: Vec<_> = std::fs::read_dir(&self.dir).into_iter().flatten().flatten().map(|e| e.path())
            .filter(|p| p.extension().map_or(false, |e| e == "json")).collect();
        files.sort();
        for f in files {
            let stem = f.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
            let parsed = std::fs::read_to_string(&f).map_err(|e| e.to_string())
                .and_then(|t| serde_json::from_str::<Service>(t.trim_start_matches('\u{feff}')).map_err(|e| e.to_string()));
            match parsed {
                Ok(mut s) => {
                    if s.id.is_empty() { s.id = stem.clone(); }
                    if s.id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') && !s.id.is_empty() && !s.command.is_empty() {
                        ok.push(s)
                    } else {
                        errors.push(format!("{stem}.json : id ou commande invalide"))
                    }
                }
                Err(e) => errors.push(format!("{stem}.json : {e}")),
            }
        }
        (ok, errors)
    }

    fn get(&self, id: &str) -> Res<Service> {
        self.load().0.into_iter().find(|s| s.id == id).ok_or((404, "Service inconnu".into()))
    }

    async fn mine(&self, id: &str) -> bool {
        self.procs.lock().await.get_mut(id).map_or(false, |c| matches!(c.try_wait(), Ok(None)))
    }

    async fn is_up(s: &Service) -> Option<bool> {
        let h = s.health.as_ref()?;
        let addr = (h.host.clone().unwrap_or("127.0.0.1".into()), h.port);
        Some(matches!(tokio::time::timeout(Duration::from_millis(300), TcpStream::connect(addr)).await, Ok(Ok(_))))
    }

    async fn state(&self, s: &Service) -> &'static str {
        let (up, own) = (Self::is_up(s).await, self.mine(&s.id).await);
        match (up, own) {
            (None, true) => "running",
            (None, false) => "stopped",
            (Some(true), true) => "ready",
            (Some(false), true) => "starting",
            (Some(true), false) => "external",
            (Some(false), false) => "stopped",
        }
    }

    pub async fn listing(&self) -> Value {
        let (list, errors) = self.load();
        let mut out = vec![];
        for s in &list {
            out.push(json!({"id": s.id, "name": s.name.clone().unwrap_or(s.id.clone()),
                "url": s.url.clone().filter(|u| !u.is_empty()), "output": s.output.is_some(),
                "confirm": s.confirm, "oneshot": s.oneshot, "state": self.state(s).await}));
        }
        json!({"services": out, "errors": errors})
    }

    pub async fn status(&self, id: &str) -> Res<Value> {
        let s = self.get(id)?;
        let mut log = String::new();
        if let Ok(mut f) = tokio::fs::File::open(self.logs.join(format!("{id}.log"))).await {
            let len = f.metadata().await.map(|m| m.len()).unwrap_or(0);
            let _ = tokio::io::AsyncSeekExt::seek(&mut f, std::io::SeekFrom::Start(len.saturating_sub(4000))).await;
            let mut buf = vec![];
            let _ = f.read_to_end(&mut buf).await;
            log = String::from_utf8_lossy(&buf).into_owned();
        }
        let link = s.url.clone().filter(|u| !u.is_empty()).or_else(|| {
            s.health.as_ref().and_then(|h| h.host.as_ref().filter(|x| *x != "127.0.0.1").map(|x| format!("http://{x}:{}", h.port)))
        });
        Ok(json!({"state": self.state(&s).await, "log": log, "link": link}))
    }

    pub async fn start(&self, id: &str) -> Res<()> {
        let s = self.get(id)?;
        if self.mine(id).await || Self::is_up(&s).await == Some(true) {
            return Err((500, format!("{} tourne déjà", s.name.clone().unwrap_or(s.id.clone()))));
        }
        std::fs::create_dir_all(&self.logs).map_err(|e| (500, e.to_string()))?;
        let log = std::fs::File::create(self.logs.join(format!("{id}.log"))).map_err(|e| (500, e.to_string()))?;
        let err = log.try_clone().map_err(|e| (500, e.to_string()))?;
        let mut cmd = Command::new(&s.command[0]);
        cmd.args(&s.command[1..]).stdin(Stdio::null()).stdout(log).stderr(err)
            .env("PYTHONUNBUFFERED", "1").env("PYTHONIOENCODING", "utf-8");
        if let Some(cwd) = s.cwd.as_ref().filter(|c| !c.is_empty()) { cmd.current_dir(cwd); }
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        #[cfg(unix)]
        cmd.process_group(0);
        let child = cmd.spawn().map_err(|e| (500, format!("Lancement impossible : {e}")))?;
        self.procs.lock().await.insert(id.to_string(), child);
        Ok(())
    }

    pub async fn stop(&self, id: &str) -> Res<()> {
        let s = self.get(id)?;
        if !self.mine(id).await {
            return Err((500, "Aucun processus lancé par cette application".into()));
        }
        let mut procs = self.procs.lock().await;
        let child = procs.get_mut(id).unwrap();
        let pid = child.id();
        if let Some(stop) = s.stop.as_ref().filter(|c| !c.is_empty()) {
            let mut c = Command::new(&stop[0]);
            c.args(&stop[1..]).stdin(Stdio::null());
            if let Some(cwd) = s.cwd.as_ref().filter(|c| !c.is_empty()) { c.current_dir(cwd); }
            let _ = tokio::time::timeout(Duration::from_secs(30), c.output()).await;
        } else if let Some(pid) = pid {
            kill_tree(pid).await;
        }
        if tokio::time::timeout(Duration::from_secs(10), child.wait()).await.is_err() {
            let _ = child.kill().await;
        }
        procs.remove(id);
        Ok(())
    }

    pub async fn outputs(&self, id: &str, offset: usize) -> Res<Value> {
        let s = self.get(id)?;
        let Some(root) = s.output.map(PathBuf::from) else { return Ok(json!({"files": [], "total": 0})) };
        let found = tokio::task::spawn_blocking(move || {
            let mut found: Vec<(std::time::SystemTime, String)> = vec![];
            let mut todo = vec![root.clone()];
            while let Some(d) = todo.pop() {
                for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                    let p = e.path();
                    let Ok(m) = e.metadata() else { continue };
                    if m.is_dir() { todo.push(p); }
                    else if media::content_type(&p).is_some() {
                        if let (Ok(t), Ok(rel)) = (m.modified(), p.strip_prefix(&root)) {
                            found.push((t, rel.to_string_lossy().replace('\\', "/")));
                        }
                    }
                }
            }
            found.sort_by(|a, b| b.cmp(a));
            found
        }).await.map_err(|e| (500, e.to_string()))?;
        let files: Vec<&String> = found.iter().skip(offset).take(60).map(|(_, n)| n).collect();
        Ok(json!({"files": files, "total": found.len()}))
    }

    /// Chemin d'un média du dossier output ; None hors du dossier ou si le type n'est pas autorisé.
    pub async fn output_file(&self, id: &str, name: &str) -> Res<Option<(PathBuf, &'static str)>> {
        let s = self.get(id)?;
        let Some(root) = s.output else { return Ok(None) };
        let Ok(root) = tokio::fs::canonicalize(root).await else { return Ok(None) };
        let Ok(p) = tokio::fs::canonicalize(root.join(name)).await else { return Ok(None) };
        Ok(match media::content_type(&p) {
            Some(t) if p.starts_with(&root) && p != root && p.is_file() => Some((p, t)),
            _ => None,
        })
    }
}

async fn kill_tree(pid: u32) {
    #[cfg(windows)]
    let _ = Command::new("taskkill").args(["/PID", &pid.to_string(), "/T", "/F"]).creation_flags(0x0800_0000).output().await;
    #[cfg(unix)]
    let _ = Command::new("kill").args(["-TERM", "--", &format!("-{pid}")]).output().await;
}
