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
  # Keep the PSP binary below the PRX cap and within MIPS branch range.
  export CARGO_PROFILE_RELEASE_OPT_LEVEL="${CARGO_PROFILE_RELEASE_OPT_LEVEL:-s}"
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
ICON1="$ROOT/crates/halo-psp/assets/ICON1.PMF"
PIC1="$ROOT/crates/halo-psp/assets/PIC1.PNG"
[[ -f "$ICON0" ]] || ICON0="NULL"
[[ -f "$ICON1" ]] || ICON1="NULL"
[[ -f "$PIC1" ]] || PIC1="NULL"

if [[ -f "$PRX" ]]; then
  DISC_VER="$(python3 -c '
import re, pathlib, sys
text = pathlib.Path(sys.argv[1]).read_text(encoding="utf-8")
m = re.search(r"pub const GAME_VERSION:\s*GameVersion\s*=\s*GameVersion\s*\{([^}]+)\}", text)
assert m, "GAME_VERSION not found"
body = m.group(1)
major = int(re.search(r"major:\s*(\d+)", body).group(1))
minor = int(re.search(r"minor:\s*(\d+)", body).group(1))
patch = int(re.search(r"patch:\s*(\d+)", body).group(1))
print(f"{major}.{minor}{patch}")
' "$ROOT/crates/halo-net/src/lobby/content.rs")"
  # Match adhocctl product + stamped DISC_VERSION on every build so XMB Game Info matches GAME_VERSION.
  mksfo --bare -s TITLE="Halo Handheld" -s DISC_ID=HBMP00001 -s CATEGORY=MG \
    -s DISC_VERSION="$DISC_VER" -s PSP_SYSTEM_VER=1.00 -d BOOTABLE=1 -d PARENTAL_LEVEL=1 \
    -d REGION=32768 "Halo Handheld" "$SFO"
  python3 "$ROOT/tools/patch-sfo-memsize.py" "$SFO"
  pack-pbp "$PBP" "$SFO" "$ICON0" "$ICON1" NULL "$PIC1" NULL "$PRX" NULL
  echo "Built $PBP with MEMSIZE=1 (64 MB mode), DISC_VERSION=$DISC_VER, ICON0=$ICON0, ICON1=$ICON1, PIC1=$PIC1"
else
  echo "ERROR: $PRX not found"
  exit 1
fi
