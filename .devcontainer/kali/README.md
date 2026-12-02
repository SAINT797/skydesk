# Kali Linux Codespace (XFCE desktop + tools)

## Start it
1. On GitHub open this repo > **Code** > **Codespaces** > **...** > **New with options**.
2. Pick the **Kali** configuration and the **2-core** machine. Create.
3. Wait. The install runs in the background and takes roughly 20-40 minutes:
   ```
   tail -f ~/kali-setup.log      # ends with "DONE"
   ```
4. Start the desktop and open it in your browser:
   ```
   desktop
   ```
   Open the **Ports** tab, click the globe next to port **6080**, and add `/vnc.html` to the address. Click Connect.
   Keep that port **Private**. The desktop has no password; GitHub's login is the lock.
5. Stop the desktop with `desktop-stop`.

## What is installed
- Kali default tool set (`kali-linux-default`, about 13 GB): Nmap, Wireshark, Burp Suite Community, John, Metasploit, Hydra, SQLmap, Aircrack and more.
- XFCE desktop in the browser (TigerVNC + noVNC).
- Reverse engineering / forensics: GDB, Ghidra, Cutter, radare2, Volatility 3, YARA, FLOSS, binwalk, Sleuth Kit.
- Light blue team: Suricata, fail2ban, auditd, Lynis, ClamAV, rkhunter, chkrootkit, tcpdump, tshark, Velociraptor.
- Data / DevOps: Jupyter, pandas, numpy, matplotlib, scikit-learn, ansible, docker, node, git-lfs.

Optional (run them yourself, only if you have disk to spare):
- `bash .devcontainer/kali/extras-ai.sh`: Garak, Giskard, promptfoo, JupyterLab, a vulnerable LLM agent lab.
- `bash .devcontainer/kali/labs.sh`: Mutillidae and Metasploitable in Docker (best effort).

## Not included, and why
- **Full `kali-linux-everything` (34 GB):** bigger than the Codespace disk.
- **TheHive, MISP, Elastic, Wazuh, GitLab, Splunk:** each needs several GB of RAM; together far more than 8 GB.
- **Nessus:** needs a free activation code and lots of space; install it yourself if you want it.
- **Ollama:** works but is slow on CPU; small models only (see the note in `extras-ai.sh`).
- **PyCharm, GitHub Desktop, Cisco Packet Tracer:** desktop apps that need accounts or have no Linux build.
- **Binary Ninja:** paid; use Ghidra or Cutter, or the free browser version.

## Save your free hours and storage
- Free plan: 120 core-hours (about 60 hours on 2-core) and 15 GB-month of storage per month.
- Stop the Codespace when finished: `gh codespace stop`. A stopped one uses no hours, only storage.
- **Delete** it when you won't use it for a while. This setup is roughly 15-20 GB, so keeping it stopped for weeks eats the storage quota.

## Only scan what you are allowed to
Run offensive tools only against systems you own or have written permission to test (your own labs, TryHackMe, HackTheBox). Scanning random targets from Codespaces can get your GitHub account suspended.
