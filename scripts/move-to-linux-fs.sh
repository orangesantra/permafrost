#!/usr/bin/env bash
# Optional: relocate the repo off the Windows drive onto the Linux filesystem.
#
# Why: /mnt/* is a Windows drive exposed through WSL's drvfs. Rust builds there
# are dominated by I/O. A measured full build of this project took 23m23s
# wall-clock for only 3m28s of CPU time: roughly 85% waiting on the filesystem.
# On ext4 the same work is typically several times faster.
#
# This copies the repo (excluding build artifacts) to ~/permafrost and leaves
# the original untouched, so it is safe to try and easy to abandon.
set -euo pipefail

SRC="$(cd "$(dirname "$0")/.." && pwd)"
DEST="${1:-$HOME/permafrost}"

if [[ -e "$DEST" ]]; then
  echo "Refusing to overwrite existing $DEST. Pass a different path." >&2
  exit 1
fi

echo "Copying $SRC -> $DEST (skipping build artifacts)"
mkdir -p "$DEST"
# Copies dotfiles too, so .env and keys/ come across with everything else.
tar -C "$SRC" \
    --exclude=./target --exclude=./node_modules --exclude=./.next \
    --exclude=./app/node_modules --exclude=./app/.next \
    --exclude='./gates/*/rust/target' --exclude='./gates/*/js/node_modules' \
    --exclude='./gates/*/js/pkg' \
    -cf - . | tar -C "$DEST" -xf -

cat <<MSG

Done. The original at $SRC is unchanged.

.env, keys/ and the git history came across with it -- the copy is complete and
ready to build. Verify, then work only from $DEST so the two cannot diverge:

  cd $DEST
  ./scripts/check-pins.sh
  cargo test && anchor build

Two copies of keys/ now exist. Delete the old tree once you are satisfied:
  rm -rf $SRC
MSG
