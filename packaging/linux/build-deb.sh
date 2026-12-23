#!/usr/bin/env bash
# Build atp-<version>-<arch>.deb from a built binary.
#   packaging/linux/build-deb.sh <version> <path/to/atp> <out-dir>
# Installs /usr/bin/atp and /usr/share/doc/atp/README.md. Needs dpkg-deb (Debian/Ubuntu).
set -euo pipefail
version=$1 bin=$2 out=$3
case "$(uname -m)" in
x86_64 | amd64) arch=amd64 ;;
aarch64 | arm64) arch=arm64 ;;
*) echo "unsupported arch $(uname -m)" >&2; exit 1 ;;
esac
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
install -Dm0755 "$bin" "$root/usr/bin/atp"
install -Dm0644 "$(dirname "$0")/../../README.md" "$root/usr/share/doc/atp/README.md"
mkdir -p "$root/DEBIAN"
cat >"$root/DEBIAN/control" <<EOF
Package: atp
Version: $version
Section: devel
Priority: optional
Architecture: $arch
Maintainer: weavejam <noreply@weavejam.com>
Homepage: https://github.com/weavejam/atp
Depends: libc6
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Description: Claude Code and Codex on GitHub Copilot
 A local proxy that lets Claude Code, the Codex CLI and the ChatGPT/Codex
 desktop app run on GitHub Copilot models, with several Copilot accounts.
EOF
mkdir -p "$out"
f="$out/atp-${version}-${arch}.deb"
dpkg-deb --root-owner-group --build "$root" "$f" >/dev/null
echo "$f"
