//! LM Remote : un seul binaire, deux modes.
//!   lmremote agent   sur le PC : chat LM Studio, services, veille/arrêt
//!   lmremote hub     sur le NAS : Wake on LAN et relais vers l'agent
mod agent;
mod chat;
mod guard;
mod hub;
mod media;
mod power;
mod services;

use std::path::PathBuf;

pub fn env_or(name: &str, default: &str) -> String {
    std::env::var(name).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| default.to_string())
}

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let mode = args.next().unwrap_or_default();
    let mut dir = env_or("LMREMOTE_DIR", ".");
    while let Some(a) = args.next() {
        if a == "--dir" {
            dir = args.next().unwrap_or(dir);
        }
    }
    let dir = PathBuf::from(dir);
    let result = match mode.as_str() {
        "agent" => agent::run(dir).await,
        "hub" => hub::run(dir).await,
        _ => {
            eprintln!("Usage : lmremote <agent|hub> [--dir DOSSIER]\nVariables : PORT, HOST, ALLOW_FROM, LMREMOTE_DIR (agent : LM_URL, LM_API_TOKEN, MCP_JSON, AGENT_NAME)");
            std::process::exit(2);
        }
    };
    if let Err(e) = result {
        eprintln!("Erreur : {e}");
        std::process::exit(1);
    }
}
