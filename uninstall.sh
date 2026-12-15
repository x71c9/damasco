#!/usr/bin/env bash
# Removes damasco from a Linux machine: every installation, with its sites,
# data, configuration and system user, then the program.
#
#   curl -fsSL https://get.damasco.dev/uninstall.sh | sudo bash
#   sudo damasco uninstall
#
# The installer keeps this script, as its release has it, in
# /usr/local/lib/damasco; damasco uninstall runs that copy, with
# --instance, --dry-run and --keep-data for the settings below.
#
# Nothing goes before a confirmation: the uninstaller lists the
# installations, says what is deleted for good, and asks to type the name
# of the machine. The packages the installer added (bubblewrap, git, the
# libraries of the agent's browser), the reverse proxy and the DNS records
# stay as they are.
#
# Environment. sudo drops the variables of the caller, so they go after it:
#   curl -fsSL .../uninstall.sh | sudo DAMASCO_INSTANCE=blog bash
#
#   DAMASCO_INSTANCE   remove only this named installation, for example blog;
#                      the program stays while other installations remain
#   DAMASCO_KEEP_DATA  1, or the argument --keep-data: stop every installation
#                      and remove the program, keeping configuration, data and
#                      system users. Running the installer again, once per
#                      installation, brings them back as they were
#   DAMASCO_CONFIRM    the name of the machine, as uname -n prints it:
#                      confirms without a terminal
#   DAMASCO_DRY_RUN    1, or the argument --dry-run: lists what would go and
#                      asks, without stopping or deleting anything, and
#                      without root; with no installation, on a sample one:
#                      curl -fsSL .../uninstall.sh | bash -s -- --dry-run
#   NO_COLOR           any value: no colours and no animation
set -euo pipefail

REPO="x71c9/damasco"
DOCS="https://github.com/$REPO/blob/master/docs"
INSTALL_COMMAND="curl -fsSL https://get.damasco.dev/install.sh | sudo bash"
UNINSTALL_URL="https://get.damasco.dev/uninstall.sh"
# What every installation shares, as the installer writes it.
BINARY=/usr/local/bin/damasco
LIBRARY=/usr/local/lib/damasco
UNITS=(damasco.service damasco.socket damasco@.service damasco@.socket
  damasco-update.service damasco-update.path damasco-update@.path)
APPARMOR=/etc/apparmor.d/damasco-bwrap

# Everything runs from main, so a partly downloaded script does nothing.
main() {
  ui_init
  # The original stderr, for the message of Ctrl+C: it can arrive while
  # the question's read sends stderr to /dev/null.
  exec 3>&2
  trap cleanup EXIT
  trap interrupted INT TERM
  REMOVING=""

  local dry="${DAMASCO_DRY_RUN:-}" keep="${DAMASCO_KEEP_DATA:-}" arg
  for arg in "$@"; do
    case "$arg" in
      --dry-run) dry=1 ;;
      --keep-data) keep=1 ;;
      *) fail "unknown argument $arg; use --dry-run or --keep-data" ;;
    esac
  done
  [ "$dry" != 0 ] || dry=""
  [ "$keep" != 0 ] || keep=""

  if [ -z "$dry" ]; then
    [ "$(id -u)" -eq 0 ] || fail "run as root, for example: curl -fsSL $UNINSTALL_URL | sudo bash"
    [ "$(uname -s)" = Linux ] || fail "damasco runs on Linux only"
    if [ -e /etc/NIXOS ]; then
      fail "on NixOS the module services.damasco installs damasco: remove it from the configuration and rebuild; its data directory stays until removed by hand"
    fi
  fi

  local instance="${DAMASCO_INSTANCE:-}"
  if [ -n "$instance" ] && ! [[ "$instance" =~ ^[a-z0-9][a-z0-9-]{0,31}$ ]]; then
    fail "DAMASCO_INSTANCE=$instance: use lower-case letters, digits and -, up to 32"
  fi
  [ -z "$instance" ] || [ -z "$keep" ] \
    || fail "--keep-data applies to the whole machine: leave out DAMASCO_INSTANCE"

  local machine
  machine="$(uname -n)"
  banner
  header "$machine"

  # What goes: MODE is all, one (a named installation) or keep.
  MODE=all
  [ -z "$instance" ] || MODE=one
  [ -z "$keep" ] || MODE=keep
  find_installations "$instance"
  if [ "${#SERVICES[@]}" -eq 0 ] && [ "${#ORPHANS[@]}" -eq 0 ] && [ -z "$PROGRAM" ]; then
    if [ -z "$dry" ]; then
      ok "damasco is not installed on this machine"
      printf '\n'
      return
    fi
    note "dry run: no installation on this machine; showing a sample one"
    sample_installation
  fi

  show_plan
  confirm "$machine" "$dry"

  REMOVING=1
  if [ -n "$dry" ]; then
    simulate
  else
    remove
  fi
  REMOVING=""
  show_end
  if [ -n "$dry" ]; then
    note "dry run: nothing was stopped or deleted"
    printf '\n'
  fi
}

# ---------------------------------------------------------------------------
# Output, as in install.sh. On a terminal: colours, a spinner for each step
# and the banner. In a pipe or the journal: plain lines that start with
# "damasco:". NO_COLOR keeps the layout and drops colours and motion.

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
    C_LINK=$'\033[4;38;5;117m' C_DANGER=$'\033[1;38;5;203m'
  else
    C0="" C_BOLD="" C_DIM="" C_FAINT="" C_TEXT="" C_HEAD="" C_ACC=""
    C_OK="" C_WARN="" C_ERR="" C_LINK="" C_DANGER=""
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
}

# Ctrl+C: before the removal nothing went; during it, part did.
interrupted() {
  exec 2>&3
  STEP=""
  printf '\n' >&2
  if [ -n "$REMOVING" ]; then
    fail "stopped halfway; running the uninstaller again finishes the job"
  fi
  fail "stopped; nothing was deleted"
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

note() {
  if [ -z "$TTY" ]; then
    printf 'damasco: %s\n' "$*"
    return
  fi
  printf '\r\033[K  %s%s %s%s\n' "$C_FAINT" "$G_NOTE" "$*" "$C0"
}

# Something that did not go as planned; the uninstaller goes on.
warn() {
  stop_spin
  STEP=""
  WARNED=1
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
  printf '\n  %s%s%s\n' "${2:-$C_BOLD}" "$1" "$C0"
}

# A line of a section: a label in a column of its own, then the text.
row() {
  printf '    %s%-22s%s %s\n' "$C_DIM" "$1" "$C0" "$2"
}

# The name of the product in half-block letters, as the installer draws it,
# without the light: only on a terminal that shows UTF-8.
banner() {
  [ -n "$TTY" ] && [ -n "$UTF" ] || return 0
  local color=1
  [ -n "$COLOR" ] || color=0
  printf '\n'
  awk -v color="$color" '
  BEGIN {
    B["D"] = "110101101101110"; B["A"] = "111101111101101"; B["M"] = "101111101101101"
    B["S"] = "111100111001111"; B["C"] = "111100100100111"; B["O"] = "111101101101111"
    word = "DAMASCO"; n = length(word); W = 1 + n * 4
    split("255 250 244", lit, " ")
    for (r = 0; r < 3; r++) {
      s = "  "
      for (x = 0; x < W; x++) {
        t = ink(x, 2 * r); b = ink(x, 2 * r + 1)
        c = (t && b) ? "█" : t ? "▀" : b ? "▄" : ""
        if (c != "") s = s paint("38;5;" lit[r + 1]) c paint(0)
        else s = s paint("38;5;237") "░" paint(0)
      }
      print s
    }
  }
  function ink(x, y,   li, lx) {
    if (y > 4 || x < 1) return 0
    x--; li = int(x / 4); lx = x - li * 4
    if (li >= n || lx > 2) return 0
    return substr(B[substr(word, li + 1, 1)], y * 3 + lx + 1, 1) == "1"
  }
  function paint(c) { return color ? "\033[" c "m" : "" }'
}

# The machine, under the banner.
header() {
  [ -n "$TTY" ] || return 0
  local os="Linux"
  if [ -r /etc/os-release ]; then
    # shellcheck source=/dev/null
    os="$(. /etc/os-release && printf '%s' "${PRETTY_NAME:-${NAME:-Linux}}")"
  fi
  printf '\n  %suninstaller%s  %s\n\n' "$C_TEXT" "$C0" "$(dim "$os $G_SEP $1")"
}

# ---------------------------------------------------------------------------
# What is on the machine.

# The names of one installation, as the installer gives them: the default
# one when $1 is empty.
names() {
  local instance="$1"
  if [ -z "$instance" ]; then
    SERVICE=damasco.service
    SOCKET=damasco.socket
    PATH_UNIT=damasco-update.path
    USER_NAME=damasco
    CONFIG_DIR=/etc/damasco
    DATA=/var/lib/damasco
    SYSUSERS=""
  else
    SERVICE="damasco@$instance.service"
    SOCKET="damasco@$instance.socket"
    PATH_UNIT="damasco-update@$instance.path"
    USER_NAME="damasco-$instance"
    CONFIG_DIR="/etc/damasco-$instance"
    DATA="/var/lib/damasco-$instance"
    SYSUSERS="/etc/sysusers.d/damasco-$instance.conf"
  fi
}

# A value of the configuration $1.
config_value() {
  sed -n "s/^$2 *= *\"\{0,1\}\([^\"]*\)\"\{0,1\} *\$/\1/p" "$1" | head -n 1
}

# Fills one array per property, an element per installation: the one named
# $1, or every installation on the machine. ORPHANS lists data directories
# that no configuration names any more, PROGRAM whether the binary or the
# units are there, and LAST whether the program goes too.
find_installations() {
  local only="$1" config name others=0
  SERVICES=() INSTANCES=() PANELS=() DATAS=() KEEPS=() SITES=() SIZES=() ORPHANS=()
  for config in /etc/damasco/damasco.toml /etc/damasco-*/damasco.toml; do
    [ -f "$config" ] || continue
    name=""
    if [ "$config" != /etc/damasco/damasco.toml ]; then
      name="${config#/etc/damasco-}"
      name="${name%/damasco.toml}"
    fi
    if [ -n "$only" ] && [ "$name" != "$only" ]; then
      others=$((others + 1))
      continue
    fi
    add_installation "$name" "$config"
  done
  if [ -n "$only" ] && [ "${#SERVICES[@]}" -eq 0 ]; then
    fail "no installation named $only on this machine: /etc/damasco-$only/damasco.toml is missing"
  fi

  PROGRAM=""
  local unit
  [ ! -e "$BINARY" ] || PROGRAM=1
  [ ! -e "$LIBRARY" ] || PROGRAM=1
  for unit in "${UNITS[@]}"; do
    [ ! -e "/etc/systemd/system/$unit" ] || PROGRAM=1
  done
  # One installation goes: the program stays for the others.
  LAST=1
  [ "$MODE" != one ] || [ "$others" -eq 0 ] || LAST=""

  # Data left by an installation whose configuration is gone: in the
  # default places only, and only when everything goes.
  [ "$MODE" = all ] || return 0
  local dir known
  for dir in /var/lib/damasco /var/lib/damasco-*; do
    [ -d "$dir" ] || continue
    for known in "${DATAS[@]}"; do
      [ "$dir" != "$known" ] || continue 2
    done
    ORPHANS+=("$dir")
  done
}

add_installation() {
  local name="$1" config="$2" data sites size keep=""
  names "$name"
  data="$(config_value "$config" data_dir)"
  data="${data:-$DATA}"
  # A relative data_dir is relative to the directory of the configuration.
  [ "${data#/}" != "$data" ] || data="$(dirname "$config")/$data"
  if ! data_dir_of_damasco "$data" "$USER_NAME"; then
    keep=1
  fi
  sites="?"
  size="?"
  if [ -d "$data" ] && [ -r "$data" ] && [ -x "$data" ]; then
    sites="$( (find "$data/sites" -mindepth 1 -maxdepth 1 -type d 2>/dev/null || true) | wc -l)"
    size="$( (du -sh --one-file-system "$data" 2>/dev/null || true) | cut -f1)"
    size="${size:-?}"
  elif [ ! -e "$data" ]; then
    sites=0
    size=0
  fi
  SERVICES+=("$SERVICE")
  INSTANCES+=("$name")
  PANELS+=("$(config_value "$config" panel)")
  DATAS+=("$data")
  KEEPS+=("$keep")
  SITES+=("$sites")
  SIZES+=("$size")
  [ -z "$keep" ] || note "$data does not look like the data directory of $SERVICE: it stays"
}

# Whether $1 can be deleted as the data directory of the installation whose
# user is $2: the default place, or a directory of that user holding
# damasco's database, at least two levels below /.
data_dir_of_damasco() {
  local dir="${1%/}" user="$2"
  case "$dir" in
    *..* | *//*) return 1 ;;
    /var/lib/damasco | /var/lib/damasco-*) return 0 ;;
    /*/*) ;;
    *) return 1 ;;
  esac
  [ -f "$dir/installation.db" ] || return 1
  [ "$(stat -c %U "$dir" 2>/dev/null)" = "$user" ]
}

# For trying the uninstaller where damasco is not installed.
sample_installation() {
  SERVICES=(damasco.service) INSTANCES=("") PANELS=(panel.example.com)
  DATAS=(/var/lib/damasco) KEEPS=("") SITES=(3) SIZES=(1.2G) ORPHANS=()
  PROGRAM=1 LAST=1 SAMPLE=1
}

# ---------------------------------------------------------------------------
# The plan and the question.

# The arguments, separated by commas.
join() {
  local IFS=,
  printf '%s' "$*" | sed 's/,/, /g'
}

# What the program is made of on this machine.
program_parts() {
  if [ -f "$APPARMOR" ] || [ -n "${SAMPLE:-}" ]; then
    printf 'systemd units, AppArmor profile'
  else
    printf 'systemd units'
  fi
}

show_plan() {
  local i n="${#SERVICES[@]}" sites
  if [ "$n" -gt 0 ]; then
    section "Installations"
    for ((i = 0; i < n; i++)); do
      sites="${SITES[i]} sites"
      [ "${SITES[i]}" != 1 ] || sites="1 site"
      [ "${SITES[i]}" != "?" ] || sites="sites unknown"
      row "${SERVICES[i]}" "${PANELS[i]:-no panel}"
      if [ "${SIZES[i]}" = "?" ]; then
        row "" "$(dim "${DATAS[i]} $G_SEP sites and size need root")"
      else
        row "" "$(dim "$sites $G_SEP ${SIZES[i]} in ${DATAS[i]}")"
      fi
    done
  fi

  local configs=() users=() datas=()
  for ((i = 0; i < n; i++)); do
    names "${INSTANCES[i]}"
    configs+=("$CONFIG_DIR")
    users+=("$USER_NAME")
    [ -n "${KEEPS[i]}" ] || datas+=("${DATAS[i]}")
  done

  if [ "$MODE" = keep ]; then
    section "Removed"
    row "program" "$BINARY, $(program_parts)"
    if [ "$n" -eq 0 ]; then
      printf '\n'
      return
    fi
    row "published sites" "offline until the installer runs again"
    section "Kept"
    row "configuration" "$(join "${configs[@]}")"
    row "data" "$(join "${DATAS[@]}")"
    row "system users" "$(join "${users[@]}")"
    printf '\n'
    return
  fi

  section "Deleted, with no way back" "$C_DANGER"
  if [ "$n" -gt 0 ]; then
    row "sites" "every site with its history, media, releases and builds"
    row "published sites" "offline at once"
    row "assistants" "the Claude and ChatGPT logins stored by damasco"
    row "configuration" "$(join "${configs[@]}")"
    [ "${#datas[@]}" -eq 0 ] || row "data" "$(join "${datas[@]}")"
    row "system users" "$(join "${users[@]}")"
  fi
  [ "${#ORPHANS[@]}" -eq 0 ] || row "data left behind" "$(join "${ORPHANS[@]}")"
  if [ -n "$LAST" ]; then
    [ -z "$PROGRAM" ] || row "program" "$BINARY, $(program_parts)"
  else
    section "Stays"
    row "program" "for the other installations on this machine"
  fi
  printf '\n'
  if [ "$n" -gt 0 ] || [ "${#ORPHANS[@]}" -gt 0 ]; then
    warn "a copy of the data directory is the only way back: $(link "$DOCS/backup.md")"
    WARNED=""
  fi
  if [ "$MODE" = all ] && [ "$n" -gt 0 ]; then
    note "to remove only the program and keep sites and configuration: --keep-data"
  fi
  printf '\n'
}

# Goes on only when the answer is the name of the machine: from
# DAMASCO_CONFIRM, or typed on the terminal. As in the installer, the
# answer is read by this shell, never in a $(...) subshell, which sudo-rs
# would leave stopped; and no answer is never a yes.
confirm() {
  local machine="$1" dry="$2" answer verb="delete" again
  [ "$MODE" != keep ] || verb="remove the program"
  again="curl -fsSL $UNINSTALL_URL | sudo DAMASCO_CONFIRM=$machine bash"
  [ -z "$dry" ] || again="DAMASCO_CONFIRM=$machine bash uninstall.sh --dry-run"
  if [ -n "${DAMASCO_CONFIRM+set}" ]; then
    [ "$DAMASCO_CONFIRM" = "$machine" ] \
      || fail "DAMASCO_CONFIRM=$DAMASCO_CONFIRM is not the name of this machine, $machine; nothing was deleted"
    ok "confirmed with DAMASCO_CONFIRM" "$machine"
    return
  fi
  if ! { : </dev/tty; } 2>/dev/null; then
    fail "no terminal to confirm on; nothing was deleted. Without a terminal: $again"
  fi
  printf '  %s%s%s Type %s%s%s, the name of this machine, to %s: ' \
    "$C_ACC" "$G_ASK" "$C0" "$C_HEAD" "$machine" "$C0" "$verb" >/dev/tty
  if ! read -r answer </dev/tty 2>/dev/null; then
    printf '\n' >/dev/tty || true
    fail "could not read the answer from the terminal; nothing was deleted. Run again with: $again"
  fi
  answer="$(printf '%s' "$answer" | sed 's/^[[:space:]]*//; s/[[:space:]]*$//')"
  if [ "$answer" != "$machine" ]; then
    fail "${answer:-an empty answer} is not $machine; nothing was deleted"
  fi
  printf '\n' >/dev/tty
}

# ---------------------------------------------------------------------------
# The removal. Each part that fails is a warning, and the rest goes on:
# running the uninstaller again finishes the job.

remove() {
  local i n="${#SERVICES[@]}"
  WARNED=""
  for ((i = 0; i < n; i++)); do
    names "${INSTANCES[i]}"
    stop_installation || continue
    [ "$MODE" != keep ] || continue
    delete_installation "${DATAS[i]}" "${KEEPS[i]}" "${SIZES[i]}"
  done
  local dir
  for dir in "${ORPHANS[@]}"; do
    step "deleting $dir"
    if delete_path "$dir"; then
      ok "deleted $dir" "no configuration named it"
    fi
  done
  [ -z "$LAST" ] || [ -z "$PROGRAM" ] || remove_program
}

stop_installation() {
  local unit
  step "stopping $SERVICE"
  for unit in "$PATH_UNIT" "$SOCKET" "$SERVICE"; do
    systemctl disable --now --quiet "$unit" >/dev/null 2>&1 || true
  done
  if systemctl is-active --quiet "$SERVICE" 2>/dev/null; then
    warn "$SERVICE is still running, so its files stay; see systemctl status $SERVICE"
    return 1
  fi
  if [ "$MODE" = keep ]; then
    ok "stopped $SERVICE" "configuration and data kept"
  else
    ok "stopped $SERVICE"
  fi
}

delete_installation() {
  local data="$1" keep="$2" size="$3"
  if [ -z "$keep" ] && [ -e "$data" ]; then
    step "deleting $data"
    if delete_path "$data"; then
      ok "deleted $data" "${size#\?}"
    fi
  fi
  step "deleting $CONFIG_DIR"
  if delete_path "$CONFIG_DIR" \
    && delete_path "/etc/systemd/system/$SOCKET.d" \
    && { [ -z "$SYSUSERS" ] || delete_path "$SYSUSERS"; }; then
    ok "deleted $CONFIG_DIR"
  fi
  remove_user "$USER_NAME"
}

# rm -rf that stays on the file system of $1 and reports what it could not
# delete.
delete_path() {
  [ -e "$1" ] || [ -L "$1" ] || return 0
  local out
  if ! out="$(rm -rf --one-file-system -- "$1" 2>&1)"; then
    warn "could not delete all of $1: $(tail -n 1 <<<"$out")"
    return 1
  fi
}

remove_user() {
  local user="$1"
  getent passwd "$user" >/dev/null || return 0
  step "removing the user $user"
  if ! userdel "$user" >/dev/null 2>&1; then
    warn "could not remove the user $user; see userdel $user"
    return
  fi
  ! getent group "$user" >/dev/null || groupdel "$user" >/dev/null 2>&1 || true
  ok "removed the user $user"
}

remove_program() {
  local unit link parts
  parts="$(program_parts)"
  # systemd-sysusers creates the default user at boot from its file, with
  # or without the default installation.
  [ "$MODE" = keep ] || remove_user damasco
  step "removing the program"
  systemctl stop damasco-update.service >/dev/null 2>&1 || true
  delete_path "$BINARY" || true
  # This script too, when it runs from there: bash reads it through the
  # file it keeps open.
  delete_path "$LIBRARY" || true
  for unit in "${UNITS[@]}"; do
    delete_path "/etc/systemd/system/$unit" || true
  done
  # Links of units that systemctl disable could not reach.
  for link in /etc/systemd/system/*.wants/damasco*; do
    [ ! -L "$link" ] || delete_path "$link" || true
  done
  if [ -f "$APPARMOR" ]; then
    if command -v apparmor_parser >/dev/null; then
      apparmor_parser -R "$APPARMOR" >/dev/null 2>&1 || true
    fi
    delete_path "$APPARMOR" || true
  fi
  [ "$MODE" = keep ] || delete_path /etc/sysusers.d/damasco.conf || true
  systemctl daemon-reload >/dev/null 2>&1 || warn "systemctl daemon-reload failed"
  systemctl reset-failed 'damasco*' >/dev/null 2>&1 || true
  ok "removed $BINARY" "$parts"
}

# The same steps, simulated.
simulate() {
  local i n="${#SERVICES[@]}"
  for ((i = 0; i < n; i++)); do
    names "${INSTANCES[i]}"
    step "stopping $SERVICE"
    sleep 0.8
    if [ "$MODE" = keep ]; then
      ok "stopped $SERVICE" "configuration and data kept"
      continue
    fi
    ok "stopped $SERVICE"
    if [ -z "${KEEPS[i]}" ]; then
      step "deleting ${DATAS[i]}"
      sleep 1.2
      ok "deleted ${DATAS[i]}" "${SIZES[i]#\?}"
    fi
    ok "deleted $CONFIG_DIR"
    ok "removed the user $USER_NAME"
  done
  local dir
  for dir in "${ORPHANS[@]}"; do
    ok "deleted $dir" "no configuration named it"
  done
  if [ -n "$LAST" ] && [ -n "$PROGRAM" ]; then
    step "removing the program"
    sleep 0.6
    ok "removed $BINARY" "$(program_parts)"
  fi
}

show_end() {
  local others
  if [ -n "${WARNED:-}" ]; then
    title "damasco is partly removed"
    row "" "the warnings above say what is left; running the uninstaller again"
    row "" "finishes the job"
  elif [ "$MODE" = keep ]; then
    title "damasco is removed; its configuration and data stay"
  elif [ -z "$LAST" ]; then
    others="$( (find /etc -maxdepth 2 -path '/etc/damasco*/damasco.toml' 2>/dev/null || true) | wc -l)"
    if [ "$others" -eq 1 ]; then
      title "${SERVICES[0]} is removed; 1 other installation remains"
    else
      title "${SERVICES[0]} is removed; $others other installations remain"
    fi
  else
    title "damasco is no longer on this machine"
  fi

  if [ "$MODE" = keep ]; then
    local i named=""
    for ((i = 0; i < ${#INSTANCES[@]}; i++)); do
      [ -z "${INSTANCES[i]}" ] || named=1
    done
    section "Install again"
    row "" "$(dim "brings back each installation as it was")"
    row "default" "$(code "$INSTALL_COMMAND")"
    [ -z "$named" ] || row "named" "$(code "${INSTALL_COMMAND%bash}DAMASCO_INSTANCE=<name> bash")"
    printf '\n'
    return
  fi
  [ -n "$LAST" ] || { printf '\n'; return 0; }
  section "Left in place"
  row "packages" "bubblewrap, git and the libraries of the agent's browser,"
  row "" "which other programs may use"
  row "reverse proxy" "the names of damasco in the Caddyfile or in the other proxy"
  row "DNS" "the records of the panel, of its previews and of the sites"
  section "Install again"
  row "" "$(code "$INSTALL_COMMAND")"
  printf '\n'
}

main "$@"
