#!/usr/bin/env bash
set -euo pipefail

# Single source of truth for Python lint/format/type-check tool versions.
RUFF_VERSION="0.17.6"
TY_VERSION="1.2.0"

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

mode="${1:-all}"

run_fmt() {
  uvx "ruff@${RUFF_VERSION}" format --check --config e2e/pyproject.toml e2e e2e/bin/* scripts/demo
}

run_lint() {
  uvx "ruff@${RUFF_VERSION}" check --config e2e/pyproject.toml e2e e2e/bin/* scripts/demo
  (cd e2e && uvx "ty@${TY_VERSION}" check . bin/* ../scripts/demo)
}

case "$mode" in
  fmt)
    run_fmt
    ;;
  lint)
    run_lint
    ;;
  all)
    run_fmt
    run_lint
    ;;
  fix)
    uvx "ruff@${RUFF_VERSION}" format --config e2e/pyproject.toml e2e e2e/bin/* scripts/demo
    uvx "ruff@${RUFF_VERSION}" check --fix --config e2e/pyproject.toml e2e e2e/bin/* scripts/demo
    (cd e2e && uvx "ty@${TY_VERSION}" check . bin/* ../scripts/demo)
    ;;
  *)
    echo "Usage: $0 [all|fmt|lint|fix]" >&2
    exit 2
    ;;
esac
