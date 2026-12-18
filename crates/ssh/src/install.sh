# Install the Zuse command for this user from a verified release, without Python or sudo.
# Run by `zuse_ssh::remote::install` with @@VERSION@@ and @@BASE@@ filled in (both validated).
# Unpacks the release's CLI package into ~/.zuse/remote/<version> and points
# ~/.zuse/remote/current at it. Every failure prints one `zuse-install:` line.
set -eu
version='@@VERSION@@'
base='@@BASE@@'
fail() { echo "zuse-install: $1" >&2; exit 1; }

case "$(uname -s)" in
  Linux) system=linux ;;
  Darwin) system=macos ;;
  *) fail "Zuse runs on Linux and macOS, not $(uname -s)" ;;
esac
case "$(uname -m)" in
  x86_64 | amd64) arch=x86_64 ;;
  aarch64 | arm64) arch=aarch64 ;;
  *) fail "Zuse runs on x86_64 and ARM64 processors, not $(uname -m)" ;;
esac

root="$HOME/.zuse/remote"
target="$root/$version"
if [ -x "$target/bin/zuse" ]; then
  ln -sfn "$version" "$root/current"
  echo "zuse-install: ready $version"
  exit 0
fi

if command -v curl >/dev/null 2>&1; then
  fetch() { curl -fsSL --retry 2 -o "$2" "$1"; }
elif command -v wget >/dev/null 2>&1; then
  fetch() { wget -q -O "$2" "$1"; }
else
  fail "it needs curl or wget to download Zuse"
fi
if command -v sha256sum >/dev/null 2>&1; then
  digest() { sha256sum "$1" | cut -d ' ' -f 1; }
elif command -v shasum >/dev/null 2>&1; then
  digest() { shasum -a 256 "$1" | cut -d ' ' -f 1; }
else
  fail "it needs sha256sum or shasum to verify the download"
fi
command -v tar >/dev/null 2>&1 || fail "it needs tar to unpack Zuse"

name="zuse-cli-$version-$system-$arch"
mkdir -p "$root"
work=$(mktemp -d "$root/.install.XXXXXX")
trap 'rm -rf "$work"' EXIT
fetch "$base/v$version/SHA256SUMS.cli" "$work/sums" \
  || fail "couldn't download Zuse $version; check that it can reach github.com"
expected=$(awk -v file="$name.tar.gz" '{ n = $2; sub(/^\*/, "", n); if (n == file) print $1 }' "$work/sums")
[ -n "$expected" ] || fail "Zuse $version has no download for $system $arch"
fetch "$base/v$version/$name.tar.gz" "$work/package.tar.gz" \
  || fail "couldn't download Zuse $version; check that it can reach github.com"
[ "$(digest "$work/package.tar.gz")" = "$expected" ] || fail "the download didn't match its checksum"
tar -xzf "$work/package.tar.gz" -C "$work"
[ -x "$work/$name/bin/zuse" ] || fail "the package has no zuse command"
rm -rf "$target"
mv "$work/$name" "$target"
ln -sfn "$version" "$root/current"
echo "zuse-install: installed $version"
