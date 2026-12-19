#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"

PROFILE="release"
BUILD_DIR="$ROOT/target"
REPACK_ONLY=0
DUEL=0
EXTRA_ARGS=()
for arg in "$@"; do
  case "$arg" in
    --duel) DUEL=1 ;;
    --duel-trace)
      DUEL=1
      BUILD_DIR="$ROOT/target/ppsspp-pair/build"
      export CARGO_TARGET_DIR="$BUILD_DIR"
      EXTRA_ARGS+=("--features" "duel-trace") ;;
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

OUT_DIR="$BUILD_DIR/mipsel-sony-psp/$PROFILE"
PRX="$OUT_DIR/halo-psp.prx"
SFO="$OUT_DIR/PARAM.SFO"
PBP="$OUT_DIR/EBOOT.PBP"

ICON0="$ROOT/crates/halo-psp/assets/ICON0.PNG"
PIC1="$ROOT/crates/halo-psp/assets/PIC1.PNG"
[[ -f "$ICON0" ]] || ICON0="NULL"
[[ -f "$PIC1" ]] || PIC1="NULL"

if [[ -f "$PRX" ]]; then
  if [[ "$DUEL" -eq 1 ]]; then
    # Match adhocctl's product on both isolated test devices.
    mksfo --bare -s TITLE="Halo Handheld" -s DISC_ID=HBMP00001 -s CATEGORY=MG \
      -s DISC_VERSION=1.00 -s PSP_SYSTEM_VER=1.00 -d BOOTABLE=1 -d PARENTAL_LEVEL=1 \
      -d REGION=32768 "Halo Handheld" "$SFO"
  else
    mksfo "Halo Handheld" "$SFO"
  fi
  python3 "$ROOT/tools/patch-sfo-memsize.py" "$SFO"
  pack-pbp "$PBP" "$SFO" "$ICON0" NULL NULL "$PIC1" NULL "$PRX" NULL
  echo "Built $PBP with MEMSIZE=1 (64 MB mode), ICON0=$ICON0, PIC1=$PIC1"
else
  echo "ERROR: $PRX not found"
  exit 1
fi
