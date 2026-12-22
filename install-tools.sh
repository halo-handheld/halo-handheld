#!/usr/bin/env bash
# Halo Handheld — One-Command Build Tools Installer (macOS / Linux / Windows WSL2 Ubuntu)
#
# Installs everything needed to cook your own Xbox Halo CE .map files and build EBOOT.PBP:
#   1. OS compiler & build tools (Xcode CLT on macOS, build-essential/git/python3/curl on Linux)
#   2. Rust (rustup) + the pinned nightly toolchain from rust-toolchain.toml
#   3. cargo-psp
#   4. Official prebuilt PSPDEV toolchain (mksfo, pack-pbp) into ~/pspdev + shell PATH setup
#
# Usage:
#   ./install-tools.sh           # Install any missing build tools
#   ./install-tools.sh --check   # Verify what is already installed (no changes)

set -euo pipefail

ROOT="$(cd "$(dirname "$0")" && pwd)"
CHECK_ONLY=0
COOK_ONLY=0
for arg in "$@"; do
  case "$arg" in
    --check|--dry-run) CHECK_ONLY=1 ;;
    --cook-only|--no-psp) COOK_ONLY=1 ;;
    -h|--help)
      echo "Usage: ./install-tools.sh [--cook-only] [--check]"
      echo "  --cook-only  Install only OS tools + Rust (skip cargo-psp & PSPDEV; use with prebuilt EBOOT.PBP)"
      echo "  --check      Verify what is already installed (no changes)"
      exit 0
      ;;
    *)
      echo "Unknown option: $arg (use --cook-only, --check, or --help)" >&2
      exit 1
      ;;
  esac
done

PSPDEV_DIR="${PSPDEV:-$HOME/pspdev}"
export PATH="$HOME/.cargo/bin:$PSPDEV_DIR/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"

OS="$(uname -s)"
ARCH="$(uname -m)"

say()  { printf "\n==> %s\n" "$*"; }
ok()   { printf "  [OK] %s\n" "$*"; }
warn() { printf "  [!]  %s\n" "$*"; }
fail() { printf "  [ERROR] %s\n" "$*" >&2; exit 1; }

printf "==========================================================\n"
printf "  Halo Handheld — Build Tools Installer (%s / %s)\n" "$OS" "$ARCH"
printf "==========================================================\n"

case "$OS" in
  Darwin|Linux) ;;
  *)
    fail "Unsupported OS '$OS'. On Windows 10/11, install WSL2 Ubuntu ('wsl --install' in Admin PowerShell) and run ./install-tools.sh inside Ubuntu."
    ;;
esac

# ── Step 1: OS Prerequisites ─────────────────────────────────────────────────
say "Step 1/4: Checking OS build tools..."
if [[ "$OS" == "Darwin" ]]; then
  if xcode-select -p >/dev/null 2>&1; then
    ok "Xcode Command Line Tools installed ($(xcode-select -p))"
  elif [[ "$CHECK_ONLY" -eq 1 ]]; then
    warn "Xcode Command Line Tools NOT installed (run: xcode-select --install)"
  else
    warn "Triggering Apple Xcode Command Line Tools installer..."
    xcode-select --install || true
    echo ""
    echo "  Please click 'Install' in the macOS popup window, wait for it to finish,"
    echo "  and then re-run:  ./install-tools.sh"
    exit 0
  fi
  if ! command -v python3 >/dev/null 2>&1; then
    fail "python3 not found after Xcode CLT check. Install Python 3 and re-run."
  fi
  ok "python3 & curl available"
else
  MISSING_PKGS=()
  command -v cc >/dev/null 2>&1 || MISSING_PKGS+=(build-essential)
  command -v git >/dev/null 2>&1 || MISSING_PKGS+=(git)
  command -v python3 >/dev/null 2>&1 || MISSING_PKGS+=(python3)
  command -v pkg-config >/dev/null 2>&1 || MISSING_PKGS+=(pkg-config)
  command -v curl >/dev/null 2>&1 || MISSING_PKGS+=(curl)
  command -v tar >/dev/null 2>&1 || MISSING_PKGS+=(tar)
  if [[ ${#MISSING_PKGS[@]} -eq 0 ]]; then
    ok "Linux build tools already installed (cc, git, python3, pkg-config, curl, tar)"
  elif [[ "$CHECK_ONLY" -eq 1 ]]; then
    warn "Missing Linux tools: ${MISSING_PKGS[*]}"
  else
    if command -v apt-get >/dev/null 2>&1; then
      sudo apt-get update
      sudo apt-get install -y build-essential git python3 pkg-config curl tar gzip ca-certificates
    elif command -v dnf >/dev/null 2>&1; then
      sudo dnf install -y @development-tools git python3 pkgconf-pkg-config curl tar gzip
    elif command -v pacman >/dev/null 2>&1; then
      sudo pacman -Sy --noconfirm base-devel git python pkgconf curl tar gzip
    else
      fail "Could not detect apt-get/dnf/pacman. Please install: ${MISSING_PKGS[*]}"
    fi
    ok "Installed Linux build tools"
  fi
fi

# ── Step 2: Rust (rustup) + Workspace Toolchain ───────────────────────────────
say "Step 2/4: Checking Rust (rustup)..."
if [[ -f "$HOME/.cargo/env" ]]; then
  # shellcheck disable=SC1091
  source "$HOME/.cargo/env"
fi
if command -v rustup >/dev/null 2>&1; then
  ok "rustup installed ($(rustup --version 2>/dev/null | head -n1))"
elif [[ "$CHECK_ONLY" -eq 1 ]]; then
  warn "rustup NOT installed"
else
  echo "  Installing Rust via rustup..."
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
  # shellcheck disable=SC1091
  source "$HOME/.cargo/env"
  ok "rustup installed"
fi

if command -v rustc >/dev/null 2>&1; then
  if [[ "$COOK_ONLY" -eq 1 ]]; then
    ok "Rust ready ($(cd / && rustc --version))"
  elif [[ "$CHECK_ONLY" -eq 0 && -f "$ROOT/rust-toolchain.toml" ]]; then
    # Running rustc inside the repo triggers rustup to fetch the exact pinned nightly + rust-src.
    RUST_VER="$(cd "$ROOT" && rustc --version)"
    ok "Workspace Rust toolchain ready ($RUST_VER)"
  else
    ok "rustc available ($(rustc --version))"
  fi
fi

# ── Step 3: cargo-psp ────────────────────────────────────────────────────────
if [[ "$COOK_ONLY" -eq 1 ]]; then
  say "Step 3/4: Skipping cargo-psp (--cook-only mode; using prebuilt EBOOT.PBP)"
  say "Step 4/4: Skipping PSPDEV (--cook-only mode; using prebuilt EBOOT.PBP)"
else
say "Step 3/4: Checking cargo-psp..."
if command -v cargo-psp >/dev/null 2>&1; then
  ok "cargo-psp installed ($(command -v cargo-psp))"
elif [[ "$CHECK_ONLY" -eq 1 ]]; then
  warn "cargo-psp NOT installed (run: cargo install cargo-psp)"
else
  echo "  Installing cargo-psp (this takes ~1-2 minutes)..."
  cargo install cargo-psp
  ok "cargo-psp installed ($(command -v cargo-psp))"
fi

# ── Step 4: PSPDEV (mksfo, pack-pbp) ─────────────────────────────────────────
say "Step 4/4: Checking PSPDEV (mksfo & pack-pbp)..."
find_pspdev_bin() {
  for cand in "$PSPDEV_DIR/bin" "$HOME/pspdev/bin" "/opt/pspdev/bin" "/usr/local/pspdev/bin"; do
    if [[ -x "$cand/mksfo" && -x "$cand/pack-pbp" ]]; then
      echo "$cand"
      return 0
    fi
  done
  if command -v mksfo >/dev/null 2>&1 && command -v pack-pbp >/dev/null 2>&1; then
    dirname "$(command -v mksfo)"
    return 0
  fi
  return 1
}

if FOUND_BIN="$(find_pspdev_bin)"; then
  ok "PSPDEV installed ($FOUND_BIN)"
  PSPDEV_DIR="$(dirname "$FOUND_BIN")"
elif [[ "$CHECK_ONLY" -eq 1 ]]; then
  warn "PSPDEV NOT installed (mksfo / pack-pbp missing)"
else
  echo "  Resolving latest official PSPDEV prebuilt release for $OS / $ARCH..."
  PSPDEV_URL="$(python3 - "$OS" "$ARCH" <<'PY'
import json, sys, urllib.request

os_name, arch = sys.argv[1], sys.argv[2]
fallback = {
    ("Darwin", "arm64"):  "https://github.com/pspdev/pspdev/releases/latest/download/pspdev-macos-latest-arm64.tar.gz",
    ("Darwin", "x86_64"): "https://github.com/pspdev/pspdev/releases/latest/download/pspdev-macos-15-intel-x86_64.tar.gz",
    ("Linux", "x86_64"):  "https://github.com/pspdev/pspdev/releases/latest/download/pspdev-ubuntu-latest-x86_64.tar.gz",
    ("Linux", "aarch64"): "https://github.com/pspdev/pspdev/releases/latest/download/pspdev-ubuntu-24.04-arm-arm64.tar.gz",
    ("Linux", "arm64"):   "https://github.com/pspdev/pspdev/releases/latest/download/pspdev-ubuntu-24.04-arm-arm64.tar.gz",
}

def pick_asset(assets):
    names = [(a.get("name", ""), a.get("browser_download_url", "")) for a in assets]
    if os_name == "Darwin":
        key = "arm64" if arch == "arm64" else "x86_64"
        for n, u in names:
            if "macos" in n and key in n and n.endswith(".tar.gz"):
                return u
    else:
        is_arm = arch in ("aarch64", "arm64")
        for n, u in names:
            if "ubuntu" in n and (("arm64" in n) if is_arm else ("x86_64" in n)) and n.endswith(".tar.gz"):
                return u
        if not is_arm:
            for n, u in names:
                if "debian" in n and n.endswith(".tar.gz"):
                    return u
    return None

url = None
try:
    req = urllib.request.Request(
        "https://api.github.com/repos/pspdev/pspdev/releases/latest",
        headers={"User-Agent": "halo-handheld-installer"},
    )
    with urllib.request.urlopen(req, timeout=12) as resp:
        data = json.load(resp)
        url = pick_asset(data.get("assets", []))
except Exception:
    url = None

print(url or fallback.get((os_name, arch), ""))
PY
)"
  if [[ -z "$PSPDEV_URL" ]]; then
    fail "No prebuilt PSPDEV archive found for $OS/$ARCH. See https://pspdev.github.io/installation.html"
  fi
  echo "  Downloading: $PSPDEV_URL"
  TMP_DIR="$(mktemp -d)"
  trap 'rm -rf "$TMP_DIR"' EXIT
  TARBALL="$TMP_DIR/pspdev.tar.gz"
  curl -fL --progress-bar "$PSPDEV_URL" -o "$TARBALL"

  echo "  Extracting PSPDEV into $PSPDEV_DIR..."
  mkdir -p "$TMP_DIR/extract"
  tar -xzf "$TARBALL" -C "$TMP_DIR/extract"
  rm -rf "$PSPDEV_DIR"
  if [[ -d "$TMP_DIR/extract/pspdev/bin" ]]; then
    mv "$TMP_DIR/extract/pspdev" "$PSPDEV_DIR"
  elif [[ -d "$TMP_DIR/extract/bin" ]]; then
    mv "$TMP_DIR/extract" "$PSPDEV_DIR"
  else
    SUB="$(find "$TMP_DIR/extract" -maxdepth 2 -type d -name bin | head -n1 || true)"
    [[ -n "$SUB" ]] || fail "Unexpected PSPDEV archive layout."
    mv "$(dirname "$SUB")" "$PSPDEV_DIR"
  fi

  if [[ "$OS" == "Darwin" ]]; then
    xattr -dr com.apple.quarantine "$PSPDEV_DIR" 2>/dev/null || true
  fi
  export PATH="$PSPDEV_DIR/bin:$PATH"
  ok "PSPDEV installed to $PSPDEV_DIR"
fi
fi

# ── Shell PATH Persistence (idempotent) ──────────────────────────────────────
ensure_profile_path() {
  local rc="$1"
  local marker="# >>> Halo Handheld build tools >>>"
  [[ -f "$rc" ]] || touch "$rc"
  if ! grep -Fq "$marker" "$rc"; then
    cat >> "$rc" <<EOF

$marker
export PSPDEV="$PSPDEV_DIR"
export PATH="\$HOME/.cargo/bin:\$PSPDEV/bin:\$PATH"
# <<< Halo Handheld build tools <<<
EOF
    ok "Added PSPDEV & Cargo to $rc"
  else
    ok "Shell PATH already configured in $rc"
  fi
}

if [[ "$CHECK_ONLY" -eq 0 ]]; then
  if [[ "$OS" == "Darwin" || "${SHELL:-}" == *zsh* ]]; then
    ensure_profile_path "$HOME/.zshrc"
  fi
  if [[ "$OS" == "Linux" || -f "$HOME/.bashrc" ]]; then
    ensure_profile_path "$HOME/.bashrc"
  fi
fi

# ── Final Verification ───────────────────────────────────────────────────────
say "Verification Summary"
ALL_OK=1
CHECK_TOOLS=(rustc cargo cargo-psp mksfo pack-pbp python3)
if [[ "$COOK_ONLY" -eq 1 ]]; then
  CHECK_TOOLS=(rustc cargo python3)
fi
for tool in "${CHECK_TOOLS[@]}"; do
  if p="$(command -v "$tool" 2>/dev/null)"; then
    ok "$tool -> $p"
  else
    warn "$tool -> MISSING"
    ALL_OK=0
  fi
done

echo ""
if [[ "$ALL_OK" -eq 1 ]]; then
  if [[ "$COOK_ONLY" -eq 1 ]]; then
    printf "Ready to cook maps (zero cargo-psp / PSPDEV needed)!\n"
    printf "Next step: run  ./setup.sh --maps /path/to/maps --eboot /path/to/halo-handheld-psp.zip\n"
  else
    printf "All Halo Handheld build tools are ready!\n"
    printf "Next step: run  ./setup-gui.sh  (or  ./setup.sh ) to cook your maps and build EBOOT.PBP.\n"
  fi
  if [[ "$CHECK_ONLY" -eq 0 ]]; then
    printf "(Tip: reopen your terminal or run 'source ~/.zshrc' / 'source ~/.bashrc' if building manually.)\n"
  fi
else
  if [[ "$COOK_ONLY" -eq 1 ]]; then
    printf "Some build tools are still missing. Run  ./install-tools.sh --cook-only  to install them.\n"
  else
    printf "Some build tools are still missing. Run  ./install-tools.sh  to install them.\n"
  fi
  exit 1
fi
