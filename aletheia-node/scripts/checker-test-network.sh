#!/usr/bin/env bash
# A private test chain for the checker node test (ADR-084): one State validator, the check-in
# collector beside it, and N checker nodes installed with deploy/checker/install-checker-node.sh
# exactly as a buyer would install one (test mode, under one directory). NON-PRODUCTION: a
# fresh devnet genesis made here; it never touches Mainnet Beta.
#
#   bash scripts/checker-test-network.sh up [nodes] [dir]    start (default 5 nodes, /tmp/checker-test)
#   bash scripts/checker-test-network.sh down [dir]          stop everything
#
# Needs a bundle from scripts/package-checker-node.sh in target/checker-bundle.
set -euo pipefail
cd "$(dirname "$0")/.."
repo=$PWD

cmd=${1:-up}
say() { echo "checker-test-network: $*"; }
fail() { echo "checker-test-network: FAILED: $*" >&2; exit 1; }

down() {
  local dir=$1
  for n in "$dir"/nodes/*/; do [[ -x "$n/stop.sh" ]] && "$n/stop.sh"; done
  for p in collector validator signer; do
    [[ -f "$dir/$p.pid" ]] && kill "$(cat "$dir/$p.pid")" 2>/dev/null || true
    rm -f "$dir/$p.pid"
  done
  say "stopped everything under $dir"
}

if [[ "$cmd" == "down" ]]; then down "${2:-/tmp/checker-test}"; exit 0; fi
[[ "$cmd" == "up" ]] || fail "usage: $0 up [nodes] [dir] | down [dir]"
nodes=${2:-5}
dir=${3:-/tmp/checker-test}
bundle=$(ls -t target/checker-bundle/aletheia-checker-*.tar.gz 2>/dev/null | head -1)
[[ -n "$bundle" ]] || fail "no bundle; run scripts/package-checker-node.sh first"
bundle_sha=$(cut -d' ' -f1 "$bundle.sha256")
[[ ! -e "$dir" ]] || fail "$dir exists; run '$0 down $dir' and remove it first"
mkdir -p "$dir/state/bin" "$dir/nodes"
tar -xzf "$bundle" -C "$dir/state" ./bin
bin="$dir/state/bin"

# --- The State's validator -------------------------------------------------------------------
pw() { head -c 32 /dev/urandom | base64 > "$1"; chmod 0600 "$1"; }
pw "$dir/state/consensus-pw"; pw "$dir/state/node-pw"
"$bin/aletheia-signer" keygen --kind consensus --chain-id 7779 --network devnet \
  --out "$dir/state/consensus-key.json" --password-file "$dir/state/consensus-pw" > "$dir/state/consensus.public"
"$bin/aletheia-signer" keygen --kind node --out "$dir/state/node-key.json" \
  --password-file "$dir/state/node-pw" > "$dir/state/node.public"
validator_key=$(sed -n 's/^node_key = "\(.*\)"$/\1/p' "$dir/state/node.public")
cat > "$dir/genesis.toml" <<EOF
# Checker node test chain (NON-PRODUCTION, devnet). Made by scripts/checker-test-network.sh.
[chain]
chain_id = 7779
network = "devnet"
protocol_version = 1
genesis_time_ms = $(( $(date +%s) * 1000 ))
slot_duration_ms = 500

[fees]
eu_price_aey = "1000000000"
eu_price_alnt = "1"

[[validators]]
$(cat "$dir/state/consensus.public")
node_key = "$validator_key"
EOF

"$bin/aletheia-signer" run --keystore "$dir/state/consensus-key.json" --password-file "$dir/state/consensus-pw" \
  --state-dir "$dir/state/signer" --socket "$dir/state/signer.sock" >> "$dir/state/signer.log" 2>&1 &
echo $! > "$dir/signer.pid"
for _ in $(seq 1 50); do [[ -S "$dir/state/signer.sock" ]] && break; sleep 0.2; done
cat > "$dir/state/node.toml" <<EOF
[node]
data_dir = "$dir/state/data"
genesis = "$dir/genesis.toml"
listen = "127.0.0.1:27771"
node_keystore = "$dir/state/node-key.json"
node_key_password_file = "$dir/state/node-pw"

[signer]
socket = "$dir/state/signer.sock"

[rpc]
listen = "127.0.0.1:27781"
requests_per_second = 2000
EOF
"$bin/aletheiad" --config "$dir/state/node.toml" >> "$dir/state/validator.log" 2>&1 &
echo $! > "$dir/validator.pid"
for _ in $(seq 1 60); do "$bin/aletheia-cli" --rpc 127.0.0.1:27781 status >/dev/null 2>&1 && break; sleep 0.5; done
"$bin/aletheia-cli" --rpc 127.0.0.1:27781 status >/dev/null 2>&1 || fail "the validator did not start (see $dir/state/validator.log)"
say "validator up on 127.0.0.1:27771, chain 7779"

# --- Checker nodes, installed as a buyer would -----------------------------------------------
# Short intervals so a test shows results in minutes, not hours.
export CHECKIN_EVERY_SECS=${CHECKIN_EVERY_SECS:-20}
: > "$dir/state/licences.toml"
echo "chain_id = 7779" >> "$dir/state/licences.toml"
for i in $(seq 1 "$nodes"); do
  id=$(printf 'TEST-%04d' "$i")
  bash deploy/checker/install-checker-node.sh --bundle "$bundle" --bundle-sha256 "$bundle_sha" \
    --genesis "$dir/genesis.toml" --seed 127.0.0.1:27771 --seed-key "$validator_key" \
    --licence "$id" --checkin http://127.0.0.1:27790 \
    --listen "127.0.0.1:$((28000 + i))" --rpc-port "$((29000 + i))" \
    --prefix "$dir/nodes/$id" > "$dir/nodes/$id.install.log" 2>&1 \
    || fail "installing $id failed (see $dir/nodes/$id.install.log)"
  key=$(sed -n 's/^node_key = "\(.*\)"$/\1/p' "$dir/nodes/$id/etc/node-key.public")
  printf '\n[[licence]]\nid = "%s"\nnode_key = "%s"\nlabel = "Test node %d"\n' "$id" "$key" "$i" >> "$dir/state/licences.toml"
  say "installed $id (node key ${key:0:12}...)"
done

# --- The collector ---------------------------------------------------------------------------
"$bin/aletheia-checkin" serve --listen 127.0.0.1:27790 --rpc 127.0.0.1:27781 \
  --licences "$dir/state/licences.toml" --register "$dir/state/uptime.json" \
  --slot-secs "${CHECKIN_SLOT_SECS:-300}" >> "$dir/state/collector.log" 2>&1 &
echo $! > "$dir/collector.pid"
say "collector on http://127.0.0.1:27790 (status page /, JSON /api/v1/status)"
say "stop with: $0 down $dir"
