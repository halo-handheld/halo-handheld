#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"

PROFILE="release"
REPACK_ONLY=0
EXTRA_ARGS=()
for arg in "$@"; do
  case "$arg" in
    --debug) PROFILE="debug" ;;
    --release) PROFILE="release" ;;
    --repack-only) REPACK_ONLY=1 ;;
    *) EXTRA_ARGS+=("$arg") ;;
  esac
done

CARGO_ARGS=()
if [[ "$PROFILE" == "release" ]]; then
  CARGO_ARGS+=(--release)
fi

if [[ "$REPACK_ONLY" -eq 0 ]]; then
  (cd "$ROOT/crates/halo-psp" && cargo psp ${CARGO_ARGS[@]+"${CARGO_ARGS[@]}"} ${EXTRA_ARGS[@]+"${EXTRA_ARGS[@]}"})
fi

OUT_DIR="$ROOT/target/mipsel-sony-psp/$PROFILE"
PRX="$OUT_DIR/halo-psp.prx"
SFO="$OUT_DIR/PARAM.SFO"
PBP="$OUT_DIR/EBOOT.PBP"

ICON0="$ROOT/crates/halo-psp/assets/ICON0.PNG"
PIC1="$ROOT/crates/halo-psp/assets/PIC1.PNG"
[[ -f "$ICON0" ]] || ICON0="NULL"
[[ -f "$PIC1" ]] || PIC1="NULL"

if [[ -f "$PRX" ]]; then
  mksfo "Halo Handheld" "$SFO"
  python3 "$ROOT/tools/patch-sfo-memsize.py" "$SFO"
  pack-pbp "$PBP" "$SFO" "$ICON0" NULL NULL "$PIC1" NULL "$PRX" NULL
  echo "Built $PBP with MEMSIZE=1 (64 MB mode), ICON0=$ICON0, PIC1=$PIC1"
else
  echo "ERROR: $PRX not found"
  exit 1
fi
