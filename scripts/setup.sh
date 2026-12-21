#!/usr/bin/env bash
set -euo pipefail

echo -e "\033[36m// Initializing osno2 environment provisioning sequence...\033[0m"

# 1. Enforce dependencies
if ! command -v wezterm &> /dev/null; then
    echo -e "\033[33mWarning: WezTerm not found on PATH. osno2 will run in fallback terminal mode.\033[0m"
    echo -e "\033[33m         Install WezTerm: https://wezfurlong.org/wezterm/installation.html\033[0m"
fi

if ! command -v cargo &> /dev/null; then
    echo -e "\033[31mError: Rust toolchain not found. Install via https://rustup.rs\033[0m"
    exit 1
fi

# 2. Determine platform config directory (mirrors ProjectDirs::from("", "", "osno2"))
case "$(uname -s)" in
    Linux*)
        CONFIG_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/osno2"
        ;;
    Darwin*)
        CONFIG_DIR="$HOME/Library/Application Support/osno2"
        ;;
    MINGW*|MSYS*|CYGWIN*)
        CONFIG_DIR="${APPDATA}/osno2"
        ;;
    *)
        CONFIG_DIR="$HOME/.config/osno2"
        ;;
esac

LIBRARY_DIR="$CONFIG_DIR/library"
PLAYLISTS_DIR="$CONFIG_DIR/playlists"

echo "Platform config directory: $CONFIG_DIR"
echo "Creating production directories..."
mkdir -p "$CONFIG_DIR" "$LIBRARY_DIR" "$PLAYLISTS_DIR"

# 3. Seed the production WezTerm config without overwriting existing data.
# The launcher also seeds/refreshes this file at runtime (it only ever
# writes the osno2-managed copy); seeding here just makes a manual
# `wezterm --config-file` launch work before the first osno2 run.
# NOTE: the filename must match AppPaths::wezterm_config().
if [ ! -f "$CONFIG_DIR/wezterm-osno2.lua" ]; then
    echo "Seeding WezTerm config to $CONFIG_DIR/wezterm-osno2.lua"
    cp assets/wezterm.lua "$CONFIG_DIR/wezterm-osno2.lua"
else
    echo "Existing osno2 WezTerm config detected. Skipping seed."
fi

# 4. Scaffold dev_env sandbox (mirrors debug AppPaths layout)
DEV_CONFIG="dev_env/config"
DEV_LIBRARY="dev_env/library"
DEV_PLAYLISTS="dev_env/playlists"

if [ ! -d "$DEV_CONFIG" ]; then
    echo "Creating dev_env sandbox..."
    mkdir -p "$DEV_CONFIG" "$DEV_LIBRARY" "$DEV_PLAYLISTS"
else
    echo "dev_env already exists. Skipping."
fi

# Seed dev wezterm config so the launcher works without a release build.
# Debug builds no longer redirect here automatically: point osno2 at the
# sandbox explicitly with
#   OSNO2_CONFIG_DIR="$PWD/dev_env/config" OSNO2_IPC_RUNTIME_DIR="$PWD/dev_env/ipc"
if [ ! -f "$DEV_CONFIG/wezterm-osno2.lua" ]; then
    echo "Seeding WezTerm config to $DEV_CONFIG/wezterm-osno2.lua"
    cp assets/wezterm.lua "$DEV_CONFIG/wezterm-osno2.lua"
fi

echo -e "\033[32m// Environment sequence verified successfully.\033[0m"
