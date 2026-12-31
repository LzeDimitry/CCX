#!/usr/bin/env bash
set -Eeuo pipefail
umask 022
YES=0 NO_DEPS=0
for arg in "$@"; do case "$arg" in
  --yes) YES=1 ;;
  --no-deps) NO_DEPS=1 ;;
  -h|--help) printf 'Використання: %s [--yes] [--no-deps]\n' "${0##*/}"; exit 0 ;;
  *) printf 'Помилка: невідомий аргумент: %s\n' "$arg" >&2; exit 2 ;;
esac; done
say() { printf '%s\n' "$*"; }
die() { printf 'Помилка: %s\n' "$*" >&2; exit 1; }
confirm() {
  (( YES )) || { read -r -p "$1 [y/N] " a && [[ $a == [yY] || $a == [yY][eE][sS] || $a == [тТ] || $a == [тТ][аА][кК] ]]; }
}
(( EUID != 0 )) || die "не запускайте встановлення від імені root."
cd -- "$(dirname -- "${BASH_SOURCE[0]}")"
[[ -f Cargo.toml && -f Cargo.lock ]] || die "запустіть install.sh із клону CCX (немає Cargo.toml або Cargo.lock)."
BIN_DIR="$HOME/.local/bin"
DEST="$BIN_DIR/ccx"
if [[ -L $DEST ]]; then
  link=$(readlink -- "$DEST") || die "не вдалося прочитати посилання $DEST."
  [[ $link == /* ]] || link="$BIN_DIR/$link"
  [[ $(readlink -m -- "$link") == "$(readlink -m -- "$BIN_DIR/ccx-rust")" ]] || die "$DEST вказує не на ccx-rust; не змінюю невідоме посилання."
  TARGET="$BIN_DIR/ccx-rust"
else
  [[ ! -e $DEST || -f $DEST ]] || die "$DEST існує, але це не звичайний файл."
  TARGET="$DEST"
fi
[[ ! -L $TARGET && ( ! -e $TARGET || -f $TARGET ) ]] || die "$TARGET не є звичайним файлом."
# shellcheck source=/dev/null
OS=$(. /etc/os-release 2>/dev/null && printf '%s %s' "${ID:-}" "${ID_LIKE:-}") || OS=
case " $OS " in
  *" debian "*|*" ubuntu "*) FAMILY=debian; BUILD="build-essential pkg-config curl"; KITTY=kitty; SECRET=libsecret-tools ;;
  *" arch "*) FAMILY=arch; BUILD="base-devel curl"; KITTY=kitty; SECRET=libsecret ;;
  *" fedora "*) FAMILY=fedora; BUILD="gcc gcc-c++ make pkgconf-pkg-config curl"; KITTY=kitty; SECRET=libsecret ;;
  *) FAMILY=unknown; BUILD=; KITTY=; SECRET= ;;
esac
rust_ok() {
  local v; command -v cargo >/dev/null && v=$(rustc --version 2>/dev/null) || return 1
  [[ $v =~ ^rustc[[:space:]]+([0-9]+)\.([0-9]+)\.[0-9]+([[:space:]]|$) ]] || return 1
  (( 10#${BASH_REMATCH[1]} > 1 || (10#${BASH_REMATCH[1]} == 1 && 10#${BASH_REMATCH[2]} >= 89) ))
}
rust_stable_ok() { local -x RUSTUP_TOOLCHAIN=stable; rust_ok; }
gcc_ok() {
  printf 'int main(void){return 0;}\n' | gcc -x c -fsyntax-only - >/dev/null 2>&1 &&
  printf 'int main(){if constexpr(true){return 0;}}\n' | g++ -std=c++17 -x c++ -fsyntax-only - >/dev/null 2>&1
}
install_packages() { command -v sudo >/dev/null || die "для встановлення пакунків потрібен sudo."
  case $FAMILY in
    debian) sudo env DEBIAN_FRONTEND=noninteractive apt-get update && sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends "$@" ;;
    arch) sudo pacman -S --needed --noconfirm "$@" ;;
    fedora) sudo dnf install -y "$@" ;;
  esac; }
providers=()
if (( ! NO_DEPS )); then
  for cli in codex opencode; do
    if ! command -v "$cli" >/dev/null && [[ ! -e $BIN_DIR/$cli && ! -L $BIN_DIR/$cli ]] && confirm "Встановити $cli через npm у ~/.local?"; then
      case $cli in
        codex) providers+=("@openai/codex") ;;
        opencode) providers+=("opencode-ai") ;;
      esac
    fi
  done
  missing_npm=0
  if (( ${#providers[@]} )) && ! command -v npm >/dev/null; then missing_npm=1; fi
  missing_build=0; for t in gcc g++ make pkg-config; do command -v "$t" >/dev/null || missing_build=1; done
  gcc_ok || missing_build=1
  ! rust_ok && ! rust_stable_ok && ! command -v rustup >/dev/null && ! command -v curl >/dev/null && ! command -v wget >/dev/null && missing_build=1 || :
  missing_kitty=0; command -v kitty >/dev/null || missing_kitty=1
  missing_secret=0; command -v secret-tool >/dev/null || missing_secret=1
  if (( missing_build + missing_kitty + missing_secret + missing_npm )); then
    if [[ $FAMILY == unknown ]]; then
      (( ! missing_build )) || die "невідомий дистрибутив: встановіть GCC для C і C++17, стабільний Rust >= 1.89, kitty і secret-tool вручну."
    else
      pkgs=(); (( missing_build )) && read -r -a pkgs <<< "$BUILD" || :
      (( missing_kitty )) && pkgs+=("$KITTY") || :; (( missing_secret )) && pkgs+=("$SECRET") || :
      if (( missing_npm )); then pkgs+=(nodejs npm); fi
      if confirm "Встановити відсутні пакунки через sudo: ${pkgs[*]}?"; then install_packages "${pkgs[@]}" || die "не вдалося встановити пакунки."
      elif (( missing_build )); then die "без залежностей збірка неможлива."
      fi
    fi
  fi
fi
if ! rust_ok && ! rust_stable_ok; then
  (( ! NO_DEPS )) || die "потрібен стабільний Rust >= 1.89 (edition 2024); запустіть без --no-deps."
  confirm "Встановити стабільний Rust >= 1.89 через офіційний rustup?" || die "встановлення Rust скасовано."
  if command -v rustup >/dev/null; then rustup toolchain install stable || die "не вдалося встановити stable Rust."
  elif command -v curl >/dev/null; then curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable --no-modify-path || die "не вдалося встановити Rust через rustup."
  else wget -qO- https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable --no-modify-path || die "не вдалося встановити Rust через rustup."
  fi
  export PATH="$HOME/.cargo/bin:$PATH"; hash -r
fi
if ! rust_ok; then
  rust_stable_ok || die "Потрібен Rust 1.89 або новіший."
  export RUSTUP_TOOLCHAIN=stable
fi
gcc_ok || die "потрібні gcc і g++ із підтримкою C та C++17; запустіть без --no-deps або встановіть їх."
cargo build --release --locked --target-dir target || die "збірка cargo не вдалася."
[[ -x target/release/ccx ]] || die "не знайдено target/release/ccx."
mkdir -p -- "$BIN_DIR"
stage=$(mktemp "$BIN_DIR/.ccx.XXXXXX")
trap '[[ -z ${stage:-} ]] || rm -f -- "$stage"' EXIT
install -m 0755 -- target/release/ccx "$stage"
mv -fT -- "$stage" "$TARGET"
stage=
say "CCX встановлено: $TARGET"
[[ ! -L $DEST ]] || say "Символьне посилання збережено: $DEST -> $(readlink -- "$DEST")"
if ! command -v kitty >/dev/null || ! command -v secret-tool >/dev/null; then say "Увага: kitty або secret-tool відсутні; встановіть їх за потреби."; fi
if (( ${#providers[@]} )); then
  command -v npm >/dev/null || die "CCX встановлено. Для вибраних CLI потрібен npm."
  npm_flags=()
  if [[ " ${providers[*]} " == *" opencode-ai "* ]]; then
    # The package needs its postinstall step to select the native executable.
    npm_version=$(npm --version)
    if (( ${npm_version%%.*} >= 12 )); then npm_flags+=(--allow-scripts=opencode-ai); fi
  fi
  npm install "${npm_flags[@]}" --global --prefix "$HOME/.local" "${providers[@]}" || die "CCX встановлено. Перевірте npm і версію Node.js для CLI."
fi
# shellcheck disable=SC2016
say 'Порада для PATH: export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$PATH"'
say "Нагадування: вхід до CLI провайдерів (Codex/OpenCode) не виконувався й необов’язковий; за потреби увійдіть вручну."
say "Конфігурацію CCX, облікові дані та служби не змінено."
