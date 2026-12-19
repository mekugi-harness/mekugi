#!/usr/bin/env bash
# Shared by the CI image build and releases using an older published image.
set -euo pipefail
PLAYWRIGHT_CLI_VERSION=0.1.26

cli_matches() {
  local version
  version=$(playwright-cli --version) && [[ "$version" == "$PLAYWRIGHT_CLI_VERSION" ]]
}

if ! cli_matches 2>/dev/null; then
  npm install --global "@playwright/cli@${PLAYWRIGHT_CLI_VERSION}"
  cli_matches || { echo "Expected playwright-cli $PLAYWRIGHT_CLI_VERSION" >&2; exit 1; }
fi

# Use the global CLI's platform and revision before app dependencies exist.
browser_matches() {
  node - "$(realpath "$(command -v playwright-cli)")" <<'JS'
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
  playwright-cli install-browser chromium --no-shell --with-deps --force
  browser_matches || { echo "Missing or unusable pinned Chrome for Testing" >&2; exit 1; }
fi
