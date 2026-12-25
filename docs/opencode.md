# OpenCode with ATP (experimental) · OpenCode 手动接入

OpenCode 1.19.6 was tested against ATP with a local simulated Copilot upstream. A streaming text response reached the terminal. Live Copilot access, tools, images and multi-turn sessions were not tested. This is manual setup, not an `atp opencode` command.

已用 OpenCode 1.19.6 和本地模拟上游验证流式文本回显。真实 Copilot、工具、图片和多轮对话尚未验证。这里使用手动配置，不是 `atp opencode` 子命令。

## 1. Configure a provider · 添加提供方

Merge the following fields into your user-level `opencode.json`. Do not replace an existing configuration. Use the Anthropic provider, **not** Chat Completions. The example model name selects ATP's Sonnet mapping. Use the actual port from `atp status` if not using the default.

将下列字段合并到用户级 `opencode.json`，不要覆盖原配置。示例模型名选中 ATP 的 Sonnet 映射；如果修改过端口，用 `atp status` 核对。保留环境变量占位符，不要填入真实令牌。

```json
{
  "provider": {
    "atp": {
      "npm": "@ai-sdk/anthropic",
      "name": "ATP",
      "options": {
        "baseURL": "http://127.0.0.1:4142/v1",
        "apiKey": "{env:ATP_LOCAL_KEY}"
      },
      "models": {
        "claude-sonnet-4-5": { "name": "ATP Sonnet" }
      }
    }
  }
}
```

## 2. Launch · 启动

Use only in trusted projects: the agent and its child processes can inherit the local proxy key. It is not a GitHub credential. Never print or commit it.

仅在信任的项目中使用：助手和子进程可能继承本地代理密钥。它不是 GitHub 令牌，但也不应打印或提交。

**macOS / Linux**

```sh
( export ATP_LOCAL_KEY="$(atp token)"; test -n "$ATP_LOCAL_KEY" && opencode -m atp/claude-sonnet-4-5 )
```

**PowerShell**

```powershell
$previous = $env:ATP_LOCAL_KEY
try {
    $env:ATP_LOCAL_KEY = atp token
    if ($LASTEXITCODE -ne 0 -or !$env:ATP_LOCAL_KEY) { throw 'ATP unavailable' }
    opencode -m atp/claude-sonnet-4-5
} finally { $env:ATP_LOCAL_KEY = $previous }
```

[OpenCode provider configuration](https://opencode.ai/docs/providers/) · [English](../README.md) · [简体中文](../README.zh-CN.md)
