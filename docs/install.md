# Installation

damasco is a single binary that runs as a systemd service on a Linux server. The installer downloads a release, verifies it and sets up the service. One installation serves several sites from one panel. A reverse proxy in front of damasco terminates HTTPS for the panel, for the preview of each site, `<slug>.preview.<panel>`, and for the domains of the sites.

## Requirements

| | Minimum | Notes |
| :--- | :--- | :--- |
| Architecture | x86_64 or aarch64 | Static binaries, independent of the C library of the distribution |
| systemd | 249 | Ubuntu 22.04 and later, Debian 12 and 13, RHEL 9 and its derivatives (AlmaLinux, Rocky Linux), Fedora 40, Arch Linux, openSUSE Tumbleweed and Raspberry Pi OS based on Debian 12 or 13 qualify. systemd 254 and later start damasco in the `main` leaf of its cgroup (`DelegateSubgroup=`); with older ones damasco moves itself there, and the log notes that systemd ignores `DelegateSubgroup=` |
| cgroups | v2 (unified hierarchy) | The default on every distribution listed above |
| User namespaces | Available to unprivileged users | On Ubuntu 23.10 and later the installer adds an AppArmor profile for bubblewrap |
| bubblewrap | The distribution's | Installed by the installer. Before 0.8 (Ubuntu 22.04, RHEL 9) it lacks `--disable-userns`; the system call filter of the sandbox then refuses new user namespaces in its place |
| Memory | 2 GB, 4 GB recommended | By default the agent may use 40% of the memory (at most 4 GiB with `assistant.full`, 2 GiB without) and a build 50% (at most 3 GiB). One agent turn and one build run at a time per installation, whatever the number of sites |
| Disk | 5 GB free | Runtimes downloaded on first use (Node.js, Claude Code, Codex and, with `assistant.full`, the agent's headless Chromium: about 1 GB together); for each site, its `node_modules`, published releases and media. The panel warns under 2 GiB free |
| Network | Outbound HTTPS | Runtime downloads, the assistant's API, npm |

The installer installs `bubblewrap`, `git`, `ca-certificates`, `libatomic` (needed by the Node.js that damasco downloads) and the libraries and fonts of the agent's headless Chromium (NSS, ATK, X11, GBM, ALSA, fontconfig, Liberation) when missing, through `apt-get`, `dnf`, `pacman` or `zypper`.

Installation is tested before each release on Ubuntu 24.04 (x86_64 and aarch64), and by hand on Ubuntu 22.04 and 26.04, Debian 12 and 13, AlmaLinux 9 and Fedora 45, the last two with SELinux enforcing. The aarch64 builds of damasco, Node.js, Claude Code and Codex are compatible with kernels using 16K pages, such as the one of the Raspberry Pi 5: their segments are aligned to 64K and their allocators do not assume 4K pages.

Two DNS records point to the server before the installation: the panel, for example `panel.example.com`, and the wildcard of the previews, `*.preview.panel.example.com`. The domains of the sites come later, from the panel, which lists the records each one needs (see [Sites and domains](#sites-and-domains)). HTTPS is required: the session and preview cookies are `Secure`. An installation without a domain needs neither DNS records nor HTTPS, and is reachable only from the machine itself or through an SSH tunnel (see [Without a domain](#without-a-domain)).

## Install

```bash
curl -fsSL https://get.damasco.dev/install.sh | sudo bash
```

`get.damasco.dev/install.sh` redirects to the installer of the latest release on GitHub, `https://github.com/x71c9/damasco/releases/latest/download/install.sh`, which works the same.

The installer asks for the domain of the panel, for example `panel.example.com`; the preview of each site answers on `<slug>.preview.<panel>`, such as `blog.preview.panel.example.com`. An empty answer installs without a domain, on `admin.localhost`; an IP address is refused, since the previews need names under the panel. Without a terminal, for example in provisioning scripts, the domain comes from `DAMASCO_PANEL`. Variables go after `sudo`, which does not pass the caller's environment:

```bash
curl -fsSL https://get.damasco.dev/install.sh \
  | sudo DAMASCO_PANEL=panel.example.com bash
```

| Variable | Effect |
| :--- | :--- |
| `DAMASCO_PANEL` | Domain of the panel on a new installation; `admin.localhost` (or another `*.localhost` name) installs without a domain. Required without a terminal |
| `DAMASCO_INSTANCE` | Name of an installation besides the default one, see [Several installations on one machine](#several-installations-on-one-machine) |
| `DAMASCO_PORT` | Local port of a new installation: 4100 for the default one, the first free one from 4101 for the others when unset |
| `DAMASCO_ASK_PORT` | How a new installation brings its names to the reverse proxy. A port: Caddy asks damasco on it before getting a certificate, so domains added in the panel work at once; the default installation uses 4099 when unset. `none`: the names go into the proxy by hand, the default for named installations and the choice for nginx. Only one installation per machine asks on a port |
| `DAMASCO_UPGRADE` | `1`: only replaces the binary and the units and restarts every installation, never creates one (what `damasco update` does) |
| `DAMASCO_VERSION` | Release tag to install, for example `v2.0.0`; the latest release when unset |
| `DAMASCO_BASE_URL` | Directory or URL holding the release archives and `SHA256SUMS`, instead of GitHub |
| `DAMASCO_PREFIX` | Installs the files under this directory without root and without touching systemd; for testing the installer |
| `DAMASCO_DRY_RUN` | `1`, or the argument `--dry-run` (`curl -fsSL https://get.damasco.dev/install.sh \| bash -s -- --dry-run`): the question, the steps and the closing instructions, simulated, without root and without downloading, installing or writing anything |

The installer, in order:

1. checks the architecture and the version of systemd;
2. downloads `damasco-<arch>-linux.tar.gz` and `SHA256SUMS` from the release and verifies the checksum;
3. installs the missing packages (`bubblewrap`, `git`, `ca-certificates`, `libatomic`, the libraries of the headless Chromium);
4. writes the files listed below, keeping an existing configuration;
5. creates the `damasco` system user, enables `damasco.socket` and `damasco.service`;
6. starts the service, waits until it listens, and shows the result of the environment checks the service ran at start;
7. prints the next steps: the DNS records, the reverse proxy (with the Caddy configuration when the installation asks on a port) and the one-time link that creates the owner of the installation; without a domain, how to open the panel on the machine or through an SSH tunnel; last, the two commands that uninstall ([Uninstall](#uninstall)).

On a terminal the output has colours and a progress indicator for each step; `NO_COLOR` turns the colours and the animation off. In a pipe or a log, each step is a plain line starting with `damasco:`.

| Path | Content |
| :--- | :--- |
| `/usr/local/bin/damasco` | The binary, with the panel embedded |
| `/usr/local/lib/damasco/uninstall.sh` | The uninstaller of the release, run by `damasco uninstall` |
| `/etc/damasco/damasco.toml` | Configuration |
| `/etc/systemd/system/damasco.service`, `damasco.socket` | Service and listening socket (`127.0.0.1:4100`) |
| `/etc/systemd/system/damasco-update.service`, `damasco-update.path` | Updates asked from the panel, run as root |
| `/etc/sysusers.d/damasco.conf` | The `damasco` system user |
| `/etc/apparmor.d/damasco-bwrap` | Only where AppArmor restricts user namespaces |
| `/var/lib/damasco` | Data directory, created by systemd, readable by `damasco` only |

The checksum guards against corrupted downloads. `SHA256SUMS` comes from the same release as the archive, so it does not replace trust in the GitHub repository.

### Without a domain

An installation without a domain is meant for trying damasco before a domain exists. The panel is `admin.localhost`, and the configuration adds, under `[hosts]`:

```toml
panel = "admin.localhost"
scheme = "http"
port = 4100
```

Browsers resolve `localhost` and its subdomains to their own machine without DNS. The panel answers on `http://admin.localhost:4100`, the preview of each site on `http://<slug>.preview.admin.localhost:4100` and its published version on `http://<slug>.localhost:4100`, with no certificate and no reverse proxy. damasco listens on `127.0.0.1` only, so nothing is open to the network.

- **On the same machine** (a Linux laptop or desktop): the browser opens `http://admin.localhost:4100`.
- **From another computer** (a server): an SSH tunnel carries the port, and stays open while the panel is in use:

  ```bash
  ssh -N -L 4100:127.0.0.1:4100 <user>@<server>
  ```

  The two port numbers stay equal: the panel refuses requests whose origin names another port. With PuTTY the same tunnel goes in Connection › SSH › Tunnels (source port `4100`, destination `127.0.0.1:4100`). Phones cannot open such a tunnel.

Browsers count each `localhost` name as a site of its own, so the preview inside the panel is a third-party frame. Its cookie is partitioned (`SameSite=None; Secure; Partitioned`), which Chrome keeps over plain HTTP on `localhost` names: in Chrome the panel, the one-time link of the owner and the preview inside the panel work through a tunnel to a server. Safari refuses `Secure` cookies over plain HTTP and blocks cookies in third-party frames: the panel works, the frame of the preview shows "This preview is private", and Preview opens the preview in a tab of its own, through a second cookie, `SameSite=Lax`. Both were tested with Chrome on Linux and Safari 26 on macOS; Firefox is not verified.

Moving to a domain later:

1. point the domain and `*.preview.<domain>` to the server;
2. in `/etc/damasco/damasco.toml`, set `panel` to the domain and remove `scheme` and `port`, then `systemctl restart damasco`;
3. set up the reverse proxy ([Reverse proxy](#reverse-proxy)).

Sites and their history stay. Sessions end, since the cookies change name with HTTPS, and the published sites leave `<slug>.localhost` until domains are added in the panel.

## Several installations on one machine

One installation serves several sites from one panel. A machine holds several installations, each with its own panel, sites, data, owner, assistant sign-in, system user and port, next to the default one or without it. `DAMASCO_INSTANCE` names a new one; `router` is reserved:

```bash
curl -fsSL https://get.damasco.dev/install.sh \
  | sudo DAMASCO_INSTANCE=blog DAMASCO_PANEL=panel.blog.example.com bash
```

| | Default installation | Installation `blog` |
| :--- | :--- | :--- |
| Service and socket | `damasco.service`, `damasco.socket` | `damasco@blog.service`, `damasco@blog.socket` |
| Port | 4100 | the first free one from 4101, or `DAMASCO_PORT`; in `damasco@blog.socket.d/listen.conf` |
| System user | `damasco` | `damasco-blog` |
| Configuration | `/etc/damasco/damasco.toml` | `/etc/damasco-blog/damasco.toml` |
| Data | `/var/lib/damasco` | `/var/lib/damasco-blog` |
| Updates from the panel | `damasco-update.path` | `damasco-update@blog.path` |
| Owner link | `sudo damasco owner-link` | `sudo damasco --instance blog owner-link` |
| Names in the reverse proxy | Asked on port 4099, or `DAMASCO_ASK_PORT` | By hand, or `DAMASCO_ASK_PORT` |

Names use lower-case letters, digits and `-`, up to 32 characters. The reverse proxy sends the hostnames of each installation to its port. Caddy has one address to ask about certificates, so only one installation per machine receives its domains automatically: the default one unless `DAMASCO_ASK_PORT=none`, or a named one installed with `DAMASCO_ASK_PORT` on a machine where no other installation asks. The installer refuses a second one. The panel, previews and domains of the other installations go into the proxy by hand, see [Names by hand](#names-by-hand). The binary, the AppArmor profile and the units are shared: installing or upgrading any installation restarts all of them on the new binary. Each installation downloads its own runtimes into its data directory and has its own memory limits, computed from the memory of the whole machine: on a small machine `limits.agent_memory` and `limits.build_memory` keep several installations within it.

## NixOS

On NixOS the installer does not apply: units and users belong in the system configuration. The repository is a flake with the package and a NixOS module:

```nix
{
  inputs.damasco.url = "github:x71c9/damasco/v2.19.1";

  outputs = { nixpkgs, damasco, ... }: {
    nixosConfigurations.server = nixpkgs.lib.nixosSystem {
      modules = [
        damasco.nixosModules.default
        {
          nixpkgs.config.allowUnfreePredicate = pkg: nixpkgs.lib.getName pkg == "claude-code";
          services.damasco = {
            enable = true;
            panelDomain = "panel.example.com";
            askPort = 4099;
            caddy.enable = true;
            instances.blog = { panelDomain = "panel.blog.example.com"; port = 4101; };
          };
        }
      ];
    };
  };
}
```

| Option | Default | Meaning |
| :--- | :--- | :--- |
| `services.damasco.enable` | `false` | The default installation |
| `services.damasco.panelDomain` | | Domain of the panel; the previews answer on `<slug>.preview.<panelDomain>`. |
| `services.damasco.port` | `4100` | Local port the reverse proxy forwards to |
| `services.damasco.askPort` | `null` | Local port where Caddy asks whether a name is served, before getting its certificate; domains added in the panel then work without touching the proxy. One installation per machine at most |
| `services.damasco.caddy.enable` | `false` | Caddy in front of the installation with `askPort`: one block serves its panel, previews and domains, with on-demand certificates. Other installations go into `services.caddy.virtualHosts` by hand |
| `services.damasco.settings` | `{ }` | Further keys of `damasco.toml`, such as `limits` or `sandbox` |
| `services.damasco.instances.<name>` | `{ }` | More installations, each with `panelDomain`, `port` (required), `askPort` and `settings` |
| `services.damasco.nodejs` | `nodejs_26` | Node.js, from the nixpkgs of the system |
| `services.damasco.claudeCode` | the flake's | Claude Code, from the nixpkgs of the damasco flake |
| `services.damasco.chromium` | the flake's | The agent's headless browser, from the nixpkgs of the damasco flake, as Claude Code; `null` leaves the agent without one. The module also turns on fontconfig and the default fonts |
| `services.damasco.package` | the flake's | The damasco package |

The module creates the same names and paths as the installer: `damasco.service` with the user `damasco`, `/etc/damasco/damasco.toml` and `/var/lib/damasco`; for `instances.blog`, `damasco-blog.service`, `/etc/damasco-blog/damasco.toml` and `/var/lib/damasco-blog`. The rest of this guide applies as it is, apart from these differences:

- **Runtimes.** The Node.js and Claude Code builds damasco downloads expect a dynamic loader NixOS does not have, so they come from nixpkgs: Node.js from the system's, Claude Code from the one the damasco flake locks, in the version damasco is tested with. `inputs.damasco.inputs.nixpkgs.follows` replaces that nixpkgs: on a stable channel Claude Code is then older, and may offer no artifacts. Claude Code is unfree, hence the `allowUnfreePredicate` above, which applies to that nixpkgs too. Codex, a static binary, is still downloaded by damasco.
- **Upgrades.** The version follows the flake input: `nix flake update damasco`, then `nixos-rebuild switch`. The panel shows a newer release with that command instead of a button, and `damasco update` refuses to run.
- **Reverse proxy.** `caddy.enable` writes the configuration of [Caddy with domains from the panel](#caddy-with-domains-from-the-panel) for the installation with `askPort`. The names of the other installations go into `services.caddy.virtualHosts`, or `services.nginx.virtualHosts` with `proxyPass` and WebSockets enabled, as in [Names by hand](#names-by-hand).

## The owner

The first start prints a link valid for 24 hours that creates the owner's account. Each restart prints a new one until the owner exists, and earlier links stay valid. The link is also in the log of the installation's unit, `damasco@blog` for an installation named `blog` (`damasco-blog` on NixOS); the page the panel shows before the owner exists gives the command with the right unit:

```bash
journalctl -u damasco | grep setup
journalctl -u damasco@blog | grep setup
```

A new link, which resets the owner's password once the owner exists, comes from the binary. Run as root, it acts as the installation's own user, so the files it writes stay readable by the service; `--instance blog` picks a named installation:

```bash
sudo damasco owner-link
sudo damasco --instance blog owner-link
```

## Sites and domains

A new installation has one site, `main`. Settings › Sites creates and deletes sites. The slug of a site names its preview, `<slug>.preview.<panel>`, and never changes: 1 to 32 lower-case letters, digits and single hyphens; `preview`, `admin`, `www` and `api` are reserved. Each site has its own folder, history, conversations and publications. The previews open only with a panel session; a published site is public and sets no cookie.

The domains of a site are added in Settings › Sites, on the site's page. A domain serves the published site as soon as it is added; adding `example.com` with its www also adds `www.example.com`, which redirects to it (308). A name already served by the installation (the panel, a preview, a domain of another site) is refused, as are IP addresses and names under the panel. Names with non-ASCII characters are entered in punycode.

Next to each domain the panel lists the DNS records it needs, to create at the registrar of the domain: A and AAAA records with the addresses of the panel for the domain, a CNAME to the domain for its www. A check then asks `/_damasco/health` on the domain, over HTTPS and then over HTTP:

| Result | Meaning | Next step |
| :--- | :--- | :--- |
| Active | HTTPS reaches this installation | None |
| No certificate | HTTP reaches this installation, HTTPS not yet | A minute for the reverse proxy to get the certificate; if it lasts, the log of the proxy says why |
| Another server | Another server answers: the DNS points elsewhere, or a proxy or a CDN stands in front of the domain | The records at the registrar, or the settings of the CDN |
| Unreachable | Nothing answers, or the name does not exist | The records at the registrar; a new record can take a while to propagate |

The panel also warns when the previews' wildcard, `*.preview.<panel>`, does not resolve to the addresses of the panel, and when less than 2 GiB are free in the data directory.

An installation whose names go into the proxy by hand lists, on the page of each site, the preview and the domains to add.

## Reverse proxy

damasco listens on `127.0.0.1:4100` and tells the panel, the previews and the domains apart by the `Host` header. The proxy forwards every hostname of an installation to the same address, keeps the original `Host`, and passes the client address in `X-Forwarded-For`. The panel uses Server-Sent Events for the chat and a WebSocket for the terminal, so the proxy must not buffer responses and must allow upgrades. Media uploads and files attached in the chat are up to 20 MiB each.

### Caddy with domains from the panel

Caddy obtains the certificates, keeps `Host`, sets `X-Forwarded-For`, streams events and upgrades WebSockets without further settings. With on-demand TLS it gets the certificate of a name on its first visit, after asking damasco whether the name is served: the panel, the preview of an existing site, a domain added in the panel. damasco answers 200 or 403 on `domains.ask_listen` (`127.0.0.1:4099` by default), so certificates are requested only for names of the installation, and a domain added in the panel works without touching the proxy:

```caddy
{
	on_demand_tls {
		ask http://127.0.0.1:4099/ask
	}
}

https:// {
	tls {
		on_demand
	}
	reverse_proxy 127.0.0.1:4100
}
```

The `https://` block answers every name without a block of its own: other sites in the same Caddyfile keep theirs. Caddy needs ports 80 and 443 reachable from the internet for the certificate challenges.

### Names by hand

Without an address to ask, each name goes into the proxy: the panel, the preview of each site and each domain, www included. A new site or domain needs a new line in the proxy before it works. With Caddy:

```caddy
panel.example.com, main.preview.panel.example.com, example.com, www.example.com {
	reverse_proxy 127.0.0.1:4101
}
```

A wildcard certificate for `*.preview.<panel>`, from a DNS challenge, covers every preview at once; Caddy needs the module of the DNS provider for it.

With nginx:

```nginx
map $http_upgrade $connection_upgrade {
    default upgrade;
    ''      close;
}

server {
    listen 80;
    listen [::]:80;
    server_name panel.example.com main.preview.panel.example.com example.com www.example.com;
    return 301 https://$host$request_uri;
}

server {
    listen 443 ssl;
    listen [::]:443 ssl;
    http2 on;
    server_name panel.example.com main.preview.panel.example.com example.com www.example.com;

    ssl_certificate     /etc/letsencrypt/live/panel.example.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/panel.example.com/privkey.pem;

    client_max_body_size 25m;

    location / {
        proxy_pass http://127.0.0.1:4101;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection $connection_upgrade;
        proxy_buffering off;
        proxy_read_timeout 1h;
    }
}
```

The certificate covers every name in `server_name`, for example with `certbot certonly --nginx -d panel.example.com -d main.preview.panel.example.com -d example.com -d www.example.com`, run again with the new names after each site or domain.

### A proxy on another machine

damasco trusts `X-Forwarded-For` only from the addresses in `proxy.trusted`, by default `127.0.0.1` and `::1`. A proxy on another machine needs its address there, and the socket must listen on an address that machine can reach:

```toml
[proxy]
trusted = ["10.0.0.2"]
```

```bash
sudo systemctl edit damasco.socket
```

```ini
[Socket]
ListenStream=
ListenStream=10.0.0.1:4100
```

```bash
sudo systemctl restart damasco.socket damasco.service
```

The port is then reachable from the network: a firewall must restrict it to the proxy.

## Configuration

`/etc/damasco/damasco.toml`, applied with `sudo systemctl restart damasco`.

| Key | Default | Meaning |
| :--- | :--- | :--- |
| `listen` | | Address to listen on when systemd does not pass a socket; ignored in the default installation, where `damasco.socket` decides |
| `data_dir` | | Data directory; a relative path is resolved against the directory of the configuration file |
| `hosts.panel` | | Hostname of the panel; the preview of each site is `<slug>.preview.<panel>`, and the sites' own domains are added in the panel |
| `hosts.scheme` | `"https"` | How browsers reach the hostnames |
| `hosts.port` | | Port in public addresses, when not the default of the scheme |
| `domains.ask_listen` | | Loopback address where Caddy asks whether a name is served (`GET /ask?domain=<name>`: 200 or 403), before getting its certificate. Unset: names go into the proxy by hand |
| `proxy.trusted` | `["127.0.0.1", "::1"]` | Addresses whose client header is trusted |
| `proxy.header` | `"x-forwarded-for"` | Header that carries the client address |
| `limits.agent_memory` | 40% of memory, at most 4G (2G without `assistant.full`) | Memory ceiling of the agent, for example `"1536M"`. With `assistant.full`, running out of memory stops one process, usually the largest (a build, a browser), instead of the whole group |
| `limits.build_memory` | 50% of memory, at most 3G | Memory ceiling of a build |
| `sandbox.build_allow` | `[]` | Hosts the builds may reach on top of the built-in ones, for example `"*.githubusercontent.com"` |
| `sandbox.agent_allow` | `[]` | Hosts the agent may reach on top of the built-in ones. The services a browser calls by itself (Google's components, updates and network time) are refused without asking anyone, unless listed here |
| `sites.single` | `false` | One site only: the panel offers no new site and the server refuses one. The owner cannot change it; set by whoever runs the server, for example for an installation given to a client |
| `assistant.connectors` | `true` | The connectors of the Claude account the assistant signs in with (the services added at claude.ai, such as Google Drive) and its artifacts, design systems included. The assistant asks in the chat before using each one the first time; Settings › Assistant lists those allowed. `false` keeps them all away |
| `assistant.full` | `true` | The assistant works as its CLI does in a terminal: technical replies, builds and development servers in the sandbox, a headless Chromium to look at the pages, and its own MCP servers, permissions, hooks, skills, plugins and settings (`~/.claude`, `~/.codex`, the site's `.codex`), shared by every site of the installation. Codex keeps approvals on request and damasco's sandbox, and its account's apps, its own browser and computer use off. `false` gives the rules for people who are not technical (plain words, no builds or development servers from the chat) and a home no session can change |
| `runtimes.chromium` | | The agent's headless Chromium, used instead of the one damasco downloads (on NixOS, the module sets it) |

Without a `[runtimes]` section damasco downloads and manages Node.js, Claude Code and Codex in fixed versions under the data directory, and, with `assistant.full`, Chrome for Testing's headless shell for the agent. With `[runtimes]` naming Node.js and Claude Code, the agent has a browser only through `runtimes.chromium`.

## Checking the machine

The service checks the environment at every start. Until the checks pass, the panel works but the agent and the builds stay disabled. The log of the last start shows the result:

```bash
sudo systemctl restart damasco
journalctl -u damasco -b | grep -E 'environment ready|FAIL|warn'
```

Only the checks run by the service are conclusive: the unit's hardening and cgroup delegation are part of what they test. `sudo damasco check` is a quick diagnosis of the machine, run as the installation's user.

| Check | Requirement |
| :--- | :--- |
| `systemd` | systemd is the init system |
| `cgroup v2` | Unified cgroup hierarchy mounted |
| `delegation` | The service's cgroup is delegated, with the `memory`, `cpu` and `pids` controllers |
| `user namespaces` | Unprivileged user namespaces allowed |
| `bubblewrap` | `bwrap` found and able to start a sandbox |
| `git` | `git` found |

Run outside the service, `delegation` reports a warning, not a failure.

## Upgrade

Three ways lead to the same result:

- **From the panel.** Settings shows the version at the foot of the menu and, to the owner, a button when a newer release exists. The service runs unprivileged and cannot replace its own binary: the button leaves an empty request file in the data directory, and `damasco-update.path` starts `damasco-update.service`, which runs `damasco update` as root. The panel reloads when the new version answers.
- **With the binary,** as root; `--version` picks a release:

  ```bash
  sudo damasco update
  sudo damasco update --version v2.0.1
  ```

- **With the installer,** run again; `DAMASCO_VERSION` picks a release:

  ```bash
  curl -fsSL https://get.damasco.dev/install.sh | sudo bash
  ```

`damasco update` downloads the installer of the release from GitHub and runs it with `DAMASCO_UPGRADE=1`, so all three install the same files. The binary is shared by every installation on the machine, so an upgrade restarts all of them, whichever panel asked for it.

Upgrades stay within the major version. The panel and `damasco update` offer the newest release of the installed major version, even when GitHub marks a newer major version as the latest release, and `damasco update --version` refuses a release of another major version. A new major version may change the configuration and the data directory: its release notes say what it needs.

The configuration and the data directory stay as they are. Units and the binary are replaced; local changes to the units belong in drop-ins (`systemctl edit`). Before applying database migrations damasco copies the database to a `backups/` directory next to it: `installation.db` to `/var/lib/damasco/backups/`, and the `site.db` of each site to the `backups/` of its folder. While the service restarts, `damasco.socket` keeps incoming connections waiting instead of refusing them.

Going back to an earlier release after a migration is not supported: restore the backup taken before the upgrade, see [backup.md](backup.md).

## Uninstall

```bash
sudo damasco uninstall
```

The command runs the uninstaller of the installed release, which the installer keeps in `/usr/local/lib/damasco/uninstall.sh`. The same script comes from the web, for a machine where the binary is missing or broken, or an installation older than 2.18.0:

```bash
curl -fsSL https://get.damasco.dev/uninstall.sh | sudo bash
```

The uninstaller lists the installations on the machine, with their panel, number of sites and size of the data, and says what is deleted. It goes on only after the name of the machine (`uname -n`) is typed back. Without a terminal, `DAMASCO_CONFIRM` carries that name; a wrong or missing answer deletes nothing.

Everything goes, for every installation: the sites with their history, media, releases and builds, the logins of the assistants, the configuration, the data directory, the system user, then the binary, the uninstaller, the systemd units and the AppArmor profile. Published sites go offline at once. A copy of the data directory is the only way back ([Backup and restore](backup.md)).

| Variable or argument | Effect |
|---|---|
| `DAMASCO_INSTANCE=<name>`, `--instance <name>` with `damasco uninstall` | Removes only that named installation; the program stays while other installations remain. |
| `DAMASCO_KEEP_DATA=1`, `--keep-data` | Stops every installation and removes the program, keeping configuration, data and system users. Running the installer again, once per installation (with `DAMASCO_INSTANCE` for the named ones), brings them back as they were. |
| `DAMASCO_CONFIRM=<name of the machine>` | Confirms without a terminal. |
| `DAMASCO_DRY_RUN=1`, `--dry-run` | Lists what would go and asks, without stopping or deleting anything and without root; on a machine without damasco, on a sample installation. |

From the web, arguments go after `bash -s --` and variables after `sudo`:

```bash
sudo damasco uninstall --keep-data
sudo damasco --instance blog uninstall
curl -fsSL https://get.damasco.dev/uninstall.sh | sudo bash -s -- --keep-data
curl -fsSL https://get.damasco.dev/uninstall.sh | sudo DAMASCO_INSTANCE=blog bash
```

A data directory moved elsewhere with `data_dir` is deleted only when it holds `installation.db` and belongs to the installation's user; otherwise it stays, and the uninstaller says so. A part that cannot be removed is a warning and the rest goes on: running the uninstaller again finishes the job.

The uninstaller leaves in place the packages the installer added (bubblewrap, git, the libraries of the agent's browser), which other programs may use, the names of damasco in the reverse proxy, and the DNS records. On NixOS it refuses to run: the module `services.damasco` goes from the configuration, and its data directory stays until removed by hand.
