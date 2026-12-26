#!/bin/sh
# ATP user installer: sh install.sh [--login] [--server https://hub.example] [--no-browser]
# ATP_VERSION pins a release; ATP_BIN_DIR overrides the user installation directory.
set -eu
repo=weavejam/atp
version=${ATP_VERSION:-latest}
bin_dir=${ATP_BIN_DIR:-"$HOME/.local/bin"}
server=https://atp.weavejam.com
login=no
browser=yes
die() { printf 'ATP: %s\n' "$*" >&2; exit 1; }
while [ $# -gt 0 ]; do
    case "$1" in
        --login) login=yes ;;
        --server) [ $# -gt 1 ] || die '--server needs an HTTPS origin'; shift; server=${1%/}; login=yes ;;
        --no-browser) browser=no; login=yes ;;
        -h|--help) echo 'sh install.sh [--login] [--server https://hub.example] [--no-browser]'; exit 0 ;;
        *) die 'Unknown option. Never pass invitations as arguments. See --help.' ;;
    esac
    shift
done
if [ "$login" = yes ]; then
    [ -t 1 ] && [ -t 2 ] && [ -z "${CI+x}" ] && ( : </dev/tty ) 2>/dev/null || die 'Login requires a private interactive terminal.'
    case "$server" in *[!A-Za-z0-9.:/-]*) die 'Invalid Hub origin' ;; esac
    printf '%s\n' "$server" | grep -Eq '^https://[a-zA-Z0-9][a-zA-Z0-9.-]*(:[0-9]+)?$' || die 'Use an HTTPS Hub origin, not an invitation link.'
fi
case "$version" in latest) ;; *[!0-9.]*|'') die 'Invalid ATP_VERSION' ;; esac
case "$bin_dir" in /*) ;; *) die 'ATP_BIN_DIR must be absolute' ;; esac
case "$(uname -s):$(uname -m)" in
    Darwin:arm64|Darwin:x86_64) asset=universal-apple-darwin.zip ;;
    Linux:x86_64|Linux:amd64) asset=x86_64-unknown-linux-gnu.tar.gz ;;
    *) die 'Supported: macOS Intel/Apple Silicon, Linux x86_64. On Windows use install.ps1.' ;;
esac
command -v curl >/dev/null || die 'Install curl first.'
tmp=$(mktemp -d)
stage=''
cleanup() { rm -rf "$tmp"; if [ -n "$stage" ]; then rm -rf "$stage"; fi; }
trap cleanup EXIT
trap 'exit 1' INT HUP TERM
fetch() { curl -qfsSL --proto '=https' --proto-redir '=https' --retry 2 --connect-timeout 15 --max-time 180 -o "$2" "$1"; }
root="https://github.com/$repo/releases"
if [ "$version" = latest ]; then sums="$root/latest/download/SHA256SUMS"; else sums="$root/download/v$version/SHA256SUMS"; fi
echo '[1/3] 下载并校验 ATP / Downloading and verifying ATP'
fetch "$sums" "$tmp/SHA256SUMS" || die 'Cannot download release checksums.'
# Derive the exact version from one manifest; do not mix two releases if latest changes.
line=$(awk -v suffix="-$asset" 'NF==2 {sub(/^\*/,"",$2); if (substr($2,length($2)-length(suffix)+1)==suffix) {n++;print $1 " " $2}} END {if(n!=1)exit 1}' "$tmp/SHA256SUMS") || die 'No unique package in the release checksums.'
expected=${line%% *}; name=${line#* }
v=${name#atp-}; v=${v%-$asset}
[ "$name" = "atp-$v-$asset" ] && printf '%s\n' "$v" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || die 'Invalid release filename.'
[ "$version" = latest ] || [ "$v" = "$version" ] || die 'Release version mismatch.'
fetch "$root/download/v$v/$name" "$tmp/$name" || die 'Download failed.'
if command -v sha256sum >/dev/null; then hash=$(sha256sum "$tmp/$name"); else hash=$(shasum -a 256 "$tmp/$name"); fi
[ "${hash%% *}" = "$expected" ] || die 'SHA-256 mismatch; nothing installed.'
mkdir -p "$bin_dir"
stage=$(mktemp -d "$bin_dir/.atp-install.XXXXXXXX")
case "$asset" in
    *.zip) unzip -p "$tmp/$name" atp >"$stage/atp" ;;
    *) tar -xzOf "$tmp/$name" atp >"$stage/atp" ;;
esac
chmod 755 "$stage/atp"
actual=$("$stage/atp" --version) || die 'Cannot start the new ATP binary. Check OS and glibc compatibility. Your previous install is unchanged.'
[ "$actual" = "atp $v" ] || die 'Executable version mismatch.'
atp_bin=$bin_dir/atp
[ ! -d "$atp_bin" ] || die 'Install target is a directory.'
mv -f "$stage/atp" "$atp_bin"
printf 'Installed ATP %s: %s\n' "$v" "$atp_bin"
case ":$PATH:" in
    *":$bin_dir:"*) ;;
    *) printf '请将 %s 加入 PATH。当前引导将直接使用已安装的程序。\n' "$bin_dir" ;;
esac
if [ "$login" != yes ]; then echo 'Next: atp login  |  atp claude  |  atp codex'; exit 0; fi

# The installer may itself arrive via a pipe. Never let the CLI read shell source as a response.
setup() {
    printf '\n[2/3] 登录 / Sign in: %s\n' "$server"
    if identity=$("$atp_bin" whoami --cloud 2>/dev/null); then
        case "$identity" in
            *\"server\":\""$server"\"*) echo '已登录此 Hub，复用当前账号。' ;;
            *) die '当前已登录其他 Hub。请先运行 atp whoami 核对账号，不会自动切换。' ;;
        esac
    else
        echo '在浏览器填写可选邀请码，再登录并确认兑换。批准设备时请使用终端显示的设备码，不是邀请码。'
        set -- login --server "$server"
        if [ "$browser" = no ]; then set -- "$@" --no-browser; fi
        "$atp_bin" "$@" || die 'ATP 已安装，登录未完成。请检查系统钥匙串或运行 atp doctor。'
    fi
    unset identity
    printf '\n[3/3] 激活和模型权限 / Activation\n'
    models=$("$atp_bin" models --cloud) || die '无法查询模型，请稍后运行 atp whoami --cloud。'
    printf '还需要在终端输入邀请码或邀请链接吗？已在网页兑换请直接回车。 [y/N] '
    IFS= read -r answer || return 1
    case "$answer" in
        y|Y|yes|YES|Yes|是)
            echo '请在隐藏输入框粘贴邀请码或同一 Hub 的邀请链接，核对后输入 yes 确认。'
            "$atp_bin" activate || die '未确认激活结果。登录已保留，请核对 atp whoami --cloud 后再试。'
            models=$("$atp_bin" models --cloud) || die '无法查询模型，请运行 atp whoami --cloud。' ;;
    esac
    if [ -z "$models" ]; then
        echo '已登录，暂无可用模型。请联系管理员确认授权和上游资源。未更改默认来源。'
        return 0
    fi
    echo '已有可用模型。云端模式会将请求内容发送到所选 Hub。'
    printf '是否将 Cloud 设为默认？ [y/N] '
    IFS= read -r answer || return 1
    case "$answer" in y|Y|yes|YES|Yes|是) "$atp_bin" use cloud ;; esac
    printf '开始使用："%s" claude --cloud  或  "%s" codex --cloud\n' "$atp_bin" "$atp_bin"
}
setup </dev/tty
