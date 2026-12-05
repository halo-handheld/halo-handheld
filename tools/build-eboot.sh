#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"

PROFILE="release"
EXTRA_ARGS=()
for arg in "$@"; do
  case "$arg" in
    --debug) PROFILE="debug" ;;
    --release) PROFILE="release" ;;
    *) EXTRA_ARGS+=("$arg") ;;
  esac
done

CARGO_ARGS=()
if [[ "$PROFILE" == "release" ]]; then
  CARGO_ARGS+=(--release)
fi

(cd "$ROOT/crates/halo-psp" && cargo psp ${CARGO_ARGS[@]+"${CARGO_ARGS[@]}"} ${EXTRA_ARGS[@]+"${EXTRA_ARGS[@]}"})

OUT_DIR="$ROOT/target/mipsel-sony-psp/$PROFILE"
PRX="$OUT_DIR/halo-psp.prx"
SFO="$OUT_DIR/PARAM.SFO"
PBP="$OUT_DIR/EBOOT.PBP"

if [[ -f "$PRX" ]]; then
  mksfo "Halo CE PSP" "$SFO"
  python3 "$ROOT/tools/patch-sfo-memsize.py" "$SFO"
  pack-pbp "$PBP" "$SFO" NULL NULL NULL NULL NULL "$PRX" NULL
  echo "Built $PBP with MEMSIZE=1 (64 MB mode)"
else
  echo "ERROR: $PRX not found"
  exit 1
fi
