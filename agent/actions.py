"""Actions définies dans actions.json : démarrage, arrêt, état, journal, fichiers de sortie.
Le navigateur n'envoie jamais qu'un identifiant : toute commande vient de actions.json."""
import json, mimetypes, os, shutil, signal, subprocess, sys, threading
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from common.netutil import port_open

HERE = Path(__file__).resolve().parent
CONFIG, LOGS = Path(os.environ.get("ACTIONS_CONFIG", HERE / "actions.json")), HERE / "logs"
MEDIA = {".png", ".jpg", ".jpeg", ".webp", ".gif", ".mp4", ".webm", ".wav", ".mp3", ".flac"}
procs = {}
lock = threading.Lock()

def load():
    # relu à chaque appel : inutile de redémarrer après une modification
    if not CONFIG.exists():
        shutil.copy(HERE / "actions.example.json", CONFIG)
    return {a["id"]: a for a in json.loads(CONFIG.read_text(encoding="utf-8-sig"))["actions"]}

def get(aid):
    try:
        return load()[aid]
    except KeyError:
        raise FileNotFoundError("Action inconnue")

def mine(aid):
    p = procs.get(aid)
    return p is not None and p.poll() is None

def is_up(a):
    h = a.get("health")
    return port_open(h.get("host", "127.0.0.1"), h["port"], 0.3) if h else None

def state(a):
    up, own = is_up(a), mine(a["id"])
    if up is None:  # sans health : actif tant que le processus vit
        return "running" if own else "stopped"
    return ("ready" if up else "starting") if own else ("external" if up else "stopped")

def listing():
    try:
        return [{"id": a["id"], "name": a.get("name", a["id"]), "url": a.get("url") or None,
                 "output": bool(a.get("output")), "confirm": bool(a.get("confirm")),
                 "oneshot": bool(a.get("oneshot")), "state": state(a)} for a in load().values()]
    except (OSError, ValueError, KeyError) as e:
        return {"error": f"actions.json illisible : {e}"}

def status(aid):
    a = get(aid)
    log, path = "", LOGS / f"{aid}.log"
    if path.exists():
        with path.open("rb") as f:
            f.seek(max(0, path.stat().st_size - 4000))
            log = f.read().decode(errors="replace")
    h = a.get("health") or {}
    link = a.get("url") or (f"http://{h['host']}:{h['port']}" if h.get("host", "127.0.0.1") != "127.0.0.1" and h else None)
    return {"state": state(a), "log": log, "link": link}

def start(aid):
    with lock:
        a = get(aid)
        if mine(aid) or is_up(a):
            raise RuntimeError(f"{a.get('name', aid)} tourne déjà")
        LOGS.mkdir(exist_ok=True)
        opts = ({"creationflags": subprocess.CREATE_NO_WINDOW} if os.name == "nt"
                else {"start_new_session": True})
        with (LOGS / f"{aid}.log").open("wb") as out:
            procs[aid] = subprocess.Popen(a["command"], cwd=a.get("cwd") or None, stdout=out, stderr=out,
                                          stdin=subprocess.DEVNULL,
                                          env={**os.environ, "PYTHONUNBUFFERED": "1", "PYTHONIOENCODING": "utf-8"}, **opts)

def kill_tree(p):
    if os.name == "nt":
        subprocess.run(["taskkill", "/PID", str(p.pid), "/T", "/F"], capture_output=True,
                       creationflags=subprocess.CREATE_NO_WINDOW)
    else:
        os.killpg(p.pid, signal.SIGTERM)

def stop(aid):
    with lock:
        a = get(aid)
        if not mine(aid):
            raise RuntimeError("Aucun processus lancé par cette application")
        p = procs[aid]
        if a.get("stop"):  # commande d'arrêt propre, facultative
            subprocess.run(a["stop"], cwd=a.get("cwd") or None, capture_output=True, timeout=30)
        else:
            kill_tree(p)
        try:
            p.wait(10)
        except subprocess.TimeoutExpired:
            p.kill() if os.name == "nt" else os.killpg(p.pid, signal.SIGKILL)
            p.wait(5)
        del procs[aid]

def outputs(aid, limit=60, offset=0):
    a = get(aid)
    if not a.get("output"):
        return {"files": [], "total": 0}
    root, found = Path(a["output"]), []
    for p in root.rglob("*"):
        try:
            if p.suffix.lower() in MEDIA and p.is_file():
                found.append((p.stat().st_mtime, p.relative_to(root).as_posix()))
        except OSError:
            pass
    found.sort(reverse=True)
    return {"files": [n for _, n in found[offset:offset + limit]], "total": len(found)}

def output_file(aid, name):
    """Chemin d'un média du dossier output, None si hors du dossier ou non autorisé."""
    a = get(aid)
    if not a.get("output"):
        return None
    root = Path(a["output"]).resolve()
    p = (root / name).resolve()
    if root not in p.parents or p.suffix.lower() not in MEDIA or not p.is_file():
        return None
    return p, mimetypes.guess_type(p.name)[0] or "application/octet-stream"
