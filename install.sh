#!/usr/bin/env bash
# Installs or upgrades damasco on a Linux machine with systemd.
#
#   curl -fsSL https://get.damasco.dev/install.sh | sudo bash
#
# Running it again upgrades to the latest release; configuration and data stay
# as they are. One installation serves several sites from one panel. One
# machine can hold several installations, each with its own sites, data,
# system user and port: DAMASCO_INSTANCE names an installation besides the
# default one. The binary is shared, so an upgrade restarts every installation
# on the machine.
#
# Environment. sudo drops the variables of the caller, so they go after it:
#   curl -fsSL .../install.sh | sudo DAMASCO_PANEL=panel.example.com bash
#
#   DAMASCO_PANEL     domain of the panel, for example panel.example.com; the
#                     preview of each site gets <slug>.preview.<panel>.
#                     admin.localhost (or another *.localhost name) installs
#                     without a domain: plain HTTP on the loopback only, for
#                     a browser on the same machine or an SSH tunnel. Asked
#                     when missing on a new installation; required without a
#                     terminal
#   DAMASCO_INSTANCE  name of an installation besides the default one, for
#                     example blog: units damasco@blog.*, user damasco-blog,
#                     /etc/damasco-blog, /var/lib/damasco-blog. router is
#                     reserved
#   DAMASCO_PORT      local port of a new installation (default: 4100 for the
#                     default one, the first free one from 4101 for the others)
#   DAMASCO_ASK_PORT  how a new installation gets its domains to the reverse
#                     proxy. A port: Caddy asks damasco on it before getting a
#                     certificate, so domains added in the panel work at once
#                     (default: 4099 for the default installation). none: the
#                     names go into the proxy by hand (the default for named
#                     installations; also for nginx). One installation per
#                     machine asks on a port
#   DAMASCO_UPGRADE   1: only upgrade the binary and the units, and restart
#                     every installation; never create one (damasco update)
#   DAMASCO_VERSION   release tag to install, for example v0.1.0 (default: latest)
#   DAMASCO_BASE_URL  where to download the release from (default: GitHub)
#   DAMASCO_PREFIX    install under this directory and leave systemd alone,
#                     for testing the installer without root
#   DAMASCO_DRY_RUN   1, or the argument --dry-run: shows the question, the
#                     steps and the closing instructions without downloading,
#                     installing or writing anything, and without root:
#                     curl -fsSL .../install.sh | bash -s -- --dry-run
#   NO_COLOR          any value: no colours and no animation
#
# uninstall.sh, next to this script, removes damasco again. The installer
# keeps the one of its release in /usr/local/lib/damasco, which
# damasco uninstall runs:
#   sudo damasco uninstall
#   curl -fsSL https://get.damasco.dev/uninstall.sh | sudo bash
set -euo pipefail

REPO="x71c9/damasco"
DOCS="https://github.com/$REPO/blob/master/docs"
# The oldest tested: Ubuntu 22.04. Before 254 systemd ignores
# DelegateSubgroup= in damasco.service, and damasco moves itself into the
# main leaf of its cgroup.
MIN_SYSTEMD=249
# The panel's name when there is no domain. admin is a reserved slug, so no
# site can take the name in local mode (<slug>.localhost).
LOCAL_PANEL=admin.localhost

# Everything runs from main, so a partly downloaded script does nothing.
main() {
  ui_init
  trap cleanup EXIT
  trap 'exit 130' INT TERM

  local prefix="${DAMASCO_PREFIX:-}" upgrade="${DAMASCO_UPGRADE:-}" dry="${DAMASCO_DRY_RUN:-}"
  [ "${1:-}" != --dry-run ] || dry=1
  [ "$dry" != 0 ] || dry=""
  local systemd=""
  if [ -n "$dry" ]; then
    systemd="$(systemctl --version 2>/dev/null | awk 'NR == 1 {print $2}' || true)"
  else
    if [ -z "$prefix" ] && [ "$(id -u)" -ne 0 ]; then
      fail "run as root, for example: curl -fsSL https://get.damasco.dev/install.sh | sudo bash"
    fi
    [ "$(uname -s)" = Linux ] || fail "damasco runs on Linux only"
    [ -n "$prefix" ] || systemd="$(check_systemd)"
    for tool in curl tar gzip sha256sum; do
      command -v "$tool" >/dev/null || fail "$tool is required"
    done
  fi

  local arch
  case "$(uname -m)" in
    x86_64 | amd64) arch=x86_64 ;;
    aarch64 | arm64) arch=aarch64 ;;
    *) fail "unsupported architecture $(uname -m); releases exist for x86_64 and aarch64" ;;
  esac

  # The installation this run is about; none in upgrade mode.
  local instance="${DAMASCO_INSTANCE:-}"
  if [ -n "$instance" ] && ! [[ "$instance" =~ ^[a-z0-9][a-z0-9-]{0,31}$ ]]; then
    fail "DAMASCO_INSTANCE=$instance: use lower-case letters, digits and -, up to 32"
  fi
  [ "$instance" != router ] || fail "DAMASCO_INSTANCE=router is reserved; choose another name"
  [ -z "$upgrade" ] || [ -z "$instance" ] || fail "DAMASCO_UPGRADE upgrades every installation: leave out DAMASCO_INSTANCE"
  names "$instance"

  banner "$upgrade"
  header "$arch" "$systemd"

  WORK="$(mktemp -d)"
  local work="$WORK"

  local config="$prefix$CONFIG" panel="" port="" ask=""
  if [ -n "$dry" ]; then
    dry_run "$arch" "$upgrade"
    return
  fi
  if [ -z "$upgrade" ] && [ ! -f "$config" ]; then
    # Asked before anything is written; an upgrade keeps its configuration.
    ask_panel
    panel="$PANEL"
    port="$(free_port "$prefix")"
    ask="$(ask_port "$prefix" "$port")"
  fi

  local base
  if [ -n "${DAMASCO_BASE_URL:-}" ]; then
    base="${DAMASCO_BASE_URL%/}"
  elif [ -n "${DAMASCO_VERSION:-}" ]; then
    base="https://github.com/$REPO/releases/download/$DAMASCO_VERSION"
  else
    base="https://github.com/$REPO/releases/latest/download"
  fi

  local archive="damasco-$arch-linux.tar.gz"
  step "downloading $archive"
  curl -fsSL "$base/$archive" -o "$work/$archive" 2>"$work/curl.log" \
    || fail "could not download $base/$archive: $(tail -n 1 "$work/curl.log")"
  curl -fsSL "$base/SHA256SUMS" -o "$work/SHA256SUMS" 2>"$work/curl.log" \
    || fail "could not download $base/SHA256SUMS: $(tail -n 1 "$work/curl.log")"
  (cd "$work" && grep " $archive\$" SHA256SUMS | sha256sum --check --quiet) >/dev/null 2>&1 \
    || fail "checksum of $archive does not match SHA256SUMS"
  tar -xzf "$work/$archive" -C "$work"
  local release="$work/damasco-$arch-linux"

  local binary="$prefix/usr/local/bin/damasco" previous="" version
  if [ -x "$binary" ]; then
    previous="$("$binary" --version 2>/dev/null | awk '{print "v" $2}' || true)"
  fi
  version="$("$release/damasco" --version | awk '{print "v" $2}')"
  if [ "$previous" = "$version" ]; then
    ok "downloaded damasco $version" "sha256 verified, reinstalling $previous"
  elif [ -n "$previous" ]; then
    ok "downloaded damasco $version" "sha256 verified, upgrading $previous"
  else
    ok "downloaded damasco $version" "sha256 verified"
  fi

  [ -n "$prefix" ] || install_packages

  step "installing the binary and the units"
  install -D -m 0755 "$release/damasco" "$binary"
  # The uninstaller of this release, for damasco uninstall; older
  # releases have none.
  [ ! -f "$release/uninstall.sh" ] \
    || install -D -m 0755 "$release/uninstall.sh" "$prefix/usr/local/lib/damasco/uninstall.sh"
  install_units "$release" "$prefix"
  install_apparmor "$release" "$prefix"
  ok "installed $binary" "systemd units"
  if [ -z "$upgrade" ]; then
    write_config "$release" "$config" "$panel" "$port" "$ask"
    write_instance "$prefix" "$port"
  fi

  if [ -n "$prefix" ]; then
    note "installed under $prefix; systemd left untouched"
    return
  fi

  systemctl daemon-reload
  if [ -n "$upgrade" ]; then
    restart_all ""
    finish_upgrade "$version"
    return
  fi

  if ! systemd-sysusers "$SYSUSERS" >"$work/sysusers.log" 2>&1; then
    cat "$work/sysusers.log" >&2
    fail "systemd-sysusers could not create the user $USER_NAME"
  fi
  systemctl enable --quiet --now "$SOCKET"
  systemctl enable --quiet "$SERVICE"
  if [ -f "/etc/systemd/system/$PATH_TEMPLATE" ]; then
    systemctl enable --quiet --now "$PATH_UNIT"
  fi
  # The binary is shared: the other installations run the new one too.
  restart_all "$SERVICE"

  step "starting $SERVICE"
  systemctl restart "$SERVICE"
  wait_for_start "$SERVICE"
  local listen owner
  listen="$(listen_of "$SOCKET")"
  owner="$OWNER"
  ok "started $SERVICE" "$listen"
  show_checks

  # A run over an existing installation: its configuration was kept.
  if [ -z "$panel" ]; then
    panel="$(config_value "$config" panel)"
    port="$(config_value "$config" port)"
    title "damasco $version is running on $listen"
    if local_name "$panel"; then
      open_locally "$panel" "${port:-${listen##*:}}"
    fi
    if [ -n "$owner" ]; then
      section "Create the owner"
      row "" "$(link "$owner")"
      row "" "$(dim "one-time link, valid for 24 hours")"
    fi
    finish
    return
  fi

  title "damasco $version is running on $listen"
  if local_name "$panel"; then
    finish_local "$panel" "$port" "$owner"
  else
    finish_domain "$panel" "$listen" "$ask" "$owner"
  fi
  finish
}

# ---------------------------------------------------------------------------
# Output. On a terminal: colours, a spinner for each step and the banner. In
# a pipe or the journal (CI, updates asked from the panel): plain lines that
# start with "damasco:". NO_COLOR keeps the layout and drops colours and
# motion. Nothing here reads from the terminal: under sudo-rs the installer
# runs in the background of the terminal until the question (see ask_panel).

ui_init() {
  TTY="" COLOR="" UTF="" SPIN="" STEP=""
  if [ -t 1 ] && [ "${TERM:-dumb}" != dumb ]; then
    TTY=1
  fi
  [ -z "$TTY" ] || [ -n "${NO_COLOR:-}" ] || COLOR=1
  # sudo may drop the locale; terminals of today show UTF-8 all the same,
  # except the Linux console.
  case "${LC_ALL:-${LC_CTYPE:-${LANG:-}}}" in
    *[Uu][Tt][Ff]-8* | *[Uu][Tt][Ff]8*) UTF=1 ;;
    "" | C | POSIX) case "${TERM:-dumb}" in linux | vt* | dumb) ;; *) UTF=1 ;; esac ;;
  esac
  if [ -n "$COLOR" ]; then
    C0=$'\033[0m' C_BOLD=$'\033[1m' C_DIM=$'\033[38;5;245m' C_FAINT=$'\033[38;5;240m'
    C_TEXT=$'\033[38;5;252m' C_HEAD=$'\033[1;38;5;255m' C_ACC=$'\033[38;5;117m'
    C_OK=$'\033[38;5;114m' C_WARN=$'\033[38;5;221m' C_ERR=$'\033[38;5;203m'
    C_LINK=$'\033[4;38;5;117m'
  else
    C0="" C_BOLD="" C_DIM="" C_FAINT="" C_TEXT="" C_HEAD="" C_ACC=""
    C_OK="" C_WARN="" C_ERR="" C_LINK=""
  fi
  if [ -n "$UTF" ]; then
    G_OK="✓" G_ERR="✗" G_WARN="!" G_NOTE="·" G_ASK="›" G_SEP="·"
    FRAMES=(⠋ ⠙ ⠹ ⠸ ⠼ ⠴ ⠦ ⠧ ⠇ ⠏)
  else
    G_OK="+" G_ERR="x" G_WARN="!" G_NOTE="-" G_ASK=">" G_SEP="-"
    FRAMES=('-' "\\" '|' '/')
  fi
}

cleanup() {
  stop_spin
  [ -z "$TTY" ] || printf '\033[?25h'
  [ -z "${WORK:-}" ] || rm -rf -- "$WORK"
}

dim() { printf '%s%s%s' "$C_DIM" "$*" "$C0"; }
link() { printf '%s%s%s' "$C_LINK" "$*" "$C0"; }
code() { printf '%s%s%s' "$C_ACC" "$*" "$C0"; }

# A step that takes time: a spinner on a terminal until ok or fail.
step() {
  STEP="$1"
  if [ -z "$TTY" ]; then
    printf 'damasco: %s\n' "$1"
    return
  fi
  printf '\033[?25l'
  spin "$1" &
  SPIN=$!
}

spin() {
  local i=0 n=${#FRAMES[@]}
  trap 'exit 0' TERM
  while :; do
    printf '\r  %s%s%s %s%s%s' "$C_ACC" "${FRAMES[i]}" "$C0" "$C_TEXT" "$1" "$C0"
    i=$(((i + 1) % n))
    sleep 0.08
  done
}

stop_spin() {
  [ -n "${SPIN:-}" ] || return 0
  kill "$SPIN" 2>/dev/null || true
  wait "$SPIN" 2>/dev/null || true
  SPIN=""
  printf '\r\033[K\033[?25h'
}

# The end of a step, or a fact: a label and a detail in grey.
ok() {
  stop_spin
  STEP=""
  if [ -z "$TTY" ]; then
    printf 'damasco: %s%s\n' "$1" "${2:+ ($2)}"
    return
  fi
  printf '  %s%s%s %s%s' "$C_OK" "$G_OK" "$C0" "$1" "${2:+  $(dim "$2")}"
  printf '\n'
}

# A line printed while a step runs: above its spinner.
note() {
  if [ -z "$TTY" ]; then
    printf 'damasco: %s\n' "$*"
    return
  fi
  printf '\r\033[K  %s%s %s%s\n' "$C_FAINT" "$G_NOTE" "$*" "$C0"
}

warn() {
  if [ -z "$TTY" ]; then
    printf 'damasco: warning: %s\n' "$*"
    return
  fi
  printf '\r\033[K  %s%s%s %s\n' "$C_WARN" "$G_WARN" "$C0" "$*"
}

fail() {
  stop_spin
  if [ -z "$TTY" ]; then
    printf 'damasco: %s\n' "$*" >&2
    exit 1
  fi
  if [ -n "$STEP" ]; then
    printf '  %s%s %s%s\n' "$C_ERR" "$G_ERR" "$STEP" "$C0" >&2
    printf '    %s\n\n' "$*" >&2
  else
    printf '  %s%s%s %s\n\n' "$C_ERR" "$G_ERR" "$C0" "$*" >&2
  fi
  exit 1
}

title() {
  printf '\n  %s%s%s\n' "$C_HEAD" "$1" "$C0"
}

section() {
  printf '\n  %s%s%s\n' "$C_BOLD" "$1" "$C0"
}

# A line of a section: a label in a column of its own, then the text.
row() {
  printf '    %s%-22s%s %s\n' "$C_DIM" "$1" "$C0" "$2"
}

# The name of the product in half-block letters, with a light sweeping
# across it once; static on upgrades and under NO_COLOR. Only on a terminal
# that shows UTF-8.
banner() {
  [ -n "$TTY" ] && [ -n "$UTF" ] || return 0
  local animate=1 color=1
  [ -z "$1" ] || animate=0
  [ -n "$COLOR" ] || { animate=0; color=0; }
  printf '\n\033[?25l'
  awk -v animate="$animate" -v color="$color" '
  BEGIN {
    B["D"] = "110101101101110"; B["A"] = "111101111101101"; B["M"] = "101111101101101"
    B["S"] = "111100111001111"; B["C"] = "111100100100111"; B["O"] = "111101101101111"
    word = "DAMASCO"; n = length(word); W = 1 + n * 4
    split("252 248 244", sweep, " "); split("255 250 244", lit, " ")
    if (animate)
      for (f = 0; f * 1.4 - 6 <= W + 6; f++) {
        frame(f * 1.4 - 6, f > 0, 0); fflush(); system("sleep 0.025")
      }
    frame(0, animate, 1)
  }
  # Whether column x and bitmap row y (0 to 4) are inside a letter: letters
  # are 3 columns wide, after one column of background.
  function ink(x, y,   li, lx) {
    if (y > 4 || x < 1) return 0
    x--; li = int(x / 4); lx = x - li * 4
    if (li >= n || lx > 2) return 0
    return substr(B[substr(word, li + 1, 1)], y * 3 + lx + 1, 1) == "1"
  }
  function paint(c) { return color ? "\033[" c "m" : "" }
  # One frame of three lines, each holding two bitmap rows; with up, over
  # the previous frame. The light is at column pos, slanted; final has none.
  function frame(pos, up, final,   r, x, t, b, c, d, s) {
    s = up ? "\033[3A" : ""
    for (r = 0; r < 3; r++) {
      s = s "  "
      for (x = 0; x < W; x++) {
        t = ink(x, 2 * r); b = ink(x, 2 * r + 1)
        c = (t && b) ? "█" : t ? "▀" : b ? "▄" : ""
        d = x - pos + r * 1.5; if (d < 0) d = -d
        if (final) d = 99
        if (c != "")
          s = s paint(d < 1.5 ? "1;38;5;231" : d < 3 ? "38;5;254" : "38;5;" (final ? lit[r + 1] : sweep[r + 1])) c paint(0)
        else
          s = s paint(d < 2 ? "38;5;242" : "38;5;237") "░" paint(0)
      }
      s = s "\n"
    }
    printf "%s", s
  }'
  printf '\033[?25h'
}

# The machine, under the banner.
header() {
  [ -n "$TTY" ] || return 0
  local os="Linux"
  if [ -r /etc/os-release ]; then
    # shellcheck source=/dev/null
    os="$(. /etc/os-release && printf '%s' "${PRETTY_NAME:-${NAME:-Linux}}")"
  fi
  local parts="$os $G_SEP $1"
  [ -z "$2" ] || parts="$parts $G_SEP systemd $2"
  printf '\n  %sinstaller%s  %s\n\n' "$C_TEXT" "$C0" "$(dim "$parts")"
}

# ---------------------------------------------------------------------------
# The question and the closing instructions.

# Sets PANEL to the name of the panel, from DAMASCO_PANEL or asked on the
# terminal, with admin.localhost when the answer is empty. The question is
# read by this shell, never in a $(...) subshell: with the installer piped
# into it, sudo-rs (the sudo of Ubuntu 26.04) starts the command in the
# background of its terminal, and when the first read stops it, it resumes
# the shell alone, so a subshell stopped with it would wait forever, deaf to
# Ctrl+C.
ask_panel() {
  local problem
  PANEL="$(normalize_panel "${DAMASCO_PANEL:-}")"
  if [ -n "$PANEL" ]; then
    problem="$(panel_problem "$PANEL")"
    [ -z "$problem" ] || fail "DAMASCO_PANEL: $problem"
    return
  fi
  if ! { : </dev/tty; } 2>/dev/null; then
    fail "no terminal to ask the domain of the panel on; run again with DAMASCO_PANEL=panel.example.com, or DAMASCO_PANEL=$LOCAL_PANEL to install without a domain"
  fi
  explain_panel >/dev/tty
  while :; do
    printf '  %s%s%s Domain of the panel %s ' "$C_ACC" "$G_ASK" "$C0" "$(dim "[$LOCAL_PANEL]")" >/dev/tty
    # Older sudo-rs (0.2.5 to 0.2.8) makes the read fail outright: no
    # answer is not the empty answer.
    if ! read -r PANEL </dev/tty 2>/dev/null; then
      printf '\n' >/dev/tty || true
      fail "could not read the answer from the terminal; run again with: curl -fsSL https://get.damasco.dev/install.sh | sudo DAMASCO_PANEL=panel.example.com bash (or DAMASCO_PANEL=$LOCAL_PANEL)"
    fi
    PANEL="$(normalize_panel "$PANEL")"
    [ -n "$PANEL" ] || PANEL="$LOCAL_PANEL"
    problem="$(panel_problem "$PANEL")"
    [ -n "$problem" ] || break
    printf '    %s%s%s\n' "$C_ERR" "$problem" "$C0" >/dev/tty
  done
  if local_name "$PANEL"; then
    printf '    %s\n\n' "$(dim "no domain: damasco listens on the loopback only")" >/dev/tty
  else
    printf '    %s\n\n' "$(dim "the panel will be https://$PANEL")" >/dev/tty
  fi
}

explain_panel() {
  cat <<EXPLAIN
  ${C_HEAD}Domain of the panel${C0}

  ${C_TEXT}The panel is where sites are built and edited. On a domain such as
  panel.example.com, damasco serves it over HTTPS, gives each site a private
  preview at <site>.preview.panel.example.com and publishes sites on their
  own domains. The domain and *.preview.<domain> point to this machine, with
  a reverse proxy such as Caddy in front.${C0}

  ${C_TEXT}Without a domain, damasco runs on ${C_ACC}$LOCAL_PANEL${C_TEXT}: nothing is open
  to the internet, and the panel opens in a browser on this machine or, from
  another computer, through an SSH tunnel. A domain can be set later.${C0}

EXPLAIN
}

# Lower-case, without scheme, path or port.
normalize_panel() {
  printf '%s' "$1" | tr '[:upper:]' '[:lower:]' \
    | sed 's#^https\?://##; s#/.*##; s#^\([^:]*\):[0-9]*$#\1#; s#^[[:space:]]*##; s#[[:space:]]*$##'
}

# Why $1 cannot name the panel; nothing when it can.
panel_problem() {
  local name="$1"
  if [[ "$name" =~ ^[0-9.]+$ ]] || [[ "$name" == *:* ]] || [[ "$name" == \[* ]]; then
    printf 'an IP address cannot name the panel: previews live at <site>.preview.<panel>. Use a domain, or %s' "$LOCAL_PANEL"
  elif [ "$name" != localhost ] && ! [[ "$name" =~ ^[a-z0-9-]+(\.[a-z0-9-]+)+$ ]]; then
    printf '%s is not a domain such as panel.example.com' "$name"
  fi
}

# Whether the panel has no domain: localhost or a *.localhost name, which
# browsers resolve to their own machine.
local_name() {
  [ "$1" = localhost ] || [[ "$1" == *.localhost ]]
}

# A value of the [hosts] section of the configuration $1.
config_value() {
  sed -n "s/^$2 *= *\"\{0,1\}\([^\"]*\)\"\{0,1\} *\$/\1/p" "$1" | head -n 1
}

# How to reach a panel without a domain: on this machine, or through a
# tunnel whose two ports match, since the panel checks the origin of each
# request, port included.
open_locally() {
  local panel="$1" port="$2" address user
  address="$(ip -4 -o addr show scope global 2>/dev/null | awk '{sub(/\/.*/, "", $4); print $4; exit}' || true)"
  user="${SUDO_USER:-$(id -un)}"
  section "Open the panel"
  row "on this machine" "$(link "http://$panel:$port")"
  row "from another computer" "$(code "ssh -N -L $port:127.0.0.1:$port $user@${address:-<this machine>}")"
  row "" "$(dim "the user and address used to log in here; keep it running, then open")"
  row "" "$(link "http://$panel:$port") $(dim "in the browser of that computer")"
}

finish_local() {
  local panel="$1" port="$2" owner="$3"
  open_locally "$panel" "$port"
  section "Create the owner"
  row "one-time link" "$(link "${owner:-not printed: run $OWNER_LINK as root}")"
  row "" "$(dim "valid for 24 hours; restarting damasco prints a new one until the owner exists")"
  section "Set a domain later"
  row "1  DNS" "point the domain and *.preview.<domain> to this machine"
  row "2  configuration" "in $CONFIG, under [hosts]: panel = \"<domain>\","
  row "" "remove scheme and port, then: $(code "systemctl restart $SERVICE")"
  row "3  proxy" "$(link "$DOCS/install.md#reverse-proxy")"
}

finish_domain() {
  local panel="$1" listen="$2" ask="$3" owner="$4"
  section "Next steps"
  row "1  DNS" "point $panel and *.preview.$panel to this machine"
  if [ -n "$ask" ]; then
    row "2  proxy" "Caddy serves the panel, the previews and every domain added in the"
    row "" "panel, asking damasco before getting each certificate. In the Caddyfile:"
    printf '\n'
    printf '%s\n' \
      "{" \
      "  on_demand_tls {" \
      "    ask http://127.0.0.1:$ask/ask" \
      "  }" \
      "}" \
      "" \
      "https:// {" \
      "  tls {" \
      "    on_demand" \
      "  }" \
      "  reverse_proxy $listen" \
      "}" | while IFS= read -r line; do
        printf '%27s%s%s%s\n' "" "$C_ACC" "$line" "$C0"
      done
    printf '\n'
  else
    row "2  proxy" "forward $panel and the preview of each site, starting with"
    row "" "main.preview.$panel, to $listen with their original Host header,"
    row "" "and set up HTTPS. Each new site and domain goes into the proxy the"
    row "" "same way; Settings › Sites lists them."
  fi
  row "" "$(link "$DOCS/install.md#reverse-proxy")"
  row "3  owner" "$(link "${owner:-not printed: run $OWNER_LINK as root}")"
  row "" "$(dim "one-time link, valid for 24 hours; restarting damasco prints a new one")"
}

finish_upgrade() {
  title "damasco $1 is installed; every installation on this machine runs it"
  printf '\n'
  row "logs" "$(code "journalctl -u damasco -u 'damasco@*' -f")"
  row "uninstall" "$(code "sudo damasco uninstall")"
  printf '\n'
}

finish() {
  section "Files"
  row "configuration" "$CONFIG $(dim "(then: systemctl restart $SERVICE)")"
  row "data" "$DATA"
  row "backups" "$(link "$DOCS/backup.md")"
  row "logs" "$(code "journalctl -u $SERVICE -f")"
  row "lost password" "$(code "$OWNER_LINK") $(dim "as root")"
  section "Uninstall"
  if [ "$SERVICE" = damasco.service ]; then
    row "on this machine" "$(code "sudo damasco uninstall")"
    row "from the web" "$(code "curl -fsSL https://get.damasco.dev/uninstall.sh | sudo bash")"
  else
    row "on this machine" "$(code "sudo damasco --instance ${USER_NAME#damasco-} uninstall")"
    row "from the web" "$(code "curl -fsSL https://get.damasco.dev/uninstall.sh | sudo DAMASCO_INSTANCE=${USER_NAME#damasco-} bash")"
  fi
  row "" "$(dim "both list what goes and ask before deleting; --dry-run only shows it")"
  printf '\n'
}

# The same screens as an installation, with each step simulated: nothing is
# downloaded, installed or written. For trying the question and the output.
dry_run() {
  local arch="$1" upgrade="$2" panel port ask="" version="v0.0.0-dry-run"
  if [ -z "$upgrade" ]; then
    ask_panel
    panel="$PANEL"
    port="${DAMASCO_PORT:-4100}"
    [ "$SERVICE" != damasco.service ] || ask=4099
  fi
  step "downloading damasco-$arch-linux.tar.gz"
  sleep 1.2
  ok "downloaded damasco $version" "sha256 verified"
  step "installing bubblewrap"
  sleep 1.5
  ok "installed bubblewrap" "apt-get"
  step "installing the libraries of the agent's browser"
  sleep 2.5
  ok "installed the libraries of the agent's browser" "11 packages"
  step "installing the binary and the units"
  sleep 0.4
  ok "installed /usr/local/bin/damasco" "systemd units"
  if [ -n "$upgrade" ]; then
    step "restarting damasco.service"
    sleep 1
    ok "restarted damasco.service"
    ok "environment ready for the sandbox"
    finish_upgrade "$version"
    note "dry run: nothing was downloaded, installed or written"
    printf '\n'
    return
  fi
  ok "wrote $CONFIG" "$panel"
  step "starting $SERVICE"
  sleep 1
  ok "started $SERVICE" "127.0.0.1:$port"
  ok "environment ready for the sandbox"
  local owner="http://$panel:$port/setup#dry-run"
  local_name "$panel" || owner="https://$panel/setup#dry-run"
  title "damasco $version is running on 127.0.0.1:$port"
  if local_name "$panel"; then
    finish_local "$panel" "$port" "$owner"
  else
    finish_domain "$panel" "127.0.0.1:$port" "$ask" "$owner"
  fi
  finish
  note "dry run: nothing was downloaded, installed or written"
  printf '\n'
}

# ---------------------------------------------------------------------------
# The machine and the installation.

# The names of one installation: the default one when $1 is empty.
names() {
  local instance="$1"
  if [ -z "$instance" ]; then
    SERVICE=damasco.service
    SOCKET=damasco.socket
    PATH_UNIT=damasco-update.path
    PATH_TEMPLATE=damasco-update.path
    USER_NAME=damasco
    CONFIG=/etc/damasco/damasco.toml
    OWNER_LINK="damasco owner-link"
    DATA=/var/lib/damasco
    SYSUSERS=/etc/sysusers.d/damasco.conf
  else
    SERVICE="damasco@$instance.service"
    SOCKET="damasco@$instance.socket"
    PATH_UNIT="damasco-update@$instance.path"
    PATH_TEMPLATE="damasco-update@.path"
    USER_NAME="damasco-$instance"
    CONFIG="/etc/damasco-$instance/damasco.toml"
    OWNER_LINK="damasco --instance $instance owner-link"
    DATA="/var/lib/damasco-$instance"
    SYSUSERS="/etc/sysusers.d/damasco-$instance.conf"
  fi
}

# Every installation on the machine, by its service: one per configuration.
installations() {
  [ ! -f /etc/damasco/damasco.toml ] || echo damasco.service
  local config name
  for config in /etc/damasco-*/damasco.toml; do
    [ -f "$config" ] || continue
    name="${config#/etc/damasco-}"
    echo "damasco@${name%/damasco.toml}.service"
  done
}

# Restarts every installation but $1 that is running, so that all of them
# run the binary just installed. In upgrade mode ($1 empty) it waits for
# each and shows its checks.
restart_all() {
  local skip="$1" service
  for service in $(installations); do
    [ "$service" != "$skip" ] || continue
    systemctl is-enabled --quiet "$service" 2>/dev/null || continue
    step "restarting $service"
    systemctl restart "$service"
    if [ -z "$skip" ]; then
      wait_for_start "$service"
      ok "restarted $service"
      show_checks
    else
      ok "restarted $service"
    fi
  done
}

# Prints the systemd version when it is recent enough.
check_systemd() {
  [ -d /run/systemd/system ] || fail "systemd is not the init system; damasco runs as a systemd service"
  local have
  have="$(systemctl --version | awk 'NR == 1 {print $2}')"
  have="${have%%[!0-9]*}"
  if [ -z "$have" ] || [ "$have" -lt "$MIN_SYSTEMD" ]; then
    fail "systemd ${have:-of unknown version} is too old; damasco needs systemd $MIN_SYSTEMD or later (for example Ubuntu 22.04, Debian 12, RHEL 9)"
  fi
  printf '%s' "$have"
}

# Units of the release: the default installation, the templates of the named
# ones, and the updates asked from the panel. Older releases miss some.
install_units() {
  local release="$1" prefix="$2" unit
  for unit in damasco.service damasco.socket damasco@.service damasco@.socket \
    damasco-update.service damasco-update.path damasco-update@.path; do
    [ ! -f "$release/systemd/$unit" ] \
      || install -D -m 0644 "$release/systemd/$unit" "$prefix/etc/systemd/system/$unit"
  done
  install -D -m 0644 "$release/sysusers.d/damasco.conf" "$prefix/etc/sysusers.d/damasco.conf"
}

# The parts of a new named installation that the templates cannot carry:
# its system user and its port.
write_instance() {
  local prefix="$1" port="$2"
  [ -n "$port" ] || return 0
  if [ "$SERVICE" != damasco.service ]; then
    printf 'u %s - "damasco %s" %s\n' "$USER_NAME" "${USER_NAME#damasco-}" "$DATA" \
      | install -D -m 0644 /dev/stdin "$prefix$SYSUSERS"
  fi
  [ "$SERVICE" != damasco.service ] || [ "$port" != 4100 ] || return 0
  printf '[Socket]\nListenStream=\nListenStream=127.0.0.1:%s\n' "$port" \
    | install -D -m 0644 /dev/stdin "$prefix/etc/systemd/system/$SOCKET.d/listen.conf"
}

# DAMASCO_PORT, or the first port no installation and no other program uses:
# 4100 for the default installation, from 4101 for the others.
free_port() {
  local prefix="$1" port taken
  if [ -n "${DAMASCO_PORT:-}" ]; then
    if ! [[ "$DAMASCO_PORT" =~ ^[0-9]+$ ]] || [ "$DAMASCO_PORT" -lt 1024 ] || [ "$DAMASCO_PORT" -gt 65535 ]; then
      fail "DAMASCO_PORT=$DAMASCO_PORT is not a port between 1024 and 65535"
    fi
    printf '%s' "$DAMASCO_PORT"
    return
  fi
  if [ "$SERVICE" = damasco.service ]; then
    printf '4100'
    return
  fi
  taken="$(cat "$prefix"/etc/systemd/system/damasco*.socket.d/*.conf "$prefix"/etc/systemd/system/damasco.socket 2>/dev/null \
    | sed -n 's/^ListenStream=.*:\([0-9]*\)$/\1/p')"
  for port in $(seq 4101 4199); do
    grep -qx "$port" <<<"$taken" && continue
    if [ -z "$prefix" ] && command -v ss >/dev/null && [ -n "$(ss -Hltn "sport = :$port")" ]; then
      continue
    fi
    printf '%s' "$port"
    return
  done
  fail "no free port between 4101 and 4199; set DAMASCO_PORT"
}

# The address the socket of an installation listens on.
listen_of() {
  systemctl show -p Listen --value "$1" | awk '{print $1; exit}'
}

# bubblewrap runs the sandbox, git keeps the history of the site, the
# certificates let the sandbox reach HTTPS hosts, and the Node.js that
# damasco downloads needs libatomic from the host.
install_packages() {
  local missing=() atomic="" manager
  command -v bwrap >/dev/null || missing+=(bubblewrap)
  command -v git >/dev/null || missing+=(git)
  [ -d /etc/ssl/certs ] || [ -d /etc/pki/tls/certs ] || missing+=(ca-certificates)
  has_library 'libatomic\.so\.1' || atomic=1
  for manager in apt-get dnf pacman zypper ""; do
    [ -z "$manager" ] || command -v "$manager" >/dev/null && break
  done
  if [ -n "$atomic" ]; then
    case "$manager" in
      apt-get | zypper) missing+=(libatomic1) ;;
      pacman) missing+=(gcc-libs) ;;
      *) missing+=(libatomic) ;;
    esac
  fi
  if [ "${#missing[@]}" -gt 0 ]; then
    [ -n "$manager" ] || fail "no known package manager: install ${missing[*]}, then run the installer again"
    step "installing ${missing[*]}"
    if ! install_with "$manager" "${missing[@]}"; then
      cat "$WORK/packages.log" >&2
      fail "$manager could not install ${missing[*]}"
    fi
    ok "installed ${missing[*]}" "$manager"
  else
    ok "bubblewrap, git and libatomic present"
  fi
  install_browser_packages "$manager"
}

# The libraries of the agent's browser, in a step of their own: the browser
# is how the agent looks at its pages, not a condition of the installation,
# so what goes wrong here is a warning.
install_browser_packages() {
  local manager="$1" browser package packages=()
  local need="the agent's browser needs the libraries of Chrome's headless shell (NSS, ATK, X11, GBM, ALSA, fontconfig)"
  if ! browser="$(browser_packages "$manager")"; then
    warn "no known package manager; $need"
    return 0
  fi
  if [ -z "$browser" ]; then
    ok "libraries of the agent's browser present"
    return 0
  fi
  step "installing the libraries of the agent's browser"
  if [ "$manager" = apt-get ] && ! apt_update >"$WORK/packages.log" 2>&1; then
    stop_spin
    warn "apt-get update failed; $need"
    return 0
  fi
  for package in $browser; do
    # Debian 13 and Ubuntu 24.04 renamed some for 64-bit time.
    if [ "$manager" = apt-get ] && apt-cache show "${package}t64" >/dev/null 2>&1; then
      package="${package}t64"
    fi
    packages+=("$package")
  done
  if ! install_with "$manager" "${packages[@]}"; then
    stop_spin
    cat "$WORK/packages.log" >&2
    warn "$manager could not install ${packages[*]}; $need"
    return 0
  fi
  ok "installed the libraries of the agent's browser" "${#packages[@]} packages"
}

# Installs packages with `manager`, quietly unless it fails: package
# managers and their hooks talk a lot. The output is in packages.log.
install_with() {
  local manager="$1"
  shift
  case "$manager" in
    apt-get) apt_update && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq "$@" ;;
    dnf) dnf install -y -q "$@" ;;
    pacman) pacman -S --noconfirm --needed "$@" ;;
    zypper) zypper --non-interactive --quiet install "$@" ;;
  esac >"$WORK/packages.log" 2>&1
}

# apt's package lists, fetched once.
apt_update() {
  [ -z "${APT_UPDATED:-}" ] || return 0
  apt-get update -qq && APT_UPDATED=1
}

# Whether the dynamic linker knows the library named by the pattern. grep
# reads all of ldconfig's output: stopping at the first match would end
# ldconfig with SIGPIPE, a failure under pipefail.
has_library() {
  [ "$(ldconfig -p 2>/dev/null | grep -c "$1 ")" -gt 0 ]
}

# The libraries of the agent's headless Chromium (Chrome for Testing's
# headless shell, which damasco downloads) that the machine lacks, as
# packages of `manager`, and fontconfig with a font for the pages it draws.
# Each line: a library, then its package for apt-get (before the renaming
# for 64-bit time), dnf, pacman, zypper. Fails without a known manager when
# a library is missing.
browser_packages() {
  local manager="$1" column library apt dnf pacman zypper package
  case "$manager" in
    apt-get) column=2 ;;
    dnf) column=3 ;;
    pacman) column=4 ;;
    zypper) column=5 ;;
    *) column="" ;;
  esac
  local packages=()
  while read -r library apt dnf pacman zypper; do
    [ -n "$library" ] || continue
    if [ "$library" = fonts ]; then
      command -v fc-list >/dev/null && [ "$(fc-list 2>/dev/null | wc -l)" -gt 0 ] && continue
    else
      has_library "$library" && continue
    fi
    [ -n "$column" ] || return 1
    case "$column" in
      2) package="$apt" ;;
      3) package="$dnf" ;;
      4) package="$pacman" ;;
      5) package="$zypper" ;;
    esac
    case " ${packages[*]} " in *" $package "*) ;; *) packages+=("$package") ;; esac
  done <<'EOF'
libglib-2.0.so.0 libglib2.0-0 glib2 glib2 libglib-2_0-0
libgobject-2.0.so.0 libglib2.0-0 glib2 glib2 libgobject-2_0-0
libgio-2.0.so.0 libglib2.0-0 glib2 glib2 libgio-2_0-0
libnspr4.so libnspr4 nspr nspr mozilla-nspr
libnss3.so libnss3 nss nss mozilla-nss
libatk-1.0.so.0 libatk1.0-0 atk at-spi2-core libatk-1_0-0
libatk-bridge-2.0.so.0 libatk-bridge2.0-0 at-spi2-atk at-spi2-core libatk-bridge-2_0-0
libatspi.so.0 libatspi2.0-0 at-spi2-core at-spi2-core libatspi0
libdbus-1.so.3 libdbus-1-3 dbus-libs dbus libdbus-1-3
libX11.so.6 libx11-6 libX11 libx11 libX11-6
libXcomposite.so.1 libxcomposite1 libXcomposite libxcomposite libXcomposite1
libXdamage.so.1 libxdamage1 libXdamage libxdamage libXdamage1
libXext.so.6 libxext6 libXext libxext libXext6
libXfixes.so.3 libxfixes3 libXfixes libxfixes libXfixes3
libXrandr.so.2 libxrandr2 libXrandr libxrandr libXrandr2
libgbm.so.1 libgbm1 mesa-libgbm mesa libgbm1
libexpat.so.1 libexpat1 expat expat libexpat1
libxcb.so.1 libxcb1 libxcb libxcb libxcb1
libxkbcommon.so.0 libxkbcommon0 libxkbcommon libxkbcommon libxkbcommon0
libudev.so.1 libudev1 systemd-libs systemd-libs libudev1
libasound.so.2 libasound2 alsa-lib alsa-lib libasound2
libfontconfig.so.1 fontconfig fontconfig fontconfig fontconfig
fonts fonts-liberation liberation-sans-fonts ttf-liberation liberation-fonts
EOF
  [ "${#packages[@]}" -eq 0 ] || printf '%s\n' "${packages[@]}"
}

# Ubuntu 23.10 and later restrict user namespaces through AppArmor.
install_apparmor() {
  local release="$1" prefix="$2"
  local restrict=/proc/sys/kernel/apparmor_restrict_unprivileged_userns
  [ -r "$restrict" ] && [ "$(cat "$restrict")" = 1 ] || return 0
  if [ ! -f "$prefix/etc/apparmor.d/damasco-bwrap" ] \
    && grep -lsq '/usr/bin/bwrap' "$prefix"/etc/apparmor.d/* 2>/dev/null; then
    note "an AppArmor profile for bwrap already exists; leaving it as it is"
    return
  fi
  install -D -m 0644 "$release/apparmor/damasco-bwrap" "$prefix/etc/apparmor.d/damasco-bwrap"
  if [ -z "$prefix" ] && command -v apparmor_parser >/dev/null; then
    apparmor_parser -r /etc/apparmor.d/damasco-bwrap
  fi
}

# The port where the reverse proxy asks this new installation whether it
# serves a name (Caddy's on-demand TLS), or nothing when names go into the
# proxy by hand. From DAMASCO_ASK_PORT: unset means 4099 for the default
# installation and by hand for the others; none means by hand. One
# installation per machine asks on a port: the proxy has one question.
ask_port() {
  local prefix="$1" listen_port="$2" ask other
  if [ -n "${DAMASCO_ASK_PORT+set}" ]; then
    ask="$DAMASCO_ASK_PORT"
  elif [ "$SERVICE" = damasco.service ]; then
    ask=4099
  else
    ask=none
  fi
  [ "$ask" != none ] || return 0
  if ! [[ "$ask" =~ ^[0-9]+$ ]] || [ "$ask" -lt 1024 ] || [ "$ask" -gt 65535 ]; then
    fail "DAMASCO_ASK_PORT=$ask is not a port between 1024 and 65535, nor none"
  fi
  for other in "$prefix"/etc/damasco/damasco.toml "$prefix"/etc/damasco-*/damasco.toml; do
    if [ ! -f "$other" ] || [ "$other" = "$prefix$CONFIG" ]; then
      continue
    fi
    if grep -q '^ask_listen' "$other"; then
      fail "the installation in $(dirname "$other") already receives the domains automatically; run again with DAMASCO_ASK_PORT=none and add the names to the proxy by hand"
    fi
  done
  [ "$ask" != "$listen_port" ] || fail "DAMASCO_ASK_PORT=$ask is the port of the installation itself; choose another"
  if [ -z "$prefix" ] && command -v ss >/dev/null && [ -n "$(ss -Hltn "sport = :$ask")" ]; then
    fail "port $ask is in use; choose another with DAMASCO_ASK_PORT"
  fi
  printf '%s' "$ask"
}

# The configuration of a new installation. Without a domain the panel is
# served over plain HTTP on its port: browsers treat localhost names as
# secure, and the panel builds its addresses with that port.
write_config() {
  local release="$1" config="$2" panel="$3" port="$4" ask="$5"
  if [ -f "$config" ]; then
    note "keeping $config"
    return
  fi
  install -d -m 0755 "$(dirname "$config")"
  local hosts="panel = \"$panel\""
  if local_name "$panel"; then
    hosts="$hosts\\n# No domain yet: plain HTTP on the loopback, through a browser on this\\n# machine or an SSH tunnel. With a domain, remove scheme and port.\\nscheme = \"http\"\\nport = $port"
  fi
  sed -e "s|^panel = .*|$hosts|" \
      -e "s#^listen = .*#listen = \"127.0.0.1:$port\"#" \
      -e "s#^data_dir = .*#data_dir = \"$DATA\"#" \
      "$release/damasco.toml" > "$config"
  if [ -n "$ask" ]; then
    printf '\n[domains]\n# Caddy asks here whether a name is served, before getting its certificate.\nask_listen = "127.0.0.1:%s"\n' "$ask" >> "$config"
  fi
  chmod 0644 "$config"
  ok "wrote $config" "$panel"
}

# Waits until the service $1 listens. Leaves the result of the environment
# checks it ran at start in $WORK/checks, and in OWNER the owner's link when
# this start printed one. Fails with the log when the service stops.
wait_for_start() {
  local service="$1" invocation log
  OWNER=""
  : >"$WORK/checks"
  invocation="$(systemctl show -p InvocationID --value "$service")"
  for _ in $(seq 1 60); do
    log="$(journalctl --no-pager -o cat "_SYSTEMD_INVOCATION_ID=$invocation" 2>/dev/null || true)"
    if grep -q 'damasco: listening on' <<<"$log"; then
      grep -E '^damasco: (environment ready|FAIL|warn|the assistant and the builds cannot run)' <<<"$log" >"$WORK/checks" || true
      OWNER="$(grep -o 'https\?://[^ ]*/setup#[^ ]*' <<<"$log" | tail -n 1 || true)"
      return
    fi
    if systemctl is-failed --quiet "$service"; then
      stop_spin
      journalctl --no-pager -u "$service" -n 30 >&2
      fail "$service stopped; the log is above"
    fi
    sleep 0.5
  done
  stop_spin
  warn "$service did not report that it listens within 30 seconds; see journalctl -u $service"
}

# The checks of the last start, from wait_for_start.
show_checks() {
  local line
  [ -s "$WORK/checks" ] || return 0
  if [ -z "$TTY" ]; then
    cat "$WORK/checks" >&2
    return
  fi
  while IFS= read -r line; do
    line="${line#damasco: }"
    case "$line" in
      "environment ready"*) ok "$line" ;;
      warn\ *) warn "${line#warn }" ;;
      FAIL\ * | "the assistant and the builds"*)
        printf '  %s%s%s %s\n' "$C_ERR" "$G_ERR" "$C0" "${line#FAIL }"
        ;;
    esac
  done <"$WORK/checks"
}

main "$@"
