#!/usr/bin/env bash
# Build, verify, sign and atomically install spo for the current user.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
INSTALL_DIR="${SPO_INSTALL_DIR:-$HOME/.local/bin}"
RELEASE_BIN="$REPO_ROOT/target/release/spo"
INSTALL_BIN="$INSTALL_DIR/spo"

cd "$REPO_ROOT"

# The commit that `spo version` prints is read from SPO_BUILD_COMMIT
# at compile time. A value already supplied is kept; an empty one counts as
# unset. Otherwise it is the checkout's HEAD, with `-dirty` when the working
# tree differs from it. Nothing is recorded when git is missing, fails, or
# finds REPO_ROOT below the top of a checkout: a source archive unpacked
# inside another repository must not report that repository's commit. The
# function runs in a subshell, where git's repository variables (GIT_DIR and
# the like) are cleared, so that git finds the checkout from REPO_ROOT alone.
checkout_commit() (
  command -v git >/dev/null 2>&1 || return 0
  for name in $(git rev-parse --local-env-vars 2>/dev/null); do
    unset "$name"
  done
  prefix=$(git -C "$REPO_ROOT" rev-parse --show-prefix 2>/dev/null) || return 0
  [ -z "$prefix" ] || return 0
  head=$(git -C "$REPO_ROOT" rev-parse --verify --quiet 'HEAD^{commit}' 2>/dev/null) || return 0
  changes=$(git -C "$REPO_ROOT" status --porcelain 2>/dev/null) || return 0
  if [ -n "$changes" ]; then
    head="$head-dirty"
  fi
  printf '%s\n' "$head"
)

if [ -z "${SPO_BUILD_COMMIT:-}" ]; then
  SPO_BUILD_COMMIT=$(checkout_commit)
fi
if [ -n "$SPO_BUILD_COMMIT" ]; then
  export SPO_BUILD_COMMIT
  echo "==> Build commit: $SPO_BUILD_COMMIT"
else
  unset SPO_BUILD_COMMIT
  echo "==> Build commit: not recorded"
fi

echo "==> Running tests"
cargo test --all-targets --locked

echo "==> Building release binary"
# Without the old one, a build that goes elsewhere cannot install it.
rm -f "$RELEASE_BIN"
cargo build --release --locked
[ -f "$RELEASE_BIN" ] || {
  echo "cargo built to another directory; unset CARGO_TARGET_DIR and CARGO_BUILD_TARGET" >&2
  exit 1
}

if [ "$(uname -s)" = "Darwin" ]; then
  echo "==> Signing release binary"
  "$REPO_ROOT/contrib/resign.sh" "$RELEASE_BIN"
fi

echo "==> Smoke-testing release binary"
"$RELEASE_BIN" version >/dev/null
"$RELEASE_BIN" --help >/dev/null

mkdir -p "$INSTALL_DIR"
STAGED_BIN=$(mktemp "$INSTALL_DIR/.spo.install.XXXXXX")
cleanup() {
  rm -f "$STAGED_BIN"
}
trap cleanup EXIT

install -m 0755 "$RELEASE_BIN" "$STAGED_BIN"
if [ "$(uname -s)" = "Darwin" ]; then
  codesign --verify --strict "$STAGED_BIN"
fi
mv -f "$STAGED_BIN" "$INSTALL_BIN"
trap - EXIT

if [ "$(uname -s)" = "Darwin" ]; then
  codesign --verify --strict "$INSTALL_BIN"
fi
"$INSTALL_BIN" version >/dev/null

echo "installed: $INSTALL_BIN"
case ":$PATH:" in
  *":$INSTALL_DIR:"*) ;;
  *) echo "warning: $INSTALL_DIR is not on PATH" >&2 ;;
esac
