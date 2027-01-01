#!/bin/sh
# Service systemd utilisateur pour l'agent
set -e
DIR=$(cd "$(dirname "$0")" && pwd)
BIN="$DIR/../lmremote"; [ -x "$BIN" ] || BIN="$DIR/../target/release/lmremote"
mkdir -p "$HOME/.config/systemd/user" "$HOME/.local/share/lmremote"
cat > "$HOME/.config/systemd/user/lm-remote.service" <<UNIT
[Unit]
Description=LM Remote (agent)
[Service]
ExecStart=$BIN agent --dir $HOME/.local/share/lmremote
Restart=on-failure
[Install]
WantedBy=default.target
UNIT
systemctl --user daemon-reload
systemctl --user enable --now lm-remote
echo "Installe. http://localhost:8765"
