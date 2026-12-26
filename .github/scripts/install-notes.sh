#!/usr/bin/env bash
# Render the user-facing quick start independently of the publishing API.
set -eu
tag=${1:?release tag required}
repo=${GITHUB_REPOSITORY:-weavejam/atp}
[[ $tag =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]]
base="https://github.com/$repo/releases/download/$tag"
cat <<EOF
## 一键安装并登录 · Install & sign in

在自己的终端复制对应命令，安装最新稳定版。无需 GitHub CLI 或管理员权限。
Run one command in a private terminal. The installer downloads the latest stable ATP and verifies its SHA-256 before installing.

**Windows · PowerShell 5.1+**

\`\`\`powershell
& ([scriptblock]::Create([IO.StreamReader]::new((iwr -UseBasicParsing '$base/install.ps1').RawContentStream).ReadToEnd())) -Login
\`\`\`

**macOS · Apple Silicon / Intel & Linux · x86_64**

\`\`\`sh
curl -fsSL '$base/install.sh' | sh -s -- --login
\`\`\`

1. 在浏览器填写可选的**邀请码**，选择 Google、Apple 或 Microsoft 登录并确认兑换。也可在登录后使用终端的隐藏输入，粘贴短码或同一 Hub 的邀请链接。**不要把邀请码拼进命令。**
2. 用终端显示的**设备码**批准本机。设备码不是邀请码。已在网页兑换的用户，在终端询问是否还要激活时直接回车。
3. 有可用模型后，按提示选择是否默认使用 Cloud。也可单次运行 \`atp claude --cloud\` 或 \`atp codex --cloud\`。

The invitation activates access; the separate device code approves this computer. Cloud mode sends requests to your Hub. [Invitation guide](https://github.com/$repo/blob/$tag/docs/invite.md) · [Review Windows script]($base/install.ps1) · [Review macOS/Linux script]($base/install.sh)

User installation: \`%LOCALAPPDATA%\\atp\\bin\` on Windows, \`~/.local/bin\` on macOS/Linux. If needed, run \`export PATH="\$HOME/.local/bin:\$PATH"\`. Linux requires a working Secret Service keyring and a compatible glibc (v0.5.0: Ubuntu 24.04 supported, 22.04 incompatible). Omit \`-Login\` or \`--login\` for installation only. Pin a version with \`ATP_VERSION\`.
EOF
