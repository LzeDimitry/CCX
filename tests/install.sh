#!/usr/bin/env bash
# Exercise a fresh install and an upgrade without touching a user's CCX files.
set -euo pipefail
cd "$(dirname "$0")/.."
root=$(mktemp -d)
trap 'rm -rf -- "$root"' EXIT
export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
export HOME="$root" XDG_CONFIG_HOME="$root/.config" XDG_DATA_HOME="$root/.local/share"
unset CODEX_HOME
bin="$HOME/.local/bin"
bash install.sh --no-deps
test -x "$bin/ccx"
"$bin/ccx" --check
mv "$bin/ccx" "$bin/ccx-rust"
ln -s ccx-rust "$bin/ccx"
bash install.sh --no-deps
test -L "$bin/ccx"
"$bin/ccx" --check
unlink "$bin/ccx"
echo keep > "$root/unrelated"
ln -s "$root/unrelated" "$bin/ccx"
if bash install.sh --no-deps; then
    echo 'Unexpected success with unrelated symlink' >&2
    exit 1
fi
test -L "$bin/ccx"
grep -qx keep "$root/unrelated"
