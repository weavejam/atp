#!/usr/bin/env bash
# release.sh <command> [...]  — GitHub release helpers over the REST API (curl only, no gh, no
# Actions artifacts: the org's artifact storage quota can be exhausted).
#   ensure <tag> <sha>          create the draft release if missing; print its id
#   upload <id> <file>...       upload assets (replacing same-named ones)
#   finalize <id> <tag> [mac]   recompute SHA256SUMS from the assets, write the notes, publish
#                               mac = "<signing state>" when called by the macOS job
# Env: GH_TOKEN, GITHUB_REPOSITORY.
set -euo pipefail
api=https://api.github.com/repos/$GITHUB_REPOSITORY
auth=(-H "Authorization: Bearer $GH_TOKEN" -H "Accept: application/vnd.github+json" -H "X-GitHub-Api-Version: 2022-11-28")
j() { python3 -c "import json,sys; d=json.load(sys.stdin); print($1)"; }

release_by_tag() { # drafts are not returned by /releases/tags/<tag>: search the list
	curl -fsS "${auth[@]}" "$api/releases?per_page=50" | j "next((str(r['id']) for r in d if r['tag_name']=='$1'), '')"
}

cmd=$1; shift
case $cmd in
ensure)
	tag=$1 sha=$2
	id=$(release_by_tag "$tag")
	if [[ -z $id ]]; then
		id=$(curl -fsS "${auth[@]}" -X POST "$api/releases" \
			-d "{\"tag_name\":\"$tag\",\"name\":\"atp ${tag#v}\",\"target_commitish\":\"$sha\",\"draft\":true,\"body\":\"Building…\"}" | j "d['id']")
	fi
	echo "$id"
	;;
upload)
	id=$1; shift
	for f in "$@"; do
		name=$(basename "$f")
		old=$(curl -fsS "${auth[@]}" "$api/releases/$id/assets?per_page=100" | j "next((str(a['id']) for a in d if a['name']=='$name'), '')")
		[[ -z $old ]] || curl -fsS "${auth[@]}" -X DELETE "$api/releases/assets/$old" >/dev/null
		curl -fsS "${auth[@]}" -H "Content-Type: application/octet-stream" --data-binary "@$f" \
			"https://uploads.github.com/repos/$GITHUB_REPOSITORY/releases/$id/assets?name=$name" >/dev/null
		echo "uploaded $name"
	done
	;;
finalize)
	id=$1 tag=$2 mac=${3:-}
	v=${tag#v}
	work=$(mktemp -d)
	trap 'rm -rf "$work"' EXIT
	curl -fsS "${auth[@]}" "$api/releases/$id/assets?per_page=100" | j "'\n'.join(str(a['id'])+' '+a['name']+' '+str(a.get('digest')) for a in d if a['name'].startswith('atp-'))" >"$work/assets"
	[[ $(wc -l <"$work/assets") -eq 6 ]] || { echo 'Expected six platform assets' >&2; exit 1; }
	while read -r aid name digest; do
		[[ $name =~ ^atp-[A-Za-z0-9._-]+$ && $digest =~ ^sha256:[0-9a-f]{64}$ ]] || exit 1
		# Request only the binary media type. JSON metadata must never enter SHA256SUMS.
		curl -fsSL -H "Authorization: Bearer $GH_TOKEN" -H "Accept: application/octet-stream" -o "$work/$name" "$api/releases/assets/$aid"
		printf '%s  %s\n' "${digest#sha256:}" "$work/$name" | sha256sum -c -
	done <"$work/assets"
	(cd "$work" && sha256sum atp-* >SHA256SUMS)
	bash "$0" upload "$id" "$work/SHA256SUMS"
	# Keep the macOS line from the current notes unless the macOS job reports a new state.
	if [[ -z $mac ]]; then
		mac=$(curl -fsS "${auth[@]}" "$api/releases/$id" | j "next((l for l in (d.get('body') or '').splitlines() if l.startswith('macOS build:')), '')")
		mac=${mac#macOS build: }
	fi
	if [[ -z $mac ]]; then
		mac="pending (runs when the self-hosted mac runner is online; this release is updated then)"
	fi
	files=$(cd "$work" && ls -1 atp-* SHA256SUMS | sed 's/^/- /')
	cat >"$work/notes.md" <<EOF
## ATP $v

See the [release notes](https://github.com/$GITHUB_REPOSITORY/blob/$tag/CHANGELOG.md), [中文指南](https://github.com/$GITHUB_REPOSITORY/blob/$tag/README.zh-CN.md) and [Hub setup](https://github.com/$GITHUB_REPOSITORY/blob/$tag/docs/cloud.md).

Upgrade an existing installation with \`atp update\` (0.3.1+). Run \`atp doctor\` to inspect local setup, \`atp login\` to sign into a Hub or \`atp usage --html\` for an offline usage report. Hub login does not automatically grant model access.

## Install

**macOS / Linux**
\`\`\`sh
gh api -H "Accept: application/vnd.github.raw" repos/$GITHUB_REPOSITORY/contents/install.sh | sh
\`\`\`

**Windows (PowerShell)**
\`\`\`powershell
gh api -H "Accept: application/vnd.github.raw" repos/$GITHUB_REPOSITORY/contents/install.ps1 | Out-String | iex
\`\`\`

The installers download this release with \`gh\` (works while the repository is private) and put \`atp\` in
\`~/.local/bin\` (macOS/Linux) or \`%LOCALAPPDATA%\\atp\\bin\` (Windows, added to your PATH). \`ATP_VERSION=$v\` pins this version.
Then: \`atp claude\`, \`atp codex\`, or \`atp setup codex\` for the ChatGPT/Codex desktop app.

**Packages** (system-wide, need admin rights; use either these or the installers above, not both)
- macOS: open \`atp-$v-universal-apple-darwin.pkg\` to install \`/usr/local/bin/atp\`.
- Windows: \`atp-$v-x86_64-pc-windows-msvc.msi\` installs to \`C:\\Program Files\\atp\` and adds it to the system PATH; newer versions replace older ones; uninstall in Settings → Apps. Not code-signed yet, so SmartScreen may warn.
- Debian/Ubuntu: \`gh release download $tag --repo $GITHUB_REPOSITORY --pattern '*.deb' && sudo apt install ./atp-$v-amd64.deb\` installs \`/usr/bin/atp\`.

macOS build: $mac

## Files
$files
EOF
	python3 - "$work/notes.md" >"$work/patch.json" <<'PY'
import json, sys
print(json.dumps({"body": open(sys.argv[1], encoding="utf-8").read(), "draft": False}))
PY
	curl -fsS "${auth[@]}" -X PATCH "$api/releases/$id" --data-binary "@$work/patch.json" >/dev/null
	echo "published $tag"
	cat "$work/notes.md"
	;;
*) echo "unknown command $cmd" >&2; exit 2 ;;
esac
