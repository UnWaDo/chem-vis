#!/bin/sh
set -eu
npm install --prefix "$RUNNER_TEMP/browser-test" playwright@1.65.1
"$RUNNER_TEMP/browser-test/node_modules/.bin/playwright" install --with-deps chromium --only-shell
python3 -m http.server 8765 --bind 127.0.0.1 -d "$1" &
http_pid=$!
trap 'kill "$http_pid"' EXIT
curl --retry 10 --retry-connrefused --retry-delay 1 -fsS -o /dev/null http://127.0.0.1:8765/
NODE_PATH="$RUNNER_TEMP/browser-test/node_modules" node scripts/test-web.cjs http://127.0.0.1:8765/
