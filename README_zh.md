# intent-lang

[English](README.md) · **简体中文** · [下载](docs/DOWNLOAD_zh.md) · [示例](examples/README_zh.md) · [语言规范](docs/lang/SPEC.md)

[![CI](https://github.com/popsicle-lab/intent-lang/actions/workflows/ci.yml/badge.svg)](https://github.com/popsicle-lab/intent-lang/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/popsicle-lab/intent-lang)](https://github.com/popsicle-lab/intent-lang/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](Cargo.toml)

**代码还没写，先把需求跑一遍。**

intent-lang 是一门内置**形式化验证**的需求建模语言。你可以自己把业务规则写成 `.intent` 文件，
也可以让 AI 编程助手起草。`intent check` 借助 [Z3 SMT 求解器](https://github.com/Z3Prover/z3)，
既能找出违反规则的具体反例，也能证明规则对模型允许的所有情况都成立。

验证在本地完成，不用先写业务代码，不依赖 AI 服务，也不用手写证明。

**已经有代码了？** 配上绑定文件，[`intent accept`](examples/acceptance/README.md) 就能用同一份规则生成并运行验收测试，
支持 **Python**（`pytest`）、**Go**（`go test`）和 **Rust**（`cargo test`）。

## 一单 14 元的外卖，平台还要倒贴 1 元？

外卖平台原本就支持“满 30 减 10”这样的满减券。减免金额不能超过用券门槛，所以单靠满减券，最多也就是免单。
现在产品想做一次拉新活动。

> **财务的底线：** 可以免单，但不能倒贴钱给用户。
>
> **产品的新需求：** 新用户首单立减 15 元，用不用券都能享受，还能和满减券叠加。

| 首单原价 | 满减券 | 实付金额 | 结果 |
| --- | --- | --- | --- |
| 50 元 | 满 30 减 10 | 50 − 10 − 15 = **25 元** | 产品举的例子通过了 |
| 14 元 | 不用券 | 14 − 0 − 15 = **−1 元** | 违反了财务的规则 |

**第一行是产品举的例子，第二行是 Z3 找到的反例。** 还没写结算代码，产品和财务就能看到两条规则在哪笔订单上发生了冲突。

## 动手试试

[下载命令行工具](docs/DOWNLOAD_zh.md)，选择对应的 Linux、macOS 或 Windows 版本，把 `intent` 放到 `PATH` 中。工具已内置 Z3。

> 本页介绍的是主干上的功能。最新发布版是 0.5.0，还没有 `intent explore`、`intent replay`、目录之间的 `intent diff`、
> `intent symbols` 里的状态机与产品信息，以及 `unexercised` 状态；要用这些功能，请先[从源码构建](#源码构建与贡献)。

把下面的内容存为 `delivery.intent`。金额用整数表示，单位是元。券的门槛和减免金额都为 0，表示不用券。

```intent
type Order  { amount: Int  due: Int }
type Coupon { threshold: Int  discount: Int }
type User   { isNew: Bool }

@guardrail("结算")
@doc("财务允许免单，但不允许平台倒贴。")
goal "实付金额不能为负" {
  realized_by: [Pricing, FirstOrder]
}

safety Pricing(order: Order, coupon: Coupon) {
  invariant order.amount > 0
  invariant 0 <= coupon.discount && coupon.discount <= coupon.threshold
  invariant order.due >= 0
}

@tobe
@doc("新用户首单立减，可以和一张满减券叠加。")
intent FirstOrder(order: Order, coupon: Coupon, user: User) {
  modifies order.due, user.isNew
  require first: user.isNew else reject
  require eligible: order.amount >= coupon.threshold else reject
  ensure price: order.due' == order.amount - coupon.discount - 15
  ensure used: user.isNew' == false
}

example FirstOrder "50 元的订单用满 30 减 10 的券" {
  given:  { order.amount: 50, order.due: 0, user.isNew: true,
            coupon.threshold: 30, coupon.discount: 10 }
  expect: { order.due': 25, user.isNew': false }
}
```

`require` 说明谁能享受优惠，`ensure` 约定结算结果。`order.due'` 末尾的一撇表示**结算后**的实付金额。
结算后，`safety` 里的规则仍然要成立。

```bash
intent check --strict delivery.intent
```

这次检查**应该失败**（退出码为 1）。下面是一次实际输出的节选，Z3 也可能找到其他反例。

```text
❌ intent FirstOrder — FAILED
     coupon.discount = 0, coupon.threshold = 0, order.amount = 14,
     order.due = 0 → -1, user.isNew = true → false
✅ example FirstOrder "50 元的订单用满 30 减 10 的券" — verified
```

### 形式化验证比举例多做了什么？

`example` 只检查**这一单**：50 元的外卖，最后是不是付 25 元？
验证不变量时，Z3 问的是另一个问题：**有没有一笔符合条件的订单，按公式算完，实付金额却小于 0（`order.due' < 0`）？**

只要找到一笔这样的订单，就说明这项优惠可能违反财务的规则。如果 Z3 证明这样的订单不存在，
就说明在给定的前提下，所有符合条件的订单都满足这条规则。`unknown` 表示尚无结论，不能算验证通过。

运行 `intent check --show-smt delivery.intent`，可以查看提交给 Z3 的 SMT-LIB 公式。

## 从需求评审到持续集成

不必先把整个系统的需求重写一遍。挑一条出错代价高的规则，比如退款上限、访问权限或计费公式，
把它写成 `.intent` 文件，和代码放在一起维护。

| 评审时想知道什么 | 怎么做 |
| --- | --- |
| 这次改动影响了什么？ | `intent diff` 比较两个文件或目录，由求解器判断每个操作的前提收紧还是放宽、承诺变多还是变少，并各给一个例子；`intent impact` 列出受影响的目标和覆盖场景。 |
| 哪些情况需要测试？ | `intent testspec` 列出正常执行的场景，以及逐条违反前置条件的场景。 |
| 哪些场景没考虑到？ | `intent coverage` 列出[已声明维度](examples/requirements/billing.intent)中未覆盖的组合。`intent check --strict` 能发现缺少示例、`@lifecycle` 中存在不可达状态等结构问题。 |
| 目标、规则和状态机能交给别的工具展示吗？ | `intent symbols` 把产品、能力、目标、规则和状态机导出为[带源码位置的 JSON](docs/protocol/artifacts.md)，供任何评审界面使用。本仓库不画图。 |
| CI 能一次检查整个目录吗？ | 在仓库根目录运行 `intent --format json check --strict examples/acceptance`，就能看到整个目录的[结构化报告](docs/protocol/artifacts.md)。 |

### 每一步都对，合起来却错了

有些缺陷不在任何一个操作里。平台先后发出“停止、解除、停止”，网络把“解除”拖到最后才送到，
设备又动了起来：三个操作单独看都合规。

[急停示例](examples/explore/README.md)把这件事写成需求。`intent explore` 让消息乱序、重发、丢失或断线，
把允许的次序都走一遍，给出破坏规则的最短序列。`intent replay` 再把这条序列放到真实实现上逐步执行。

```bash
cd examples/explore/estop
intent explore estop.intent                                # 没有找到反例
intent explore estop.intent --without ApplyControl/newer   # 去掉“拒绝旧请求”：给出反例
```

没有找到反例，只说明在这份设定的范围内没有问题，不等于安全。报告会列出搜索碰到了哪些上限、没有考虑哪些故障。

### 代码真的遵守了这些规则吗？

`verified` 只说明模型通过了验证，并不证明实现正确。
`intent accept check` 检查业务操作到代码的绑定，`intent accept gen` 只生成测试，方便审阅。
`intent accept run` 会生成并运行测试，按子句 ID 报告结果。
在[转账验收示例](examples/acceptance/README.md)中，一条命令就能同时验收三份实现，把“多扣 1 元”的错误定位到 `TransferSafe/debit`。

“如果 A，那么 B”这样的规则，A 从没成立过就等于没测过。生成器会为 A 的每一种成立方式造一个场景；
仍然没触发到的规则报 `unexercised`，在默认的严格门禁下不算通过。

### 和 AI 编程助手协作

AI 起草的规则和它举的例子，可能恰好漏掉同一个边界条件。可以让助手对照业务约束检查提案：

> 保持需求不变，运行 `intent check --strict delivery.intent`。
> 解释反例违反了哪条业务规则，以及为什么产品举的例子仍能通过。

新需求可以让助手用 [write-intent](.agents/skills/write-intent/SKILL.md) 从产品文档起草预期行为（`@tobe`）。
已有系统可以先用 [extract-facts](.agents/skills/extract-facts/SKILL.md) 提取事实，经人工确认后再描述现有行为（`@asis`）。
`intent trace` 能找出已确认却没写进模型的事实。运行 `intent check --include-asis` 可以同时检查两类需求。

Z3 只能检查写下来的规则，所以要让产品和开发一起核对示例。规则定下来后，在新会话里用
[implement-testspec](.agents/skills/implement-testspec/SKILL.md) 编写验收，避免助手为了让测试通过而反过来修改需求。

## 源码构建与贡献

需要 [Rust](https://rustup.rs/)、[CMake](https://cmake.org/) 和 C++ 工具链，构建时会一并编译 Z3。
要跑齐三个验收适配器的测试，还需要 Go 和装有 `pytest` 的 Python 3。

```bash
git clone https://github.com/popsicle-lab/intent-lang.git
cd intent-lang
cargo build --release --locked -p intent-lang-cli
./target/release/intent check --strict examples/acceptance/transfer.intent
cargo test --workspace
```

有一条规则不知道怎么表达，或者遇到了意想不到的反例？
欢迎[提交 Issue](https://github.com/popsicle-lab/intent-lang/issues/new)，附上一份能复现问题的最小 `.intent` 文件和你期望的结果。
也欢迎贡献业务示例、改进文档或提交 PR。

[命令速查](examples/USAGE.md) · [输出格式与样例](docs/protocol/samples/README.md) · [项目定位](docs/lang/POSITIONING.md) · [语言设计](docs/lang/DECISIONS.md) · [编辑器支持](tools/grammar/README.md) · [更新记录](CHANGELOG.md) · [MIT 许可证](Cargo.toml)
