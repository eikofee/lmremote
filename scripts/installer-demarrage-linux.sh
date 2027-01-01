#!/bin/sh
# Service systemd utilisateur
set -e
DIR=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$HOME/.config/systemd/user"
cat > "$HOME/.config/systemd/user/lm-remote.service" <<UNIT
[Unit]
Description=LM Remote
[Service]
ExecStart=$(command -v python3) "$DIR/../agent/server.py"
Restart=on-failure
[Install]
WantedBy=default.target
UNIT
systemctl --user daemon-reload
systemctl --user enable --now lm-remote
echo "Installe. http://localhost:8765"
