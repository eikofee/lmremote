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

/// Dossier exposé dans l'explorateur. Lecture seule sauf `"write": true` (renommer, supprimer).
#[derive(Deserialize, Clone, Debug)]
pub struct Folder {
    pub name: Option<String>,
    pub path: String,
    #[serde(default)]
    pub write: bool,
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
    #[serde(default)]
    pub folders: Vec<Folder>,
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
                "url": s.url.clone().filter(|u| !u.is_empty()), "folders": s.folders.iter().enumerate().map(|(i, f)| json!({"name": f.name.clone().unwrap_or(format!("Dossier {}", i + 1)), "write": f.write})).collect::<Vec<_>>(),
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

    /// Dossier racine (canonique) et chemin demandé (canonique) : refuse tout ce qui sort du dossier,
    /// y compris par lien symbolique.
    async fn resolve(&self, id: &str, folder: usize, rel: &str) -> Res<(Folder, PathBuf, PathBuf)> {
        let s = self.get(id)?;
        let f = s.folders.get(folder).cloned().ok_or((404, "Dossier inconnu".to_string()))?;
        let root = tokio::fs::canonicalize(&f.path).await.map_err(|_| (404, "Dossier introuvable".to_string()))?;
        let target = tokio::fs::canonicalize(root.join(rel.trim_start_matches(['/', '\\']))).await
            .map_err(|_| (404, "Introuvable".to_string()))?;
        if !target.starts_with(&root) { return Err((404, "Introuvable".into())); }
        Ok((f, root, target))
    }

    pub async fn list(&self, id: &str, folder: usize, rel: &str) -> Res<Value> {
        let (_, root, dir) = self.resolve(id, folder, rel).await?;
        let shown = dir.strip_prefix(&root).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        let entries = tokio::task::spawn_blocking(move || {
            let mut out: Vec<(bool, u64, Value)> = vec![];
            for e in std::fs::read_dir(&dir).map_err(|e| (500, e.to_string()))?.flatten() {
                let Ok(m) = e.metadata() else { continue };
                let mtime = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
                let name = e.file_name().to_string_lossy().into_owned();
                out.push((m.is_dir(), mtime, json!({"name": name, "dir": m.is_dir(), "size": m.len(), "mtime": mtime,
                    "media": media::content_type(&e.path()).is_some()})));
            }
            // dossiers d'abord, puis les plus récents
            out.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
            Ok::<_, (u16, String)>(out.into_iter().map(|(_, _, v)| v).collect::<Vec<_>>())
        }).await.map_err(|e| (500, e.to_string()))??;
        Ok(json!({"path": shown, "entries": entries}))
    }

    /// Fichier à télécharger (pas un dossier).
    pub async fn file(&self, id: &str, folder: usize, rel: &str) -> Res<PathBuf> {
        let (_, _, p) = self.resolve(id, folder, rel).await?;
        if p.is_file() { Ok(p) } else { Err((404, "Introuvable".into())) }
    }

    pub async fn rename(&self, id: &str, folder: usize, rel: &str, to: &str) -> Res<()> {
        let (f, root, src) = self.resolve(id, folder, rel).await?;
        if !f.write { return Err((403, "Dossier en lecture seule".into())); }
        if src == root { return Err((403, "Le dossier racine ne peut pas être renommé".into())); }
        if to.is_empty() || to == "." || to == ".." || to.chars().any(|c| matches!(c, '/' | '\\' | ':' | '\0')) {
            return Err((400, "Nom invalide".into()));
        }
        let dst = src.parent().ok_or((400, "Nom invalide".to_string()))?.join(to);
        if tokio::fs::symlink_metadata(&dst).await.is_ok() { return Err((409, "Ce nom existe déjà".into())); }
        tokio::fs::rename(&src, &dst).await.map_err(|e| (500, e.to_string()))
    }

    /// Supprime un fichier ou un dossier vide (jamais de suppression récursive).
    pub async fn delete(&self, id: &str, folder: usize, rel: &str) -> Res<()> {
        let (f, root, p) = self.resolve(id, folder, rel).await?;
        if !f.write { return Err((403, "Dossier en lecture seule".into())); }
        if p == root { return Err((403, "Le dossier racine ne peut pas être supprimé".into())); }
        let r = if p.is_dir() { tokio::fs::remove_dir(&p).await } else { tokio::fs::remove_file(&p).await };
        r.map_err(|e| (500, if p.is_dir() { "Dossier non vide".to_string() } else { e.to_string() }))
    }
}

async fn kill_tree(pid: u32) {
    #[cfg(windows)]
    let _ = Command::new("taskkill").args(["/PID", &pid.to_string(), "/T", "/F"]).creation_flags(0x0800_0000).output().await;
    #[cfg(unix)]
    let _ = Command::new("kill").args(["-TERM", "--", &format!("-{pid}")]).output().await;
}
