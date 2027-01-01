#!/usr/bin/env python3
"""Hub : toujours allumé (NAS). Réveille le PC (Wake on LAN) et relaie son agent quand il répond.
Python 3.8+, aucune dépendance. Config : hub.json (copié de hub.example.json au premier lancement)."""
import http.client, json, os, shutil, sys, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from common.netutil import allowed_host, client_allowed, parse_networks, port_open, send_wol

HERE = Path(__file__).resolve().parent
CONFIG = Path(os.environ.get("HUB_CONFIG", HERE / "hub.json"))
HOST = os.environ.get("HOST", "0.0.0.0")
ALLOW = parse_networks(os.environ.get("ALLOW_FROM", ""))
wake_sent = 0.0  # instant du dernier paquet magique

def config():
    if not CONFIG.exists():
        shutil.copy(HERE / "hub.example.json", CONFIG)
    return json.loads(CONFIG.read_text(encoding="utf-8-sig"))

def pc_state(c):
    pc = c["pc"]
    if port_open(pc["host"], pc["agent_port"], 0.5):
        return "on"
    return "waking" if time.time() - wake_sent < pc.get("wake_timeout", 240) else "off"

HOP = {"connection", "keep-alive", "transfer-encoding", "upgrade", "proxy-authenticate",
       "proxy-authorization", "te", "trailers", "host"}

class Handler(BaseHTTPRequestHandler):
    def reply(self, code, body, ctype="application/json"):
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("X-Content-Type-Options", "nosniff")
        if ctype.startswith("text/html"):
            self.send_header("Content-Security-Policy", "default-src 'self'; style-src 'self' 'unsafe-inline'; script-src 'self' 'unsafe-inline'")
        self.end_headers()
        self.wfile.write(body)

    def error_json(self, code, msg):
        self.reply(code, json.dumps({"error": msg}).encode())

    def do_GET(self): self.handle_any("GET")
    def do_POST(self): self.handle_any("POST")

    def handle_any(self, method):
        global wake_sent
        if not client_allowed(self.client_address[0], ALLOW):
            return self.error_json(403, "Client non autorisé")
        if not allowed_host(self.headers.get("Host", "")):
            return self.error_json(403, "Nom d'hôte refusé")
        try:
            c = config()
            path = self.path.split("?")[0]
            if path == "/api/hub/state" and method == "GET":
                return self.reply(200, json.dumps({"state": pc_state(c)}).encode())
            if path == "/api/hub/wake" and method == "POST":
                if self.headers.get_content_type() != "application/json":  # anti-CSRF
                    return self.error_json(415, "JSON attendu")
                self.rfile.read(int(self.headers.get("Content-Length") or 0))
                if pc_state(c) == "on":
                    return self.error_json(409, "Le PC est déjà allumé")
                pc = c["pc"]
                send_wol(pc["mac"], pc.get("broadcast", "255.255.255.255"), pc.get("wol_port", 9))
                wake_sent = time.time()
                return self.reply(200, b"{}")
            if pc_state(c) == "on":
                return self.proxy(method, c["pc"])
            if method == "GET" and path == "/":
                return self.reply(200, (HERE / "wake.html").read_bytes(), "text/html; charset=utf-8")
            self.error_json(503, "PC éteint")
        except (BrokenPipeError, ConnectionResetError):
            pass
        except (OSError, ValueError, KeyError) as e:
            self.error_json(500, str(e))

    def proxy(self, method, pc):
        """Relais vers l'agent, en flux : SSE, Range et gros fichiers passent sans être mis en mémoire."""
        size = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(size) if size else None
        headers = {k: v for k, v in self.headers.items() if k.lower() not in HOP}
        headers["Host"] = f"{pc['host']}:{pc['agent_port']}"
        conn = http.client.HTTPConnection(pc["host"], pc["agent_port"], timeout=600)
        try:
            conn.request(method, self.path, body=body, headers=headers)
            r = conn.getresponse()
        except OSError as e:
            conn.close()
            return self.error_json(502, f"Agent injoignable : {e}")
        try:
            self.send_response(r.status)
            for k, v in r.getheaders():
                if k.lower() not in HOP:
                    self.send_header(k, v)
            self.end_headers()
            while True:
                chunk = r.read1(65536) if hasattr(r, "read1") else r.read(65536)
                if not chunk:
                    break
                self.wfile.write(chunk)
                self.wfile.flush()
        except OSError:
            pass  # navigateur ou agent déconnecté
        finally:
            conn.close()

    def log_message(self, *args): pass

if __name__ == "__main__":
    port = int(os.environ.get("PORT") or config().get("port", 8766))
    print(f"http://localhost:{port}", flush=True)
    ThreadingHTTPServer((HOST, port), Handler).serve_forever()
