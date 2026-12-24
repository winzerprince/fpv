#!/bin/sh
# Install fpv for the current user (no root needed).
# Run from the unpacked release folder, or pass the path to the fpv binary.
set -eu
here=$(dirname "$0")
bin=${1:-$here/fpv}
[ -x "$bin" ] || { echo "fpv binary not found at $bin" >&2; exit 1; }

mkdir -p "$HOME/.local/bin" "$HOME/.local/share/applications"
install -m 755 "$bin" "$HOME/.local/bin/fpv"
install -m 644 "$here/fpv.desktop" "$HOME/.local/share/applications/fpv.desktop"
# Lets file managers offer "Open with fpv". Harmless if the tool is missing.
update-desktop-database "$HOME/.local/share/applications" 2>/dev/null || true

echo "Installed: $HOME/.local/bin/fpv"
case ":$PATH:" in
  *":$HOME/.local/bin:"*) ;;
  *) echo "Note: add $HOME/.local/bin to your PATH to run 'fpv' by name." ;;
esac
