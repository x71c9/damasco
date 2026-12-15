---
name: damasco
description: Teaches how to install, run and remove damasco, the self-hosted website builder in which Claude Code or Codex build a site through a chat, and guides the installation step by step on a Linux server or laptop. Covers the requirements, the install command, a panel domain or none (admin.localhost through an SSH tunnel), DNS records and the reverse proxy, the owner's one-time link, upgrades, backups and restores, several installations on one machine, checks, logs, known problems and the uninstaller.
when_to_use: When someone wants to install damasco, try it without a domain, put it behind Caddy or another proxy, add a domain later, upgrade it, back it up, restore it, move it to another server, understand an error of the installer or of the service, or uninstall it.
---

# damasco: installation and maintenance

damasco is a single binary that runs as a systemd service on a Linux machine. One installation serves several sites from one panel; Claude (Claude Code) or ChatGPT (Codex), through the owner's own subscription, build and change the sites through a chat, and a CMS keeps them editable without the assistant. Repository: https://github.com/x71c9/damasco (AGPL-3.0).

## How to guide

- The person learns while doing. Before each step, say in one or two sentences what it does and why; give one step at a time; check its result before the next one.
- Start by finding out, in one short exchange: the machine (provider, distribution, architecture, `systemctl --version`), how the person reaches it (SSH user, root or sudo), whether a domain exists and where its DNS is managed, and whether the goal is a quick trial or a lasting installation.
- Commands run on the machine are given to the person, who pastes back the output. Run them directly only through access the person granted in this conversation, and never the uninstaller, a restore or `rm` on damasco's directories without an explicit yes for that command.
- The owner's one-time link (`…/setup#…`) and the password open the panel: do not repeat them in summaries or write them to files.
- The documentation of the installed release is the reference for anything not covered here. `damasco --version` prints the release; read `https://raw.githubusercontent.com/x71c9/damasco/v<version>/docs/install.md` and `…/docs/backup.md` (`master` before the first installation), section by section, instead of answering from memory.

## Requirements

- Linux, x86_64 or aarch64, with systemd 249 or later and cgroups v2: Ubuntu 22.04 and later, Debian 12 and 13, RHEL 9 and derivatives (AlmaLinux, Rocky), Fedora, Arch, openSUSE Tumbleweed, Raspberry Pi OS on Debian 12 or 13. Not macOS or Windows directly: there, a Linux virtual machine. Not Alpine, Void or other distributions without systemd. NixOS uses the flake's module `services.damasco` (docs/install.md, NixOS), not the installer.
- 2 GB of memory (4 GB recommended), 5 GB of free disk, outbound HTTPS.
- A Claude or ChatGPT subscription, connected later in the panel (Settings › Assistant).
- For a lasting installation: a domain whose DNS the person controls.

## Install

```bash
curl -fsSL https://get.damasco.dev/install.sh | sudo bash
```

- `curl -fsSL https://get.damasco.dev/install.sh | bash -s -- --dry-run` shows the question, the steps and the final screen without root and without changing anything: a safe first look.
- The installer asks one question, the domain of the panel. An empty answer installs without a domain, on `admin.localhost`; an IP address is refused, since every preview lives at `<slug>.preview.<panel>`.
- Without a terminal (scripts, cloud-init) the answer comes from a variable, after `sudo`: `curl -fsSL https://get.damasco.dev/install.sh | sudo DAMASCO_PANEL=panel.example.com bash`.
- It installs bubblewrap, git, ca-certificates, libatomic and the libraries of the agent's headless Chromium when missing; on a new VPS that step is silent for a minute or two.
- The final screen gives the next steps and the one-time link that creates the owner (valid 24 hours; every restart prints a new one until the owner exists).

### Without a domain

For trying damasco. Panel on `http://admin.localhost:4100`, plain HTTP on the loopback only: nothing is open to the network.

- On the same Linux machine: open `http://admin.localhost:4100`.
- From another computer: an SSH tunnel, kept open while the panel is in use, with the same port on both sides (the panel refuses requests whose origin names another port):

  ```bash
  ssh -N -L 4100:127.0.0.1:4100 <user>@<server>
  ```

  `<user>` is the account used to log in to the server, often not root on cloud images.
- Chrome shows the preview inside the panel. Safari shows "This preview is private" in the frame and opens the preview in a tab of its own through the Preview button; that is expected without HTTPS.
- Moving to a domain later: DNS records as below; in `/etc/damasco/damasco.toml`, under `[hosts]`, `panel = "<domain>"` and remove `scheme` and `port`; `sudo systemctl restart damasco`; the reverse proxy. Sites and history stay; sessions end.

### With a domain

1. DNS, before or right after installing: the panel (`panel.example.com`) and the wildcard of the previews (`*.preview.panel.example.com`), A and AAAA to the server.
2. Reverse proxy with HTTPS in front of `127.0.0.1:4100`. The default installation lets Caddy ask damasco (`127.0.0.1:4099/ask`) before getting each certificate, so the domains added later in the panel work at once; the installer prints that Caddyfile. Other proxies (nginx): the names go in by hand, keeping the `Host` header, allowing WebSocket upgrades and not buffering responses (docs/install.md, Reverse proxy).
3. The one-time link creates the owner; then the panel connects the assistant and builds the first site, `main`.
4. The domain of a site is added in Settings › Sites; the panel lists the DNS records it needs and checks them.

## Running it

| Task | Command |
| :--- | :--- |
| State and log | `systemctl status damasco`, `journalctl -u damasco -f` |
| Quick diagnosis of the machine | `sudo damasco check` |
| New owner link, or lost password | `sudo damasco owner-link` |
| Configuration | `/etc/damasco/damasco.toml`, then `sudo systemctl restart damasco` |
| Data | `/var/lib/damasco` (sites, history, media, releases, assistant logins) |
| Upgrade | the button in the panel's Settings, `sudo damasco update`, or the install command again |
| Uninstall | `sudo damasco uninstall` (see Uninstall) |
| A release | `sudo damasco update --version v2.17.0`; upgrades stay within the major version, and going back after a migration means restoring a backup |

The result of the environment checks, which the service runs at every start:

```bash
journalctl -u damasco -b | grep -E 'environment ready|FAIL|warn'
```

Several installations on one machine: `DAMASCO_INSTANCE=blog` on the install command creates `damasco@blog` with user `damasco-blog`, `/etc/damasco-blog`, `/var/lib/damasco-blog` and the next free port from 4101; commands take `--instance blog`. The binary is shared, so an upgrade restarts every installation.

## Backups

damasco does not back itself up: the job is the configuration and the data directory, copied off the machine. SQLite databases in WAL mode are never copied with `cp` while the service runs. The simplest consistent copy stops both units for seconds:

```bash
sudo systemctl stop damasco.socket damasco.service
sudo tar -C / -czf /root/damasco-$(date +%F).tar.gz \
  --exclude=var/lib/damasco/runtimes \
  --exclude='var/lib/damasco/sites/*/site/node_modules' \
  etc/damasco var/lib/damasco
sudo systemctl start damasco.socket damasco.service
```

The copy without stopping (`sqlite3 .backup`), the restore on a new machine and the test of the procedure are in docs/backup.md: read it before a restore or a move.

## Uninstall

```bash
sudo damasco uninstall
```

It runs the uninstaller of the installed release, kept in `/usr/local/lib/damasco/uninstall.sh`. When the binary is missing or broken, or the installation predates 2.18.0, the same script comes from the web: `curl -fsSL https://get.damasco.dev/uninstall.sh | sudo bash`.

It lists the installations with their panel, sites and size, says what is deleted, and goes on only after the name of the machine (`uname -n`) is typed back. Everything goes: sites, history, media, assistant logins, configuration, data, system users, binary, units. Published sites go offline at once, with no way back but a backup.

- `--dry-run` (`damasco uninstall --dry-run`, or `… | bash -s -- --dry-run` without sudo): shows it all and deletes nothing.
- `--keep-data` (`sudo damasco uninstall --keep-data`): removes only the program; the install command brings the installation back as it was.
- `sudo damasco --instance blog uninstall` (from the web: `DAMASCO_INSTANCE=blog` after `sudo`): only that installation.
- Left in place: the packages the installer added, the reverse proxy configuration and the DNS records.

Before running it for real, ask whether a backup exists and whether the sites published from this installation may go offline.

## Known problems

| Symptom | Cause | Way out |
| :--- | :--- | :--- |
| The installer waits at the domain question, Enter and Ctrl+C do nothing | Installer older than 2.15.1 under sudo-rs (Ubuntu 26.04) | Close the SSH session, kill `sudo` from a second one (`pkill -KILL -x sudo`), run the current installer |
| "could not read the answer from the terminal" | Older sudo-rs (0.2.5 to 0.2.8) | The install command with `sudo DAMASCO_PANEL=<domain or admin.localhost> bash` after the pipe |
| "Could not get lock /var/lib/dpkg/lock" | cloud-init or unattended-upgrades on a new VPS | Wait a few minutes, run the installer again |
| "systemd N is too old" | Distribution older than the requirements | A supported distribution |
| `warn user namespaces: … AppArmor profile` on Ubuntu 26.04 | Ubuntu ships its own profile for bwrap | Harmless when the log has no `FAIL` line and no "cannot run" line: the sandbox works; `sudo damasco check` confirms |
| `sudo damasco …`: command not found (RHEL, AlmaLinux) | sudo's `secure_path` lacks `/usr/local/bin` | `sudo /usr/local/bin/damasco …` |
| Panel opens through the tunnel, sign-in or preview fail | Different ports on the two sides of the tunnel | `-L 4100:127.0.0.1:4100`, the same number twice |
| Panel works, the agent and builds are disabled | An environment check failed | The `FAIL` line of the log; docs/install.md, Checking the machine |
| A site's domain shows "No certificate" or "Unreachable" | DNS not propagated yet, or the proxy has not the name | The records the panel lists; the proxy's log |

Anything else: the log of the service first (`journalctl -u damasco -b --no-pager`), then the documentation of the installed release, then https://github.com/x71c9/damasco/issues.
