#!/bin/sh
# Linux x86_64 on GitHub Actions. Source this script if building in the same step.
set -eu
version=$(python3 -c 'import tomllib; print(next(p["version"] for p in tomllib.load(open("Cargo.lock","rb"))["package"] if p["name"] == "wasm-bindgen"))')
archive="wasm-bindgen-${version}-x86_64-unknown-linux-musl"
if [ "$version" = 0.2.130 ]; then
    curl -fsSL --retry 3 "https://github.com/wasm-bindgen/wasm-bindgen/releases/download/${version}/${archive}.tar.gz" -o "$RUNNER_TEMP/bindgen.tar.gz"
    echo "9687f3bb551b9f66f37ed32a40d7913a00f7962db653054e56857bc306c3227f  $RUNNER_TEMP/bindgen.tar.gz" | sha256sum -c -
    tar -xzf "$RUNNER_TEMP/bindgen.tar.gz" -C "$RUNNER_TEMP"
    export PATH="$RUNNER_TEMP/$archive:$PATH"
    echo "$RUNNER_TEMP/$archive" >> "$GITHUB_PATH"
else
    cargo install wasm-bindgen-cli --locked --version "=$version"
fi
