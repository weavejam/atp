#!/bin/sh
# atp installer for macOS and Linux.
#   gh api -H "Accept: application/vnd.github.raw" repos/weavejam/atp/contents/install.sh | sh
# Env: ATP_VERSION (default: latest release), ATP_BIN_DIR (default: ~/.local/bin)
set -eu

REPO=weavejam/atp
VERSION=${ATP_VERSION:-latest}
BIN_DIR=${ATP_BIN_DIR:-$HOME/.local/bin}

die() { echo "atp install: $*" >&2; exit 1; }

case "$(uname -s)" in
Darwin) asset="universal-apple-darwin.zip" ;;
Linux)
	case "$(uname -m)" in
	x86_64 | amd64) asset="x86_64-unknown-linux-gnu.tar.gz" ;;
	*) die "no Linux build for $(uname -m) yet (x86_64 only); build from source: cargo build --release --manifest-path rust/Cargo.toml" ;;
	esac
	;;
*) die "unsupported OS $(uname -s); on Windows use install.ps1" ;;
esac

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT INT TERM

if command -v gh >/dev/null 2>&1 && gh auth status >/dev/null 2>&1; then
	# Works for private repositories too.
	if [ "$VERSION" = latest ]; then
		gh release download --repo "$REPO" --pattern "atp-*-$asset" --dir "$tmp"
	else
		gh release download "v$VERSION" --repo "$REPO" --pattern "atp-*-$asset" --dir "$tmp"
	fi
else
	# Public repositories only.
	api="https://api.github.com/repos/$REPO/releases/latest"
	[ "$VERSION" = latest ] || api="https://api.github.com/repos/$REPO/releases/tags/v$VERSION"
	url=$(curl -fsSL "$api" | grep -o "\"browser_download_url\": *\"[^\"]*-$asset\"" | sed 's/.*"\(https[^"]*\)"/\1/' | head -1) ||
		die "cannot reach GitHub (sign in with: gh auth login)"
	[ -n "$url" ] || die "no $asset in $REPO's release $VERSION (private repository? sign in with: gh auth login)"
	curl -fsSL -o "$tmp/$(basename "$url")" "$url"
fi

file=$(ls "$tmp"/atp-*-"$asset" 2>/dev/null | head -1)
[ -n "$file" ] || die "download failed"
mkdir -p "$tmp/x"
case "$file" in
*.zip) unzip -q "$file" -d "$tmp/x" ;;
*) tar -xzf "$file" -C "$tmp/x" ;;
esac
[ -f "$tmp/x/atp" ] || die "the archive has no atp binary"

mkdir -p "$BIN_DIR"
install -m 0755 "$tmp/x/atp" "$BIN_DIR/atp"
echo "installed $("$BIN_DIR/atp" --version) to $BIN_DIR/atp"
case ":$PATH:" in
*":$BIN_DIR:"*) ;;
*) echo "add $BIN_DIR to your PATH, e.g.: echo 'export PATH=\"$BIN_DIR:\$PATH\"' >> ~/.$(basename "${SHELL:-sh}")rc" ;;
esac
echo "next: atp claude   |   atp codex   |   atp setup codex   (atp account discover shows the logins it will use)"
