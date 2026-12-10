#!/usr/bin/env bash
# Put build artifacts on the Linux filesystem while the source stays where it is.
#
# Why: a full build from /mnt/* measured 23m23s wall-clock for 3m28s of CPU --
# about 85% of it waiting on WSL's drvfs layer. Almost all of that I/O is build
# artifacts, not source. Redirecting CARGO_TARGET_DIR to ext4 keeps a single
# source of truth (no second clone to drift from) and moves the expensive part.
#
# Usage, in each shell you build from:
#     source scripts/fast-target.sh
#     anchor build
#
# To make it permanent, add the export to ~/.bashrc.
#
# Note: this invalidates the existing ./target cache once, so the first build
# after switching is a full one -- but it runs on ext4, so it should be several
# times faster than the /mnt build it replaces.

_repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
_slug="$(basename "$_repo")"
export CARGO_TARGET_DIR="$HOME/.cargo-target/$_slug"
mkdir -p "$CARGO_TARGET_DIR"

echo "CARGO_TARGET_DIR=$CARGO_TARGET_DIR"
echo "source stays at  $_repo"
echo
echo "Verify anchor agrees about where artifacts land:"
echo "  anchor build && ls \$CARGO_TARGET_DIR/deploy/"
echo
echo "If anchor instead writes to $_repo/target/deploy, unset CARGO_TARGET_DIR"
echo "and use scripts/move-to-linux-fs.sh instead."
