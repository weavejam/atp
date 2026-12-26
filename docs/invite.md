# ATP Hub 邀请与激活 / Hub invitations

## 收到邀请

在自己的私人终端操作。先通过可信渠道核对 Hub 地址，**不要按陌生邀请切换登录服务器**。已经登录就跳过第一步。

```sh
atp login                   # 自建 Hub 改用 atp login --server https://hub.example
atp whoami                  # 核对将获得权限的普通账号和 Hub
atp activate
atp whoami                  # 查看兑换后的模型
```

在隐藏输入提示中粘贴一项：短码或完整的同源邀请链接。核对终端显示的 Hub，输入 `yes` 确认（同样不回显），其他回答取消。短码和链接代表同一份邀请，只能使用一次。绑定邮箱时，请登录使用该已验证邮箱的账号。无需向 Agent 提供短码、链接、令牌或设备码。

- 短码格式为 `ATP-XXXX-XXXX-XXXX-XXXX-XX`，可省略 ATP 前缀、空白和横杠；忽略大小写，O 视为 0，I/L 视为 1。末两位为校验码，输错请重新核对。
- 链接格式为 `https://hub.example/invite#v1.<payload>.<sig>`，须使用当前登录 Hub 的规范源地址，不含查询参数。CLI 不打开链接，不根据链接选择服务器；只把 `#` 后的凭据交给当前 Hub 验签。短码则只提交规范化的值。
- 不接受命令行凭据、管道、文件或自动确认。兑换失败时请核对账号、邮箱和有效期；账号禁用请联系管理员，限流请稍后再试。网络中断时可先用 `atp whoami` 检查结果。

## 管理邀请

仅限受信任的管理员。管理登录与普通登录互不替代，保存在不同的系统钥匙串项中。即使已登录普通账号，也必须单独完成 `invites:manage` 设备授权。自建 Hub 须为管理登录显式指定 `--server`，否则使用官方 Hub。`--no-browser` 只显示手动步骤；在核对过的 `/device` 页手动输入设备码并确认权限。管理令牌不会传给浏览器、代理或激活接口。

```sh
atp invite login            # 或 atp invite login --server https://hub.example --no-browser
atp invite create --name pilot
atp invite create --name cohort --count 3 --days 2 --models a,b --daily-limit 100
atp invite create --name individual --email person@example.org
atp invite list
atp invite revoke ID        # 用列表里的 ID，不是短码
atp invite logout           # 不影响普通登录；普通 atp logout 也不退出管理登录
```

| 选项 | 含义 |
| --- | --- |
| `--name NAME` | 必填的管理标签，不要写入秘密。 |
| `--count 1..20` | 默认 1，每份邀请独立使用。 |
| `--days 1..30` | 默认 7 天，仅限制**兑换期限**，不是授权期限。 |
| `--email EMAIL` | 绑定已验证邮箱。邮箱作为命令参数可能出现在 shell 历史中。 |
| `--models a,b` | 默认永久开放全部模型；指定时永久追加这些模型，不缩减原有的更广权限。 |
| `--daily-limit N` | 省略不改原限额；指定时按模型分别应用，仅针对兑换时可用的目标模型。未列模型时使用创建时配置的模型快照，不自动给未来新增模型设置此限额。 |

只有 `create` 会展示一次短码和链接。逐份选中 `---` 之间的整段文字，私下发给对应接收者；不必把整段粘到激活提示里，只粘其中的短码或链接。CLI 不自动写剪贴板、日志或历史，不支持创建结果重定向或 JSON 导出。请避开录屏、终端录制、共享终端和 Agent 会话，发送后清理剪贴板和终端回滚记录。

`list` 仅输出 JSON 元数据，包括 ID、名称、状态（`pending` / `redeemed` / `expired` / `revoked`）、时间（Unix 秒）、兑换人、是否绑定邮箱、模型和限额。丢失或泄露时撤销仍待用的邀请并重新创建。撤销不是收回已授予的权限。
