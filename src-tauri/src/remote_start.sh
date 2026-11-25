PORT=5901
listening() { (ss -ltn 2>/dev/null || netstat -ltn 2>/dev/null) | grep -q ":$PORT "; }

if listening; then echo OK; exit 0; fi
if ! command -v vncserver >/dev/null 2>&1; then echo NEEDS_INSTALL; exit 3; fi

mkdir -p "$HOME/.vnc"
if [ ! -f "$HOME/.vnc/xstartup" ]; then
  cat > "$HOME/.vnc/xstartup" <<'XEOF'
#!/bin/sh
unset SESSION_MANAGER
unset DBUS_SESSION_BUS_ADDRESS
if command -v dbus-launch >/dev/null 2>&1; then
  exec dbus-launch --exit-with-session startxfce4
fi
exec startxfce4
XEOF
  chmod +x "$HOME/.vnc/xstartup"
fi

# Bound to the server's loopback only; reachable solely through the SSH tunnel.
LOG=/tmp/skydesk-vnc.log
vncserver :1 -localhost yes -SecurityTypes None --I-KNOW-THIS-IS-INSECURE -geometry 1600x900 -depth 24 >"$LOG" 2>&1 \
  || vncserver :1 -localhost yes -SecurityTypes None -geometry 1600x900 -depth 24 >"$LOG" 2>&1 \
  || { cat "$LOG"; exit 1; }

for i in 1 2 3 4 5 6 7 8; do
  if listening; then echo OK; exit 0; fi
  sleep 1
done
cat "$LOG"
exit 1
