#!/bin/sh
# Run in a disposable terminal on Linux with util-linux script, zip and unzip.
# Fake release, no account, network, API requests or changes to the real PATH.
set -eu
root=$(CDPATH='' cd "$(dirname "$0")/.." && pwd)
d=$(mktemp -d)
trap 'rm -rf "$d"' EXIT
export HOME="$d" PATH="$d:$PATH" ATP_BIN_DIR="$d/path with space" ATP_VERSION=0.5.0
unset CI
cd "$d"
cat >curl <<'MOCK'
#!/bin/sh
for arg do
    if [ "${prev:-}" = -o ]; then out=$arg; fi
    prev=$arg
done
cp "$HOME/${arg##*/}" "$out"
MOCK
cat >uname <<'MOCK'
#!/bin/sh
case $1 in -s) echo "$SYSTEM";; -m) echo x86_64;; esac
MOCK
cat >atp <<'MOCK'
#!/bin/sh
echo "$*" >> "$HOME/commands"
case $1 in
  --version) echo 'atp 0.5.0';;
  whoami) [ -f "$HOME/signed" ] || exit 1; echo '{"server":"https://atp.weavejam.com","models":[]}';;
  login) [ -t 0 ] || exit 1; touch "$HOME/signed";;
  activate) [ -t 0 ] || exit 1; touch "$HOME/active";;
  models) if [ -f "$HOME/active" ]; then echo demo; fi;;
  use) [ "$2" = cloud ] && touch "$HOME/cloud";;
  *) exit 1;;
esac
MOCK
chmod +x atp curl uname
zip -q atp-0.5.0-universal-apple-darwin.zip atp
tar czf atp-0.5.0-x86_64-unknown-linux-gnu.tar.gz atp
sha256sum atp-* >SHA256SUMS
for SYSTEM in Linux Darwin; do
    export SYSTEM
    rm -f signed active cloud commands
    printf 'y\ny\n' | script -qec "cat '$root/install.sh' | sh -s -- --login" /dev/null >/dev/null
    test -f cloud && test -f active && test -f signed
    grep -qx 'login --server https://atp.weavejam.com' commands
    grep -qx 'activate' commands
    grep -qx 'use cloud' commands
    rm -f cloud active commands
    printf '\n' | script -qec "sh '$root/install.sh' --login" /dev/null >/dev/null
    ! grep -qE '^(activate|login|use)' commands || exit 1
    if script -qec "sh '$root/install.sh' --server https://wrong.example" /dev/null >/dev/null; then exit 1; fi
    echo "$SYSTEM: interactive setup, skip and Hub isolation OK"
done
printf 'altered' >> atp-0.5.0-universal-apple-darwin.zip
if sh "$root/install.sh" 2>/dev/null; then exit 1; fi
cmp atp "$ATP_BIN_DIR/atp"
if CI=true sh "$root/install.sh" --login 2>/dev/null; then exit 1; fi
echo 'Tampering rejected, current installation preserved, CI interaction refused'
