#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
out=${1:-dist}
if [ "$#" -gt 0 ]; then shift; fi
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cargo build --locked --release --target wasm32-unknown-unknown -p molviz-web "$@"
wasm-bindgen --target web --no-typescript --out-dir "$tmp" \
    "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/release/molviz_web.wasm"
cp shells/web/browser.js shells/web/webdav.js "$tmp/"
id=$({ (cd "$tmp" && find . -type f | LC_ALL=C sort | xargs sha256sum); sha256sum shells/web/index.html shells/web/offline.js; } | sha256sum | cut -c 1-20)
mkdir -p "$out/static/$id"
cp -R "$tmp/." "$out/static/$id/"
sed "s/ASSET_ID/$id/g" shells/web/index.html > "$out/index.html"
{
    echo 'const ASSETS = ['
    (cd "$tmp" && find . -type f | LC_ALL=C sort | sed "s|^\\./|    \"static/$id/|; s|$|\",|")
    echo '];'
    cat shells/web/offline.js
} > "$out/offline.js"
