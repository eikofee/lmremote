# LM Remote

Télécommande web d'un PC depuis le téléphone : réveil (Wake on LAN), services lancés à la demande (ComfyUI, scripts…), chat LM Studio, veille et arrêt.
Un seul binaire Rust, deux modes :

- `lmremote agent` sur le **PC** : interface, chat LM Studio, services, veille/arrêt.
- `lmremote hub` sur le **NAS** (toujours allumé) : réveille le PC et relaie l'agent dès qu'il répond.

Réseaux : hub et agent se parlent sur le réseau local ; le hub est joint par les terminaux via Tailscale. Pas de mot de passe : l'agent peut être limité au réseau local avec `ALLOW_FROM=192.168.1.0/24`. Les `POST` exigent du JSON (anti-CSRF) et l'en-tête `Host` est filtré (anti DNS rebinding).

## Compiler
`cargo build --release` → `target/release/lmremote`. Tests : `cargo test`.

## Agent (PC)
`lmremote agent [--dir DOSSIER]`, puis http://localhost:8765. Variables : `PORT`, `HOST`, `LM_URL` (http://127.0.0.1:1234), `LM_API_TOKEN`, `MCP_JSON`, `ALLOW_FROM`, `AGENT_NAME`.
Le dossier de données contient `services/`, `conversations/` et `logs/`. Démarrage à l'ouverture de session : `scripts/installer-demarrage-windows.ps1` ou `scripts/installer-demarrage-linux.sh`, avec le binaire à côté de `scripts/`.

### Services : un fichier JSON = un service
`services/<id>.json` (l'exemple ComfyUI est créé au premier lancement, chemins avec des `/`) :
```json
{"name": "ComfyUI", "cwd": "C:/ComfyUI_windows_portable",
 "command": ["cmd", "/c", "run_nvidia_gpu.bat"],
 "health": {"host": "127.0.0.1", "port": 3000}, "url": "",
 "folders": [{"name": "Output", "path": "C:/ComfyUI_windows_portable/ComfyUI/output", "write": true}]}
```
Facultatifs : `health` (sinon actif tant que le processus vit), `url`, `folders` (explorateur, voir plus bas), `stop` (commande d'arrêt, sinon arbre de processus), `oneshot`, `confirm`. Le navigateur n'envoie qu'un identifiant : toute commande vient de ces fichiers. Un fichier invalide est signalé sans bloquer les autres. `GET /api/manifest` liste les services, le chat et la veille/arrêt.
L'onglet Services affiche une carte par service : démarrer/arrêter, lien, journal et explorateur de fichiers.

### Explorateur de fichiers
`folders` liste les dossiers accessibles (`name`, `path`, `write`). Seuls ces dossiers sont visibles : rien ne peut en sortir (liens symboliques et `..` compris). Par défaut en lecture seule (liste, aperçu, téléchargement) ; `"write": true` autorise renommer (même dossier, sans écraser) et supprimer (fichier ou dossier vide, jamais de suppression récursive). Les fichiers qui ne sont pas des médias sont toujours servis en téléchargement, jamais affichés dans la page.

## Hub (NAS)
`docker compose up -d` (voir `docker-compose.yml`) : l'image `ghcr.io/eikofee/lmremote` est construite par GitHub Actions (amd64 et arm64) à chaque push sur `main`. Au premier push, rendre le paquet public dans GitHub (Packages → réglages) ou faire `docker login ghcr.io` sur le NAS. `network_mode: host` est obligatoire : le broadcast Wake on LAN n'atteint pas le réseau local depuis un réseau bridge. Copier `hub.example.json` vers `hub-data/hub.json` et y mettre l'IP et la MAC du PC. Le relais Tailscale vise `127.0.0.1:8766`.

## Prérequis Wake on LAN
BIOS : Wake on LAN activé. Carte réseau : « Wake on Magic Packet ». Windows : démarrage rapide désactivé. Connexion filaire. Après un réveil, la session Windows doit s'ouvrir seule pour que l'agent démarre.

Bibliothèques incluses dans l'interface : marked et DOMPurify (licences dans `ui/static/`).
