#!/usr/bin/env bash
# Build & run Franchise (Linux / WSL). Run from anywhere.
#   PROFILE=debug ./run.sh     faster compile, slower engine
#   SKIP_UI=1 ./run.sh         reuse the existing ui/dist build
set -e
cd "$(dirname "$0")"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/gridiron-target}"
PROFILE="${PROFILE:-release}"

if [ -z "$SKIP_UI" ]; then
  NODE_MAJOR=$(node -v 2>/dev/null | sed 's/^v\([0-9]*\).*/\1/')
  if [ "${NODE_MAJOR:-0}" -lt 20 ]; then
    echo "note: node >= 20 not found here, skipping the UI build (run.ps1 builds it with Windows node)."
  else
    npm --prefix ui install
    npm --prefix ui run build
  fi
fi

if [ "$PROFILE" = "release" ]; then
  cargo build --release -p gridiron-server
else
  cargo build -p gridiron-server
fi
exec "$CARGO_TARGET_DIR/$PROFILE/gridiron"
