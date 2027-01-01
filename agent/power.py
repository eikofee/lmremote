"""Veille et arrêt du PC. Commandes fixes : le navigateur ne choisit que 'sleep' ou 'shutdown'."""
import os, subprocess, threading

COMMANDS = {
    "nt": {"sleep": ["rundll32.exe", "powrprof.dll,SetSuspendState", "0,1,0"],
           "shutdown": ["shutdown", "/s", "/t", "0"]},
    "posix": {"sleep": ["systemctl", "suspend"], "shutdown": ["systemctl", "poweroff"]},
}

def run(kind):
    cmd = COMMANDS["nt" if os.name == "nt" else "posix"].get(kind)
    if not cmd:
        raise KeyError("Action système inconnue")
    # léger délai pour que la réponse HTTP parte avant l'extinction
    threading.Timer(1.0, lambda: subprocess.Popen(cmd)).start()
