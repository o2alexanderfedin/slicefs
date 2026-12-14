#!/bin/bash
# self-test: none (needs Homebrew; brew-install.yml and release-dist.yml run it)
# The Homebrew install checks of the formula (REL-06, #192). CI runs them.
#   brew-test.sh fixture VERSION DIR
#       DIR (new or empty) gets the three archives of the formula, made by
#       package.sh in the release layout with a stub binary that prints
#       "slicefs <VERSION without v>" for --version, and DIR/SHA256SUMS.
#   brew-test.sh local VERSION DIR
#       make the formula (formula.sh make VERSION DIR/SHA256SUMS
#       --base-url file://DIR) into a new
#       local tap (local/slicefs-test), install it, run brew test, check
#       --version, the man pages, the completions and (macOS) that the
#       binary has no quarantine attribute; print brew audit --strict.
#       On macOS without FUSE-T: the install must fail and print the cask
#       command (negative case); then, only in CI, install the FUSE-T cask.
#       At the end: uninstall and untap.
#   brew-test.sh tap VERSION SOURCE
#       SOURCE github: tap the slicefs repository by its full URL.
#       SOURCE checkout: tap a new one-commit git repository that holds the
#       Formula/slicefs.rb of this checkout. Then install, brew test,
#       --version, uninstall, untap.
# Every brew call uses the fully qualified formula name (tap trust of
# Homebrew 6 and later). The last line is
#   BREW ok mode=<fixture|local|tap> os=<uname -s> arch=<uname -m> version=<VERSION>
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/common.sh"

GH_REPO_URL="https://github.com/o2alexanderfedin/slicefs"
REPO_TAP="o2alexanderfedin/slicefs"
LOCAL_TAP="local/slicefs-test"
FUSE_T_LIB="/usr/local/lib/libfuse-t.dylib"
FUSE_T_CASK="macos-fuse-t/cask/fuse-t"
VERSION_RE='^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$'
PLATFORMS="macos-universal linux-x86_64-gnu linux-aarch64-gnu"

check_version() {
  printf '%s\n' "$1" | grep -Eq "$VERSION_RE" || die "bad version (want vX.Y.Z or vX.Y.Z-pre): '$1'"
}

ok_line() { echo "BREW ok mode=$1 os=$(uname -s) arch=$(uname -m) version=$2"; }

# Homebrew on PATH (ubuntu runners have it in /home/linuxbrew but maybe not
# on PATH), and no auto update or analytics during the checks.
brew_env() {
  if ! command -v brew >/dev/null 2>&1; then
    if [ -x /home/linuxbrew/.linuxbrew/bin/brew ]; then
      eval "$(/home/linuxbrew/.linuxbrew/bin/brew shellenv)"
    else
      die "no Homebrew on this machine"
    fi
  fi
  export HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_ANALYTICS=1 HOMEBREW_NO_ENV_HINTS=1
  echo "brew: $(brew --version | head -n 1)"
  # tap-new, test and audit turn on the developer mode of Homebrew; the
  # cleanup turns it off again when it was off before.
  if brew developer 2>/dev/null | grep -q disabled; then DEV_OFF=1; fi
}

DEV_OFF=""
restore_developer() {
  if [ -n "$DEV_OFF" ]; then brew developer off >/dev/null 2>&1 || true; fi
}

tap_exists() { brew tap | grep -Fxq "$1"; }

# On macOS the binary needs FUSE-T. Install the cask only in CI: on a
# developer machine, ask for it.
need_fuse_t() {
  [ "$(uname -s)" = Darwin ] || return 0
  [ -e "$FUSE_T_LIB" ] && return 0
  [ "${CI:-}" = true ] || die "FUSE-T is not installed: brew install --cask $FUSE_T_CASK"
  echo "== install FUSE-T (CI only)"
  brew install --cask "$FUSE_T_CASK"
  [ -e "$FUSE_T_LIB" ] || die "the FUSE-T cask gave no $FUSE_T_LIB"
}

# install_and_check FORMULA PV: install, brew test, --version.
install_and_check() {
  local f="$1" pv="$2" out prefix
  echo "== brew install $f"
  brew install "$f"
  echo "== brew test $f"
  brew test "$f"
  prefix=$(brew --prefix)
  out=$("$prefix/bin/slicefs" --version)
  echo "slicefs --version: $out"
  [ "$out" = "slicefs $pv" ] || die "slicefs --version printed '$out', want 'slicefs $pv'"
}

do_fixture() {
  local v="$1" dir="$2" stub p f
  check_version "$v"
  if [ -e "$dir" ] && [ -n "$(ls -A "$dir")" ]; then die "not empty: $dir"; fi
  mkdir -p "$dir"
  dir="$(cd "$dir" && pwd)"
  stub=$(new_tmpdir)
  trap "rm -rf '$stub'" EXIT
  cat > "$stub/slicefs" <<EOF
#!/bin/sh
# A stub slicefs binary of brew-test.sh fixture.
case "\${1:-}" in
  --version) echo "slicefs ${v#v}" ;;
  *) echo "slicefs stub: \$*" ;;
esac
EOF
  chmod 755 "$stub/slicefs"
  for p in $PLATFORMS; do
    "$BASH" "$HERE/package.sh" "$v" "$p" "$stub/slicefs" "$HERE/testdata/package/assets" "$dir" >/dev/null
  done
  (cd "$dir" && for f in $(ls ./*.tar.gz | sed 's|^\./||' | LC_ALL=C sort); do echo "$(sha256_of "$f")  $f"; done) > "$stub/SHA256SUMS"
  cp "$stub/SHA256SUMS" "$dir/SHA256SUMS"
  cat "$dir/SHA256SUMS"
  ok_line fixture "$v"
}

LOCAL_CLEAN=""
local_cleanup() {
  if [ -n "$LOCAL_CLEAN" ]; then
    brew uninstall --force "$LOCAL_TAP/slicefs" >/dev/null 2>&1 || true
    brew untap "$LOCAL_TAP" >/dev/null 2>&1 || true
    rm -rf "$LOCAL_CLEAN"
  fi
  restore_developer
}

do_local() {
  local v="$1" dir="$2" f="$LOCAL_TAP/slicefs" tmp tapdir rc out prefix p
  check_version "$v"
  [ -f "$dir/SHA256SUMS" ] || die "no $dir/SHA256SUMS (run brew-test.sh fixture first)"
  dir="$(cd "$dir" && pwd)"
  brew_env
  tap_exists "$LOCAL_TAP" && die "the tap $LOCAL_TAP exists already; untap it first"
  tmp=$(new_tmpdir)
  LOCAL_CLEAN="$tmp"
  trap local_cleanup EXIT
  "$BASH" "$HERE/formula.sh" make "$v" "$dir/SHA256SUMS" --base-url "file://$dir" > "$tmp/slicefs.rb"
  echo "== brew tap-new --no-git $LOCAL_TAP"
  brew tap-new --no-git "$LOCAL_TAP"
  tapdir=$(brew --repository "$LOCAL_TAP")
  mkdir -p "$tapdir/Formula"
  cp "$tmp/slicefs.rb" "$tapdir/Formula/slicefs.rb"

  if [ "$(uname -s)" = Darwin ] && [ ! -e "$FUSE_T_LIB" ]; then
    echo "== negative case: brew install $f with no FUSE-T"
    # No GITHUB_ACTIONS: Homebrew would add an error annotation for this expected failure.
    if out=$(env -u GITHUB_ACTIONS brew install "$f" 2>&1 </dev/null); then rc=0; else rc=$?; fi
    printf '%s\n' "$out" | sed 's/^/negative | /'
    echo "negative exit: $rc"
    [ "$rc" != 0 ] || die "brew install worked with no FUSE-T; the Requirement does not hold"
    printf '%s\n' "$out" | grep -Fq "brew install --cask $FUSE_T_CASK" \
      || die "the failed install did not print 'brew install --cask $FUSE_T_CASK'"
    echo "negative case ok: the install failed and printed the cask command"
  fi
  need_fuse_t

  install_and_check "$f" "${v#v}"
  echo "== brew list --verbose $f"
  brew list --verbose "$f"
  prefix=$(brew --prefix)
  for p in share/man/man1/slicefs.1 etc/bash_completion.d/slicefs \
           share/zsh/site-functions/_slicefs share/fish/vendor_completions.d/slicefs.fish; do
    [ -e "$prefix/$p" ] || die "missing after install: $prefix/$p"
    echo "installed: $p"
  done
  ls "$prefix/share/man/man1/"slicefs-*.1 >/dev/null 2>&1 || die "no slicefs-*.1 page in $prefix/share/man/man1"
  if [ "$(uname -s)" = Darwin ]; then
    if xattr -p com.apple.quarantine "$prefix/bin/slicefs" >/dev/null 2>&1; then
      die "the installed binary has a com.apple.quarantine attribute"
    fi
    echo "no quarantine attribute on the installed binary"
  fi

  # brew audit --strict: printed for the record, not a gate. It was clean on
  # Homebrew 7.0.17 to 7.0.20 (plan 51-02). A new audit rule of a later
  # Homebrew must not stop the release run that calls this mode.
  echo "== brew audit --strict $f (report only)"
  if brew audit --strict "$f" 2>&1; then echo "audit exit: 0"; else echo "audit exit: $?"; fi

  echo "== brew uninstall $f"
  brew uninstall "$f"
  brew untap "$LOCAL_TAP"
  LOCAL_CLEAN=""
  rm -rf "$tmp"
  ok_line local "$v"
}

TAP_CLEAN=""
tap_cleanup() {
  if [ -n "$TAP_CLEAN" ]; then
    brew uninstall --force "$REPO_TAP/slicefs" >/dev/null 2>&1 || true
    brew untap "$REPO_TAP" >/dev/null 2>&1 || true
    rm -rf "$TAP_CLEAN"
  fi
  restore_developer
}

do_tap() {
  local v="$1" source="$2" f="$REPO_TAP/slicefs" tmp url
  check_version "$v"
  case "$source" in
    github|checkout) ;;
    *) die "bad source (want github or checkout): '$source'" ;;
  esac
  brew_env
  tap_exists "$REPO_TAP" && die "the tap $REPO_TAP exists already; untap it first"
  tmp=$(new_tmpdir)
  TAP_CLEAN="$tmp"
  trap tap_cleanup EXIT
  if [ "$source" = github ]; then
    url="$GH_REPO_URL"
  else
    [ -f "$REPO_ROOT/Formula/slicefs.rb" ] || die "no Formula/slicefs.rb in this checkout"
    mkdir -p "$tmp/tap/Formula"
    cp "$REPO_ROOT/Formula/slicefs.rb" "$tmp/tap/Formula/slicefs.rb"
    git -C "$tmp/tap" init -q
    git -C "$tmp/tap" add Formula/slicefs.rb
    git -C "$tmp/tap" -c user.name=brew-test -c user.email= commit -q -m "Formula of the checkout"
    url="file://$tmp/tap"
  fi
  echo "== brew tap $REPO_TAP $url"
  brew tap "$REPO_TAP" "$url"
  need_fuse_t
  install_and_check "$f" "${v#v}"
  echo "== brew uninstall $f"
  brew uninstall "$f"
  brew untap "$REPO_TAP"
  TAP_CLEAN=""
  rm -rf "$tmp"
  ok_line tap "$v"
}

case "${1:-}" in
  fixture) [ $# = 3 ] || die "usage: brew-test.sh fixture VERSION DIR"; do_fixture "$2" "$3" ;;
  local) [ $# = 3 ] || die "usage: brew-test.sh local VERSION DIR"; do_local "$2" "$3" ;;
  tap) [ $# = 3 ] || die "usage: brew-test.sh tap VERSION SOURCE"; do_tap "$2" "$3" ;;
  *) die "usage: brew-test.sh fixture VERSION DIR | local VERSION DIR | tap VERSION SOURCE" ;;
esac
