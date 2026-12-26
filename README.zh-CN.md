# ATP — Agent Token Proxy

[English](README.md) · **简体中文** · [下载最新版](https://github.com/weavejam/atp/releases/latest) · [详细参数](README.md#accounts-and-commands) · [MIT 许可证](LICENSE)

**用你熟悉的编程助手，调用 GitHub Copilot 账号可用的模型。**

比如，你习惯用 Claude Code 读代码、用 Codex 改测试。进入项目目录，按平时的习惯选择一个工具：

```sh
atp claude
# 或者
atp codex
```

这就是 `atp` 这个短命令的用途。它在本机按需启动代理，把当前助手的请求发给 Copilot，不需要每次切换工具都去改配置文件。下次直接运行 `claude` 或 `codex`，仍然使用原来的配置。

> **本地代理不是本地推理。** 提示词、代码片段和工具结果等请求内容会发给 GitHub Copilot。ATP 是独立项目，不是 GitHub 官方支持的客户端。请遵守账号条款与组织的数据使用政策。

## 一键安装、登录和激活

在自己的终端里复制对应命令，无需管理员权限或 GitHub CLI。脚本会下载最新稳定版，校验 SHA-256 后安装。也可以先查看 [Windows 脚本](install.ps1) 或 [macOS/Linux 脚本](install.sh)。

**Windows x64 · PowerShell 5.1+**

```powershell
& ([scriptblock]::Create([IO.StreamReader]::new((iwr -UseBasicParsing 'https://github.com/weavejam/atp/releases/latest/download/install.ps1').RawContentStream).ReadToEnd())) -Login
```

**macOS（Apple 芯片或 Intel）和 Linux x86_64**

```sh
curl -fsSL 'https://github.com/weavejam/atp/releases/latest/download/install.sh' | sh -s -- --login
```

1. 有邀请码时，在浏览器登录页填写，选择 Google、Apple 或 Microsoft 登录，核对账号后确认兑换。
2. 在设备授权页输入自己终端上显示的**设备码**。它不是邀请码。
3. 若已在网页兑换，终端询问是否还要激活时直接回车。若没有，输入 `y`，在隐藏输入框粘贴短码或同一 Hub 的邀请链接，输入 `yes` 确认。不要把邀请放进命令。
4. 有模型时可按提示选择是否将 Cloud 设为默认。暂无模型时保留原设置，联系管理员检查授权及上游资源。

去掉 `-Login` 或 `--login` 仅安装。自建后端追加 `-Server https://hub.example` 或 `--server https://hub.example`。不会自动退出另一个 Hub。macOS/Linux 若找不到命令，执行 `export PATH="$HOME/.local/bin:$PATH"`。Linux 登录需要已解锁的 Secret Service 钥匙串；v0.5.0 的二进制可在 Ubuntu 24.04 运行，不兼容 Ubuntu 22.04 的 glibc。

## 手动安装

从 [Releases](https://github.com/weavejam/atp/releases/latest) 下载对应系统的文件。安装包和便携版选一种即可，下载后可用 `SHA256SUMS` 核对文件。

| 系统 | 安装方式 |
| --- | --- |
| macOS · Apple 芯片与 Intel | 下载 Universal ZIP，解压后把 `atp` 放入 PATH。若该版本提供 PKG，也可双击安装至 `/usr/local/bin/atp`。 |
| Windows x64 | 双击 MSI 安装，重新打开终端；也可以解压 ZIP 后自行添加到 PATH。 |
| Linux x86_64 | Debian / Ubuntu 可用 `sudo apt install ./下载的文件名.deb`，其他发行版可解压 `tar.gz`。 |

安装后运行 `atp --version` 验证。建议只选择一种安装方式，避免 PATH 中的不同版本互相覆盖。

## 一键更新

从 0.3.1 开始，仓库公开后可直接查询 GitHub 最新稳定版：

```sh
atp update --check   # 只检查，不下载安装包
atp update           # 校验 SHA-256 并安装新版
```

如果你还在用 0.3.0，第一次升级需从 Releases 下载安装。便携版原地替换程序，标准安装路径使用系统安装包，可能需要管理员确认。已有代理不会由更新命令主动停止，请在会话结束后重启代理以使用新版。

## 第一次使用

从 0.4 起，直接在交互式终端运行 `atp claude` 或 `atp codex`。没有配置本地账号和默认来源时，首次启动会让你选择 Local、Cloud 或取消。选 Cloud 后在浏览器完成注册及设备确认；尚未获准使用模型时，请联系管理员。云端模式会将请求内容发给所选 Hub，只连接可信服务。

```sh
atp doctor                  # 检查环境，不调用模型
atp login                   # 默认登录 https://atp.weavejam.com
atp login --server URL      # 自建 Hub（代替上一步）
atp whoami --cloud          # 核对账号和已获授权的模型
atp activate                # 有邀请时，在隐藏提示中粘贴短码或同源链接，输入 yes 确认
atp use cloud               # 设置默认来源
atp claude --local          # 仅本次使用本地模式
atp use local               # 切回本地，登录状态不变
atp use                     # 查看当前默认值
```

邀请只在私人终端中处理，不作为命令行参数，也不要发给 Agent。管理员先单独运行 `atp invite login`，再用 `atp invite create --name pilot` 创建（仅展示一次）、`atp invite list` 查看状态、`atp invite revoke ID` 撤销待用邀请，最后 `atp invite logout`。详见[邀请与权限](docs/invite.md)或 `atp skill invite`。

`atp login --local` 启动 GitHub 官方 Copilot CLI 的登录流程。官方客户端登录成功不代表 ATP 自动获得权限；本地模式仍需单独配置已授权的访问方式。`atp whoami --local` 检查 ATP 已配置账号，`atp logout --local --account NAME` 在确认后移除指定的 ATP 本地记录，不会退出其他客户端。详见[登录与来源](docs/cloud.md)和[用量报告](docs/usage.md)。

没有安装对应助手？在交互式终端里，ATP 会先显示 npm 全局安装命令。输入 `y` 或 `yes` 才会安装，回车取消。此功能需要 Node.js 和 npm；在 CI 或标准输入被重定向时不会自动安装。

## 按任务选工具

| 想做什么 | 命令 |
| --- | --- |
| 只在本次会话中使用 ATP | `atp claude` 或 `atp codex` |
| 指定已保存的账号 | `atp claude --account work` |
| 透传 Codex 的命令行参数 | `atp codex -- exec "检查最近的改动"` |
| 为 Codex CLI 和桌面端设置默认提供方 | `atp setup codex`（会修改持久配置） |
| 撤销上面的设置 | `atp setup codex --undo` |
| 查看或停止默认代理 | `atp status`、`atp stop` |

代理参数放在助手参数之前。比如 `atp claude --account work -- -p "解释这个函数"` 中，`--` 前面的账号由 ATP 处理，后面的参数原样交给 Claude Code。不同的账号和模型映射组合会使用不同的代理实例；查看状态或停止时要带上相同的代理参数。

## 让助手按需学习 ATP

```sh
atp skill                 # 只看主题索引
atp skill models          # 只读模型映射指南
atp skill troubleshoot    # 只读故障排查指南
atp skill install         # 确认后为检测到的客户端安装轻量引导
atp skill status          # 看看装到了哪里
atp skill uninstall       # 只移除未被修改的 ATP 引导文件
```

指南内嵌在当前版本中，查看时不联网、不启动代理。安装引导后，助手可以先查目录，再按当前任务读取一个主题，不用把整份手册塞进上下文。

## 其他客户端与隐私边界

[OpenCode 手动配置示例](docs/opencode.md)：已用 1.19.6 和本地模拟上游跑通流式文本，尚未验证真实 Copilot 账号、工具调用和多轮会话。

`atp serve` 提供 Anthropic Messages（`/v1/messages`）和 OpenAI Responses（`/v1/responses`）接口。仅支持 `/v1/chat/completions` 的客户端不能直接接入。详见[协议支持范围](README.md#what-is-supported)。

客户端通过本地密钥访问代理，不需要持有 GitHub 令牌。不要把 `atp token` 的输出贴到聊天、日志或 issue 中。手动保存的账号信息默认位于 `~/.atp/accounts.json`，依赖系统用户目录权限保护，请勿提交到 Git。
