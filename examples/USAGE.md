# 命令速查

[首页](../README_zh.md) · [示例](README_zh.md) · [语言规范](../docs/lang/SPEC.md) · [输出格式](../docs/protocol/artifacts.md)

命令都在仓库根目录执行。每个命令都可以加 `--format json` 得到结构稳定的输出（`symbols` 只有 JSON）。

## 写需求

| 命令 | 做什么 |
|---|---|
| `intent check <文件或目录>` | 解析、类型检查，用 Z3 逐个操作证明规则。给目录时把其中的文件当作一个程序，跨文件核对目标与生命周期。`--strict` 把可疑之处也算作错误 |
| `intent coverage <文件>` | 列出 `coverage` 声明的维度里没人提到的组合 |
| `intent explain <文件> <名字>` | 把一个操作、规则或目标展开成文字 |
| `intent trace <文件>` | 核对 facts.md 里已确认的事实有没有写进模型 |
| `intent symbols <文件或目录>` | 导出产品、能力、目标、操作、规则、状态机和它们在源码里的位置，给别的工具用 |

```console
$ intent check --include-asis examples/basics/transfer.intent
  ✅ intent TransferSafe — verified
  ⚠️ theorem TransferPreservesTotal — skipped (…)
  ❌ intent TransferBuggy — FAILED
       amount = 1, …, sender.balance = 1 → -1, …
```

`TransferBuggy` 多扣了 1 元，Z3 给出具体的反例。`skipped` 是工具还不能证明，不算通过。

## 操作连起来有没有问题

| 命令 | 做什么 |
|---|---|
| `intent explore <文件>` | 按 `<文件>.explore.toml` 的设定，让消息乱序、重发、丢失、断线，找破坏规则的最短序列 |
| `intent explore <文件> --without <子句>` | 去掉一条规则再找一次。仍然找不到反例，说明这份设定检验不到这条规则 |
| `intent replay <推演结果>` | 把反例放到真实实现上逐步执行 |

见 [explore/](explore/README.md)。

## 改需求

| 命令 | 做什么 |
|---|---|
| `intent diff <旧> <新>` | 两个文件或两个目录。每个操作的前提是收紧还是放宽、承诺是变多还是变少，各给一个例子 |
| `intent impact <旧> <新>` | 受影响的目标、关系人和覆盖场景 |

```console
$ cp examples/requirements/billing.intent /tmp/v1.intent
$ sed 's/amount > 0/amount > 10/' /tmp/v1.intent > /tmp/v2.intent
$ intent diff /tmp/v1.intent /tmp/v2.intent
  ✎ intent Transfer
      precondition: tighter
        no longer accepted, e.g. amount = 1
      postcondition: unchanged
```

`potentially_breaking` 只统计规则放松的改动。前提收紧不计入，但旧的调用方可能因此被拒绝，要单独看。

## 验收代码

| 命令 | 做什么 |
|---|---|
| `intent testspec <文件>` | 列出应该测的场景，不生成代码 |
| `intent accept check <文件>` | 核对绑定与需求是否对得上，不执行 |
| `intent accept gen <文件>` | 生成 `pytest`、`go test` 或 `cargo test` 测试 |
| `intent accept run <文件>` | 生成并执行，按子句给出结论 |

见 [acceptance/](acceptance/README.md)。

## 退出码

| | 0 | 1 | 2 |
|---|---|---|---|
| `check` | 通过 | 有错误、反例或没有结论的证明 | — |
| `explore` | 界内没有反例 | 有反例 | 搜索没有做完，或推演不了 |
| `replay` | 规则都成立 | 实现违反了规则 | 执行不了或判断不了 |
| `accept run` | 门禁通过 | 门禁不通过 | 环境或绑定有错 |

全部命令的退出码见[工件协议](../docs/protocol/artifacts.md)。
