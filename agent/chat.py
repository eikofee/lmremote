"""Conversations enregistrées sur le serveur et relais vers /api/v1/chat de LM Studio."""
import json, os, queue, re, threading, time, urllib.request, urllib.error
from pathlib import Path

HERE = Path(__file__).resolve().parent
DATA = HERE / "conversations"
MCP_JSON = Path(os.environ.get("MCP_JSON") or Path.home() / ".lmstudio" / "mcp.json")
ID = re.compile(r"^[0-9a-f]{24}$")
live = {}  # id -> Live : génération en cours, suivie par les navigateurs connectés
guard = threading.Lock()

class Live:
    def __init__(self, conv):
        self.conv, self.subs, self.stop = conv, [], threading.Event()
        self.answer = {"role": "assistant", "text": "", "reasoning": "", "tools": []}

    def publish(self, event):
        for q in self.subs:
            q.put(event)

def path(cid):
    if not isinstance(cid, str) or not ID.match(cid):
        raise ValueError("Identifiant invalide")
    return DATA / f"{cid}.json"

def read(cid):
    return json.loads(path(cid).read_text(encoding="utf-8"))

def write(cid, conv):
    write_raw(cid, json.dumps(conv, ensure_ascii=False))

def write_raw(cid, text):
    DATA.mkdir(exist_ok=True)
    tmp = path(cid).with_suffix(".tmp")
    tmp.write_text(text, encoding="utf-8")
    os.replace(tmp, path(cid))

def listing():
    out = []
    for f in sorted(DATA.glob("*.json"), key=lambda p: p.stat().st_mtime, reverse=True):
        try:
            out.append({"id": f.stem, "title": json.loads(f.read_text(encoding="utf-8"))["title"]})
        except (OSError, ValueError, KeyError):
            pass
    return {"chats": out}

def get(cid):
    with guard:
        if cid in live:
            conv = json.loads(json.dumps(live[cid].conv))
            messages = [m for m, orig in zip(conv["messages"], live[cid].conv["messages"]) if orig is not live[cid].answer]
            return {"messages": messages, "busy": True}
    conv = read(cid)
    return {"messages": conv["messages"], "error": conv.get("error"), "busy": False}

def delete(cid):
    with guard:
        if cid in live:
            raise RuntimeError("Génération en cours dans cette conversation")
        path(cid).unlink(missing_ok=True)

def stop(cid):
    with guard:
        if cid in live:
            live[cid].stop.set()

def subscribe(cid):
    """Réponse en cours et file des événements suivants, ou None si rien n'est en cours."""
    path(cid)
    with guard:
        state = live.get(cid)
        if not state:
            return None
        q = queue.Queue()
        state.subs.append(q)
        return json.loads(json.dumps(state.answer)), q

def unsubscribe(cid, q):
    with guard:
        if cid in live and q in live[cid].subs:
            live[cid].subs.remove(q)

def tools():
    result = {"tools": [], "path": str(MCP_JSON)}
    try:
        servers = json.loads(MCP_JSON.read_text(encoding="utf-8-sig")).get("mcpServers", {})
        result["tools"] = [f"mcp/{name}" for name in servers]
    except FileNotFoundError:
        pass
    except (OSError, ValueError, AttributeError) as e:
        result["error"] = f"mcp.json illisible : {e}"
    return result

def transcript(messages):
    """Reprise d'une conversation que LM Studio ne peut pas prolonger (arrêt, erreur, purge)."""
    *past, last = messages
    lines = [("Utilisateur : " if m["role"] == "user" else "Assistant : ") + m["text"] for m in past]
    text = ("Historique de notre conversation :\n" + "\n\n".join(lines) +
            "\n\nNouveau message de l'utilisateur :\n" + last["text"]) if past else last["text"]
    return payload_input(text, last.get("images", []))

def payload_input(text, images):
    if not images:
        return text
    items = [{"type": "text", "content": text}] if text else []
    return items + [{"type": "image", "data_url": u} for u in images]

def start(body, lm_url, token):
    """Lance la réponse en arrière-plan : elle continue et s'enregistre sans navigateur connecté."""
    cid = body.get("id")
    path(cid)
    text, images = str(body.get("text", "")), body.get("images") or []
    if not all(isinstance(u, str) and u.startswith("data:image/") for u in images):
        raise ValueError("Image invalide")
    chosen = body.get("tools") or []
    if not set(chosen) <= set(tools()["tools"]):
        raise ValueError("Tool inconnu")
    with guard:
        if cid in live:
            raise RuntimeError("Une réponse est déjà en cours")
        try:
            conv = read(cid)
        except FileNotFoundError:
            conv = {"title": (text.strip().splitlines() or ["Image"])[0][:60], "messages": [], "response_id": None}
        state = live[cid] = Live(conv)
    try:
        conv["messages"].append({"role": "user", "text": text, "images": images})
        request = {"model": body["model"], "stream": True}
        if body.get("reasoning"):
            request["reasoning"] = body["reasoning"]
        if chosen:
            request["integrations"] = chosen

        def call(previous):
            data = dict(request)
            if previous:
                data.update(previous_response_id=previous, input=payload_input(text, images))
            else:
                data["input"] = transcript(conv["messages"])
            req = urllib.request.Request(lm_url + "/api/v1/chat", data=json.dumps(data).encode(),
                                         headers={"Content-Type": "application/json"})
            if token:
                req.add_header("Authorization", "Bearer " + token)
            return urllib.request.urlopen(req, timeout=600)

        previous = conv.get("response_id")
        try:
            try:
                response = call(previous)
            except urllib.error.HTTPError:
                if not previous:
                    raise
                response = call(None)
        except urllib.error.HTTPError as e:
            raise RuntimeError(f"LM Studio {e.code} : {e.read().decode(errors='replace')[:500]}")
    except BaseException:
        with guard:
            live.pop(cid, None)
            state.publish(None)
        raise
    with guard:
        conv["messages"].append(state.answer)
        conv.update(response_id=None, error=None)
    write(cid, conv)
    threading.Thread(target=worker, args=(cid, state, response), daemon=True).start()

FORWARD = {"message.delta", "reasoning.delta", "prompt_processing.progress", "model_load.progress"}

def worker(cid, state, response):
    conv, answer, saved = state.conv, state.answer, time.monotonic()
    try:
        with response:
            for line in response:
                if state.stop.is_set():
                    break
                if not line.startswith(b"data:"):
                    continue
                event = json.loads(line[5:])
                kind = event.get("type")
                with guard:
                    if kind == "message.delta":
                        answer["text"] += event["content"]
                    elif kind == "reasoning.delta":
                        answer["reasoning"] += event["content"]
                    elif kind == "tool_call.success":
                        tool = {"name": event["tool"], "args": event.get("arguments"),
                                "output": str(event.get("output", ""))[:20000]}
                        answer["tools"].append(tool)
                        state.publish({"type": "tool", "tool": tool})
                    elif kind == "tool_call.failure":
                        tool = {"name": event.get("metadata", {}).get("tool_name", "tool"),
                                "args": event.get("arguments"), "error": event.get("reason")}
                        answer["tools"].append(tool)
                        state.publish({"type": "tool", "tool": tool})
                    elif kind == "error":
                        conv["error"] = event.get("error", {}).get("message", "Erreur LM Studio")
                        state.publish({"type": "error", "message": conv["error"]})
                    elif kind == "chat.end":
                        result = event.get("result", {})
                        answer["stats"] = result.get("stats")
                        if not conv["error"]:
                            conv["response_id"] = result.get("response_id")
                    if kind in FORWARD:
                        state.publish(event)
                if time.monotonic() - saved > 5:  # sauvegarde régulière en cas de coupure
                    with guard:
                        snapshot = json.dumps(conv, ensure_ascii=False)
                    write_raw(cid, snapshot)
                    saved = time.monotonic()
    except (OSError, ValueError) as e:
        conv["error"] = f"Connexion à LM Studio interrompue : {e}"
    finally:
        with guard:
            snapshot = json.dumps(conv, ensure_ascii=False)
        write_raw(cid, snapshot)
        with guard:
            live.pop(cid, None)
            state.publish(None)
