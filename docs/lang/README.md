# intent-lang 语言概览

> 5 分钟了解 intent-lang —— 一门声明"意图"而非"实现"的形式化语言。

---

## 一句话定义

**intent-lang** 是一门通用的意图声明语言：你只说"要什么"，系统自动证明"对不对"。

```intent
type Account { balance: Int }

intent TransferSafe(sender: Account, receiver: Account, amount: Int) {
  require amount > 0                                   // 前置条件
  require sender.balance >= amount
  ensure sender.balance' == sender.balance - amount     // 后置条件
  ensure receiver.balance' == receiver.balance + amount
  invariant sender.balance' >= 0                        // 不变量
}
```

```
$ intent check transfer.intent
  ✅ intent TransferSafe — verified
```

不需要写实现，也不需要写证明：Z3 自动验证。代码写好之后，同一份规则还能生成验收测试。

---

## 核心概念

| 关键字 | 含义 | 示例 |
|--------|------|------|
| `type` | 定义数据结构 | `type Account { balance: Int }` |
| `intent` | 声明一个意图 | `intent TransferSafe(...) { ... }` |
| `require` | 前置条件（调用前必须满足） | `require amount > 0` |
| `ensure` | 后置条件（执行后必须满足） | `ensure balance' == balance - amount` |
| `invariant` | 不变量（前后都必须满足） | `invariant balance' >= 0` |
| `safety` | 参数同名的 intent 都必须保持的规则 | `safety NeverOverdraft(sender: Account) { ... }` |
| `goal` | 规则为什么存在，由谁实现 | `goal "不能透支" { realized_by: [NeverOverdraft] }` |
| `example` | 用具体数值锚定意图 | `example TransferSafe "工资" { given: {...} expect: {...} }` |
| `modifies` | 允许改动的状态，其余保持不变 | `modifies sender.balance` |
| `else reject` | 不满足前提时拒绝，状态不变 | `require amount > 0 else reject` |
| `@lifecycle` | 这个枚举是一条生命周期，检查可达性 | `@lifecycle enum Status { Open, Closed }` |
| `product` | 产品名、摘要与能力的介绍顺序（可省略） | `product "转账" { capability "付款" }` |

### Primed 变量 `x'` / `after(x)`

`x'`（或等价的 `after(x)`）表示变量执行后的新值：

```intent
// 以下两种写法等价：
ensure sender.balance' == sender.balance - amount
ensure after(sender.balance) == sender.balance - amount
//     ^^^^^^^^^^^^^^^^         ^^^^^^^^^^^^^^
//     新值（执行后）               旧值（执行前）
```

> `after(x)` 别名对 LLM 更友好——LLM 可能不理解 prime 记号的语义。

---

## 为什么不用现有工具？

| | intent-lang | Dafny | TLA+ | Lean 4 |
|---|---|---|---|---|
| **你写什么** | 只写条件 | 实现 + 条件 | 状态机 | 实现 + 证明 |
| **需要写证明？** | ❌ 自动 | ❌ 自动 | ❌ 穷举 | ✅ 手写 |
| **需要写实现？** | ❌ | ✅ 必须 | ⚠️ 状态转换 | ✅ 必须 |
| **LLM 可生成？** | ⭐⭐⭐⭐⭐ | ⭐⭐ | ⭐⭐ | ⭐ |
| **学习曲线** | 低 | 中 | 高 | 高 |

> 详细对比见 [examples/comparison/](../../examples/comparison/COMPARISON.md)

---

## 能用它做什么

| 阶段 | 命令 | 得到什么 |
|---|---|---|
| 写需求 | `intent check` | 逐个操作证明规则；不成立时给反例 |
| 看操作之间 | `intent explore` | 消息乱序、重发、丢失时，破坏规则的最短序列 |
| 改需求 | `intent diff`、`intent impact` | 每个操作收紧还是放宽、承诺变多还是变少，影响哪些目标 |
| 验收代码 | `intent accept run` | 生成并执行 Python、Go、Rust 测试，按子句给结论 |
| 复现问题 | `intent replay` | 把推演的反例放到真实实现上走一遍 |
| 接别的工具 | `intent symbols` | 目标、规则、状态机的 JSON |

命令的用法见[命令速查](../../examples/USAGE.md)。

自然语言到 `.intent` 由 AI 编程助手配合技能完成（`write-intent`、`extract-facts`），工具本身不调用大模型。
见 [LLM 友好性分析](LLM.md)。

### 还没有实现的

- `axiom`、`function` 能解析和做类型检查，但不参与证明；带结构体量词的 `theorem` 会跳过，不算通过；
- 领域插件（`import smarthome`）只能解析，不会加载。设计见 [PLUGINS.md](../architecture/PLUGINS.md)；
- 规划、执行、运行时校验这几层只有设计稿，见 [EXECUTION.md](../architecture/EXECUTION.md)。

---

## 技术栈

| 用途 | 技术 |
|------|------|
| 实现语言 | Rust |
| 解析器 | `logos`（词法）+ 手写递归下降 |
| 证明 | Z3，随工具一起编译 |
| 推演 | 显式状态搜索，不用求解器 |
| 验收 | `pytest`、`go test`、`cargo test` |

---

## 下一步阅读

| 想了解... | 阅读 |
|-----------|------|
| 完整语法规范 | [SPEC.md](SPEC.md) |
| 命令怎么用 | [命令速查](../../examples/USAGE.md) |
| 输出的 JSON 是什么结构 | [工件协议](../protocol/artifacts.md)、[样例](../protocol/samples/README.md) |
| 它管什么、不管什么 | [POSITIONING.md](POSITIONING.md) |
| 为什么这样设计 | [DECISIONS.md](DECISIONS.md) |
| 与大模型的关系 | [LLM.md](LLM.md) |
| 软件开发场景（设计设想） | [docs/software/](../software/) |
| 智能家居场景（设计设想） | [docs/smarthome/](../smarthome/) |
| 领域插件（设计稿） | [docs/architecture/PLUGINS.md](../architecture/PLUGINS.md) |
| 从意图到执行（设计稿） | [docs/architecture/EXECUTION.md](../architecture/EXECUTION.md) |
