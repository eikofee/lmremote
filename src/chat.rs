//! Conversations enregistrées sur le PC et relais vers /api/v1/chat de LM Studio.
//! La réponse est générée dans une tâche de fond : elle continue sans navigateur connecté.
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::{collections::HashMap, path::PathBuf, sync::{Arc, Mutex}, time::{Duration, Instant}};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

pub type Res<T> = Result<T, (u16, String)>;

struct LiveState {
    conv: Value,   // conversation, sans la réponse en cours
    answer: Value, // réponse en cours
    subs: Vec<UnboundedSender<Value>>,
    stop: bool,
}

pub struct Chat {
    dir: PathBuf,
    pub lm_url: String,
    token: String,
    mcp: PathBuf,
    http: reqwest::Client,
    live: Mutex<HashMap<String, Arc<Mutex<LiveState>>>>,
}

fn valid_id(id: &str) -> bool {
    id.len() == 24 && id.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
}

fn err<T>(code: u16, m: impl Into<String>) -> Res<T> { Err((code, m.into())) }

fn with_answer(conv: &Value, answer: &Value) -> Value {
    let mut c = conv.clone();
    c["messages"].as_array_mut().unwrap().push(answer.clone());
    c
}

impl LiveState {
    fn publish(&mut self, event: Value) {
        self.subs.retain(|s| s.send(event.clone()).is_ok());
    }
}

impl Chat {
    pub fn new(base: &std::path::Path, lm_url: String, token: String) -> Arc<Chat> {
        let mcp = std::env::var_os("MCP_JSON").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").or(std::env::var_os("USERPROFILE")).unwrap_or_default()).join(".lmstudio").join("mcp.json")
        });
        Arc::new(Chat { dir: base.join("conversations"), lm_url, token, mcp,
            http: reqwest::Client::builder().connect_timeout(Duration::from_secs(10)).build().unwrap(),
            live: Mutex::new(HashMap::new()) })
    }

    fn path(&self, id: &str) -> Res<PathBuf> {
        if !valid_id(id) { return err(500, "Identifiant invalide"); }
        Ok(self.dir.join(format!("{id}.json")))
    }

    fn read(&self, id: &str) -> Res<Option<Value>> {
        match std::fs::read_to_string(self.path(id)?) {
            Ok(t) => serde_json::from_str(&t).map(Some).map_err(|e| (500, e.to_string())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => err(500, e.to_string()),
        }
    }

    fn write(&self, id: &str, conv: &Value) {
        let Ok(path) = self.path(id) else { return };
        let _ = std::fs::create_dir_all(&self.dir);
        let tmp = path.with_extension("tmp");
        if std::fs::write(&tmp, conv.to_string()).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }

    pub fn listing(&self) -> Value {
        let mut files: Vec<_> = std::fs::read_dir(&self.dir).into_iter().flatten().flatten()
            .filter(|e| e.path().extension().map_or(false, |x| x == "json"))
            .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
        files.sort_by(|a, b| b.0.cmp(&a.0));
        let chats: Vec<Value> = files.iter().filter_map(|(_, p)| {
            let v: Value = serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()?;
            Some(json!({"id": p.file_stem()?.to_str()?, "title": v.get("title")?}))
        }).collect();
        json!({"chats": chats})
    }

    pub fn get(&self, id: &str) -> Res<Value> {
        self.path(id)?;
        if let Some(l) = self.live.lock().unwrap().get(id) {
            return Ok(json!({"messages": l.lock().unwrap().conv["messages"], "busy": true}));
        }
        match self.read(id)? {
            Some(c) => Ok(json!({"messages": c["messages"], "error": c.get("error"), "busy": false})),
            None => err(404, "Conversation introuvable"),
        }
    }

    pub fn delete(&self, id: &str) -> Res<()> {
        let path = self.path(id)?;
        if self.live.lock().unwrap().contains_key(id) { return err(500, "Génération en cours dans cette conversation"); }
        let _ = std::fs::remove_file(path);
        Ok(())
    }

    pub fn stop(&self, id: &str) {
        if let Some(l) = self.live.lock().unwrap().get(id) { l.lock().unwrap().stop = true; }
    }

    /// Réponse en cours et file des événements suivants, ou None si rien n'est en cours.
    pub fn subscribe(&self, id: &str) -> Res<Option<(Value, UnboundedReceiver<Value>)>> {
        self.path(id)?;
        let Some(l) = self.live.lock().unwrap().get(id).cloned() else { return Ok(None) };
        let mut s = l.lock().unwrap();
        let (tx, rx) = unbounded_channel();
        s.subs.push(tx);
        Ok(Some((s.answer.clone(), rx)))
    }

    pub fn tools(&self) -> Value {
        let mut r = json!({"tools": [], "path": self.mcp.to_string_lossy()});
        match std::fs::read_to_string(&self.mcp) {
            Ok(t) => match serde_json::from_str::<Value>(t.trim_start_matches('\u{feff}')) {
                Ok(v) => r["tools"] = v.get("mcpServers").and_then(|m| m.as_object())
                    .map(|m| m.keys().map(|k| json!(format!("mcp/{k}"))).collect()).unwrap_or_default(),
                Err(e) => r["error"] = json!(format!("mcp.json illisible : {e}")),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => r["error"] = json!(format!("mcp.json illisible : {e}")),
        }
        r
    }

    fn input(text: &str, images: &[Value]) -> Value {
        if images.is_empty() { return json!(text); }
        let mut items = if text.is_empty() { vec![] } else { vec![json!({"type": "text", "content": text})] };
        items.extend(images.iter().map(|u| json!({"type": "image", "data_url": u})));
        json!(items)
    }

    /// Reprise d'une conversation que LM Studio ne peut pas prolonger (arrêt, erreur, purge).
    fn transcript(messages: &[Value]) -> Value {
        let (last, past) = messages.split_last().unwrap();
        let text = |m: &Value| m["text"].as_str().unwrap_or("").to_string();
        let t = if past.is_empty() { text(last) } else {
            let lines: Vec<String> = past.iter().map(|m| format!("{}{}",
                if m["role"] == "user" { "Utilisateur : " } else { "Assistant : " }, text(m))).collect();
            format!("Historique de notre conversation :\n{}\n\nNouveau message de l'utilisateur :\n{}", lines.join("\n\n"), text(last))
        };
        let images = last["images"].as_array().cloned().unwrap_or_default();
        Self::input(&t, &images)
    }

    async fn call(&self, request: &Value, previous: Option<&str>, text: &str, images: &[Value], messages: &[Value]) -> Res<reqwest::Response> {
        let mut data = request.clone();
        match previous {
            Some(p) => { data["previous_response_id"] = json!(p); data["input"] = Self::input(text, images); }
            None => data["input"] = Self::transcript(messages),
        }
        let mut req = self.http.post(format!("{}/api/v1/chat", self.lm_url)).json(&data);
        if !self.token.is_empty() { req = req.bearer_auth(&self.token); }
        let r = req.send().await.map_err(|e| (500, format!("LM Studio injoignable : {e}")))?;
        if !r.status().is_success() {
            let code = r.status().as_u16();
            let body = r.text().await.unwrap_or_default();
            return err(code, format!("LM Studio {code} : {}", body.chars().take(500).collect::<String>()));
        }
        Ok(r)
    }

    pub async fn start(self: &Arc<Self>, body: &Value) -> Res<()> {
        let id = body["id"].as_str().unwrap_or("").to_string();
        self.path(&id)?;
        let text = body["text"].as_str().unwrap_or("").to_string();
        let images = body["images"].as_array().cloned().unwrap_or_default();
        if !images.iter().all(|u| u.as_str().map_or(false, |s| s.starts_with("data:image/"))) { return err(500, "Image invalide"); }
        let chosen = body["tools"].as_array().cloned().unwrap_or_default();
        let known = self.tools()["tools"].as_array().cloned().unwrap_or_default();
        if !chosen.iter().all(|t| known.contains(t)) { return err(500, "Tool inconnu"); }
        let Some(model) = body["model"].as_str() else { return err(500, "Modèle manquant") };

        let mut conv = self.read(&id)?.unwrap_or_else(|| {
            let title: String = text.trim().lines().next().unwrap_or("Image").chars().take(60).collect();
            json!({"title": title, "messages": [], "response_id": null})
        });
        conv["messages"].as_array_mut().ok_or((500, "Conversation illisible".to_string()))?
            .push(json!({"role": "user", "text": text, "images": images}));
        let answer = json!({"role": "assistant", "text": "", "reasoning": "", "tools": []});
        let state = Arc::new(Mutex::new(LiveState { conv: conv.clone(), answer: answer.clone(), subs: vec![], stop: false }));
        {
            let mut live = self.live.lock().unwrap();
            if live.contains_key(&id) { return err(500, "Une réponse est déjà en cours"); }
            live.insert(id.clone(), state.clone());
        }
        let mut request = json!({"model": model, "stream": true});
        if let Some(r) = body.get("reasoning").filter(|r| !r.is_null() && **r != json!("")) { request["reasoning"] = r.clone(); }
        if !chosen.is_empty() { request["integrations"] = json!(chosen); }

        let messages = conv["messages"].as_array().unwrap().clone();
        let previous = conv["response_id"].as_str().map(String::from);
        let mut response = self.call(&request, previous.as_deref(), &text, &images, &messages).await;
        if response.is_err() && previous.is_some() {
            response = self.call(&request, None, &text, &images, &messages).await;
        }
        let response = match response {
            Ok(r) => r,
            Err(e) => { self.live.lock().unwrap().remove(&id); return Err(e); }
        };
        conv["response_id"] = Value::Null;
        conv["error"] = Value::Null;
        self.write(&id, &with_answer(&conv, &answer));
        state.lock().unwrap().conv = conv;
        let me = self.clone();
        tokio::spawn(async move { me.worker(id, state, response).await });
        Ok(())
    }

    async fn worker(&self, id: String, state: Arc<Mutex<LiveState>>, response: reqwest::Response) {
        let mut stream = response.bytes_stream();
        let (mut buf, mut saved) = (Vec::<u8>::new(), Instant::now());
        let mut failure: Option<String> = None;
        'outer: while let Some(chunk) = stream.next().await {
            match chunk {
                Ok(c) => buf.extend_from_slice(&c),
                Err(e) => { failure = Some(format!("Connexion à LM Studio interrompue : {e}")); break; }
            }
            while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = buf.drain(..=pos).collect();
                if state.lock().unwrap().stop { break 'outer; }
                let Some(rest) = line.strip_prefix(b"data:") else { continue };
                let Ok(event) = serde_json::from_slice::<Value>(rest) else { continue };
                Self::apply(&mut state.lock().unwrap(), &event);
                if saved.elapsed() > Duration::from_secs(5) { // sauvegarde régulière en cas de coupure
                    let snap = { let s = state.lock().unwrap(); with_answer(&s.conv, &s.answer) };
                    self.write(&id, &snap);
                    saved = Instant::now();
                }
            }
        }
        let snap = {
            let mut s = state.lock().unwrap();
            if let Some(f) = failure { s.conv["error"] = json!(f); }
            let snap = with_answer(&s.conv, &s.answer);
            snap
        };
        self.write(&id, &snap);
        self.live.lock().unwrap().remove(&id);
        let mut s = state.lock().unwrap();
        s.publish(json!({"type": "done"}));
        s.subs.clear();
    }

    fn apply(s: &mut LiveState, event: &Value) {
        let kind = event["type"].as_str().unwrap_or("");
        let cat = |a: &mut Value, k: &str, e: &Value| {
            let old = a[k].as_str().unwrap_or("").to_string();
            a[k] = json!(old + e["content"].as_str().unwrap_or(""));
        };
        match kind {
            "message.delta" => cat(&mut s.answer, "text", event),
            "reasoning.delta" => cat(&mut s.answer, "reasoning", event),
            "tool_call.success" | "tool_call.failure" => {
                let tool = if kind == "tool_call.success" {
                    let out = match &event["output"] { Value::String(t) => t.clone(), Value::Null => String::new(), o => o.to_string() };
                    json!({"name": event["tool"], "args": event.get("arguments"), "output": out.chars().take(20000).collect::<String>()})
                } else {
                    json!({"name": event["metadata"]["tool_name"].as_str().unwrap_or("tool"), "args": event.get("arguments"), "error": event.get("reason")})
                };
                s.answer["tools"].as_array_mut().unwrap().push(tool.clone());
                s.publish(json!({"type": "tool", "tool": tool}));
            }
            "error" => {
                let m = event["error"]["message"].as_str().unwrap_or("Erreur LM Studio").to_string();
                s.conv["error"] = json!(m);
                s.publish(json!({"type": "error", "message": m}));
            }
            "chat.end" => {
                s.answer["stats"] = event["result"]["stats"].clone();
                if s.conv["error"].is_null() { s.conv["response_id"] = event["result"]["response_id"].clone(); }
            }
            _ => {}
        }
        if matches!(kind, "message.delta" | "reasoning.delta" | "prompt_processing.progress" | "model_load.progress") {
            s.publish(event.clone());
        }
    }
}
