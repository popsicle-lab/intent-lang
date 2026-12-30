# 有界推演示例

[English](README_en.md) · **简体中文** · [示例](../README_zh.md) · [首页](../../README_zh.md)

`intent check` 证明每个操作单独看是对的。这里的两个例子都通过检查，问题出在操作之间：
消息乱序、重发、迟到。`intent explore` 把允许的次序都走一遍，找出最短的坏序列。

| 目录 | 问题 | 挡住它的规则 |
|---|---|---|
| [estop/](estop/) | 停止、解除、停止依次发出，迟到的解除盖掉后来的停止 | `ApplyControl/newer`（按次序号拒绝旧请求） |
| [orders/](orders/) | 付款后通知发货，客户取消之后通知才到 | `Ship/still_wanted` |

```sh
cd examples/explore/estop
intent check estop.intent
intent explore estop.intent                                # 界内没有找到反例
intent explore estop.intent --without ApplyControl/newer   # 去掉规则：两个反例
```

第一个反例 4 步：该解除的设备还停着。第二个 6 步，正是上面说的问题：该停着的设备动了。

把反例放到真实实现上走一遍（Python、Go、Rust 各有一份实现和绑定，`ESTOP_DEMO_BUGGY=1`
打开“只听最后收到的”缺陷）：

```sh
intent --format json explore estop.intent --without ApplyControl/newer > trace.json
ESTOP_DEMO_BUGGY=1 intent replay trace.json                      # 复现：规则被违反
intent replay trace.json                                         # 正确实现：第 6 步拒绝了迟到的解除
intent replay trace.json --binding rust/estop.intent.bind.toml
```

有几个对象、谁会发起操作、消息会出什么问题、搜多远，写在 `<文件>.explore.toml` 里；
操作做什么、什么算出错，都在 `.intent` 里。次序号是急停这份需求自己的协议，工具不认识它。

没有找到反例只对这份设定成立：报告列出碰到了哪些上限（`limits_hit`）、没有打开哪些故障
（`faults_off`）、哪些操作不在模型里（`not_modeled`）。设计见
[RFC](../../docs/rfc-bounded-exploration.md)，输出格式见[工件协议](../../docs/protocol/artifacts.md)。
