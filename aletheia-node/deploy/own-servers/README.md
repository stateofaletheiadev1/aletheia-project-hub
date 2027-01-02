# AletheiaChain Mainnet on two servers

| Server | Runs | Reached by |
| --- | --- | --- |
| Mainnet 1 | `aletheiad` (RPC on 127.0.0.1:7781), explorer (3000), wallet pages (3001), nginx (80) | the load balancer only |
| Load balancer | nginx, HTTPS, per-visitor limits | everyone |

Names: `rpc.stateofaletheia.org`, `aletheiascan.mainnet.stateofaletheia.org`,
`wallet.mainnet.stateofaletheia.org`. All three point at the load balancer.

## Install

1. Node: `docs/operations/vps.md`, built from the release commit by an unprivileged user.
2. Node.js 24 in `/usr/local` (check the download against `SHASUMS256.txt`).
3. Explorer: `npm run build`. Wallet: `WALLET_TARGET=node npm run build`. Copy `build`,
   `package.json` and `package-lock.json` to `/opt/aletheia-explorer` and `/opt/aletheia-wallet`,
   run `npm ci --omit=dev --ignore-scripts` in each, and install the unit from its `deploy/`.
4. `mainnet-1.conf` and `balancer.conf` go in `/etc/nginx/conf.d/` of their server.
5. The firewall of Mainnet 1 admits port 80 from the load balancer's security group only.

## Order of starting

The genesis names one validator. Its consensus key lives in `aletheia-signer` on one machine at a
time. Start `aletheiad` only once the chain data and key are settled, and enable
`aletheia-watchdog.timer` after that: before it, the watchdog would restart a healthy explorer.
In `node.toml` set `[rpc] requests_per_second = 2000`; the load balancer limits each visitor.
