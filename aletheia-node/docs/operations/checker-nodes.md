# Checker nodes: install and check-ins (test chain)

A checker node is a full node with no consensus key: it fetches and re-executes every block
and never votes. ADR-084 describes the design. Everything here is for a test chain; nothing in
it is cleared for Mainnet Beta.

## Build the bundle

```sh
cargo build --release --locked -p aletheiad -p aletheia-arno-exec -p aletheia-cli \
  -p aletheia-signerd -p aletheia-checkin
bash scripts/package-checker-node.sh          # prints the bundle path and its SHA-256
```

## Try it on one machine

```sh
CHECKIN_SLOT_SECS=60 bash scripts/checker-test-network.sh up 5 /tmp/checker-test
# status page: http://127.0.0.1:27790/   JSON: /api/v1/status
bash scripts/checker-test-network.sh down /tmp/checker-test
```

This makes a fresh devnet chain (7779) with one State validator, installs five checker nodes
with the installer as a buyer would, and runs the collector. Stop one node with
`/tmp/checker-test/nodes/TEST-0004/stop.sh` and it shows as offline within two slots.

## Install on a VPS (Ubuntu or Debian, x86-64, 1 GB memory, 10 GB disk)

```sh
sudo bash install-checker-node.sh \
  --bundle aletheia-checker-<version>-linux-x86_64.tar.gz --bundle-sha256 <published sha256> \
  --genesis genesis.toml --seed <State node ip>:7771 --seed-key <its node key> \
  --licence <licence id> --checkin http://<collector ip>:7790
```

The script prints the node key. The State adds it to the collector's `licences.toml`:

```toml
chain_id = 7779

[[licence]]
id = "TEST-0001"
node_key = "<64 hex>"
label = "Test node 1"     # public; never a name or contact details
```

Open TCP 7771 in the firewall so other nodes can reach this one. RPC stays on loopback.

## Collector

```sh
aletheia-checkin serve --listen 0.0.0.0:7790 --rpc 127.0.0.1:7781 \
  --licences licences.toml --register uptime.json --slot-secs 300
```

Run it beside a node the State runs, behind a TLS proxy if it faces the internet. Restarting
it keeps the register; changing `--slot-secs` needs a new register file.
