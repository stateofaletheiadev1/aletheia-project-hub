#!/usr/bin/env bash
# Packs the checker node bundle that deploy/checker/install-checker-node.sh installs (ADR-084).
#
#   cargo build --release --locked -p aletheiad -p aletheia-arno-exec -p aletheia-cli \
#       -p aletheia-signerd -p aletheia-checkin
#   bash scripts/package-checker-node.sh [out_dir]
#
# Writes aletheia-checker-<commit>-linux-x86_64.tar.gz and prints its SHA-256, which is the
# value buyers pass as --bundle-sha256. Publishing a bundle is a release decision, not part of
# this script.
set -euo pipefail
cd "$(dirname "$0")/.."

out=${1:-target/checker-bundle}
bin=target/release
commit=$(git rev-parse --short=12 HEAD)
dirty=$(git status --porcelain --untracked-files=no | head -c1)
version="$commit${dirty:+-modified}"
name="aletheia-checker-$version-linux-x86_64"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT

mkdir -p "$stage/bin" "$stage/systemd"
for b in aletheiad aletheia-arno-exec aletheia-cli aletheia-signer aletheia-checkin; do
  [[ -x "$bin/$b" ]] || { echo "package-checker-node: $bin/$b is missing; build it first" >&2; exit 1; }
  install -m 0755 "$bin/$b" "$stage/bin/$b"
done
install -m 0644 deploy/systemd/aletheiad.service deploy/checker/checker.conf \
  deploy/checker/aletheia-checkin.service deploy/checker/aletheia-checkin.timer \
  deploy/sysctl/99-aletheia.conf "$stage/systemd/"
install -m 0755 deploy/checker/install-checker-node.sh "$stage/"
echo "$version" > "$stage/VERSION"
(cd "$stage" && find bin systemd install-checker-node.sh VERSION -type f | sort | xargs sha256sum > SHA256SUMS)

mkdir -p "$out"
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime='2026-01-01 00:00Z' \
  -czf "$out/$name.tar.gz" -C "$stage" .
sha=$(sha256sum "$out/$name.tar.gz" | cut -d' ' -f1)
echo "$sha  $name.tar.gz" > "$out/$name.tar.gz.sha256"
echo "package-checker-node: $out/$name.tar.gz"
echo "package-checker-node: sha256 $sha"
