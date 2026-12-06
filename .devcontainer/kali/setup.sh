#!/usr/bin/env bash
# Installs Kali's default toolset + XFCE desktop (noVNC) + extras. Safe to re-run: finished steps are skipped,
# and one failing package never stops the rest. Progress: tail -f ~/kali-setup.log
set -u
export DEBIAN_FRONTEND=noninteractive
STATE="$HOME/.kali-setup"; mkdir -p "$STATE" "$HOME/bin"
APT=(sudo -E apt-get -y -o Dpkg::Options::=--force-confold -o Dpkg::Options::=--force-confdef)
log() { echo "[$(date +%H:%M:%S)] $*"; }

# inst NAME pkg...   -> install in one go; if that fails, retry package by package and skip the missing ones
inst() {
  local name=$1; shift
  [ -f "$STATE/$name.done" ] && { log "skip $name (done)"; return; }
  log ">>> $name"
  if "${APT[@]}" install --no-install-recommends "$@"; then touch "$STATE/$name.done"; log "OK $name"; return; fi
  log "batch failed, trying one by one"
  for p in "$@"; do "${APT[@]}" install --no-install-recommends "$p" || log "SKIPPED package: $p"; done
  touch "$STATE/$name.done"
}

log "disk before: $(df -h /workspaces 2>/dev/null | tail -1)"
sudo apt-get update || log "apt update failed"
echo "wireshark-common wireshark-common/install-setuid boolean false" | sudo debconf-set-selections

# 1. Desktop first (small), so you can use it while the big install continues
inst wallpapers kali-wallpapers-all
inst desktop xfce4 xfce4-terminal xfce4-whiskermenu-plugin xfce4-goodies dbus-x11 kali-menu kali-themes firefox-esr \
     tigervnc-standalone-server tigervnc-common tigervnc-tools novnc websockify

cat > "$HOME/bin/desktop" <<'EOS'
#!/usr/bin/env bash
mkdir -p ~/.vnc
cat > ~/.vnc/xstartup <<'X'
#!/bin/sh
unset SESSION_MANAGER
unset DBUS_SESSION_BUS_ADDRESS
exec dbus-launch --exit-with-session startxfce4
X
chmod +x ~/.vnc/xstartup
vncserver -kill :1 >/dev/null 2>&1
vncserver :1 -localhost yes -SecurityTypes None --I-KNOW-THIS-IS-INSECURE -geometry 1600x900 -depth 24 \
  || vncserver :1 -localhost yes -SecurityTypes None -geometry 1600x900 -depth 24 || exit 1
pkill -f "websockify.*6080" 2>/dev/null
nohup websockify --web=/usr/share/novnc 6080 localhost:5901 >/tmp/websockify.log 2>&1 &
echo "Desktop running. In the PORTS tab open port 6080, then add /vnc.html to the URL."
EOS
cat > "$HOME/bin/desktop-stop" <<'EOS'
#!/usr/bin/env bash
vncserver -kill :1; pkill -f "websockify.*6080"; echo stopped
EOS
chmod +x "$HOME/bin/desktop" "$HOME/bin/desktop-stop"
grep -q 'HOME/bin' "$HOME/.bashrc" || echo 'export PATH="$HOME/bin:$PATH"' >> "$HOME/.bashrc"

# 2. Kali's default tool set (about 13 GB installed per Kali's docs)
inst kali-default kali-linux-default

# 3. Reverse engineering, forensics, blue team, data/DevOps (single installs, missing names are skipped)
inst re-forensics gdb gdb-multiarch ghidra radare2 yara binwalk foremost sleuthkit
inst blue suricata fail2ban auditd lynis clamav rkhunter chkrootkit tcpdump tshark
inst data-devops jupyter-notebook python3-pip pipx python3-pandas python3-numpy python3-matplotlib \
     python3-scipy python3-sklearn jq tmux htop ansible docker.io docker-compose git-lfs nodejs npm

# 4. FLOSS (pip package name: flare-floss) in its own isolated env
inst build-tools build-essential g++ python3-dev
if [ ! -f "$STATE/floss.done" ]; then
  log ">>> floss"; pipx install flare-floss && touch "$STATE/floss.done" || log "FAILED floss"
  pipx ensurepath >/dev/null 2>&1
fi

# Volatility 3 (the apt package is not reliably available): isolated pipx install, command is `vol`
if [ ! -f "$STATE/vol3.done" ]; then
  log ">>> volatility3"; pipx install volatility3 && touch "$STATE/vol3.done" || log "FAILED volatility3"
fi

# 5. Velociraptor (single binary from GitHub releases)
if [ ! -f "$STATE/velociraptor.done" ]; then
  log ">>> velociraptor"
  # No GitHub API or gh needed: follow the /latest redirect, then read the asset list page.
  TAG=$(curl -fsSIL -o /dev/null -w '%{url_effective}' https://github.com/Velocidex/velociraptor/releases/latest | sed 's#.*/tag/##')
  PATHPART=$(curl -fsSL "https://github.com/Velocidex/velociraptor/releases/expanded_assets/$TAG" \
             | grep -o 'href="[^"]*linux-amd64"' | head -1 | cut -d'"' -f2)
  if [ -n "$TAG" ] && [ -n "$PATHPART" ] \
     && sudo curl -fsSL -o /usr/local/bin/velociraptor "https://github.com$PATHPART" \
     && sudo chmod +x /usr/local/bin/velociraptor; then
    touch "$STATE/velociraptor.done"; log "OK velociraptor ($TAG)"
  else log "FAILED velociraptor (tag=$TAG)"; fi
fi

log "disk after: $(df -h /workspaces 2>/dev/null | tail -1)"
touch "$STATE/ALL.done"
log "DONE. Start the desktop with:  desktop"
