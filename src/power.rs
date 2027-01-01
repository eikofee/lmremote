//! Veille et arrêt du PC. Commandes fixes : le navigateur ne choisit que « sleep » ou « shutdown ».
use std::process::Command;

pub fn command(kind: &str) -> Option<Vec<&'static str>> {
    let windows = cfg!(windows);
    Some(match (kind, windows) {
        ("sleep", true) => vec!["rundll32.exe", "powrprof.dll,SetSuspendState", "0,1,0"],
        ("shutdown", true) => vec!["shutdown", "/s", "/t", "0"],
        ("sleep", false) => vec!["systemctl", "suspend"],
        ("shutdown", false) => vec!["systemctl", "poweroff"],
        _ => return None,
    })
}

/// Lance la commande après un court délai pour que la réponse HTTP parte avant.
pub fn run(kind: &str) -> bool {
    let Some(cmd) = command(kind) else { return false };
    if std::env::var_os("LMREMOTE_DRY_RUN").is_some() {
        return true; // tests
    }
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        let _ = Command::new(cmd[0]).args(&cmd[1..]).spawn();
    });
    true
}
