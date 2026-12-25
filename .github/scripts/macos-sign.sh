#!/usr/bin/env bash
# macos-sign.sh <binary>
# release.yml's build-macos job: signs the (universal) atp binary with the company's Developer ID
# Application certificate (Suzhou Zhishi Miaoyan Software Technology Co., Ltd, team QTKH7M6UMC):
# hardened runtime, secure timestamp, identifier com.weavejam.atp; then notarizes it (inside a
# zip: a bare binary cannot be stapled, Gatekeeper checks the ticket online).
#
# Env (optional; whatever is missing is skipped with a warning and the binary ships unsigned):
#   APPLE_DEVELOPER_ID_APP_P12, APPLE_DEVELOPER_ID_APP_P12_PASSWORD   base64 .p12, its password
#   APPLE_NOTARY_API_KEY_P8, APPLE_NOTARY_KEY_ID, APPLE_NOTARY_ISSUER_ID   App Store Connect API key
#   APPLE_TEAM_ID   the certificate must belong to this team (checked)
# Writes "signed=…" and "notarized=…" to $GITHUB_OUTPUT. Never run with -x (secrets).
# Adapted from longarm's .github/scripts/macos-sign.sh. Runs with macOS's bash 3.2.
set -euo pipefail
umask 077

die() { echo "::error::macos-sign: $*" >&2; exit 1; }
warn() { echo "::warning title=macOS signing::$*"; }

[[ $# -eq 1 && -f $1 ]] || die "usage: macos-sign.sh <binary>"
bin=$1
repo=$(cd "$(dirname "$0")/../.." && pwd)
command -v codesign >/dev/null || die "needs macOS (codesign, notarytool)"

app=0 notary=0
[[ -n ${APPLE_DEVELOPER_ID_APP_P12:-} ]] && app=1
n=0
for x in "${APPLE_NOTARY_API_KEY_P8:-}" "${APPLE_NOTARY_KEY_ID:-}" "${APPLE_NOTARY_ISSUER_ID:-}"; do
	[[ -n $x ]] && n=$((n + 1))
done
case $n in
0) ;;
3) notary=1 ;;
*) die "APPLE_NOTARY_API_KEY_P8, APPLE_NOTARY_KEY_ID and APPLE_NOTARY_ISSUER_ID go together" ;;
esac
team=${APPLE_TEAM_ID:-}
out() { echo "$1" >>"${GITHUB_OUTPUT:-/dev/null}"; }

[[ $app == 1 && $notary == 1 && -n $team ]] || die "missing application signing or notarization configuration"

sec=$(mktemp -d "${RUNNER_TEMP:-/tmp}/macos-sign.XXXXXX")
kc=$sec/atp-sign.keychain-db
orig_list=()
while IFS= read -r k; do
	k=${k#"${k%%[![:space:]]*}"}
	k=${k#\"}
	k=${k%\"}
	[[ -n $k ]] && orig_list+=("$k")
done < <(security list-keychains -d user)
cleanup() {
	set +e
	if [[ ${#orig_list[@]} -gt 0 ]]; then security list-keychains -d user -s "${orig_list[@]}"; fi
	security delete-keychain "$kc" 2>/dev/null
	rm -rf "$sec"
}
trap cleanup EXIT

# ---- identity in a temporary keychain (never the login keychain: a locked one hangs codesign)
kcpw=$(openssl rand -hex 24)
security create-keychain -p "$kcpw" "$kc"
security set-keychain-settings -lut 7200 "$kc"
security unlock-keychain -p "$kcpw" "$kc"
printf '%s' "$APPLE_DEVELOPER_ID_APP_P12" | tr -d ' \t\r\n' | openssl base64 -d -A >"$sec/app.p12" || die "the .p12 secret is not base64"
[[ -s $sec/app.p12 ]] || die "the .p12 secret is empty"
security import "$sec/app.p12" -k "$kc" -f pkcs12 -P "${APPLE_DEVELOPER_ID_APP_P12_PASSWORD:-}" -T /usr/bin/codesign >/dev/null ||
	die "security import failed (wrong password, or no private key in the .p12; re-export with -legacy)"
rm -f "$sec/app.p12"
: "${APPLE_DEVELOPER_ID_INSTALLER_P12:?missing Developer ID Installer certificate}"
: "${APPLE_DEVELOPER_ID_INSTALLER_P12_PASSWORD:?missing Installer password}"
printf '%s' "$APPLE_DEVELOPER_ID_INSTALLER_P12" | tr -d ' \t\r\n' | openssl base64 -d -A >"$sec/installer.p12"
security import "$sec/installer.p12" -k "$kc" -f pkcs12 -P "$APPLE_DEVELOPER_ID_INSTALLER_P12_PASSWORD" -T /usr/bin/pkgbuild -T /usr/bin/productsign >/dev/null
rm -f "$sec/installer.p12"
security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$kcpw" "$kc" >/dev/null
# Apple's Developer ID intermediates (pinned): a .p12 usually holds only the leaf.
for c in "DeveloperIDG2CA.cer:f16cd3c54c7f83cea4bf1a3e6a0819c8aaa8e4a1528fd144715f350643d2df3a" \
	"DeveloperIDCA.cer:7afc9d01a62f03a2de9637936d4afe68090d2de18d03f29c88cfb0b1ba63587f"; do
	f=$repo/.github/apple-certs/${c%%:*}
	[[ $(shasum -a 256 "$f" | cut -d' ' -f1) == "${c#*:}" ]] || die "$f: sha256 mismatch"
	security import "$f" -k "$kc" >/dev/null 2>&1 || true
done
security list-keychains -d user -s "$kc" ${orig_list[@]+"${orig_list[@]}"}
ids=$(security find-identity -v -p codesigning "$kc" | grep -E '^ *[0-9]+\) [0-9A-F]{40} "Developer ID Application' || true)
[[ $(printf '%s\n' "$ids" | grep -c .) -eq 1 ]] || die "the .p12 must hold exactly one Developer ID Application identity"
hash=$(sed -nE 's/^ *[0-9]+\) ([0-9A-F]{40}) .*/\1/p' <<<"$ids")
name=$(sed -nE 's/^ *[0-9]+\) [0-9A-F]{40} "(.*)".*/\1/p' <<<"$ids")
echo "identity: $name"
if [[ -n $team && $name != *"($team)" ]]; then die "\"$name\" is not a certificate of team $team"; fi

# ---- sign
codesign --force --options runtime --timestamp --identifier com.weavejam.atp --sign "$hash" --keychain "$kc" "$bin"
codesign --verify --strict --verbose=2 "$bin"
info=$(codesign -dv --verbose=2 "$bin" 2>&1)
grep -q '^CodeDirectory .*flags=.*(runtime)' <<<"$info" || die "no hardened runtime"
grep -q '^Timestamp=' <<<"$info" || die "no secure timestamp"
if [[ -n $team ]]; then grep -q "^TeamIdentifier=$team\$" <<<"$info" || die "TeamIdentifier is not $team"; fi
out signed=true

# ---- notarize (bounded: Apple's queue has hung for hours before)
if [[ $notary == 0 ]]; then
	warn "APPLE_NOTARY_* are not set: signed but not notarized"
	out notarized=false
	exit 0
fi
printf '%s\n' "$APPLE_NOTARY_API_KEY_P8" >"$sec/AuthKey.p8"
auth=(--key "$sec/AuthKey.p8" --key-id "$APPLE_NOTARY_KEY_ID" --issuer "$APPLE_NOTARY_ISSUER_ID")
mkdir "$sec/n"
cp "$bin" "$sec/n/atp"
ditto -c -k --keepParent "$sec/n" "$sec/atp-notarize.zip"
if ! xcrun notarytool submit "$sec/atp-notarize.zip" "${auth[@]}" --wait --timeout 30m --output-format json >"$sec/result.json" 2>"$sec/result.err"; then
	echo "::error::notarytool submit failed: $(tr '\n' ' ' <"$sec/result.err")"
fi
id=$(plutil -extract id raw -o - "$sec/result.json" 2>/dev/null || true)
status=$(plutil -extract status raw -o - "$sec/result.json" 2>/dev/null || true)
echo "notarization: ${status:-no result} (submission ${id:-none})"
case $status in
Accepted) out notarized=true ;;
"In Progress" | "")
	die "notarization did not finish in time (submission ${id:-none})"
	;;
*)
	[[ -z $id ]] || xcrun notarytool log "$id" "${auth[@]}" || true
	die "notarization was rejected ($status)"
	;;
esac

# Installer signatures and notarization are separate from the executable's.
: "${team:?missing APPLE_TEAM_ID}"
version=${GITHUB_REF_NAME#v}
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die 'expected stable release tag'
installer=$(security find-identity -v -p basic "$kc" | grep '"Developer ID Installer:' | grep -F "($team)" | awk '{print $2}')
[[ $installer =~ ^[0-9A-F]{40}$ ]] || die 'expected one matching installer identity'
pkg="out/atp-$version-universal-apple-darwin.pkg"
mkdir -p "$sec/root/usr/local/bin" out
install -m 755 "$bin" "$sec/root/usr/local/bin/atp"
pkgbuild --root "$sec/root" --install-location / --identifier com.weavejam.atp.pkg \
  --version "$version" --ownership recommended --sign "$installer" --keychain "$kc" --timestamp "$pkg"
pkgutil --check-signature "$pkg" | grep -F "($team)" || die 'unexpected installer signature'
xcrun notarytool submit "$pkg" "${auth[@]}" --wait --timeout 30m --output-format json >"$sec/pkg.json"
[[ $(plutil -extract status raw -o - "$sec/pkg.json") == Accepted ]] || die 'installer notarization failed'
xcrun stapler staple "$pkg"
xcrun stapler validate "$pkg"
spctl --assess --type install --verbose=2 "$pkg"
