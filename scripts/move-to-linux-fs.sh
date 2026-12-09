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

echo "Copying $SRC -> $DEST (skipping target/, node_modules/, .next/)"
mkdir -p "$DEST"
tar -C "$SRC" \
    --exclude=./target --exclude=./node_modules --exclude=./.next \
    --exclude=./app/node_modules --exclude=./app/.next \
    -cf - . | tar -C "$DEST" -xf -

cat <<MSG

Done. The original at $SRC is unchanged.

Next:
  cd $DEST
  ./scripts/check-pins.sh
  anchor build

Keys and .env are not in git; copy them across yourself if you created any:
  cp -r $SRC/keys $DEST/ 2>/dev/null || true
  cp $SRC/.env $DEST/ 2>/dev/null || true

Once you are happy, build only from $DEST so the two copies cannot diverge.
MSG
