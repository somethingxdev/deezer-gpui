#!/bin/sh
set -eu
cd "$(dirname "$0")"
data=${XDG_DATA_HOME:-"$HOME/.local/share"}
bin="$HOME/.local/bin/reezer"
desktop="$data/applications/reezer.desktop"
install -Dm755 reezer "$bin"
install -Dm644 app-icon.png "$data/icons/reezer.png"
mkdir -p "$data/applications"
exec_path=$(printf '%s' "$bin" | sed 's/[\\"`$]/\\\\&/g; s/%/%%/g')
cat > "$desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Reezer
Exec="$exec_path"
Icon=reezer
StartupWMClass=reezer
Terminal=false
Categories=AudioVideo;Audio;Player;
EOF
echo "Installed Reezer in $bin"
