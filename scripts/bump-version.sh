#!/usr/bin/env bash
#
# Bump the workspace version in Cargo.toml.
#
# Only the "0.<minor>.0" scheme is supported for now: the minor number is
# incremented by one and patch stays at 0.
#
# Usage:
#   scripts/bump-version.sh
#
# This edits Cargo.toml in place, creates a commit, and tags it "v<new>".
#
# Requirements: git. The working tree must be clean.

set -euo pipefail

# Resolve repo root (parent of this script's directory).
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
cd "${REPO_ROOT}"

# Require a clean working tree so the bump commit only contains the version change.
if [[ -n "$(git status --porcelain)" ]]; then
  echo "error: working tree is not clean; commit or stash changes first" >&2
  exit 1
fi

# Read current version from the workspace Cargo.toml.
CURRENT="$(sed -n 's/^version[[:space:]]*=[[:space:]]*"\(.*\)"/\1/p' Cargo.toml | head -n1)"
if [[ -z "${CURRENT}" ]]; then
  echo "error: could not determine version from Cargo.toml" >&2
  exit 1
fi

# Enforce the supported 0.<minor>.0 scheme.
if [[ ! "${CURRENT}" =~ ^0\.([0-9]+)\.0$ ]]; then
  echo "error: current version '${CURRENT}' is not in the supported '0.<minor>.0' form" >&2
  exit 1
fi

MINOR="${BASH_REMATCH[1]}"
NEW="0.$((MINOR + 1)).0"

NEW_TAG="v${NEW}"

# Fail early if the target tag already exists.
if git rev-parse -q --verify "refs/tags/${NEW_TAG}" >/dev/null; then
  echo "error: git tag '${NEW_TAG}' already exists" >&2
  exit 1
fi

# Replace the first version = "..." line in Cargo.toml.
sed -i "0,/^version[[:space:]]*=[[:space:]]*\".*\"/s//version = \"${NEW}\"/" Cargo.toml

# Keep Cargo.lock in sync if cargo is available.
if command -v cargo >/dev/null 2>&1; then
  cargo update -p picosched --precise "${NEW}" >/dev/null 2>&1 || true
fi

# Commit and tag.
git add Cargo.toml Cargo.lock 2>/dev/null || git add Cargo.toml
git commit -m "Bump version to ${NEW}" >/dev/null
git tag "${NEW_TAG}"

echo "Bumped version: ${CURRENT} -> ${NEW}"
echo "Committed and tagged ${NEW_TAG}"
