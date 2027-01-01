"""Hub + agent réels, sur des ports libres, avec un récepteur UDP pour le paquet magique.
Lancer : python3 -m unittest discover -s tests"""
import json, os, socket, subprocess, sys, tempfile, time, unittest, urllib.request, urllib.error
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MAC = "AA:BB:CC:DD:EE:FF"

def free_port(kind=socket.SOCK_STREAM):
    with socket.socket(socket.AF_INET, kind) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]

def call(port, path, body=None, host=None):
    req = urllib.request.Request(f"http://127.0.0.1:{port}{path}", method="POST" if body is not None else "GET",
                                 data=json.dumps(body).encode() if body is not None else None,
                                 headers={"Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(req, timeout=10) as r:
            return r.status, r.read()
    except urllib.error.HTTPError as e:
        return e.code, e.read()

def wait_port(port):
    for _ in range(50):
        with socket.socket() as s:
            if s.connect_ex(("127.0.0.1", port)) == 0:
                return
        time.sleep(0.1)
    raise RuntimeError("serveur non démarré")

class Stack(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory()
        t = Path(cls.tmp.name)
        cls.agent_port, cls.hub_port = free_port(), free_port()
        cls.udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        cls.udp.bind(("127.0.0.1", 0)); cls.udp.settimeout(3)
        (t / "actions.json").write_text(json.dumps({"actions": [
            {"id": "sleeper", "name": "Sleeper", "command": [sys.executable, "-c", "import time; time.sleep(60)"]}]}))
        (t / "hub.json").write_text(json.dumps({"pc": {
            "host": "127.0.0.1", "agent_port": cls.agent_port, "mac": MAC,
            "broadcast": "127.0.0.1", "wol_port": cls.udp.getsockname()[1]}}))
        env = {**os.environ, "HOST": "127.0.0.1", "PYTHONDONTWRITEBYTECODE": "1"}
        cls.hub = subprocess.Popen([sys.executable, "-I", str(ROOT / "hub/hub.py")],
                                   env={**env, "PORT": str(cls.hub_port), "HUB_CONFIG": str(t / "hub.json")})
        cls.agent = None
        cls.tmpdir = t; cls.env = env
        wait_port(cls.hub_port)

    @classmethod
    def tearDownClass(cls):
        for p in (cls.hub, cls.agent):
            if p: p.terminate(); p.wait(5)
        cls.udp.close(); cls.tmp.cleanup()

    def start_agent(self, **extra):
        type(self).agent = subprocess.Popen([sys.executable, str(ROOT / "agent/server.py")],
            env={**self.env, "PORT": str(self.agent_port), "ACTIONS_CONFIG": str(self.tmpdir / "actions.json"), **extra})
        wait_port(self.agent_port)

    def test_1_pc_off_then_wake(self):
        self.assertEqual(json.loads(call(self.hub_port, "/api/hub/state")[1])["state"], "off")
        self.assertIn(b"R\xc3\xa9veiller", call(self.hub_port, "/")[1])
        self.assertEqual(call(self.hub_port, "/api/manifest")[0], 503)
        self.assertEqual(call(self.hub_port, "/api/hub/wake", {})[0], 200)
        packet, _ = self.udp.recvfrom(2048)
        self.assertEqual(packet, b"\xff" * 6 + bytes.fromhex(MAC.replace(":", "")) * 16)
        self.assertEqual(json.loads(call(self.hub_port, "/api/hub/state")[1])["state"], "waking")

    def test_2_agent_on_relayed(self):
        self.start_agent()
        self.assertEqual(json.loads(call(self.hub_port, "/api/hub/state")[1])["state"], "on")
        self.assertIn(b"LM Remote", call(self.hub_port, "/")[1])
        manifest = json.loads(call(self.hub_port, "/api/manifest")[1])
        self.assertEqual(manifest["services"]["power"], ["sleep", "shutdown"])
        self.assertEqual(manifest["services"]["actions"][0]["id"], "sleeper")
        self.assertEqual(call(self.hub_port, "/api/actions/sleeper/start", {})[0], 200)
        self.assertEqual(json.loads(call(self.hub_port, "/api/actions/sleeper/status")[1])["state"], "running")
        self.assertEqual(call(self.hub_port, "/api/actions/sleeper/stop", {})[0], 200)
        self.assertEqual(json.loads(call(self.hub_port, "/api/actions/sleeper/status")[1])["state"], "stopped")
        self.assertEqual(call(self.hub_port, "/api/actions/inconnue/status")[0], 404)
        self.assertEqual(call(self.hub_port, "/api/power/nimporte", {})[0], 404)

    def test_3_agent_allow_from(self):
        type(self).agent.terminate(); type(self).agent.wait(5)
        self.start_agent(ALLOW_FROM="10.0.0.0/8")
        self.assertEqual(call(self.agent_port, "/api/manifest")[0], 403)

if __name__ == "__main__":
    unittest.main()
