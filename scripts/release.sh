#!/usr/bin/env bash
# Release Glint X.Y.Z: GitHub release + Homebrew tap + Apple-silicon bottle.
#   scripts/release.sh 0.1.1
# Installed copies pick it up on their own (`[update] auto`), or with `glint update`.
set -euo pipefail
cd "$(dirname "$0")/.."

V=${1:-}
die() { echo "release: $*" >&2; exit 1; }
[[ $V =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "usage: scripts/release.sh X.Y.Z"
git diff --quiet && git diff --cached --quiet || die "commit or stash your changes first"
git rev-parse -q --verify "refs/tags/v$V" >/dev/null && die "tag v$V already exists"
command -v gh >/dev/null || die "needs the GitHub CLI (gh)"
# Before anything is published: without the same certificate, every user would lose the permissions.
SIGN_ID="Glint Code Signing"
security find-identity -p codesigning | grep -qF "\"$SIGN_ID\"" || die "no certificate \"$SIGN_ID\" in the keychain"
export HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_ENV_HINTS=1
REPO=matthewgson/glint TAP_REPO=matthewgson/homebrew-tap FORMULA=matthewgson/tap/glint

echo "==> 1/4 Version $V: test, commit, tag, GitHub release"
perl -0pi -e "s/^version = \"[^\"]*\"/version = \"$V\"/m" Cargo.toml   # first one: [workspace.package]
grep -q "^version = \"$V\"" Cargo.toml || die "could not set the version in Cargo.toml"
cargo test --workspace -q
cargo build --release -q
git commit -qam "Release v$V"
git tag -a "v$V" -m "Glint $V"
git push -q origin HEAD "v$V"
gh release create "v$V" -R "$REPO" --title "Glint $V" --generate-notes >/dev/null

echo "==> 2/4 Homebrew tap: point the formula at v$V"
brew tap "${FORMULA%/*}" >/dev/null 2>&1 || true
TAP=$(brew --repository "${FORMULA%/*}")
git -C "$TAP" pull -q --ff-only
URL="https://github.com/$REPO/archive/refs/tags/v$V.tar.gz"
SHA=$(curl -fsSL "$URL" | shasum -a 256 | cut -d' ' -f1)
python3 - "$TAP/Formula/glint.rb" "$URL" "$SHA" <<'PY'
import re, sys
path, url, sha = sys.argv[1:]
s = open(path).read()
s = re.sub(r'^  url ".*"$', f'  url "{url}"', s, count=1, flags=re.M)
s = re.sub(r'^  sha256 ".*"$', f'  sha256 "{sha}"', s, count=1, flags=re.M)
s = re.sub(r'\n  bottle do\n.*?\n  end\n', '\n', s, flags=re.S)   # old bottle is for the old version
open(path, 'w').write(s)
PY

echo "==> 3/4 Bottle (builds from source once; build tools are removed afterwards)"
BEFORE=$(brew list --formula -1 | sort)
brew uninstall -q glint 2>/dev/null || true
brew install -q --build-bottle "$FORMULA"
WORK=$(mktemp -d); pushd "$WORK" >/dev/null
brew bottle -q --json --root-url="https://github.com/$TAP_REPO/releases/download/glint-$V" "$FORMULA" >/dev/null
JSON=$(ls ./*.bottle.json)
# Homebrew names the bottle after the macOS that built it, and any older one would then build from source, without
# our signature. The app itself runs on older ones.
python3 - "$JSON" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
for f in d.values():
    (built, tag), = f["bottle"]["tags"].items()
    tag["filename"] = tag["filename"].replace(built, "arm64_tahoe")
    f["bottle"]["tags"] = {"arm64_tahoe": tag}
json.dump(d, open(sys.argv[1], "w"), indent=2)
PY
read -r LOCAL REMOTE < <(python3 -c "import json,sys; t=list(json.load(open(sys.argv[1])).values())[0]['bottle']['tags']; t=list(t.values())[0]; print(t['local_filename'], t['filename'])" "$JSON")
# Homebrew builds with a scratch HOME (no keychain): sign the app in the
# bottle here, so Accessibility permission carries over between versions.
if security find-identity -p codesigning 2>/dev/null | grep -q "\"$SIGN_ID\""; then
  T=$(mktemp -d)
  tar -xzf "$LOCAL" -C "$T"
  codesign --force --identifier app.glint.Glint --sign "$SIGN_ID" "$T"/glint/*/Glint.app
  codesign --verify "$T"/glint/*/Glint.app
  (cd "$T" && tar -czf - glint) > "$LOCAL"
  rm -rf "$T"
  python3 - "$JSON" "$(shasum -a 256 "$LOCAL" | cut -d' ' -f1)" <<'PY'
import json, sys
path, sha = sys.argv[1:]
d = json.load(open(path))
for f in d.values():
    for t in f["bottle"]["tags"].values():
        t["sha256"] = sha
json.dump(d, open(path, "w"), indent=2)
PY
  echo "    signed with \"$SIGN_ID\""
fi
mv "$LOCAL" "$REMOTE"
gh release create "glint-$V" -R "$TAP_REPO" --title "glint $V bottles" \
  --notes "Prebuilt Homebrew bottle for glint $V (Apple silicon)." "$REMOTE" >/dev/null
mv "$REMOTE" "$LOCAL"
brew bottle -q --merge --write --no-commit "$JSON" >/dev/null
popd >/dev/null; rm -rf "$WORK"
git -C "$TAP" commit -qam "glint $V"
git -C "$TAP" push -q
# Remove build-only dependencies this step installed (rust, llvm, …), but nothing
# that was there before needs by now: the build may have upgraded that.
NEW=$(comm -13 <(echo "$BEFORE") <(brew list --formula -1 | sort) | grep -vx glint || true)
NEEDED=$(brew deps --union $BEFORE | sort) || NEEDED=$NEW
NEW=$(comm -23 <(echo "$NEW") <(echo "$NEEDED"))
[ -n "$NEW" ] && brew uninstall -q --ignore-dependencies $NEW

echo "==> 4/4 Verify: reinstall from the bottle, restart Glint"
# (Not `brew reinstall`: it keeps the --build-bottle option and compiles again.)
brew uninstall -q "$FORMULA"
brew install -q "$FORMULA"
grep -q '"poured_from_bottle": *true' "$(brew --prefix "$FORMULA")/INSTALL_RECEIPT.json" || die "glint was not poured from the bottle"
[ "$(glint --version)" = "glint $V" ] || die "installed glint is not $V"
glint restart   # /Applications/Glint.app links to Homebrew's; a test build there gives way to it
echo "Released Glint $V: https://github.com/$REPO/releases/tag/v$V"
