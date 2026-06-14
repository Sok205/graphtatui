#!/usr/bin/env bash
# Fetch the YAGO3-10 knowledge graph into ./data/yago3-10/ for the example config
# examples/yago3-10.dataset.toml. The data is not committed (~49 MB).
#
# Source: TimDettmers/ConvE (readable entity-name version of YAGO3-10).
set -euo pipefail

dest="./data/yago3-10"
url="https://github.com/TimDettmers/ConvE/raw/master/YAGO3-10.tar.gz"
tarball="$(mktemp -t yago3-10.XXXXXX.tar.gz)"
trap 'rm -f "$tarball"' EXIT

mkdir -p "$dest"
echo "Downloading YAGO3-10 from $url ..."
curl -fL --retry 3 --retry-delay 2 "$url" -o "$tarball"

echo "Extracting train/valid/test into $dest ..."
tar xzf "$tarball" -C "$dest"

echo "Done. $(wc -l < "$dest/train.txt") training triples at $dest/train.txt"
echo "Now run: graphtatui --config examples/yago3-10.dataset.toml import"
