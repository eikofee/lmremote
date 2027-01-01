#!/usr/bin/env python3
"""Télécommande web pour LM Studio. Python 3.8+, aucune dépendance."""
import json, os, queue, sys, urllib.request, urllib.error
from pathlib import Path
from urllib.parse import urlsplit, parse_qs, unquote
sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
import chat, actions, power
from common.netutil import allowed_host, parse_networks, client_allowed
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

HERE = Path(__file__).resolve().parent
LM_URL = os.environ.get("LM_URL", "http://127.0.0.1:1234").rstrip("/")
LM_TOKEN = os.environ.get("LM_API_TOKEN", "")
PORT = int(os.environ.get("PORT", "8765"))
HOST = os.environ.get("HOST", "0.0.0.0")
# Mode « derrière le hub » : ALLOW_FROM=192.168.1.0/24 (réseaux ou IP séparés par des virgules)
ALLOW = parse_networks(os.environ.get("ALLOW_FROM", ""))
NAME = os.environ.get("AGENT_NAME", "PC")

ROUTES = {
    ("GET", "/api/models"): "/api/v1/models",
    ("POST", "/api/load"): "/api/v1/models/load",
    ("POST", "/api/unload"): "/api/v1/models/unload",
}

class Handler(BaseHTTPRequestHandler):
    def reply(self, code, body, ctype="application/json", extra=()):
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("X-Content-Type-Options", "nosniff")
        if ctype.startswith("text/html"):
            self.send_header("Content-Security-Policy",
                             "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:")
        for k, v in extra: self.send_header(k, v)
        self.end_headers()
        self.wfile.write(body)

    def error_json(self, code, msg):
        self.reply(code, json.dumps({"error": msg}).encode())

    def do_GET(self): self.handle_any("GET")
    def do_POST(self): self.handle_any("POST")

    def handle_any(self, method):
        if not client_allowed(self.client_address[0], ALLOW):
            return self.error_json(403, "Client non autorisé")
        if not allowed_host(self.headers.get("Host", "")):
            return self.error_json(403, "Nom d'hôte refusé")
        if method == "GET" and self.path == "/":
            return self.reply(200, (HERE / "index.html").read_bytes(), "text/html; charset=utf-8")
        url = urlsplit(self.path)
        if url.path == "/api/manifest" and method == "GET":
            return self.reply(200, json.dumps(self.manifest()).encode())
        if url.path.startswith("/api/power/") and method == "POST":
            return self.handle_power(url.path.rsplit("/", 1)[1])
        if url.path.startswith("/api/actions") or url.path.startswith("/output/"):
            return self.handle_actions(method, url)
        if method == "GET" and url.path.startswith("/static/"):
            return self.send_static(url.path[len("/static/"):])
        if url.path == "/api/tools" or url.path.startswith("/api/chat"):
            return self.handle_chat(method, url.path)
        target = ROUTES.get((method, self.path))
        if not target:
            return self.error_json(404, "Introuvable")
        body = None
        if method == "POST":
            # Exiger du JSON bloque les requêtes envoyées par des sites tiers (CSRF)
            if self.headers.get_content_type() != "application/json":
                return self.error_json(415, "JSON attendu")
            body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        req = urllib.request.Request(LM_URL + target, data=body, method=method,
                                     headers={"Content-Type": "application/json"})
        if LM_TOKEN: req.add_header("Authorization", "Bearer " + LM_TOKEN)
        try:
            with urllib.request.urlopen(req, timeout=600) as r:
                ctype = r.headers.get("Content-Type", "application/json")
                return self.reply(r.status, r.read(), ctype)
        except urllib.error.HTTPError as e:
            # un 401 de LM Studio ne doit pas redemander le mot de passe au navigateur
            self.error_json(502, f"LM Studio {e.code} : {e.read().decode(errors='replace')[:500]}")
        except (BrokenPipeError, ConnectionResetError):
            pass  # navigateur déconnecté
        except OSError as e:
            self.error_json(502, f"LM Studio injoignable : {e}")

    def send_static(self, name):
        types = {".js": "text/javascript", ".css": "text/css"}
        file = HERE / "static" / Path(name).name
        if file.suffix not in types or not file.is_file():
            return self.error_json(404, "Introuvable")
        self.reply(200, file.read_bytes(), types[file.suffix] + "; charset=utf-8")

    def read_json(self):
        if self.headers.get_content_type() != "application/json":
            raise ValueError("JSON attendu")
        size = int(self.headers.get("Content-Length") or 0)
        if not 0 <= size <= 40_000_000:
            raise ValueError("Requête trop volumineuse")
        return json.loads(self.rfile.read(size))

    def handle_chat(self, method, route):
        try:
            if method == "GET":
                if route.startswith("/api/chats/") and route.endswith("/stream"):
                    return self.stream_chat(route.split("/")[3])
                if route == "/api/tools":
                    result = chat.tools()
                elif route == "/api/chats":
                    result = chat.listing()
                elif route.startswith("/api/chats/"):
                    result = chat.get(route.rsplit("/", 1)[1])
                else:
                    return self.error_json(404, "Introuvable")
                return self.reply(200, json.dumps(result).encode())
            body = self.read_json()
            if route == "/api/chat":
                chat.start(body, LM_URL, LM_TOKEN)
            elif route == "/api/chat/stop":
                chat.stop(body.get("id"))
            elif route == "/api/chats/delete":
                chat.delete(body.get("id"))
            else:
                return self.error_json(404, "Introuvable")
            self.reply(200, b"{}")
        except FileNotFoundError:
            self.error_json(404, "Conversation introuvable")
        except (OSError, ValueError, KeyError, TypeError, RuntimeError) as e:
            self.error_json(500, str(e))

    def stream_chat(self, cid):
        """Réponse en cours puis ses événements. Se reconnecter reprend là où on en est."""
        sub = chat.subscribe(cid)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Cache-Control", "no-store")
        self.send_header("X-Accel-Buffering", "no")
        self.end_headers()
        send = lambda event: self.wfile.write(b"data: " + json.dumps(event).encode() + b"\n\n")
        if not sub:
            return send({"type": "done"})
        message, q = sub
        try:
            send({"type": "snapshot", "message": message})
            while True:
                try:
                    event = q.get(timeout=10)
                except queue.Empty:
                    self.wfile.write(b": ping\n\n")  # garde la connexion ouverte
                    continue
                if event is None:
                    return send({"type": "done"})
                send(event)
        except OSError:
            pass
        finally:
            chat.unsubscribe(cid, q)

    def manifest(self):
        """Ce que cet agent propose : le hub (ou l'interface) s'en sert pour construire sa page."""
        acts = actions.listing()
        return {"name": NAME, "version": 2,
                "services": {"chat": True, "actions": acts if isinstance(acts, list) else [],
                             "power": ["sleep", "shutdown"]}}

    def handle_power(self, kind):
        if self.headers.get_content_type() != "application/json":
            return self.error_json(415, "JSON attendu")
        self.rfile.read(int(self.headers.get("Content-Length") or 0))
        try:
            power.run(kind)
        except KeyError as e:
            return self.error_json(404, str(e))
        self.reply(200, b"{}")

    def handle_actions(self, method, url):
        parts = unquote(url.path).strip("/").split("/")  # api/actions[/<id>/<op>] ou output/<id>/<fichier>
        try:
            if parts[0] == "output" and method == "GET" and len(parts) > 2:
                return self.send_media(parts[1], "/".join(parts[2:]))
            if parts[:2] == ["api", "actions"] and method == "GET" and len(parts) == 2:
                return self.reply(200, json.dumps(actions.listing()).encode())
            if parts[:2] == ["api", "actions"] and len(parts) == 4:
                aid, op = parts[2], parts[3]
                if method == "GET" and op == "status":
                    return self.reply(200, json.dumps(actions.status(aid)).encode())
                if method == "GET" and op == "outputs":
                    offset = max(0, int(parse_qs(url.query).get("offset", ["0"])[0]))
                    return self.reply(200, json.dumps(actions.outputs(aid, offset=offset)).encode())
                if method == "POST" and op in ("start", "stop"):
                    if self.headers.get_content_type() != "application/json":
                        return self.error_json(415, "JSON attendu")
                    self.rfile.read(int(self.headers.get("Content-Length") or 0))
                    actions.start(aid) if op == "start" else actions.stop(aid)
                    return self.reply(200, b"{}")
            self.error_json(404, "Introuvable")
        except FileNotFoundError as e:
            self.error_json(404, str(e))
        except (BrokenPipeError, ConnectionResetError):
            pass
        except (OSError, ValueError, KeyError, RuntimeError) as e:
            self.error_json(500, str(e))

    def send_media(self, aid, name):
        found = actions.output_file(aid, name)
        if not found:
            return self.error_json(404, "Introuvable")
        path, ctype = found
        size = path.stat().st_size
        start, end, code = 0, size - 1, 200
        rng = self.headers.get("Range", "")
        if rng.startswith("bytes="):  # nécessaire pour avancer dans les vidéos
            a, _, b = rng[6:].partition("-")
            if a:
                start, end = int(a), min(int(b), size - 1) if b else size - 1
            else:
                start = max(0, size - int(b))
            if start > end:
                return self.error_json(416, "Plage invalide")
            code = 206
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(end - start + 1))
        self.send_header("Accept-Ranges", "bytes")
        self.send_header("X-Content-Type-Options", "nosniff")
        if code == 206:
            self.send_header("Content-Range", f"bytes {start}-{end}/{size}")
        self.end_headers()
        with path.open("rb") as f:
            f.seek(start)
            left = end - start + 1
            while left > 0:
                chunk = f.read(min(65536, left))
                if not chunk:
                    break
                self.wfile.write(chunk)
                left -= len(chunk)

    def log_message(self, *args): pass

if __name__ == "__main__":
    server = ThreadingHTTPServer((HOST, PORT), Handler)
    if sys.stdout: print(f"http://localhost:{PORT}", flush=True)
    server.serve_forever()
