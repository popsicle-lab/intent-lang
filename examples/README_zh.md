# intent-lang 示例

[English](README.md) · **简体中文** · [首页](../README_zh.md) · [下载](../docs/DOWNLOAD_zh.md) · [语言规范](../docs/lang/SPEC.md)

[外卖优惠示例](../README_zh.md#动手试试)里，例子通过了，规则却有问题。这里反过来试试：
规则通过了验证，却拒绝了一笔业务上应该允许的交易。

## 账户余额能全部转走吗？

账户里有 42 元，能把 42 元全部转走吗？银行允许余额为零，但不允许透支。把下面的内容存为 `debit.intent`：

```intent
type Account { balance: Int }

@guardrail("转账")
@doc("余额可以为零，但不能欠款。")
goal "转账不能让付款人透支" { realized_by: [Debit] }

@tobe
@doc("只有余额足以支付整笔转账，才能扣款。")
intent Debit(sender: Account, amount: Int) {
  modifies sender.balance
  require positive: amount > 0 else reject
  require funds: sender.balance >= amount else reject
  ensure debit: sender.balance' == sender.balance - amount
  invariant no_overdraft: sender.balance >= 0
}

example Debit "全额转出" {
  given:  { sender.balance: 42, amount: 42 }
  expect: { sender.balance': 0 }
}
```

```sh
intent check --strict debit.intent
```

四项检查全部通过：扣款操作、两条拒绝分支和一个示例。
现在**只把** `sender.balance >= amount` 改成 `sender.balance > amount`，重新运行同一条命令。

```text
V0021: example contradicts Debit/funds: (sender.balance > amount)
```

收紧后的规则仍能防止透支，所以不变量通过了验证。但银行不再允许用户转走最后一元钱。
示例补充了仅靠“不许透支”表达不了的承诺：**允许全额转出**。

## 运行仓库里的示例

下面的命令都在仓库根目录执行，需要先把 `intent` 放到 `PATH` 中。

```sh
git clone https://github.com/popsicle-lab/intent-lang.git
cd intent-lang
```

### 验证完整转账

[转账模型](acceptance/transfer.intent)同时考虑收付款账户，要求双方账户处于激活状态，还规定了拒绝转账时的行为。

```sh
intent check --strict examples/acceptance/transfer.intent
intent testspec examples/acceptance/transfer.intent
```

留意 `TransferSafe/funds`：付款人余额不足时必须拒绝转账，**双方账户都要保持不变**。
[验收指南](acceptance/README.md)展示了如何用同一份规则测试 Python（`pytest`）、Go（`go test`）和 Rust（`cargo test`），
以及如何把失败的断言定位到 `TransferSafe/debit`。

### 找出多扣的一元钱

```sh
intent check --include-asis examples/basics/transfer.intent
```

这个[故意保留错误的模型](basics/transfer.intent)应该返回退出码 1。`--include-asis` 会把多扣一元的
`TransferBuggy` 纳入验证。例如，余额 1 元时转出 1 元，余额会变成 −1 元。
另一个定理 `TransferPreservesTotal` 的量词涉及结构体，当前会被**跳过**，不算证明通过。

### 其他场景

| 想了解什么 | 命令 | 观察重点 |
| --- | --- | --- |
| 计费规则漏了哪些情况？ | `intent coverage examples/requirements/billing.intent` | 已声明维度的组合，例如冻结账户和零金额。 |
| 迟到的“解除”会盖掉后来的“停止”吗？ | `intent explore examples/explore/estop/estop.intent --without ApplyControl/newer` | 去掉“拒绝旧请求”的规则后的两个反例。`StopIsNotUndone` 那个有 6 步，最后一步送到的是“解除”。[更多说明](explore/README.md) |
| 带条件的规则真的测到了吗？ | `intent accept run examples/acceptance/retention/retention.intent` | 报告里每条规则的 `exercised`。需要 Python 和 `pytest`。[更多说明](acceptance/README.md#带条件的规则) |
| 已解决的工单能重新打开吗？ | `intent symbols examples/requirements/ticket.intent` | 输出的 `lifecycles` 里，`CustomerRejectResolved` 让工单从 `Resolved` 回到 `InProgress`。 |
| 已确认的事实都写进模型了吗？ | `intent trace examples/dogfood/intent-lang.intent` | 检查 intent-lang 自身模型中已确认的事实是否都能对应到需求子句。 |
| CI 能一起检查多个文件吗？ | `intent --format json check --strict examples/acceptance` | `intent.check_report` 同时包含文件结果和程序级检查。 |

这些示例是相互独立的程序，有些会复用同一个名字。请检查相应文件或子目录，不要把整个 `examples/` 目录当作一个程序。
