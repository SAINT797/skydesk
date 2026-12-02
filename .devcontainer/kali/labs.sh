#!/usr/bin/env bash
# OPTIONAL: vulnerable practice targets in Docker (best effort, Docker-in-a-container can be fiddly).
set -u
sudo pgrep dockerd >/dev/null || { sudo nohup dockerd >/tmp/dockerd.log 2>&1 & sleep 8; }
cd ~ && git clone --depth 1 https://github.com/webpwnized/mutillidae-docker 2>/dev/null || true
(cd ~/mutillidae-docker && sudo docker compose up -d) || echo "Mutillidae failed, see docker logs"
sudo docker run -d --name metasploitable2 tleemcjr/metasploitable2:latest sh -c "/bin/services.sh && tail -f /dev/null" \
  || echo "Metasploitable container failed"
echo "Mutillidae: forward port 80 of its container; Metasploitable IP: sudo docker inspect -f '{{.NetworkSettings.IPAddress}}' metasploitable2"
echo "Only attack these local practice targets."
