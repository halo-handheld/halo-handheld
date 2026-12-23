#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")" && pwd)"

# Prefer the self-contained Rust Setup Wizard (zero Python, zero extract-xiso, direct .iso support).
for CAND in "$ROOT/halo-cook" "$ROOT/bin/halo-cook"; do
  if [ -f "$CAND" ]; then
    chmod +x "$CAND" 2>/dev/null || true
    exec "$CAND" --wizard "$@"
  fi
done

exec python3 "$ROOT/tools/setup_gui.py" "$@"
