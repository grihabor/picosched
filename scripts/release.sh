#!/usr/bin/env bash
#
# Build the picosched binary in release mode and upload it to a GitHub release.
#
# Usage:
#   scripts/release.sh
#
# The release tag is taken from the git tag on the current commit. The script
# fails if the current commit has no tag, or if the tag does not match
# "v<version>" where <version> is read from the workspace Cargo.toml.
# The release is created if it does not already exist.
#
# Requirements: cargo, git, gh (authenticated via `gh auth login`).

set -euo pipefail

BIN_NAME="picosched"
TARGET="${TARGET:-}"

# Resolve repo root (parent of this script's directory).
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
cd "${REPO_ROOT}"

# Read version from the workspace Cargo.toml.
VERSION="$(sed -n 's/^version[[:space:]]*=[[:space:]]*"\(.*\)"/\1/p' Cargo.toml | head -n1)"
if [[ -z "${VERSION}" ]]; then
  echo "error: could not determine version from Cargo.toml" >&2
  exit 1
fi

TAG="v${VERSION}"

# Require a git tag on the current commit.
TAGS_AT_HEAD="$(git tag --points-at HEAD)"
if [[ -z "${TAGS_AT_HEAD}" ]]; then
  echo "error: current commit has no git tag (expected ${TAG})" >&2
  exit 1
fi

# The expected tag (matching Cargo.toml version) must be on the current commit.
if ! grep -qxF "${TAG}" <<<"${TAGS_AT_HEAD}"; then
  echo "error: no git tag '${TAG}' on current commit (matching Cargo.toml version)" >&2
  echo "       tags on HEAD: ${TAGS_AT_HEAD//$'\n'/ }" >&2
  exit 1
fi

# Build.
echo ">> Building ${BIN_NAME} (release)..."
if [[ -n "${TARGET}" ]]; then
  cargo build --release --bin "${BIN_NAME}" --target "${TARGET}"
  BIN_PATH="target/${TARGET}/release/${BIN_NAME}"
  ASSET_NAME="${BIN_NAME}-${TAG}-${TARGET}"
else
  cargo build --release --bin "${BIN_NAME}"
  BIN_PATH="target/release/${BIN_NAME}"
  ARCH="$(uname -m)"
  OS="$(uname -s | tr '[:upper:]' '[:lower:]')"
  ASSET_NAME="${BIN_NAME}-${TAG}-${OS}-${ARCH}"
fi

if [[ ! -f "${BIN_PATH}" ]]; then
  echo "error: built binary not found at ${BIN_PATH}" >&2
  exit 1
fi

# Stage the asset with a descriptive name.
STAGE_DIR="$(mktemp -d)"
trap 'rm -rf "${STAGE_DIR}"' EXIT
ASSET_PATH="${STAGE_DIR}/${ASSET_NAME}"
cp "${BIN_PATH}" "${ASSET_PATH}"

# Create the release if it does not exist yet.
if ! gh release view "${TAG}" >/dev/null 2>&1; then
  echo ">> Creating release ${TAG}..."
  gh release create "${TAG}" \
    --title "${TAG}" \
    --notes "Release ${TAG}"
else
  echo ">> Release ${TAG} already exists."
fi

# Upload (clobber so re-runs overwrite the asset).
echo ">> Uploading ${ASSET_NAME}..."
gh release upload "${TAG}" "${ASSET_PATH}" --clobber

echo ">> Done: ${TAG} <- ${ASSET_NAME}"
