#!/usr/bin/env bash
# Installs an AletheiaChain checker node: a full node that checks every block and does not
# vote, plus the check-in that proves to the State's register that it is online (ADR-084).
#
#   sudo bash install-checker-node.sh --bundle aletheia-checker-<version>-linux-x86_64.tar.gz \
#       --genesis genesis.toml --seed 203.0.113.10:7771 --seed-key <64 hex> \
#       --licence AGV-NODE-0001 --checkin http://203.0.113.10:7790
#
# Test mode, for many nodes on one machine and no root: add --prefix /some/dir. Everything goes
# under that directory, nothing is installed system-wide, and the node and the check-in run as
# background processes (start.sh, stop.sh and status.sh are written there).
#
# What it does, in order:
#   1. checks the machine (Linux x86-64, memory, disk, free ports);
#   2. checks the bundle against its SHA256SUMS (and --bundle-sha256, if given) and unpacks it;
#   3. makes the node key in an encrypted keystore with a random password, on this machine;
#   4. writes node.toml (no consensus key: a checker never votes) and the check-in settings;
#   5. starts the node and the check-in, waits for the node to answer, and prints the node key,
#      which is what the State puts in the licence register.
# Run it again with the same arguments to repair an install: keys and chain data are kept.
set -euo pipefail

usage() {
  sed -n '2,20p' "$0" | sed 's/^# \{0,1\}//'
  cat <<'EOF'

Options:
  --bundle FILE            release bundle (tar.gz) with bin/ and SHA256SUMS      (required)
  --bundle-sha256 HEX      expected SHA-256 of the bundle file itself            (recommended)
  --genesis FILE           the chain's genesis.toml                              (required)
  --seed HOST:PORT         a node of the State to start from                     (required)
  --seed-key HEX           that node's node key, so no one can pose as it        (recommended)
  --licence ID             the licence this node runs under                      (required for check-ins)
  --checkin URL            the State's collector, http://ip:port                 (required for check-ins)
  --listen ADDR            P2P listen address              (default 0.0.0.0:7771)
  --rpc-port PORT          local RPC port, loopback only   (default 7781)
  --snapshot               start from a verified snapshot fetched from peers (mainnet)
  --prefix DIR             test mode: install under DIR, no root, no systemd
EOF
}

say() { echo "install-checker-node: $*"; }
fail() { echo "install-checker-node: FAILED: $*" >&2; exit 1; }

bundle="" bundle_sha="" genesis="" seed="" seed_key="" licence="" checkin=""
listen="0.0.0.0:7771" rpc_port="7781" snapshot="no" prefix=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --bundle) bundle=$2; shift 2 ;;
    --bundle-sha256) bundle_sha=$2; shift 2 ;;
    --genesis) genesis=$2; shift 2 ;;
    --seed) seed=$2; shift 2 ;;
    --seed-key) seed_key=$2; shift 2 ;;
    --licence) licence=$2; shift 2 ;;
    --checkin) checkin=$2; shift 2 ;;
    --listen) listen=$2; shift 2 ;;
    --rpc-port) rpc_port=$2; shift 2 ;;
    --snapshot) snapshot="yes"; shift ;;
    --prefix) prefix=$2; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) usage >&2; fail "unknown option $1" ;;
  esac
done

[[ -n "$bundle" && -n "$genesis" && -n "$seed" ]] || { usage >&2; fail "--bundle, --genesis and --seed are required"; }
[[ -f "$bundle" ]] || fail "bundle $bundle not found"
[[ -f "$genesis" ]] || fail "genesis $genesis not found"
[[ "$seed" =~ ^[0-9.]+:[0-9]+$ ]] || fail "--seed must be ip:port (got $seed)"
[[ -z "$seed_key" || "$seed_key" =~ ^[0-9a-f]{64}$ ]] || fail "--seed-key must be 64 lowercase hex digits"
[[ "$rpc_port" =~ ^[0-9]+$ ]] || fail "--rpc-port must be a number"
if [[ -n "$licence" || -n "$checkin" ]]; then
  [[ -n "$licence" && -n "$checkin" ]] || fail "--licence and --checkin go together"
  [[ "$licence" =~ ^[A-Za-z0-9_-]{1,64}$ ]] || fail "--licence may hold letters, digits, - and _ only"
  [[ "$checkin" =~ ^http://[0-9.]+:[0-9]+/?$ ]] || fail "--checkin must be http://ip:port"
fi

# --- 1. The machine --------------------------------------------------------------------------
[[ "$(uname -s)" == "Linux" ]] || fail "a checker node runs on Linux"
[[ "$(uname -m)" == "x86_64" ]] || fail "this bundle is for x86-64; this machine is $(uname -m)"
mem_mb=$(awk '/MemTotal/ { print int($2 / 1024) }' /proc/meminfo)
(( mem_mb >= 900 )) || fail "the node needs at least 1 GB of memory; this machine has ${mem_mb} MB"
if [[ -n "$prefix" ]]; then
  mode="test"
  root=$(mkdir -p "$prefix" && cd "$prefix" && pwd)
  bin_dir="$root/bin" etc_dir="$root/etc" data_dir="$root/data"
else
  mode="system"
  [[ $EUID -eq 0 ]] || fail "run as root (sudo), or use --prefix for a test install"
  command -v systemctl >/dev/null || fail "systemd is required; use --prefix for a test install"
  root="/" bin_dir="/usr/local/bin" etc_dir="/etc/aletheia" data_dir="/var/lib/aletheia"
fi
disk_dir=$(dirname "$data_dir"); mkdir -p "$disk_dir"
free_gb=$(df -Pk "$disk_dir" | awk 'NR == 2 { print int($4 / 1048576) }')
(( free_gb >= 10 )) || fail "at least 10 GB of free disk is needed under $disk_dir; $free_gb GB free"
port_busy() { command -v ss >/dev/null && ss -ltn "( sport = :$1 )" | grep -q LISTEN; }
p2p_port=${listen##*:}
already_running="no"
[[ -f "$etc_dir/node.toml" ]] && already_running="maybe"
if [[ "$already_running" == "no" ]]; then
  port_busy "$p2p_port" && fail "port $p2p_port is already in use; choose --listen"
  port_busy "$rpc_port" && fail "port $rpc_port is already in use; choose --rpc-port"
fi
say "machine ok: ${mem_mb} MB memory, ${free_gb} GB free disk, $mode install"

# --- 2. The bundle ---------------------------------------------------------------------------
if [[ -n "$bundle_sha" ]]; then
  got=$(sha256sum "$bundle" | cut -d' ' -f1)
  [[ "$got" == "$bundle_sha" ]] || fail "bundle SHA-256 is $got, expected $bundle_sha: do not use this file"
  say "bundle matches the published SHA-256"
else
  say "warning: no --bundle-sha256 given; only the bundle's own checksums are checked"
fi
unpack=$(mktemp -d)
trap 'rm -rf "$unpack"' EXIT
tar -xzf "$bundle" -C "$unpack"
[[ -f "$unpack/SHA256SUMS" ]] || fail "the bundle has no SHA256SUMS"
(cd "$unpack" && sha256sum --quiet -c SHA256SUMS) || fail "a file in the bundle does not match SHA256SUMS"
for b in aletheiad aletheia-arno-exec aletheia-cli aletheia-signer aletheia-checkin; do
  [[ -x "$unpack/bin/$b" ]] || fail "the bundle lacks bin/$b"
done
mkdir -p "$bin_dir"
for b in aletheiad aletheia-arno-exec aletheia-cli aletheia-signer aletheia-checkin; do
  install -m 0755 "$unpack/bin/$b" "$bin_dir/$b"
done
say "installed $(cat "$unpack/VERSION" 2>/dev/null || echo 'unknown version') to $bin_dir"

# --- 3. Keys and directories -----------------------------------------------------------------
if [[ "$mode" == "system" ]]; then
  id aletheia >/dev/null 2>&1 || useradd --system --home "$data_dir" --shell /usr/sbin/nologin aletheia
  install -d -o aletheia -g aletheia -m 0700 "$data_dir"
  install -d -m 0755 "$etc_dir"
else
  mkdir -p "$etc_dir" "$data_dir"; chmod 0700 "$data_dir" "$etc_dir"
fi
install -m 0644 "$genesis" "$etc_dir/genesis.toml"
password_file="$etc_dir/node-key-password"
if [[ ! -f "$etc_dir/node-key.json" ]]; then
  umask 077
  head -c 32 /dev/urandom | base64 > "$password_file"
  chmod 0600 "$password_file"
  "$bin_dir/aletheia-signer" keygen --kind node --out "$etc_dir/node-key.json" \
    --password-file "$password_file" > "$etc_dir/node-key.public"
  umask 022
  say "made a new node key; back up $etc_dir/node-key.json and $password_file together"
else
  say "keeping the existing node key"
fi
node_key=$(sed -n 's/^node_key = "\([0-9a-f]*\)"$/\1/p' "$etc_dir/node-key.public")
[[ "$node_key" =~ ^[0-9a-f]{64}$ ]] || fail "could not read the node key from $etc_dir/node-key.public"
if [[ "$mode" == "system" ]]; then
  chown root:aletheia "$etc_dir/node-key.json"; chmod 0640 "$etc_dir/node-key.json"
  chown root:root "$password_file"; chmod 0600 "$password_file"
  node_password_path="/run/credentials/aletheiad.service/node-key-password"
else
  node_password_path="$password_file"
fi

# --- 4. Configuration ------------------------------------------------------------------------
{
  echo "# Checker node: follows and checks the chain, never votes (no consensus key)."
  echo "# Written by install-checker-node.sh."
  echo "[node]"
  echo "data_dir = \"$data_dir\""
  echo "genesis = \"$etc_dir/genesis.toml\""
  echo "listen = \"$listen\""
  echo "node_keystore = \"$etc_dir/node-key.json\""
  echo "node_key_password_file = \"$node_password_path\""
  [[ "$snapshot" == "yes" ]] && echo "restore_snapshot = \"peers\""
  echo
  echo "[[peers]]"
  echo "address = \"$seed\""
  [[ -n "$seed_key" ]] && echo "node_key = \"$seed_key\""
  echo
  echo "[rpc]"
  echo "listen = \"127.0.0.1:$rpc_port\""
} > "$etc_dir/node.toml"
if [[ -n "$licence" ]]; then
  {
    echo "CHECKIN_RPC=127.0.0.1:$rpc_port"
    echo "CHECKIN_TO=$checkin"
    echo "CHECKIN_LICENCE=$licence"
  } > "$etc_dir/checkin.env"
fi

# --- 5. Start --------------------------------------------------------------------------------
wait_for_rpc() {
  for _ in $(seq 1 120); do
    if "$bin_dir/aletheia-cli" --rpc "127.0.0.1:$rpc_port" status >/dev/null 2>&1; then return 0; fi
    sleep 1
  done
  return 1
}

if [[ "$mode" == "system" ]]; then
  src="$unpack/systemd"
  install -m 0644 "$src/aletheiad.service" /etc/systemd/system/aletheiad.service
  install -d /etc/systemd/system/aletheiad.service.d
  install -m 0644 "$src/checker.conf" /etc/systemd/system/aletheiad.service.d/checker.conf
  [[ -f "$src/99-aletheia.conf" ]] && install -m 0644 "$src/99-aletheia.conf" /etc/sysctl.d/ && sysctl --system >/dev/null
  systemctl daemon-reload
  systemctl enable aletheiad >/dev/null 2>&1
  systemctl restart aletheiad
  wait_for_rpc || fail "the node did not answer within two minutes: journalctl -u aletheiad"
  if [[ -n "$licence" ]]; then
    install -m 0644 "$src/aletheia-checkin.service" "$src/aletheia-checkin.timer" /etc/systemd/system/
    systemctl daemon-reload
    systemctl enable --now aletheia-checkin.timer >/dev/null 2>&1
  fi
  logs="journalctl -u aletheiad -f"
else
  cat > "$root/start.sh" <<EOF
#!/usr/bin/env bash
# Starts this test checker node and its check-in in the background.
cd "$root"
if [[ -f node.pid ]] && kill -0 "\$(cat node.pid)" 2>/dev/null; then echo "node already running"; else
  nohup "$bin_dir/aletheiad" --config "$etc_dir/node.toml" >> "$root/node.log" 2>&1 &
  echo \$! > node.pid
fi
if [[ -f "$etc_dir/checkin.env" ]]; then
  if [[ -f checkin.pid ]] && kill -0 "\$(cat checkin.pid)" 2>/dev/null; then echo "check-in already running"; else
    . "$etc_dir/checkin.env"
    nohup "$bin_dir/aletheia-checkin" send --rpc "\$CHECKIN_RPC" --to "\$CHECKIN_TO" --licence "\$CHECKIN_LICENCE" \\
      --node-keystore "$etc_dir/node-key.json" --password-file "$password_file" --every-secs \${CHECKIN_EVERY_SECS:-120} \\
      >> "$root/checkin.log" 2>&1 &
    echo \$! > checkin.pid
  fi
fi
EOF
  cat > "$root/stop.sh" <<EOF
#!/usr/bin/env bash
# Stops this test checker node (SIGTERM: the node finishes cleanly) and its check-in.
cd "$root"
for p in checkin node; do
  [[ -f \$p.pid ]] && kill "\$(cat \$p.pid)" 2>/dev/null; rm -f \$p.pid
done
EOF
  cat > "$root/status.sh" <<EOF
#!/usr/bin/env bash
"$bin_dir/aletheia-cli" --rpc "127.0.0.1:$rpc_port" status
tail -n 2 "$root/checkin.log" 2>/dev/null
EOF
  chmod 0755 "$root/start.sh" "$root/stop.sh" "$root/status.sh"
  "$root/start.sh"
  wait_for_rpc || fail "the node did not answer within two minutes: see $root/node.log"
  logs="tail -f $root/node.log"
fi

height=$("$bin_dir/aletheia-cli" --rpc "127.0.0.1:$rpc_port" --output json status | sed -n 's/.*"finalizedHeight": *\([0-9]*\).*/\1/p')
cat <<EOF

The checker node is running.

  Node key (send this to the State for the licence register):
    $node_key

  Finalized height now: ${height:-unknown} (it rises as the node catches up)
  Licence:              ${licence:-none, so no check-ins are sent}
  Logs:                 $logs
  Keys to back up:      $etc_dir/node-key.json and $password_file
EOF
