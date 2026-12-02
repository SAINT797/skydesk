# SkyDesk

Tiny (~5 MB binary, well under 100 MB installer) SSH client with a built-in terminal and a
remote graphical desktop. Windows, Linux, macOS.

Works with any VM that gives you SSH: Oracle Cloud, GitHub Codespaces (via SSH), AWS, VPS, etc.

## Use
1. Connect: host, user, private key (file path, or paste it), passphrase if any.
2. **Terminal** tab: full interactive shell.
3. **Desktop** tab -> *Start*: starts TigerVNC + XFCE on the VM (loopback only) and shows it
   through the SSH tunnel. If the VM has no desktop yet, click *Install desktop on server*;
   the command is typed into the terminal so you can see it and enter your sudo password.

All traffic goes over the single SSH connection. No ports are opened on the VM except SSH.

## Security
- First connection pins the server's host key (trust on first use); a changed key is refused.
- Saved profiles hold host/user/port/key *path* only. Pasted keys and passphrases live in memory only.
- The local desktop bridge listens on 127.0.0.1 with a random path token and an Origin check.
- The remote VNC has no password but only listens on the VM's loopback. Do not use on a
  multi-user server you don't trust.

## Providers
The sidebar has presets for Oracle Cloud, AWS, Hoody and InstaBox (plus any SSH server).
- **Hoody:** user `root`, host `{projectId}-{computerId}-ssh.{serverName}.computers.hoody.com`. Add your public key under the computer's Connect tab. Each computer needs its own key.
- **InstaBox:** enter your API key (`ibk_...`) and the machine ID (`m_...`). SkyDesk requests a short-lived SSH certificate for your key on every connect and verifies the server against InstaBox's CA. The API key is never saved.

## GitHub Codespaces
Pick **GitHub Codespaces** in the sidebar. Needs the GitHub CLI on your PC:
```
gh auth login
gh auth refresh -h github.com -s codespace
gh codespace ssh -c YOUR-CODESPACE-NAME     # once, so gh creates its key
```
Then press Refresh, pick the Codespace and Connect. SkyDesk runs `gh codespace ssh --stdio` as the transport,
and a stopped Codespace is started automatically. Tick *Stop the Codespace when I press Disconnect* to save hours.
Closing the app without pressing Disconnect leaves it running until GitHub's idle timeout stops it.
A ready-made Kali desktop configuration is in `.devcontainer/kali/`.

## Auto-update
The app checks GitHub Releases on start and offers "Install and restart". To ship an update:
push a new tag (`v0.1.1`, `v0.1.2`, ...). CI sets the version from the tag, signs the build and
publishes the release plus `latest.json`. One-time setup: add the repo secret
`TAURI_SIGNING_PRIVATE_KEY` (Settings > Secrets and variables > Actions).

## Offline workspace
A remote desktop can't be reached with zero network, so Offline works on a saved local copy:
1. While online: connect, open **Offline workspace**, pick the remote folder (default `~`), **Pull from server**.
2. Offline (no internet, no VM needed): browse and edit the copy, and use the local terminal that opens inside it.
3. Back online: connect, **Push my changes**. Only files you changed are sent.

Safety: Pull refuses if you have unpushed local edits. Push overwrites the server's version of
the files you changed (no merge), so don't edit the same files on the server in between.
The copy lives in the app data folder under `mirror/<profile>`. Nothing is encrypted at rest,
so keep secrets out of the folder you mirror (e.g. avoid `~/.ssh`).

## Build
    npm install
    npx tauri dev        # run
    npx tauri build      # installer in src-tauri/target/release/bundle
Linux needs: libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev libayatana-appindicator3-dev.
Push a `v*` tag to get Windows/Linux/macOS installers from GitHub Actions.
