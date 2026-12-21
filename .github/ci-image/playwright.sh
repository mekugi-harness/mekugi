#!/usr/bin/env bash
# Shared by the CI image build and releases using an older published image.
set -euo pipefail
PLAYWRIGHT_CLI_VERSION=0.1.26
app_manifest=$(realpath "$1")
app_playwright_version=$(node -p 'require(process.argv[1]).devDependencies.playwright' "$app_manifest")

acceptance_cli_matches() {
  local version
  version=$(playwright-cli --version) && [[ "$version" == "$PLAYWRIGHT_CLI_VERSION" ]]
}

if ! acceptance_cli_matches 2>/dev/null; then
  npm install --global "@playwright/cli@${PLAYWRIGHT_CLI_VERSION}"
  acceptance_cli_matches || { echo "Expected playwright-cli $PLAYWRIGHT_CLI_VERSION" >&2; exit 1; }
fi

# The Go acceptance tests use playwright-cli; Storybook uses the WebUI's pin.
# Install that exact package to resolve its revision before app dependencies exist.
if [[ "$(playwright --version 2>/dev/null)" != "Version $app_playwright_version" ]]; then
  npm install --global "playwright@$app_playwright_version"
  [[ "$(playwright --version)" == "Version $app_playwright_version" ]] || {
    echo "Expected Playwright $app_playwright_version for Storybook" >&2
    exit 1
  }
fi

# Each CLI resolves its own executable, even when both report the same Chrome version.
browser_matches() {
  node - "$(realpath "$(command -v "$1")")" <<'JS'
const cli = require('node:module').createRequire(process.argv[2]);
const { registry } = cli('playwright-core/lib/coreBundle').registry;
const chrome = registry.findExecutable('chromium');
const executable = chrome.executablePath();
const { status, stdout } = require('node:child_process').spawnSync(
  executable, ['--version'], { encoding: 'utf8' },
);
if (status !== 0 || stdout.trim() !== `Google Chrome for Testing ${chrome.browserVersion}`)
  process.exit(1);
console.log(executable, stdout.trim());
JS
}

# Keep both revisions in the shared cache. Force replacement of damaged installs.
export PLAYWRIGHT_SKIP_BROWSER_GC=1
if ! browser_matches playwright-cli; then
  playwright-cli install-browser chromium --no-shell --with-deps --force
  browser_matches playwright-cli || { echo "Missing or unusable Chromium for acceptance tests" >&2; exit 1; }
fi
if ! browser_matches playwright; then
  playwright install chromium --no-shell --with-deps --force
  browser_matches playwright || { echo "Missing or unusable Chromium for Storybook" >&2; exit 1; }
fi
