# GitHub Actions workflows

- `release.yml` validates pull request and main trees. It builds, smoke-tests
  and packages the Cargo native runtime on Linux amd64, Linux arm64 and macOS
  arm64, along with the terminal and browser clients. Tags publish releases.
- `ci-image.yml` builds the Linux CI image used by validation and packaging.
  Each architecture checks that the locked Ruff runs offline. The Linux amd64
  formatting job installs uv only if the image lacks the pinned version.
  If `scripts/uv.lock` is newer than the image, uv can fetch the locked wheel.
- `sandbox-kit.yml` checks and packages the sandbox kit.
- `harbor.yml` runs [Harbor checks](../../benchmarks/harbor/README.md#offline-validation)
  on Linux for adapter, CLI and runtime packaging changes.

Native archive reuse and native test reuse are independent. Test-only changes
rerun the suite without invalidating the package. Passing native test receipts
are keyed by platform, image, and test inputs. Besides exact Actions cache
hits, the workflow can reuse artifacts from successful main runs or PR runs
verified by main. Release tags and manual runs always run native tests.
