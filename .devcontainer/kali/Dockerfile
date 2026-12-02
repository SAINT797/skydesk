# Small base only. The heavy tool install happens in setup.sh after the Codespace starts,
# so the disk holds ONE copy of everything (a baked image would be stored twice).
FROM kalilinux/kali-rolling:latest
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      sudo git curl wget ca-certificates gnupg procps locales openssh-client \
      less nano vim zsh unzip xz-utils libatomic1 libstdc++6 \
 && rm -rf /var/lib/apt/lists/* \
 && useradd -m -s /bin/bash -G sudo vscode \
 && echo 'vscode ALL=(ALL) NOPASSWD:ALL' > /etc/sudoers.d/vscode \
 && chmod 0440 /etc/sudoers.d/vscode
