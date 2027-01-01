# LM Remote

Deux modes, un même dépôt :
- **agent** (`agent/`, sur le PC) : chat LM Studio, actions (ComfyUI, scripts…) définies dans `agent/actions.json`, veille et arrêt.
- **hub** (`hub/`, sur le NAS, toujours allumé) : réveille le PC (Wake on LAN) et relaie l'agent dès qu'il répond. Voir `docker-compose.hub.yml`.

Réseaux : hub et agent communiquent sur le réseau local (`ALLOW_FROM=192.168.1.0/24` côté agent pour refuser le reste) ; le hub est joint par les terminaux via Tailscale. Le hub doit tourner en `network_mode: host` pour que le paquet magique atteigne le réseau local. Copier `hub/hub.example.json` vers `hub-data/hub.json` et y mettre l'IP et la MAC du PC.

Tests : `python3 -m unittest discover -s tests`.

## Agent

Interface web pour charger, décharger et discuter avec les modèles de LM Studio.
Prérequis : Python 3.8+ et le serveur LM Studio démarré (port 1234).

## Lancer
    python agent/server.py
Ouvrir http://localhost:8765 sur le PC. Depuis un autre appareil : http://IP_DU_PC:8765 ou via Tailscale.

## Au démarrage
- Windows : `powershell -ExecutionPolicy Bypass -File scripts/installer-demarrage-windows.ps1`
- Linux : `sh scripts/installer-demarrage-linux.sh`
- LM Studio doit aussi démarrer son serveur à l'ouverture de session (réglage dans l'application, ou `lms server start`).

## Réglages (variables d'environnement)
`PORT` (8765), `HOST` (0.0.0.0), `LM_URL` (http://127.0.0.1:1234), `LM_API_TOKEN` si l'authentification LM Studio est activée.

## Sécurité
Aucun mot de passe : tout appareil du réseau local ou du VPN peut ouvrir l'application. `HOST=127.0.0.1` la limite au PC et aux relais locaux (Tailscale). Ne pas ouvrir le port sur la box.
« Serve on Local Network » n'est pas nécessaire dans LM Studio : seul ce serveur lui parle.

Linux avec jeton : ajouter `Environment=LM_API_TOKEN=...` sous `[Service]` dans `~/.config/systemd/user/lm-remote.service`, puis `systemctl --user daemon-reload && systemctl --user restart lm-remote`.
Windows avec jeton : créer la variable d’environnement utilisateur `LM_API_TOKEN`, puis rouvrir la session.

## Actions
Adapter `agent/actions.json` (créé au premier lancement à partir de `actions.example.json`, chemins avec des `/`). Par action : `id`, `name`, `command`, `cwd` ; facultatifs : `health` (`host`, `port`), `url`, `output`, `stop` (commande d'arrêt), `oneshot`, `confirm`.
Le navigateur n'envoie qu'un identifiant : toute commande vient de ce fichier. L'application n'arrête que les processus qu'elle a lancés.
L'interface actuelle n'affiche que l'action `comfyui` ; une interface générique est à faire.

## Chat
- Réflexion : les choix proposés sont ceux que le modèle déclare.
- Images : disponibles avec un modèle compatible vision.
- Historique : dossier `conversations/` sur le PC.
- La réponse est générée sur le PC : fermer la page ou verrouiller le téléphone ne l'interrompt pas, et on la retrouve en cours en revenant.
- Contexte : taille choisie au chargement du modèle. La barre d'état indique les tokens utilisés et prévient quand le contexte est presque plein.
- Tools : les serveurs de `~/.lmstudio/mcp.json` (autre emplacement : variable `MCP_JSON`). Dans LM Studio :
  activer « Require Authentication » et « Allow calling servers from mcp.json », créer un jeton autorisé à les appeler,
  le définir dans `LM_API_TOKEN`. Les appels s'exécutent sans demande de confirmation.

## Mise à jour
Remplacer les fichiers, garder `actions.json` et `conversations/`, puis redémarrer LM Remote (ou la session).

Bibliothèques incluses : marked et DOMPurify (licences dans `static/`).
