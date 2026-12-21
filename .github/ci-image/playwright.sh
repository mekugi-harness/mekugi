#!/usr/bin/env bash
# Shared by the CI image build and releases using an older published image.
set -euo pipefail
version=$(node -p 'require(process.argv[1]).devDependencies.playwright' "$(realpath "$1")")

# Prepare the WebUI pin before the app dependencies exist in the CI image.
if [[ "$(playwright --version 2>/dev/null)" != "Version $version" ]]; then
  npm install --global "playwright@$version"
  [[ "$(playwright --version)" == "Version $version" ]] || exit 1
fi

browser_matches() {
  node - "$(realpath "$(command -v playwright)")" <<'JS'
const cli = require('node:module').createRequire(process.argv[2]);
const { registry } = cli('playwright-core/lib/coreBundle').registry;
const chrome = registry.findExecutable('chromium');
const { status, stdout } = require('node:child_process').spawnSync(
  chrome.executablePath(), ['--version'], { encoding: 'utf8' },
);
if (status !== 0 || stdout.trim() !== `Google Chrome for Testing ${chrome.browserVersion}`)
  process.exit(1);
console.log(stdout.trim());
JS
}

if ! browser_matches; then
  # Playwright can otherwise reuse a broken cache with a completion marker.
  playwright install chromium --no-shell --with-deps --force
  browser_matches || { echo "Missing or unusable pinned Chrome for Testing" >&2; exit 1; }
fi
