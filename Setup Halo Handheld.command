#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")" && pwd)"

# Prefer the self-contained Rust Setup Wizard (zero Python, zero extract-xiso, direct .iso support).
for CAND in "$ROOT/halo-cook" "$ROOT/bin/halo-cook"; do
  if [ -f "$CAND" ]; then
    # Clear macOS Gatekeeper quarantine flag so unsigned release downloads launch smoothly.
    xattr -dr com.apple.quarantine "$CAND" 2>/dev/null || true
    chmod +x "$CAND" 2>/dev/null || true
    exec "$CAND" --wizard "$@"
  fi
done

exec python3 "$ROOT/tools/setup_gui.py" "$@"
