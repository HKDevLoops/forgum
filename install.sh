#!/usr/bin/env bash
#
# install.sh - One-command celestial installer for Forgum.
#
# Detects OS/arch, WSL runtime, Linux distribution, and native package manager
# (Zypper, APT, DNF/YUM, Pacman, APK, XBPS, Portage, Homebrew, FreeBSD pkg),
# automatically installs missing dependencies with elevated root privileges,
# reconciles conflicts interactively, downloads prebuilt binaries or compiles from source,
# ensures directories are on PATH, records receipt tracking, and launches the rich
# Celestial Terminal UI Wizard for interactive configuration.
#
# Usage:
#   ./install.sh [--version X.Y.Z] [--channel stable|alpha|nightly|dev] [--headless]
#                [--telemetry allow|decline] [-y|--yes] [--no-deps] [--build-from-source]
#                [--uninstall] [--purge]
#
# Environment overrides:
#   FORGUM_VERSION      release version to install (e.g. 0.0.16-beta)
#   FORGUM_CHANNEL      release channel stream (default: stable)
#   FORGUM_INSTALL_DIR  explicit install directory (must be on PATH)
#   FORGUM_REPO         owner/name of the GitHub repo (default: HKDevLoops/Forgum)
#   FORGUM_AUTO_DEPS    set to 1 to auto-install dependencies, 0 to skip (default: 1)
#
# Examples:
#   curl -4 -fsSL --connect-timeout 5 https://raw.githubusercontent.com/HKDevLoops/Forgum/dev/install.sh | bash
#   ./install.sh --channel alpha
#   ./install.sh --channel nightly
#   ./install.sh --headless -y
#   ./install.sh --uninstall
#   ./install.sh --purge
#

set -euo pipefail

REPO="${FORGUM_REPO:-HKDevLoops/Forgum}"
VERSION_OVERRIDE=""
CHANNEL="${FORGUM_CHANNEL:-stable}"
HEADLESS=0
TELEMETRY=""
FIRST_RUN=0
ASSUME_YES=0
AUTO_DEPS="${FORGUM_AUTO_DEPS:-1}"
BUILD_FROM_SOURCE=0
UNINSTALL=0
PURGE=0

# --- argument parsing -------------------------------------------------------
while [ $# -gt 0 ]; do
  case "$1" in
    --version)
      [ $# -ge 2 ] || { echo "error: --version requires an argument" >&2; exit 2; }
      VERSION_OVERRIDE="$2"; shift 2 ;;
    --channel)
      [ $# -ge 2 ] || { echo "error: --channel requires an argument (stable|alpha|nightly|dev)" >&2; exit 2; }
      CHANNEL="$2"; shift 2 ;;
    --headless) HEADLESS=1; shift ;;
    --telemetry)
      [ $# -ge 2 ] || { echo "error: --telemetry requires an argument (allow|decline)" >&2; exit 2; }
      TELEMETRY="$2"; shift 2 ;;
    --first-run) FIRST_RUN=1; shift ;;
    -y|--yes) ASSUME_YES=1; shift ;;
    --no-deps) AUTO_DEPS=0; shift ;;
    --build-from-source|--source) BUILD_FROM_SOURCE=1; shift ;;
    --uninstall|uninstall) UNINSTALL=1; shift ;;
    --purge|purge) PURGE=1; UNINSTALL=1; shift ;;
    -h|--help)
      grep '^#' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "error: unknown argument '$1' (try --help)" >&2; exit 2 ;;
  esac
done

# --- banner -----------------------------------------------------------------
echo -e "\033[35m✦ FORGUM CELESTIAL INSTALLER ✦\033[0m"
echo -e "\033[90mIdempotent, non-destructive installer with conflict reconciliation\033[0m"

# --- terminal preflight diagnostics -----------------------------------------
HAS_TRUECOLOR=0
if [ "${COLORTERM:-}" = "truecolor" ] || [ "${COLORTERM:-}" = "24bit" ] || \
   [ -n "${KITTY_WINDOW_ID:-}" ] || [ -n "${WEZTERM_PANE:-}" ] || [ -n "${ALACRITTY_LOG:-}" ] || \
   [ -n "${GHOSTTY_RESOURCES_DIR:-}" ] || [ "${TERM_PROGRAM:-}" = "iTerm.app" ] || [ "${TERM_PROGRAM:-}" = "ghostty" ]; then
  HAS_TRUECOLOR=1
fi

HAS_UTF8=0
LOCALE_VARS="${LC_ALL:-} ${LC_CTYPE:-} ${LANG:-}"
if echo "$LOCALE_VARS" | grep -qi -E 'utf-8|utf8'; then
  HAS_UTF8=1
elif [ -n "${TERM_PROGRAM:-}" ] || [ -n "${COLORTERM:-}" ]; then
  HAS_UTF8=1
fi

echo -e "\033[36m>> Preflight Terminal Diagnostics:\033[0m"
if [ "$HAS_TRUECOLOR" -eq 1 ]; then
  echo -e "  \033[32m[✓] 24-bit TrueColor display detected\033[0m"
else
  echo -e "  \033[33m[!] TrueColor not detected (256-color fallback will be used)\033[0m"
fi

if [ "$HAS_UTF8" -eq 1 ]; then
  echo -e "  \033[32m[✓] UTF-8 encoding active\033[0m"
else
  echo -e "  \033[33m[!] Locale does not specify UTF-8 (cosmic box-drawing glyphs may degrade)\033[0m"
fi

# ffmpeg optional recording check
if command -v ffmpeg >/dev/null 2>&1; then
  echo -e "  \033[32m[✓] ffmpeg detected (mascot recording and video exports active)\033[0m"
else
  echo -e "  \033[90m[-] ffmpeg not detected (optional)\033[0m"
  echo -e "      \033[90mTip: Install ffmpeg to enable high-fps mascot recording & export.\033[0m"
fi

# --- WSL, container, and platform / distro detection ------------------------
IS_CONTAINER=0
if [ -f /.dockerenv ] || [ -f /run/.containerenv ] || [ -f /run/systemd/container ] || [ -n "${container:-}" ]; then
  IS_CONTAINER=1
fi

IS_WSL=0
WSL_DISTRO=""
if [ "$IS_CONTAINER" -eq 0 ]; then
  if [ -n "${WSL_DISTRO_NAME:-}" ]; then
    IS_WSL=1
    WSL_DISTRO="${WSL_DISTRO_NAME}"
  elif [ -f /proc/sys/fs/binfmt_misc/WSLInterop ] || [ -d /run/WSL ]; then
    IS_WSL=1
    WSL_DISTRO="WSL"
  elif [ -f /proc/version ] && grep -qi -E 'microsoft|wsl' /proc/version 2>/dev/null; then
    IS_WSL=1
    WSL_DISTRO="WSL"
  fi
fi

RAW_OS="$(uname -s | tr '[:upper:]' '[:lower:]')"
ARCH="$(uname -m)"

DISTRO_ID=""
DISTRO_NAME=""
DISTRO_VERSION=""
DISTRO_ID_LIKE=""

if [ -f /etc/os-release ]; then
  DISTRO_ID="$((grep -E '^ID=' /etc/os-release 2>/dev/null || true) | head -n1 | cut -d= -f2 | tr -d '"'\' )"
  DISTRO_NAME="$((grep -E '^PRETTY_NAME=' /etc/os-release 2>/dev/null || true) | head -n1 | cut -d= -f2 | tr -d '"'\' )"
  [ -z "$DISTRO_NAME" ] && DISTRO_NAME="$((grep -E '^NAME=' /etc/os-release 2>/dev/null || true) | head -n1 | cut -d= -f2 | tr -d '"'\' )"
  DISTRO_VERSION="$((grep -E '^VERSION_ID=' /etc/os-release 2>/dev/null || true) | head -n1 | cut -d= -f2 | tr -d '"'\' )"
  DISTRO_ID_LIKE="$((grep -E '^ID_LIKE=' /etc/os-release 2>/dev/null || true) | head -n1 | cut -d= -f2 | tr -d '"'\' )"
elif [ -f /usr/lib/os-release ]; then
  DISTRO_ID="$((grep -E '^ID=' /usr/lib/os-release 2>/dev/null || true) | head -n1 | cut -d= -f2 | tr -d '"'\' )"
  DISTRO_NAME="$((grep -E '^PRETTY_NAME=' /usr/lib/os-release 2>/dev/null || true) | head -n1 | cut -d= -f2 | tr -d '"'\' )"
  DISTRO_ID_LIKE="$((grep -E '^ID_LIKE=' /usr/lib/os-release 2>/dev/null || true) | head -n1 | cut -d= -f2 | tr -d '"'\' )"
elif [ -f /etc/SuSE-release ]; then
  DISTRO_ID="opensuse"
  DISTRO_NAME="openSUSE"
elif [ -f /etc/debian_version ]; then
  DISTRO_ID="debian"
  DISTRO_NAME="Debian $(cat /etc/debian_version 2>/dev/null)"
elif [ -f /etc/redhat-release ]; then
  DISTRO_ID="rhel"
  DISTRO_NAME="$(cat /etc/redhat-release 2>/dev/null)"
elif [ -f /etc/arch-release ]; then
  DISTRO_ID="arch"
  DISTRO_NAME="Arch Linux"
elif [ -f /etc/alpine-release ]; then
  DISTRO_ID="alpine"
  DISTRO_NAME="Alpine Linux $(cat /etc/alpine-release 2>/dev/null)"
fi

if [ -z "$DISTRO_NAME" ]; then
  case "$RAW_OS" in
    darwin) DISTRO_ID="darwin"; DISTRO_NAME="macOS $(sw_vers -productVersion 2>/dev/null || true)" ;;
    freebsd) DISTRO_ID="freebsd"; DISTRO_NAME="FreeBSD $(uname -r)" ;;
    linux) DISTRO_ID="linux"; DISTRO_NAME="Generic Linux" ;;
    *) DISTRO_ID="$RAW_OS"; DISTRO_NAME="$RAW_OS" ;;
  esac
fi

# Resolve native package manager
PACKAGE_MANAGER=""
PM_CMD=""

COMBINED_DISTRO="${DISTRO_ID} ${DISTRO_ID_LIKE}"
case "$COMBINED_DISTRO" in
  *opensuse*|*sles*|*suse*)
    if command -v zypper >/dev/null 2>&1; then
      PACKAGE_MANAGER="zypper"
      PM_CMD="$(command -v zypper)"
    fi
    ;;
  *debian*|*ubuntu*|*kali*|*pop*|*linuxmint*|*raspbian*)
    if command -v apt-get >/dev/null 2>&1; then
      PACKAGE_MANAGER="apt-get"
      PM_CMD="$(command -v apt-get)"
    fi
    ;;
  *fedora*|*rhel*|*centos*|*rocky*|*almalinux*)
    if command -v dnf >/dev/null 2>&1; then
      PACKAGE_MANAGER="dnf"
      PM_CMD="$(command -v dnf)"
    elif command -v yum >/dev/null 2>&1; then
      PACKAGE_MANAGER="yum"
      PM_CMD="$(command -v yum)"
    fi
    ;;
  *arch*|*manjaro*|*endeavouros*|*artix*)
    if command -v pacman >/dev/null 2>&1; then
      PACKAGE_MANAGER="pacman"
      PM_CMD="$(command -v pacman)"
    fi
    ;;
  *alpine*)
    if command -v apk >/dev/null 2>&1; then
      PACKAGE_MANAGER="apk"
      PM_CMD="$(command -v apk)"
    fi
    ;;
esac

# Fallback detection if distribution string was empty or generic
if [ -z "$PACKAGE_MANAGER" ]; then
  if command -v zypper >/dev/null 2>&1; then
    PACKAGE_MANAGER="zypper"; PM_CMD="$(command -v zypper)"
  elif command -v apt-get >/dev/null 2>&1; then
    PACKAGE_MANAGER="apt-get"; PM_CMD="$(command -v apt-get)"
  elif command -v dnf >/dev/null 2>&1; then
    PACKAGE_MANAGER="dnf"; PM_CMD="$(command -v dnf)"
  elif command -v yum >/dev/null 2>&1; then
    PACKAGE_MANAGER="yum"; PM_CMD="$(command -v yum)"
  elif command -v pacman >/dev/null 2>&1; then
    PACKAGE_MANAGER="pacman"; PM_CMD="$(command -v pacman)"
  elif command -v apk >/dev/null 2>&1; then
    PACKAGE_MANAGER="apk"; PM_CMD="$(command -v apk)"
  elif command -v xbps-install >/dev/null 2>&1; then
    PACKAGE_MANAGER="xbps"; PM_CMD="$(command -v xbps-install)"
  elif command -v emerge >/dev/null 2>&1; then
    PACKAGE_MANAGER="emerge"; PM_CMD="$(command -v emerge)"
  elif command -v brew >/dev/null 2>&1; then
    PACKAGE_MANAGER="brew"; PM_CMD="$(command -v brew)"
  elif command -v pkg >/dev/null 2>&1 && [ "$RAW_OS" = "freebsd" ]; then
    PACKAGE_MANAGER="pkg"; PM_CMD="$(command -v pkg)"
  fi
fi

echo -e "\033[36m>> Platform & Environment Diagnostics:\033[0m"
if [ "$IS_CONTAINER" -eq 1 ]; then
  echo -e "  \033[32m[✓] Environment: Container (Docker/Podman Sandbox)\033[0m"
elif [ "$IS_WSL" -eq 1 ]; then
  echo -e "  \033[32m[✓] Environment: WSL2 (${WSL_DISTRO})\033[0m"
else
  echo -e "  \033[32m[✓] Environment: Native (${RAW_OS})\033[0m"
fi
echo -e "  \033[32m[✓] Distribution: ${DISTRO_NAME} [${ARCH}]\033[0m"
if [ -n "$PACKAGE_MANAGER" ]; then
  printf '  \033[32m[✓] Package Manager: %s (%s)\033[0m\n' "$PACKAGE_MANAGER" "$PM_CMD"
else
  echo -e "  \033[33m[!] Package Manager: Standalone / Unrecognized\033[0m"
fi

# --- privilege elevation helper ---------------------------------------------
run_elevated() {
  if [ "$(id -u)" -eq 0 ]; then
    "$@"
  elif command -v sudo >/dev/null 2>&1; then
    if [ ! -t 0 ] && ! sudo -n true 2>/dev/null; then
      echo -e "\033[33m>> Non-interactive environment: passwordless sudo unavailable, skipping elevated command: $*\033[0m" >&2
      return 1
    fi
    echo -e "\033[36m>> Requesting elevated privileges (sudo) to install dependencies...\033[0m"
    sudo "$@"
  elif command -v doas >/dev/null 2>&1; then
    echo -e "\033[36m>> Requesting elevated privileges (doas) to install dependencies...\033[0m"
    doas "$@"
  elif command -v su >/dev/null 2>&1; then
    echo -e "\033[36m>> Requesting root password (su) to install dependencies...\033[0m"
    local escaped_cmd
    escaped_cmd="$(printf '%q ' "$@")"
    su -c "$escaped_cmd"
  else
    echo "error: Elevated privileges required to install dependencies, but neither sudo, doas, nor su found." >&2
    return 1
  fi
}

# --- uninstallation routine (soft & purge) ----------------------------------
perform_uninstall() {
  local mode="soft"
  if [ "$PURGE" -eq 1 ]; then
    mode="purge"
  fi

  echo -e "\033[35m━━━ Forgum De-Orbit Uninstaller (install.sh) ━━━\033[0m"
  echo -e "Executing: \033[36m${mode}\033[0m uninstallation\n"

  # 1. Attempt binary delegation if available
  local bin_candidates=(
    "${FORGUM_INSTALL_DIR:-}/forgum"
    "/usr/local/bin/forgum"
    "$HOME/.local/bin/forgum"
  )
  if command -v forgum >/dev/null 2>&1; then
    bin_candidates+=("$(command -v forgum)")
  fi

  for candidate in "${bin_candidates[@]}"; do
    if [ -n "$candidate" ] && [ -x "$candidate" ]; then
      echo -e "\033[32m>> Delegating to Forgum uninstaller: $candidate\033[0m"
      if "$candidate" uninstall --method "$mode" --non-interactive; then
        echo -e "\n\033[32m✓ Uninstallation successfully completed via Forgum engine.\033[0m"
        exit 0
      fi
    fi
  done

  # 2. Standalone shell fallback uninstallation
  echo -e "\033[33m>> Performing standalone shell uninstallation...\033[0m"

  # Excising shell rc hooks and path blocks
  local rc_files=(
    "$HOME/.bashrc"
    "$HOME/.zshrc"
    "$HOME/.bash_profile"
    "$HOME/.profile"
    "$HOME/.config/fish/config.fish"
    "$HOME/.xonshrc"
    "$HOME/.tcshrc"
    "$HOME/.kshrc"
    "$HOME/.yashrc"
  )
  for rc in "${rc_files[@]}"; do
    if [ -f "$rc" ]; then
      if grep -q -E 'forgum|>>> forgum' "$rc" 2>/dev/null; then
        if grep -q '# >>> forgum' "$rc" && grep -q '# <<< forgum' "$rc"; then
          sed -i.bak '/# >>> forgum/,/# <<< forgum/d' "$rc" 2>/dev/null && rm -f "${rc}.bak" 2>/dev/null || true
        else
          # Unterminated marker block (interrupted install): delete only the
          # dangling marker lines, never everything to EOF (I-09).
          sed -i.bak '/# >>> forgum/d' "$rc" 2>/dev/null && rm -f "${rc}.bak" 2>/dev/null || true
        fi
        echo -e "  \033[32m[✓]\033[0m Cleaned Forgum hooks and PATH from $rc"
      fi
    fi
  done

  # Remove completions
  if [ -d "$HOME/.config/forgum/completions" ]; then
    rm -rf "$HOME/.config/forgum/completions"
    echo -e "  \033[32m[✓]\033[0m Removed shell completions directory"
  fi

  # Remove binaries
  local remove_bins=(
    "/usr/local/bin/forgum"
    "/usr/local/bin/forgum-engine"
    "$HOME/.local/bin/forgum"
    "$HOME/.local/bin/forgum-engine"
  )
  if [ -n "${FORGUM_INSTALL_DIR:-}" ]; then
    remove_bins+=("${FORGUM_INSTALL_DIR}/forgum" "${FORGUM_INSTALL_DIR}/forgum-engine")
  fi
  for b in "${remove_bins[@]}"; do
    if [ -f "$b" ]; then
      rm -f "$b" 2>/dev/null || run_elevated rm -f "$b" 2>/dev/null || true
      echo -e "  \033[32m[✓]\033[0m Removed binary: $b"
    fi
  done

  # If purge: remove config, data, logs, runtime
  if [ "$mode" = "purge" ]; then
    echo -e ">> Purging all configuration, cache, and data directories..."
    rm -rf "$HOME/.config/forgum"
    rm -rf "$HOME/.local/share/forgum"
    rm -rf "/usr/local/share/forgum" 2>/dev/null || run_elevated rm -rf "/usr/local/share/forgum" 2>/dev/null || true
    rm -rf "/tmp/forgum-${UID:-$(id -u)}" 2>/dev/null || true
    echo -e "  \033[32m[✓]\033[0m Purged ~/.config/forgum and data directories"
  else
    echo -e "  \033[90m[-] Preserved user configuration in ~/.config/forgum (Soft mode)\033[0m"
  fi

  echo -e "\n\033[32m✓ Uninstallation completed successfully.\033[0m"
  exit 0
}

if [ "$UNINSTALL" -eq 1 ]; then
  perform_uninstall
fi

# --- package installation helper --------------------------------------------
install_system_packages() {
  local pkgs=("$@")
  [ ${#pkgs[@]} -eq 0 ] && return 0

  if [ "$AUTO_DEPS" -eq 0 ]; then
    echo -e "\033[33m>> Skipping automated package installation (--no-deps specified).\033[0m"
    return 1
  fi

  echo -e "\033[32m>> Installing dependencies via ${PACKAGE_MANAGER}: ${pkgs[*]}\033[0m"

  case "$PACKAGE_MANAGER" in
    zypper)
      run_elevated zypper --non-interactive in "${pkgs[@]}"
      ;;
    apt-get)
      run_elevated apt-get update -qq
      run_elevated env DEBIAN_FRONTEND=noninteractive apt-get install -y -qq "${pkgs[@]}"
      ;;
    dnf)
      run_elevated dnf install -y "${pkgs[@]}"
      ;;
    yum)
      run_elevated yum install -y "${pkgs[@]}"
      ;;
    pacman)
      run_elevated pacman -Sy --noconfirm "${pkgs[@]}"
      ;;
    apk)
      run_elevated apk add --no-cache "${pkgs[@]}"
      ;;
    xbps)
      run_elevated xbps-install -Sy "${pkgs[@]}"
      ;;
    emerge)
      run_elevated emerge --ask=n "${pkgs[@]}"
      ;;
    brew)
      brew install "${pkgs[@]}"
      ;;
    pkg)
      run_elevated pkg install -y "${pkgs[@]}"
      ;;
    *)
      echo -e "\033[33m>> Unrecognized package manager. Please install manually: ${pkgs[*]}\033[0m"
      return 1
      ;;
  esac
}

# --- ensure core utilities --------------------------------------------------
ensure_core_utils() {
  local missing_utils=()
  if ! command -v curl >/dev/null 2>&1 && ! command -v wget >/dev/null 2>&1; then
    missing_utils+=("curl")
  fi
  command -v tar >/dev/null 2>&1 || missing_utils+=("tar")
  command -v gzip >/dev/null 2>&1 || missing_utils+=("gzip")

  if [ ${#missing_utils[@]} -gt 0 ]; then
    echo -e "\033[33m>> Missing essential utilities: ${missing_utils[*]}\033[0m"
    install_system_packages "${missing_utils[@]}" || true
  fi
}
ensure_core_utils

# --- ensure build toolchain dependencies ------------------------------------
ensure_build_dependencies() {
  local need_toolchain=0
  local missing_deps=()

  command -v cargo >/dev/null 2>&1 || { need_toolchain=1; missing_deps+=("cargo"); }
  command -v rustc >/dev/null 2>&1 || { need_toolchain=1; missing_deps+=("rustc"); }
  if ! command -v gcc >/dev/null 2>&1 && ! command -v clang >/dev/null 2>&1 && ! command -v cc >/dev/null 2>&1; then
    need_toolchain=1
    missing_deps+=("gcc/build-essentials")
  fi
  command -v git >/dev/null 2>&1 || { need_toolchain=1; missing_deps+=("git"); }

  if [ "$need_toolchain" -eq 1 ]; then
    echo ""
    echo -e "\033[33m>> Build dependencies required to compile Forgum: ${missing_deps[*]}\033[0m"
    echo -e "\033[36m>> Automatically resolving toolchain for ${DISTRO_NAME}...\033[0m"

    local target_pkgs=()
    case "$PACKAGE_MANAGER" in
      zypper)
        target_pkgs=("rust" "cargo" "gcc" "git")
        ;;
      apt-get)
        target_pkgs=("cargo" "rustc" "build-essential" "git")
        ;;
      dnf|yum)
        target_pkgs=("cargo" "rust" "gcc" "git")
        ;;
      pacman)
        target_pkgs=("rust" "base-devel" "git")
        ;;
      apk)
        target_pkgs=("cargo" "rust" "build-base" "git")
        ;;
      xbps)
        target_pkgs=("rust" "cargo" "base-devel" "git")
        ;;
      emerge)
        target_pkgs=("dev-lang/rust" "sys-devel/gcc" "dev-vcs/git")
        ;;
      brew)
        target_pkgs=("rust" "gcc" "git")
        ;;
      pkg)
        target_pkgs=("rust" "gcc" "git")
        ;;
    esac

    if [ ${#target_pkgs[@]} -gt 0 ]; then
      install_system_packages "${target_pkgs[@]}" || true
    fi
  fi

  # Verify MSRV requirement (Rust 1.98.0+)
  local msrv="1.98.0"
  local need_rust_upgrade=0
  if command -v rustc >/dev/null 2>&1; then
    local current_rustc
    current_rustc="$(rustc --version 2>/dev/null | awk '{print $2}' || true)"
    if [ -n "$current_rustc" ]; then
      local older
      older="$(printf '%s\n%s' "$msrv" "$current_rustc" | sort -V | head -n1)"
      if [ "$older" != "$msrv" ]; then
        echo -e "\033[33m>> Installed rustc (${current_rustc}) is older than required MSRV (${msrv}).\033[0m"
        need_rust_upgrade=1
      fi
    fi
  else
    need_rust_upgrade=1
  fi

  if [ "$need_rust_upgrade" -eq 1 ]; then
    echo -e "\033[36m>> Ensuring modern Rust toolchain (${msrv}+) via rustup...\033[0m"
    if command -v rustup >/dev/null 2>&1; then
      rustup update stable
    else
      curl -4 --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --default-toolchain stable
      export PATH="$HOME/.cargo/bin:$PATH"
      if [ -f "$HOME/.cargo/env" ]; then
        # shellcheck disable=SC1091
        . "$HOME/.cargo/env"
      fi
    fi
  fi

  if ! command -v cargo >/dev/null 2>&1; then
    echo "error: Cargo/Rust toolchain is required to build Forgum from source." >&2
    exit 1
  fi
}

# --- install location -------------------------------------------------------
if [ -n "${FORGUM_INSTALL_DIR:-}" ]; then
  INSTALL_DIR="$FORGUM_INSTALL_DIR"
elif [ -w /usr/local/bin ]; then
  INSTALL_DIR="/usr/local/bin"
else
  INSTALL_DIR="$HOME/.local/bin"
fi

mkdir -p "$INSTALL_DIR"
BIN_PATH="$INSTALL_DIR/forgum"

# --- detect existing package manager installations & shadow binaries --------
EXISTING_PM=""
EXISTING_PATH=""
EXISTING_UPDATE_CMD=""

if command -v brew >/dev/null 2>&1 && brew list forgum >/dev/null 2>&1; then
  EXISTING_PM="Homebrew"
  EXISTING_PATH="$(brew --prefix forgum 2>/dev/null || echo 'Homebrew cellar')"
  EXISTING_UPDATE_CMD="brew upgrade forgum"
elif command -v pacman >/dev/null 2>&1 && pacman -Q forgum >/dev/null 2>&1; then
  EXISTING_PM="Pacman"
  EXISTING_PATH="/usr/bin/forgum"
  EXISTING_UPDATE_CMD="sudo pacman -S forgum"
elif command -v dpkg >/dev/null 2>&1 && dpkg -s forgum >/dev/null 2>&1; then
  EXISTING_PM="Apt"
  EXISTING_PATH="/usr/bin/forgum"
  EXISTING_UPDATE_CMD="sudo apt update && sudo apt install --only-upgrade forgum"
elif command -v rpm >/dev/null 2>&1 && rpm -q forgum >/dev/null 2>&1; then
  EXISTING_PM="RPM"
  EXISTING_PATH="/usr/bin/forgum"
  EXISTING_UPDATE_CMD="sudo rpm -U forgum"
elif command -v zypper >/dev/null 2>&1 && zypper se -i forgum >/dev/null 2>&1; then
  EXISTING_PM="Zypper"
  EXISTING_PATH="/usr/bin/forgum"
  EXISTING_UPDATE_CMD="sudo zypper update forgum"
elif command -v nix-env >/dev/null 2>&1 && nix-env -q forgum 2>/dev/null | grep -q forgum; then
  EXISTING_PM="Nix"
  EXISTING_PATH="nix profile"
  EXISTING_UPDATE_CMD="nix profile upgrade forgum"
elif [ -f "$HOME/.cargo/bin/forgum" ]; then
  EXISTING_PM="Cargo"
  EXISTING_PATH="$HOME/.cargo/bin/forgum"
  EXISTING_UPDATE_CMD="cargo install --force forgum"
elif command -v forgum >/dev/null 2>&1; then
  ACTIVE_BIN="$(command -v forgum)"
  if [ "$ACTIVE_BIN" != "$BIN_PATH" ]; then
    EXISTING_PM="PATH Shadow"
    EXISTING_PATH="$ACTIVE_BIN"
    # Display-only in the conflict menu (line below); removal is done with
    # `rm -f -- "$EXISTING_PATH"` directly, never through `sh -c`.
    EXISTING_UPDATE_CMD="rm -f $(printf '%q' "$ACTIVE_BIN")"
  fi
fi

# Execute the package-manager update. Dispatch on the fixed manager name
# instead of `sh -c "$EXISTING_UPDATE_CMD"` so no string is ever re-parsed
# by a shell (W-01: data stays data).
run_existing_update() {
  case "$EXISTING_PM" in
    Homebrew) brew upgrade forgum ;;
    Pacman) sudo pacman -S forgum ;;
    Apt) sudo apt update && sudo apt install --only-upgrade forgum ;;
    RPM) sudo rpm -U forgum ;;
    Zypper) sudo zypper update forgum ;;
    Nix) nix profile upgrade forgum ;;
    Cargo) cargo install --force forgum ;;
    *) echo "Unknown package manager: $EXISTING_PM" >&2; return 1 ;;
  esac
}

# --- interactive conflict reconciliation menu -------------------------------
if [ -n "$EXISTING_PM" ] && [ "$HEADLESS" -eq 0 ] && [ "$ASSUME_YES" -eq 0 ]; then
  if [ -t 0 ]; then
    echo ""
    echo -e "\033[33m⚠ Package Manager Conflict Detected!\033[0m"
    echo -e "  • Found existing Forgum via \033[36m${EXISTING_PM}\033[0m: ${EXISTING_PATH}"
    echo ""
    echo -e "How would you like to proceed?"
    if [ "$EXISTING_PM" = "PATH Shadow" ]; then
      echo -e "  \033[32m[1] Overwrite shadow binary (Remove ${EXISTING_PATH} and install to ${INSTALL_DIR})\033[0m"
    else
      echo -e "  \033[32m[1] Delegate to package manager (Run '${EXISTING_UPDATE_CMD}' and exit)\033[0m"
    fi
    echo -e "  \033[36m[2] Switch to standalone channel build (Install to ${INSTALL_DIR} and update PATH)\033[0m"
    echo -e "  \033[33m[3] Clean reinstall / overwrite\033[0m"
    echo ""
    CHOICE="2"
    read -t 10 -r -p "Select option [1/2/3] (default: 2 in 10s): " USER_CHOICE || true
    CHOICE="${USER_CHOICE:-2}"
    if [ "$CHOICE" = "1" ] && [ "$EXISTING_PM" != "PATH Shadow" ]; then
      echo -e "\033[32m>> Delegating update to ${EXISTING_PM}...\033[0m"
      run_existing_update
      exit 0
    elif [ "$CHOICE" = "1" ] && [ "$EXISTING_PM" = "PATH Shadow" ]; then
      rm -f -- "$EXISTING_PATH" 2>/dev/null || run_elevated rm -f -- "$EXISTING_PATH" 2>/dev/null || true
    fi
  else
    # Non-interactive / piped execution (curl ... | bash): automatically proceed with standalone upgrade
    echo -e "\033[36m>> Found existing Forgum via ${EXISTING_PM} (${EXISTING_PATH}). Proceeding with standalone update...\033[0m"
    CHOICE="2"
  fi
fi

# --- resolve version (100% resilient multi-tier fallback) -------------------
resolve_version() {
  if [ -n "$VERSION_OVERRIDE" ]; then
    echo "$VERSION_OVERRIDE"
    return 0
  fi
  if [ -n "${FORGUM_VERSION:-}" ]; then
    echo "$FORGUM_VERSION"
    return 0
  fi
  if [ -f "Cargo.toml" ]; then
    local v
    v="$(grep -E '^version\s*=' Cargo.toml | head -n1 | sed -E 's/.*"([^"]+)".*/\1/' 2>/dev/null || true)"
    if [ -n "$v" ]; then
      echo "$v"
      return 0
    fi
  fi

  # Fast GitHub Cargo.toml query (capped at 2s connect, 3s max-time, IPv4)
  if command -v curl >/dev/null 2>&1; then
    local gh_cargo
    gh_cargo="$(curl -fsSL -4 --connect-timeout 2 --max-time 3 -H "User-Agent: forgum-install" "https://raw.githubusercontent.com/${REPO}/dev/Cargo.toml" 2>/dev/null | grep -E '^version\s*=' | head -n1 | sed -E 's/.*"([^"]+)".*/\1/' || true)"
    if [ -n "$gh_cargo" ]; then
      echo "$gh_cargo"
      return 0
    fi
  fi

  # Default fallback constant (never blocks on network)
  echo "0.0.16-beta"
}

VERSION="$(resolve_version)"
TAG="v${VERSION}"
printf '\033[36m>> Installing Forgum %s (%s channel) from %s (%s)\033[0m\n' "$VERSION" "$CHANNEL" "$REPO" "$TAG"

# --- target architecture & OS ----------------------------------------------
case "$RAW_OS" in
  linux)
    if ldd --version 2>&1 | grep -qi musl || ls -l /lib/ld-musl* 2>/dev/null | grep -q musl; then
      TARGET_OS="unknown-linux-musl"
    else
      TARGET_OS="unknown-linux-gnu"
    fi
    ;;
  darwin) TARGET_OS="apple-darwin" ;;
  freebsd) TARGET_OS="unknown-freebsd" ;;
  *) echo "error: unsupported OS '$RAW_OS' (use install.ps1 on Windows)" >&2; exit 1 ;;
esac

case "$ARCH" in
  x86_64|amd64) TARGET_ARCH="x86_64" ;;
  aarch64|arm64) TARGET_ARCH="aarch64" ;;
  armv7*|armhf) TARGET_ARCH="armv7" ;;
  riscv64*) TARGET_ARCH="riscv64gc" ;;
  i686|i386) TARGET_ARCH="i686" ;;
  *) echo "error: unsupported architecture '$ARCH'" >&2; exit 1 ;;
esac

# --- install or compile pipeline --------------------------------------------
DOWNLOAD_OK=0
if [ "$BUILD_FROM_SOURCE" -eq 0 ] && [ -f "target/release/forgum" ]; then
  LOCAL_BIN_VER="$(./target/release/forgum --version 2>/dev/null | awk '{print $2}' || true)"
  if [ -n "$LOCAL_BIN_VER" ] && [ "$LOCAL_BIN_VER" = "$VERSION" ]; then
    install -m 0755 "target/release/forgum" "$BIN_PATH"
    echo -e "\033[32m>> Installed from local release build ($LOCAL_BIN_VER): $BIN_PATH\033[0m"
    DOWNLOAD_OK=1
  else
    echo -e "\033[33m>> Local build ($LOCAL_BIN_VER) does not match target version ($VERSION). Fetching or compiling target version...\033[0m"
  fi
fi

if [ "$DOWNLOAD_OK" -eq 0 ]; then
  TMP="$(mktemp -d 2>/dev/null || mktemp -d -t 'forgum')"
  trap 'rm -rf "$TMP"' EXIT

  if [ "$BUILD_FROM_SOURCE" -eq 0 ] && [ "$CHANNEL" != "dev" ]; then
    if [ "$CHANNEL" = "alpha" ]; then
      CANDIDATE_URLS=(
        "https://github.com/${REPO}/releases/download/alpha/forgum-alpha-${TARGET_ARCH}-${TARGET_OS}.tar.gz"
        "https://github.com/${REPO}/releases/download/${TAG}/forgum-${VERSION}-${TARGET_ARCH}-${TARGET_OS}.tar.gz"
        "https://github.com/${REPO}/releases/download/${TAG}/forgum-${TAG}-${TARGET_ARCH}-${TARGET_OS}.tar.gz"
        "https://github.com/${REPO}/releases/download/${TAG}/forgum-${TARGET_ARCH}-${TARGET_OS}.tar.gz"
        "https://github.com/${REPO}/releases/download/nightly/forgum-nightly-${TARGET_ARCH}-${TARGET_OS}.tar.gz"
      )
    elif [ "$CHANNEL" = "nightly" ]; then
      CANDIDATE_URLS=(
        "https://github.com/${REPO}/releases/download/nightly/forgum-nightly-${TARGET_ARCH}-${TARGET_OS}.tar.gz"
        "https://github.com/${REPO}/releases/download/${TAG}/forgum-${VERSION}-${TARGET_ARCH}-${TARGET_OS}.tar.gz"
        "https://github.com/${REPO}/releases/download/${TAG}/forgum-${TARGET_ARCH}-${TARGET_OS}.tar.gz"
      )
    else
      CANDIDATE_URLS=(
        "https://github.com/${REPO}/releases/download/${TAG}/forgum-${VERSION}-${TARGET_ARCH}-${TARGET_OS}.tar.gz"
        "https://github.com/${REPO}/releases/download/${TAG}/forgum-${TAG}-${TARGET_ARCH}-${TARGET_OS}.tar.gz"
        "https://github.com/${REPO}/releases/download/${TAG}/forgum-${TARGET_ARCH}-${TARGET_OS}.tar.gz"
      )
      if [ "$VERSION" = "latest" ]; then
        CANDIDATE_URLS+=(
          "https://github.com/${REPO}/releases/latest/download/forgum-${TARGET_ARCH}-${TARGET_OS}.tar.gz"
        )
      fi
    fi

    ARCHIVE=""
    for CANDIDATE in "${CANDIDATE_URLS[@]}"; do
      ASSET_NAME="$(basename "$CANDIDATE")"
      printf '\033[36m>> Checking prebuilt release archive: %s...\033[0m\n' "$ASSET_NAME"
      if command -v curl >/dev/null 2>&1; then
        if curl -fsSL -4 --connect-timeout 10 --max-filesize 67108864 -H "User-Agent: forgum-install" "$CANDIDATE" -o "$TMP/$ASSET_NAME" 2>/dev/null; then
          if [ -s "$TMP/$ASSET_NAME" ]; then
            ARCHIVE="$TMP/$ASSET_NAME"
            DOWNLOAD_OK=1
          fi
        fi
      elif command -v wget >/dev/null 2>&1; then
        if wget -q -4 --timeout=10 "$CANDIDATE" -O "$TMP/$ASSET_NAME" 2>/dev/null; then
          if [ -s "$TMP/$ASSET_NAME" ]; then
            ARCHIVE="$TMP/$ASSET_NAME"
            DOWNLOAD_OK=1
          fi
        fi
      fi

      # Cryptographic SHA-256 Checksum Verification (fail closed)
      if [ "$DOWNLOAD_OK" -eq 1 ] && [ -n "$ARCHIVE" ]; then
        echo -e "\033[36m>> Verifying cryptographic SHA-256 checksum for ${ASSET_NAME}...\033[0m"
        if [ "${FORGUM_INSECURE_SKIP_VERIFY:-0}" = "1" ]; then
          echo -e "  \033[33m[!] WARNING: checksum verification skipped (FORGUM_INSECURE_SKIP_VERIFY=1).\033[0m"
          break
        fi
        if command -v curl >/dev/null 2>&1; then
          curl -fsSL -4 --connect-timeout 5 -H "User-Agent: forgum-install" "${CANDIDATE}.sha256" -o "$TMP/${ASSET_NAME}.sha256" 2>/dev/null || true
        elif command -v wget >/dev/null 2>&1; then
          wget -q -4 --timeout=5 "${CANDIDATE}.sha256" -O "$TMP/${ASSET_NAME}.sha256" 2>/dev/null || true
        fi
        if [ ! -s "$TMP/${ASSET_NAME}.sha256" ]; then
          echo -e "\033[31m>> SECURITY ERROR: no .sha256 sidecar available for ${ASSET_NAME}.\033[0m"
          echo -e "\033[31m>> Refusing to install an unverified archive. Re-run with FORGUM_INSECURE_SKIP_VERIFY=1 to override.\033[0m"
          exit 1
        fi
        EXPECTED_SHA="$(awk '{print $1}' "$TMP/${ASSET_NAME}.sha256" | head -n1)"
        ACTUAL_SHA=""
        if command -v sha256sum >/dev/null 2>&1; then
          ACTUAL_SHA="$(sha256sum "$ARCHIVE" | awk '{print $1}')"
        elif command -v shasum >/dev/null 2>&1; then
          ACTUAL_SHA="$(shasum -a 256 "$ARCHIVE" | awk '{print $1}')"
        fi
        if [ -z "$ACTUAL_SHA" ] || [ -z "$EXPECTED_SHA" ]; then
          echo -e "\033[31m>> SECURITY ERROR: no SHA-256 tool (sha256sum/shasum) or empty checksum; refusing to install.\033[0m"
          exit 1
        fi
        if [ "$ACTUAL_SHA" != "$EXPECTED_SHA" ]; then
          echo -e "\033[31m>> SECURITY ERROR: SHA-256 checksum mismatch for ${ASSET_NAME}!\033[0m"
          echo -e "   Expected: ${EXPECTED_SHA}"
          echo -e "   Computed: ${ACTUAL_SHA}"
          echo -e "\033[31m>> Aborting installation of unverified archive to protect system integrity.\033[0m"
          exit 1
        fi
        echo -e "  \033[32m[✓] Cryptographic SHA-256 checksum verified: ${ACTUAL_SHA:0:16}...\033[0m"
        break
      fi
    done

    if [ "$DOWNLOAD_OK" -eq 1 ] && [ -n "$ARCHIVE" ]; then
      # T13: bound both the compressed download and its expanded contents
      # before writing anything to disk.
      ARCHIVE_BYTES="$(wc -c < "$ARCHIVE" | tr -d ' ')"
      if [ "${ARCHIVE_BYTES:-0}" -gt 67108864 ]; then
        echo -e "\033[31m>> SECURITY ERROR: archive exceeds the 64 MB download limit (${ARCHIVE_BYTES} bytes).\033[0m"
        exit 1
      fi
      # gzip -l reports the uncompressed tar size portably (GNU + BSD).
      TAR_TOTAL="$(gzip -l "$ARCHIVE" 2>/dev/null | awk 'NR==2 {print $2}')"
      case "${TAR_TOTAL:-}" in
        ''|*[!0-9]*) ;;
        *)
          if [ "$TAR_TOTAL" -gt 134217728 ]; then
            echo -e "\033[31m>> SECURITY ERROR: archive expands beyond the 128 MB limit (${TAR_TOTAL} bytes).\033[0m"
            exit 1
          fi
          ;;
      esac
      tar xzf "$ARCHIVE" -C "$TMP" 2>/dev/null || true
      EXTRACTED="$(find "$TMP" -maxdepth 2 -type f -name 'forgum' | head -n1 || true)"
      if [ -n "$EXTRACTED" ]; then
        chmod +x "$EXTRACTED" 2>/dev/null || true
        if "$EXTRACTED" --version >/dev/null 2>&1; then
          EXTRACTED_VER="$("$EXTRACTED" --version 2>/dev/null | awk '{print $2}' || true)"
          if [ -n "$EXTRACTED_VER" ] && [ "$VERSION" != "latest" ] && [ "$EXTRACTED_VER" != "$VERSION" ]; then
            echo -e "\033[33m>> Downloaded binary version ($EXTRACTED_VER) does not match requested target version ($VERSION). Falling back to source build...\033[0m"
            DOWNLOAD_OK=0
          else
            if [ -w "$INSTALL_DIR" ]; then
              install -m 0755 "$EXTRACTED" "$BIN_PATH"
            else
              run_elevated install -m 0755 "$EXTRACTED" "$BIN_PATH"
            fi
            echo -e "\033[32m>> Successfully installed prebuilt binary ($EXTRACTED_VER): $BIN_PATH\033[0m"
          fi
        else
          echo -e "\033[33m>> Prebuilt binary incompatible with host C library (GLIBC/musl mismatch). Falling back to source build...\033[0m"
          DOWNLOAD_OK=0
        fi
      else
        DOWNLOAD_OK=0
      fi
    fi
  fi

  if [ "$DOWNLOAD_OK" -eq 0 ]; then
    echo -e "\033[33m>> Prebuilt release asset unavailable for ${TARGET_ARCH}-${TARGET_OS}. Compiling Forgum from source...\033[0m"
    ensure_build_dependencies

    if [ -f "Cargo.toml" ]; then
      echo -e "\033[36m>> Building local workspace (--package forgum-engine --bin forgum)...\033[0m"
      cargo build --release --package forgum-engine --bin forgum
      install -m 0755 "target/release/forgum" "$BIN_PATH"
    else
      echo -e "\033[36m>> Fetching latest source from https://github.com/${REPO}.git...\033[0m"
      BUILD_DIR="$TMP/src"
      CLONE_BRANCH=()
      CARGO_BRANCH_ARG=()
      if [ "$CHANNEL" = "dev" ]; then
        CLONE_BRANCH=("--branch" "dev")
        CARGO_BRANCH_ARG=("--branch" "dev")
      fi
      if git clone --depth 1 "${CLONE_BRANCH[@]}" "https://github.com/${REPO}.git" "$BUILD_DIR" 2>/dev/null; then
        cargo build --release --manifest-path "$BUILD_DIR/Cargo.toml" --package forgum-engine --bin forgum
        install -m 0755 "$BUILD_DIR/target/release/forgum" "$BIN_PATH"
      else
        echo -e "\033[36m>> Compiling via cargo install --git...\033[0m"
        cargo install --git "https://github.com/${REPO}.git" "${CARGO_BRANCH_ARG[@]}" --package forgum-engine --bin forgum --root "$TMP/cargo-bin" --force
        install -m 0755 "$TMP/cargo-bin/bin/forgum" "$BIN_PATH"
      fi
    fi
    echo -e "\033[32m>> Compilation and installation complete: $BIN_PATH\033[0m"
  fi
fi

# --- install mascot data if available in source checkout ---------------------
SHARE_DIR="/usr/local/share/forgum"
if [ ! -w /usr/local/share ] && [ ! -w /usr/local ]; then
  SHARE_DIR="$HOME/.local/share/forgum"
fi
if [ -d "data" ]; then
  mkdir -p "$SHARE_DIR" 2>/dev/null || run_elevated mkdir -p "$SHARE_DIR" 2>/dev/null || true
  cp -r data/. "$SHARE_DIR/" 2>/dev/null || run_elevated cp -r data/. "$SHARE_DIR/" 2>/dev/null || true
elif [ -n "${BUILD_DIR:-}" ] && [ -d "$BUILD_DIR/data" ]; then
  mkdir -p "$SHARE_DIR" 2>/dev/null || run_elevated mkdir -p "$SHARE_DIR" 2>/dev/null || true
  cp -r "$BUILD_DIR/data/." "$SHARE_DIR/" 2>/dev/null || run_elevated cp -r "$BUILD_DIR/data/." "$SHARE_DIR/" 2>/dev/null || true
fi

# --- check & update PATH (idempotent prepend) --------------------------------
case ":$PATH:" in
  *":$INSTALL_DIR:"*) ;;
  *)
    printf '\033[32m>> Adding %s to PATH...\033[0m\n' "$INSTALL_DIR"
    # W-02: shell-quote the directory and keep escapes in the format string
    # only. Single-quoting via `printf %q` prevents a path containing `"`,
    # `$`, backticks or newlines from injecting commands into rc files.
    QUOTED_INSTALL_DIR="$(printf '%q' "$INSTALL_DIR")"
    PATH_BLOCK="# >>> forgum path >>>
export PATH=${QUOTED_INSTALL_DIR}:\"\$PATH\"
# <<< forgum path <<<"
    for rc in "$HOME/.bashrc" "$HOME/.zshrc" "$HOME/.bash_profile" "$HOME/.profile"; do
      if [ -f "$rc" ]; then
        if ! grep -q "forgum path" "$rc"; then
          printf "\n%s\n" "$PATH_BLOCK" >> "$rc"
          printf '\033[32m>> Added PATH export to %s\033[0m\n' "$rc"
        fi
      fi
    done
    ;;
esac

# --- record installation receipt --------------------------------------------
RECEIPT_DIR="$HOME/.config/forgum"
mkdir -p "$RECEIPT_DIR"
NOW_TS="$(date +%s 2>/dev/null || echo 0)"
# I-01: escape values before embedding them in JSON - a quote in an env- or
# CLI-derived value must not be able to reshape the receipt (it selects the
# update path when read back).
json_escape() {
  printf '%s' "$1" | sed -e 's/[\\"]/\\&/g' -e 's/\t/\\t/g' | tr -d '\r\n'
}
cat > "$RECEIPT_DIR/install_receipt.json" <<EOF
{
  "installer_source": "standalone",
  "channel": "$(json_escape "${CHANNEL}")",
  "version": "$(json_escape "${VERSION}")",
  "bin_path": "$(json_escape "${BIN_PATH}")",
  "installed_at": ${NOW_TS},
  "platform": "$(json_escape "${RAW_OS}")",
  "arch": "$(json_escape "${ARCH}")",
  "is_wsl": ${IS_WSL},
  "distro": "$(json_escape "${DISTRO_ID}")",
  "package_manager": "$(json_escape "${PACKAGE_MANAGER}")",
  "auto_update": true
}
EOF

# --- launch wizard or headless setup ---------------------------------------
TELEM_ARGS=()
if [ -n "$TELEMETRY" ]; then
  TELEM_ARGS=("--telemetry" "$TELEMETRY")
fi

if [ "$HEADLESS" -eq 1 ] || [ ! -t 0 ]; then
  # Headless execution or piped curl invocation (e.g. curl ... | bash)
  "$BIN_PATH" install --headless "${TELEM_ARGS[@]}"
  echo ""
  echo -e "\033[32m✦ FORGUM CELESTIAL INSTALLATION COMPLETE ✦\033[0m"
  echo -e "  • Installed binary: \033[36m${BIN_PATH}\033[0m"
  echo -e "  • Channel: \033[35m${CHANNEL}\033[0m | Release: \033[33m${TAG}\033[0m"
  echo -e "  • Run '\033[32mforgum\033[0m' to launch, or '\033[36mforgum tui\033[0m' for the configuration studio."
  echo ""
elif [ -t 0 ] && [ -t 1 ]; then
  # Standard interactive terminal execution
  "$BIN_PATH" install "${TELEM_ARGS[@]}"
else
  # Fallback headless execution
  "$BIN_PATH" install --headless "${TELEM_ARGS[@]}"
fi
