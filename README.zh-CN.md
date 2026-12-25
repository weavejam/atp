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

## 安装

从 [Releases](https://github.com/weavejam/atp/releases/latest) 下载对应系统的文件。安装包和便携版选一种即可，下载后可用 `SHA256SUMS` 核对文件。

| 系统 | 安装方式 |
| --- | --- |
| macOS · Apple 芯片与 Intel | 下载 Universal ZIP，解压后把 `atp` 放入 PATH。若该版本提供 PKG，也可双击安装至 `/usr/local/bin/atp`。 |
| Windows x64 | 双击 MSI 安装，重新打开终端；也可以解压 ZIP 后自行添加到 PATH。 |
| Linux x86_64 | Debian / Ubuntu 可用 `sudo apt install ./下载的文件名.deb`，其他发行版可解压 `tar.gz`。 |

如果你使用 GitHub CLI，也可以选择[用户级安装脚本](README.md#install)。安装后运行 `atp --version` 验证。

## 一键更新

从 0.3.1 开始，仓库公开后可直接查询 GitHub 最新稳定版：

```sh
atp update --check   # 只检查，不下载安装包
atp update           # 校验 SHA-256 并安装新版
```

如果你还在用 0.3.0，第一次升级需从 Releases 下载安装。便携版原地替换程序，标准安装路径使用系统安装包，可能需要管理员确认。已有代理不会由更新命令主动停止，请在会话结束后重启代理以使用新版。

## 第一次使用

需要有 Copilot 访问权限的 GitHub 账号。没有已保存账号时，ATP 默认从本机 Copilot CLI、VS Code、`gh` 和相关环境变量发现登录信息，并向 GitHub 验证。若不希望自动发现，请在第一次启动前设置环境变量 `ATP_AUTO_DISCOVER=0`。

```sh
atp account discover   # 查看本机可用登录
atp account add        # 需要新登录时，用浏览器完成 GitHub 设备授权
atp models             # 查看可用模型
atp claude -p "概括这个项目的目录结构"
```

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
