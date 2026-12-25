# Usage & estimated API cost · 用量与费用折算

```sh
atp usage                     # last 30 local calendar days
atp usage --html              # generate a private standalone snapshot and open it
atp usage --days 90 --html
atp usage --model gpt-6.3-astra --utc --json
atp usage --output daily.html # save without launching a browser; existing files are not overwritten
```

Reads the local `USAGE_LOG` or `~/.atp/usage.jsonl` without starting the proxy. A snapshot under `~/.atp/reports/` contains day/model aggregates only. It is offline, not live; rerun to refresh. No account identifiers or prompts are exported. Treat timestamps, model names and costs as sensitive. Empty `USAGE_LOG` disables logging. Records that could not be parsed or metered are counted separately. No log activity may also mean logging was disabled. Daily buckets use the machine's local calendar unless `--utc` is provided.

**折算不是账单。** 按日志中的上游模型逐请求套用 [OpenAI Standard 文本价](https://developers.openai.com/api/docs/pricing/)（2026-12-25 快照），包括历史记录。不是 Copilot 实扣、合同价、预付额度或发票。不计工具、图像溢价、税、地区折扣或批处理。上下文计数包含缓存读取与写入。Responses 的总输入拆分为未缓存、缓存读取和缓存写入；Messages 已分开。输出不重复累计推理。未知模型标注为未定价，不使用其他模型价格代替。旧版本未记录的非流式用量无法追补。

覆盖单价：保存以下结构到 `~/.atp/prices.json` 或用 `--prices FILE`。精确匹配上游模型名；每百万 token 美元价格。`write` 缺省按 `input`；`threshold` 和 `long` 可一起省略。仅当单次输入严格超过阈值时，整次请求使用长上下文价格。内置 GPT-5.4 / 5.5 长上下文缓存读取按输入倍率估算。估算仅供对比，不用于对外结算。

```json
{
  "example-model": {
    "standard": {"input": 2, "cached": 0.1, "write": 2, "output": 10},
    "threshold": 272000,
    "long": {"input": 4, "cached": 0.2, "output": 15}
  }
}
```
