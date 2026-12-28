#!/usr/bin/env bash
set -euo pipefail
umask 077
cd "$(dirname "$(realpath "$0")")"
base=${ACP_BIONIC_PROJECT:-$HOME/.local/share/acp-bionic-bridge}
dest="$base/rust"
bin="$HOME/.local/bin/acp-bionic-bridge"
reference_version='1.2.9+2'
if [[ ! -x /usr/bin/bionic || ! -f /usr/bin/bionic ]]; then
    echo "Install Bionic Desktop first (lmstudio-bionic $reference_version). Expected /usr/bin/bionic." >&2
    exit 1
fi
installed_version=$(dpkg-query -W -f='${Version}' lmstudio-bionic 2>/dev/null || true)
if [[ $installed_version != "$reference_version" ]]; then
    echo "Warning: lmstudio-bionic version ${installed_version:-unknown}. Reference version: $reference_version." >&2
fi
if [[ ${1:-} == --vision ]]; then
    command -v jq >/dev/null
    command -v pgrep >/dev/null
    cfg="$HOME/.lmstudio/apps/bionic/.internal/settings.json"
    [[ -f $cfg && ! -L $cfg ]] || { echo "Start Bionic once to create settings.json."; exit 1; }
    if pgrep -u "$UID" -x bionic >/dev/null; then
        echo "Close Bionic Desktop before configuring vision."
        exit 1
    fi
    model='zai-org/GLM-5.3-Flash'
    jq -e --arg model "$model" '.payload | any(.modelIdentifier == $model and .vision == true)'         "${cfg%/*}/ng-cloud-models.json" >/dev/null || { echo "GLM-5.3-Flash unavailable in the Bionic vision catalog."; exit 1; }
    if jq -e '.agent.visionSubagentModelSpecifier != null' "$cfg" >/dev/null; then
        echo "Keeping the existing vision model."
        exit 0
    fi
    bak=$(mktemp "$cfg.pre-vision.XXXXXXXX")
    cp "$cfg" "$bak"
    temp=$(mktemp "$cfg.XXXXXXXX")
    trap 'rm -f "$temp"' EXIT
    jq -e --arg model "$model" 'select(.agent | type == "object") |
        .agent.visionSubagentModelSpecifier = {type:"cloudInference", model:$model}' "$bak" > "$temp"
    cmp -s "$bak" "$cfg" || { echo "Settings changed. Try again."; exit 1; }
    mv "$temp" "$cfg"
    echo "Vision fallback set to GLM-5.3-Flash. Backup: $bak"
    exit 0
fi
if [[ ${1:-} == --t3 ]]; then
    command -v jq >/dev/null
    "$bin" inspect | grep -F 'editor accessible: true'
    cfg="$HOME/.t3/userdata/settings.json"
    [[ -f $cfg && ! -L $cfg ]] || { echo "settings.json not found or is a symlink"; exit 1; }
    bak=$(mktemp "$HOME/.t3/userdata/settings.pre-rust.XXXXXXXX")
    cp "$cfg" "$bak"
    echo "T3 backup: $bak"
    temp=$(mktemp "$cfg.XXXXXXXX")
    trap 'rm -f "$temp"' EXIT
    jq -e --arg bin "$bin" '
      .providerInstances.acpRegistry_bionic as $p |
      if $p.driver=="acpRegistry" and $p.config.source=="local" and
      ($p.config.commandPath==$bin or $p.config.commandArgs==["acp"])
      then .providerInstances.acpRegistry_bionic.config.commandPath=$bin |
           .providerInstances.acpRegistry_bionic.config.commandArgs=["acp"]
      else error("Unexpected Bionic+ configuration") end' "$bak" > "$temp"
    cmp -s "$bak" "$cfg" || { echo "T3 changed its settings. Try again.";exit 1; }
    mv "$temp" "$cfg"
    echo "Bionic+ now uses acp-bionic-bridge. Restart T3 when idle."
    exit 0
fi
[[ $# == 0 ]] || { echo "Usage: bash install.sh [--t3|--vision]"; exit 1; }
[[ $(uname -s) == Linux ]] || { echo "Linux is required."; exit 1; }
for tool in xvfb-run Xvfb xauth xdotool dbus-run-session pgrep; do command -v "$tool" >/dev/null || { echo "Missing $tool";exit 1; };done
[[ ! -e $bin && ! -L $bin ]] || { echo "$bin already exists. Leaving it unchanged."; exit 1; }
if [[ -f SHA256SUMS && -f bin/acp-bionic-bridge ]]; then
    [[ $(uname -m) == x86_64 ]] || { echo "The bundled binary requires x86_64."; exit 1; }
    sha256sum --check SHA256SUMS
    [[ ! -e $dest && ! -L $dest ]] || { echo "$dest already exists. Leaving it unchanged."; exit 1; }
    mkdir -p "$base"
    mkdir "$dest"
    cp -R Cargo.toml Cargo.lock src tests LICENSE README.md install.sh .gitignore "$dest/"
    echo "Sources: $dest"
    executable=bin/acp-bionic-bridge
else
    cargo build --locked --release
    executable="${CARGO_TARGET_DIR:-target}/release/acp-bionic-bridge"
fi
install -Dm755 "$executable" "$bin"
"$bin" --version
echo "Executable: $bin"
echo "T3 unchanged. Try $bin start and $bin inspect"
