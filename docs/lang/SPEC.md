# intent-lang 语法规范

[English](SPEC_en.md) · **简体中文** · [首页](../../README_zh.md) · [下载](../DOWNLOAD_zh.md) · [示例](../../examples/README_zh.md)

> 本文档是 intent-lang 的权威语法参考。

[意图](#3-意图声明) · [安全规则](#4-安全规则) · [验证结论](#69-验证结论的取值) · [模块](#8-模块系统) · [表达式](#9-表达式) · [SMT 编码](#10-smt-编码策略)

语法示例可以是片段，`...` 表示省略的内容。可直接运行的完整示例请看[示例指南](../../examples/README_zh.md)。

---

## 1. 程序结构

```ebnf
program     ::= declaration*
declaration ::= import_decl | type_decl | enum_decl | function_decl
              | intent_decl | safety_decl | theorem_decl | axiom_decl
              | goal_decl | coverage_decl | example_decl
```

---

## 2. 类型系统

### 2.1 内置类型

| 类型 | 说明 | 示例 |
|------|------|------|
| `Int` | 任意精度整数 | `42`, `-1` |
| `Bool` | 布尔值 | `true`, `false` |
| `String` | 字符串 | `"hello"` |
| `Seq<T>` | 有序序列 | `Seq<Int>` |
| `Set<T>` | 无序集合 | `Set<String>` |

### 2.2 结构体

```intent
type Account {
  balance: Int
  owner: String
  active: Bool
}
```

```ebnf
type_decl   ::= "type" IDENT type_params? "{" field_list "}"
type_params ::= "<" IDENT ("," IDENT)* ">"
field_list  ::= (IDENT ":" type_expr)*
```

### 2.3 枚举

```intent
enum Role { Admin, Editor, Viewer }
```

```ebnf
enum_decl ::= annotation* "enum" IDENT "{" IDENT ("," IDENT)* "}"
```

标 `@lifecycle` 的枚举参与状态机结构检查，见 §6.7.2。

### 2.4 泛型

```intent
type Pair<A, B> {
  first: A
  second: B
}
```

---

## 3. 意图声明

核心构造。声明一个操作应满足的条件，不写实现。

```intent
intent TransferSafe(sender: Account, receiver: Account, amount: Int) {
  modifies sender.balance, receiver.balance               // frame（可省略）

  require positive: amount > 0 else reject                // 业务规则（违反 ⇒ 拒绝）
  require funds:    sender.balance >= amount else reject
  ensure debit:  sender.balance' == sender.balance - amount    // 后置条件
  ensure credit: receiver.balance' == receiver.balance + amount
  invariant no_overdraft: sender.balance' >= 0             // 不变量
}
```

```ebnf
intent_decl ::= annotation* "intent" IDENT "(" param_list ")" "{" intent_item* "}"
intent_item ::= modifies_clause | clause
modifies_clause ::= "modifies" ("*" | path ("," path)*)
clause      ::= "require" (IDENT ":")? expr ("else" "reject")?
              | ("ensure" | "invariant") (IDENT ":")? expr
path        ::= IDENT ("." IDENT)*
```

### 语义

| 子句 | 含义 | 何时必须为真 |
|------|------|------------|
| `require P` | 前置条件（调用方契约，违反 = 未定义行为） | 调用前 |
| `require P else reject` | **业务规则**：违反 ⇒ 操作被观测地拒绝且**所有状态不变** | 调用前 |
| `ensure Q` | 后置条件 | 执行后 |
| `invariant I` | 不变量 | 执行前后都必须 |

**验证条件**：`(∧ require_i) ∧ (∧ ensure_k) ∧ (∧ invariant_j) ∧ frame → (∧ invariant_j')`
（ensure 定义后状态、被假设；invariant' 与 safety' 是证明目标。）

**不变量的证明目标形态**：`invariant` 意为"任何状态下都成立"，所以前置形态
被当作假设、**后置形态才是证明目标**。若整条表达式一个 prime 都没有，其中的
状态字段在用作目标时自动补 prime：`invariant a.balance >= 0` 的义务是
`a.balance' >= 0`。若表达式任何位置出现了 prime，说明作者在刻意关联前后态
（`a.balance' >= a.balance`），则原样使用——再补 prime 会把它压成恒真式。
裸标识符（标量入参 `amount`、枚举变体 `Active`）不是状态，永不补 prime。

**不变量的前置假设形态**：去掉全部 prime 后作为前状态的假设——
`invariant a.balance' >= 0` 假设 `a.balance >= 0`。若同一条路径既带 prime
又不带（`u.points' > u.points`、`u.points' >= u.points + 1`），表达式是前后两个
状态之间的关系，没有前状态形态，只作证明目标、不作假设：去掉 prime 得到的
`u.points > u.points` 不可满足，会把正确的 intent 判成 `self-contradictory`。
`safety` 规则与 `else reject` 分支按同一规则处理。

**空洞检查（V0020）**：额外做一次 SAT 检查 —— 若 intent 自身子句不可满足
（如 `require amount > 0` 与 `require amount < 0` 并存），任何"验证通过"
都是空洞真，报 `self-contradictory` 错误而非 verified。

### 子句标签（D4）

`ensure debit: ...` 中的 `debit` 是可选标签，为子句提供稳定 ID
（`TransferSafe/debit`）；未命名子句用声明序号兜底（`TransferSafe/ensure[0]`）。
标签在 intent 内必须唯一（`E0006`）。ID 贯穿 testspec、验收报告与 diff。

### `modifies` 与 frame 语义（D2）

- 显式 `modifies a.b, c.d`：intent 只允许改这些状态路径；ensure 中 primed
  的路径必须 ⊆ modifies（`E0007`）；
- 省略：frame 自动推断为 ensure 中出现 primed 的路径集合
  （invariant 的 primed 是证明目标、不计入 frame）；
- **frame 之外的可观测状态默认不变**（`x' == x` 被注入假设，且成为
  验收测试的断言）；
- `modifies *`：显式放弃 frame 语义（弱规范，不推荐）。

### `else reject`（D3）

`require P else reject` 把"违反怎么办"从 binding 层收回到需求层：
违反 ⇒ 拒绝 + 状态不变。每条带标记的 require 会生成一条额外 VC
（`Intent/label (reject branch)`）：`¬P ∧ 其余 require ∧ 空 frame`
必须与 invariant/safety 相容；验收管线为它生成"期待拒绝 + 状态不变"
的负面测试。拒绝的具体形态（异常/错误码）由 binding 声明。

### Primed 变量

`x'` 表示变量执行后的新值。同时支持 `after(x)` 作为等价别名，方便 LLM 生成和阅读。

```intent
// 以下两种写法等价：
ensure sender.balance' == sender.balance - amount
ensure after(sender.balance) == sender.balance - amount
```

规则：

- 只能出现在 `ensure` 和 `invariant` 中
- 类型与 `x` 相同
- 支持嵌套字段：`account.balance'` 或 `after(account.balance)`
- `after(...)` 在 AST 层面脱糖为 primed 形式

---

## 4. 安全规则

全局不变量，自动附加到同作用域所有 intent 的验证条件中。

```intent
safety HomeSafety(home: Home) {
  invariant !home.occupied ==> home.frontDoor.locked
  invariant home.frontDoor.open ==> !home.frontDoor.locked
}
```

```ebnf
safety_decl ::= "safety" IDENT "(" param_list ")" "{" invariant_clause* "}"
```

### 作用范围按参数名绑定

safety 的参数不是全称量词，而是**按名字匹配**的自由符号：上例约束的是符号
`home`，只有同样声明了 `home: Home` 的 intent 才会被附加这条规则。参数对不上
的 intent 直接跳过——那些符号指向它够不到的状态，frame 也不会为其生成等式，
硬要它证明只会得到无意义的反例。

这带来一个已知漏网场景：若某 intent 用别的参数名操作同类型状态
（`intent Foo(h: Home)`），它逃出 `HomeSafety(home: Home)` 的管辖。**建议同一
类型的状态参数在全文件内统一命名。** 这是名字绑定的固有限制，将来若为 safety
引入真正的全称量化即可消除。在那之前，`intent check` 对每个漏网参数报
`S0010`（warning，`--strict` 下为 error）：intent 的某个参数与 safety 的某个参数
同类型，名字却和 safety 里这个类型的参数都不同——不论 safety 整条没有挂上，
还是挂上了但漏了同类型的第二个参数（`intent Transfer(a: Account, b: Account)`
里的 `b`）。名字对得上、只因缺少 safety 的其他参数而没挂上的不报：改名也挂不上。

### 4.1 没有附加规则的操作

规则只附加给同一文件里参数同名的 intent（上文与 §8.4）。别的文件里的操作、用别的参数名
的操作，改的是同一种对象，却不在证明范围内。`intent check` 对它们另外提示，按参数声明的
**类型**认对象，按 `modifies` 认改动的字段：

- 不改动规则涉及的任何字段的操作（只读、改别的字段）从不提示；
- 把规则代入操作的参数后用求解器判断：保得住就不提示；从某个状态出发、任何允许的结果
  都违反规则是 `S0015`；有的结果违反是 `S0016`；
- 规则附加了、也证明了，但操作可能改动规则依赖的字段又没说改成什么，是 `S0014`。
  例如 `急停 ==> 不动`，“清空影子”把急停一起清掉，规则仍然成立，急停却没了；
- 规则还涉及操作没有的对象时判断不了，只记在 JSON 的 `safety_concerns` 里，不打印；
- `@asis` 的操作不判断。

### 4.2 操作之间：有界推演

safety 的证明是逐个操作做的：之前成立，之后也成立。消息迟到、乱序、重发造成的问题不在任何
一个操作里。`intent explore <文件>` 按 `<文件>.explore.toml` 的设定，把操作和消息的各种次序
走一遍，找出破坏 safety 的最短序列。没有新语法：消息是操作的一个参数，发送操作用
`ensure m.x' == …` 说明内容，接收操作把它当输入。设定的写法与结论的含义见
`docs/rfc-bounded-exploration.md`，示例见 `examples/explore/`。

有的规则只在没有消息在路上时才该成立（两边最终一致）。这样的规则照样写成 safety，在设定里
列为 `quiescent`；写给它的参数组合不要和单个操作的参数同名同组，否则 `intent check` 会要求
每个操作都保持它。

---

## 5. 定理

需要被 SMT solver 证明的性质。

```intent
theorem TransferPreservesTotal {
  forall s: Account, r: Account, a: Int,
    TransferSafe(s, r, a) ==>
      s.balance' + r.balance' == s.balance + r.balance
}
```

```ebnf
theorem_decl ::= "theorem" IDENT "{" expr "}"
```

当前编码器会跳过量词涉及结构体的定理，上面的语法示例也属于这种情况。跳过不代表证明通过（见 §6.9）。

---

## 6. 公理

公理表达无需证明、直接假设为真的领域知识。

> **当前实现限制：** 0.5.0 的 CLI 可以解析和类型检查 `axiom`，但不会把它加入验证条件。
> 不要依赖公理得出验证结论。可以用 `intent check --show-smt` 查看实际提交给求解器的假设。

```intent
axiom temp_monotonic {
  forall t: Thermostat,
    t.mode == Heat && t.target > t.temperature ==>
      t.temperature' > t.temperature
}
```

```ebnf
axiom_decl ::= "axiom" IDENT "{" expr "}"
```

> ⚠️ 错误的公理会导致验证不可靠 (unsound)。公理必须经过领域专家审核。

---

## 6.5 业务目标 (Goal — RFC A1)

`goal` 块声明业务层意图——为什么这套规则存在。
与 `safety`/`intent` 同级，是一等语法节点（不是注释）。

```intent
goal "用户余额永远满足透支底线" {
  rationale: "防止账户被透支放任，符合监管要求"
  stakeholder: ["finance", "compliance"]
  measure: "审计日志中无 balance < -overdraftLimit 的快照"
  realized_by: [BalanceSafety, Transfer, Refund]
}
```

```ebnf
goal_decl  ::= "goal" STRING "{" goal_field+ "}"
goal_field ::= "rationale"   ":" STRING
             | "stakeholder" ":" "[" STRING ("," STRING)* "]"
             | "measure"     ":" STRING
             | "realized_by" ":" "[" IDENT  ("," IDENT)*  "]"
```

**类型检查**：`realized_by` 中的每个标识符必须是已声明的
`safety` / `intent` / `theorem` 名字；否则在 `intent.check_report` 中报告 `W0010`。
默认是警告，目录检查时 `--strict` 将其提升为错误（见 §8.4）。

**用途**：`intent impact` 通过 `realized_by` 反查"修改某条 intent
影响哪些目标 / 哪些 stakeholder"，见 `docs/protocol/artifacts.md`。

---

## 6.5.1 产品声明 (Product)

`product` 说明整个程序在讲什么产品、有哪些能力、按什么顺序介绍。可以不写；一个程序最多一个。

```intent
product "售后工单" {
  summary: "客户自己提交，客服按时处理"
  capability "自助售后": "客户从提交到关单"
  capability "流转协作": "客服接手、转派和升级"
}
```

```ebnf
product_decl ::= annotation* "product" STRING "{" product_item* "}"
product_item ::= "summary" ":" STRING
               | "capability" STRING (":" STRING)?
```

- goal 用 `@capability("能力名")` / `@guardrail("能力名")` 归到某个能力（§6.7.1）。能力的顺序是声明的顺序，与文件名、字母序无关。
- `product`、`summary`、`capability` 只在这个位置有特殊含义，不是保留字：字段名 `product: Product`、子句标签 `require product: …` 照常可用。
- 是元数据，不进求解器，加不加都不影响验证结论。文件导入不引入它。
- 没有 `product`，或 `product` 没有列任何 `capability` 时，下面的检查（重复声明除外）都不做：不要求给 goal 分组。

| 代码 | 含义 | 级别 |
|---|---|---|
| `E0016` | 程序里有第二个 `product`，或同一个能力声明了两次 | 错误 |
| `W0015` | goal 写的能力名没有声明；附上最接近的名字和全部已声明的能力 | 警告；`--strict` 下为错误 |
| `S0011` | 没有任何 goal 属于这个能力 | 警告（`--strict` 下也是） |
| `S0012` | 这个能力只有护栏，没有正向目标 | 提示 |
| `S0013` | goal 没有归到任何能力 | 提示 |

后三项说的是“缺了什么”，只在检查目录时报告：检查单个文件时，缺的可能写在别的文件里。

---

## 6.6 完备性维度 (Coverage — RFC A3)

`coverage` 块声明应该被规则覆盖的领域维度笛卡尔积。

```intent
coverage "permission-matrix" {
  dimensions: {
    role: [Admin, Editor, Viewer, Guest]
    sensitivity: [Public, Internal, Confidential, Secret]
    user_state: [authenticated, banned]
  }
}
```

```ebnf
coverage_decl ::= "coverage" STRING "{" "dimensions" ":" "{" dim+ "}" "}"
dim           ::= IDENT ":" "[" expr ("," expr)* "]"
```

**类型检查**：维度值是 *opaque labels*（域内符号），
**故意不做** 类型检查。它们只用于 `intent coverage` 工具的语法级
见证扫描——在每条 safety/intent 子句的文本中查找字面值出现。

**为什么这样设计**：完备性是 *沟通工具*，不是证明工具——
让 reviewer 看到"哪些组合根本没人提及"已经有足够价值。
完整理由见 `docs/lang/DECISIONS.md` 决策 8。

---

## 6.7 时态标注 (As-is / To-be — RFC A2)

复用现有 `@annotation` 系统区分意图的生命周期：

```intent
@asis
intent LegacyV1(...) { ... }   // 老代码现在的实际行为

@tobe
intent NewV2(...) { ... }      // 新承诺的目标行为
```

| 标注 | 含义 | `intent check` 默认 |
|------|------|---------------------|
| `@asis` | 老代码的实然 | **跳过**（除非 `--include-asis`） |
| `@tobe` | 新承诺的应然 | 验证 |
| 无标注  | 当前规则 | 验证 |

迁移场景的典型用法：把老逻辑翻译成 `@asis` 一次性入库，
再为新承诺写 `@tobe`，让 review 同时看到"现状"与"目标"。

---

## 6.7.1 可视化注解 (@capability / @guardrail / @doc)

这几个注解**不参与 Z3 验证**，只用来给目标分组、给人看说明；下游从 `intent symbols` 读取。

```intent
@capability("自助售后闭环")
goal "客户能自助完成售后闭环" { realized_by: [CreateTicket, AssignTicket, ...] }

@guardrail("自助售后闭环")
goal "客户只能操作自己的工单" { ... }

@doc("客户建单主流程：校验订单归属与售后政策，通过则建单入队")
intent CreateTicket(c: Customer, t: Ticket, o: Order) { ... }
```

| 注解 | 作用于 | 语义 |
|------|--------|------|
| `@capability("组名")` | `goal` | 正向能力目标；位置参数是所属**主题组**，同组聚成一个 subgraph |
| `@guardrail("组名")` | `goal` | 护栏目标；同组内画边但不强制共享归属 |
| `@doc("一句话")` | `intent` / `goal` | 人类可读说明；渲染为 Goal Graph / State Machine 图下方的图例表，交互式 HTML 中还作节点悬浮提示 |

不写这些注解时可视化回退到平铺图 / 无图例，向后兼容。分组与图例的详细
渲染规则见 `tools/visualizer/GUIDE.md`。

---

## 6.7.2 生命周期标注 (@lifecycle — rfc-workflow-hardening D3)

`@lifecycle` 标在 `enum` 上，声明"这个枚举是一条生命周期"。只有被声明的枚举才
参与状态机结构检查（S0003–S0008）：

```intent
@lifecycle
enum RegistrationPhase { Entry, SiteResolved, Registered }

@lifecycle
enum SnQueryPhase { Idle, Querying, Answered }
```

- **可标多个**：每个声明的枚举独立检查；
- **不声明就完全不检查**，且不报警。这是刻意的：转账、排序这类域本来就没有
  生命周期，"猜一个主导枚举"会把 `Priority` 这样的普通枚举当生命周期分析，
  产出凭空捏造的"状态不可达"。宁可漏报，不可假阳性。

一台状态机是**一个类型的一个字段**（`Ticket.status`），不是一个枚举：两个类型共用
一个枚举时是两台，各算各的。多台时诊断里写成 `Status (Ticket.status)`。

转移由子句推导，`intent symbols` 的 `lifecycles[]` 导出全部推导结果：

| 子句 | 推导 |
|---|---|
| `require x == A`、`x == A \|\| x == B`、`x != C`、`!(…)` | 源态的集合 |
| `ensure x' == B`、`x' == B \|\| x' == C`、`x' == if c then B else C` | 目标态 |
| `ensure (x == A && c) ==> x' == B` | 只从 A 出发，条件 `c` 记在这条边上 |
| 没有任何 `require` 提到 `x` | **entry 边**：操作创建了实体，或在任何状态下都适用，子句分不出是哪种 |
| `require x == A \|\| 别的条件`、`ensure x' == y.status`、`modifies x` 而没有 `ensure` 说改成什么 | 标为推不出并写明原因，不补成无条件的边 |

生命的起点与终点默认也是推导的：entry 边的目标是起点，没有出边的状态是终点。
创建发生在这些文件之外、或确实有多个起点时，写在注解里：

```intent
@lifecycle(initial: Packed, terminal: Delivered, terminal: Lost)
enum ParcelState { Packed, Moving, Delivered, Lost }
```

参数只能是 `initial`、`terminal`，值是这个枚举自己的变体，可以重复（否则 `W0014`）。

没有起点依据时不判断可达性；有推不出的转移时，依赖它的结论（不可达、到不了终态、
没有终态）标为未知，不当作缺陷。图上可达只说明子句允许这样走，不说明沿途的条件能
同时满足，也不说明运行中的系统不会越出这张图。

| 码 | 含义 | 默认严重度 |
|----|------|-----------|
| `S0001` | intent/safety 未被任何 goal 的 `realized_by` 认领 | warning |
| `S0002` | intent 没有 `example` 块（`@asis` intent 豁免，见下） | warning |
| `S0003` | `@lifecycle` 枚举没有起点依据（没有 creation 边，也没有声明 `initial`），或没有驱动任何迁移 | warning |
| `S0004` | 存在 creation 边的前提下，某状态从 creation 不可达 | **error** |
| `S0005` | 没有终态（所有状态都有出边） | warning |
| `S0006` | 某些状态到不了任何终态（陷阱环） | warning |
| `S0007` | 一个 intent 无条件断言多个互斥次态（结构级 V0020） | **error** |
| `S0008` | 一条声明的生命周期有多于一个入口（多条 creation 边，且没有全部声明为 `initial`） | warning |
| `S0010` | intent 的参数与 safety 参数同类型，名字却和 safety 里这个类型的参数都不同（见 §4） | warning |
| `S0014` | intent 可能改动某条 safety 依赖的字段（在 `modifies` 里），却没有 `ensure` 说改成什么（见 §4.1） | warning（`--strict` 下也是） |
| `S0015` | intent 违反一条没有附加到它身上的 safety，附例子（见 §4.1） | warning |
| `S0016` | intent 可能违反这样的 safety：它的子句排除不了；或判断不了 | warning（`--strict` 下也是）/ 提示 |

除注明的以外，`intent check --strict` 把上表的 warning 升为 error。只有 S0004 与 S0007
默认即 error，因为只有它们是无歧义的缺陷：没有 creation 边可能是"创建发生在本文件
之外"，没有终态可能是"长生命周期实体（如 Active ↔ Frozen）"——把这些判成错误会逼
作者编造假的 Bootstrap 操作或假的终态，为迁就工具而污染需求。

`S0008` 值得单说：一条生命周期本该只有一个入口。若某个 intent 断言了 `phase' == X`
却把前提写成 Bool（`require ctx.devicesFound` 而不是 `require ctx.phase ==
DevicesResolved`），这条边就失去源态、被推导成第二条 creation 边——链条被切断，而
`S0004` 恰好因此失效（自带 creation 边的状态天然可达）。实测中它把建模成立的生命
周期（各 1 条入口）与破碎的（2 条和 3 条，其中一条直接进终态）完全分开。默认
warning 而非 error，是因为双入口确实可能合法（实体既可注册创建也可导入创建）。

`S0002` 不适用于 `@asis` intent。`@asis` 记录既有代码的实然行为，其权威示例是产线
数据与存量测试，由验收环节采集；在建模期逐条索要只会得到编造的数值，而编造比缺失
更坏。实测一个逆向建模的真实服务：29 个 intent 全部是 `@asis`、23 个没有 example，
这条检查因此淹没了真正能区分建模成立与否的信号。

---

## 6.8 示例块 (Example — rfc-modeling-integrity D5)

`example` 块用作者挑选的具体值锚定形式化规范（specification by example）。

```intent
example TransferSafe "工资转账" {
  given:  { sender.balance: 1000, receiver.balance: 50, amount: 300 }
  expect: { sender.balance': 700, receiver.balance': 350 }
}
```

```ebnf
example_decl ::= "example" IDENT STRING? "{" example_section* "}"
example_section ::= ("given" | "expect") ":" "{" binding ("," binding)* "}"
binding      ::= path "'"? ":" literal
```

三重角色：

1. **防形式化偏差**（唯一的机器检查手段）：`intent check` 用 Z3 把具体值
   代入每条子句，包括挂在这个 intent 上的 `safety` 规则（不变量按证明时的形态
   代入后状态，有前状态形态的再代入前状态，见 §3），矛盾即报 `V0021` 并指出
   违反的具体子句 ——
   "公式自洽但不是作者想要的"从此可被抓住；
2. **验收种子数据**：`intent accept gen` 根据绑定把示例转为 Python（`pytest`）、
   Go（`go test`）或 Rust（`cargo test`）用例，让业务选定的数值与求解器给出的见证值互补；
3. **可读文档**：非程序员 stakeholder 能看懂具体数字。

规则：`given`/`expect` 的值必须是字面量（`E0009`）；`expect` 的路径应为
primed（`W0012`）；`expect` 可以只写部分后状态，未写的字段遵循 frame 语义。

整数字面量可为负：`b.velocityY: -164` 合法。词法层只产出非负数字，`-164` 由
解析器在前缀负号处折回字面量，因此它在所有位置都与 `164` 同等看待。这对重力、
温度、增量、欠款一类天然为负的量是必需的——曾因缺此支持而整类场景写不出 example。

---

## 6.9 验证结论的取值

`intent check` 对每条 VC 给出下列结论之一：

| 结论 | 含义 |
|------|------|
| `verified` | 目标在假设下成立 |
| `failed` | 不成立，附反例（一组使目标为假的取值，每条状态路径写出操作前后的值：`o.pay = 0 → -1`） |
| `unknown` | Z3 超时或落在不可判定片段——**不是**通过 |
| `self-contradictory` | 子句本身不可满足，实现为空洞真（`V0020`） |
| `error` | 工具未能得出可信结论，拒绝作答 |
| `skipped` | 编码器还不能表达（目前是带结构体量词的 `theorem`），没有被证明。默认不影响退出码，但总结行显示 ⚠️；`--strict` 下算不通过 |

`error` 的一个来源是发射的 SMT-LIB2 没有被 Z3 完整接受
（`Z3 rejected part of the generated SMT-LIB2 (N assertion(s) written, M accepted)`）。
Z3 会**丢弃**无法解析的断言并继续求解，剩下一个约束更弱的问题；求解器于是照常
给出 sat/unsat，而那个答案回答的不是提出的问题。检查器比对写出与收到的断言条数，
不一致即拒绝作答——宁可无结论，不可给错结论。

出现它说明 intent-lang 的编码器有缺陷，而非需求写错。用 `--show-smt` 看发射内容；
已知触发源见 §7。

---

## 7. 纯函数

辅助定义，无副作用。

```intent
function max(a: Int, b: Int) -> Int {
  if a >= b then a else b
}
```

```ebnf
function_decl ::= "function" IDENT "(" param_list ")" "->" type_expr "{" expr "}"
```

> **当前实现不验证 function。** 语法与类型检查接受它，但 VC 生成器不会把函数体
> 编码进 SMT——调用点会以未声明符号的形式发射，Z3 拒绝该断言。`intent check`
> 因此报 `Z3 rejected part of the generated SMT-LIB2`（见 §6.9），拒绝给出结论。
>
> 在实现之前，请把函数体**手工内联**到子句里。这条限制曾长期不可见：Z3 丢弃
> 无法解析的断言后继续求解，剩下一个约束更弱的问题，于是有证明目标时报「失败
> 且无反例」、无证明目标时报「已验证」——两种都是无依据的结论。

---

## 8. 模块系统

### 8.1 导入

intent-lang 有两种导入：**插件导入** 和 **文件导入**。

> **当前实现限制：** 下表的插件列描述插件接口的设计。0.5.0 的 CLI 能解析插件路径，
> 但不会加载插件包。项目间共享类型请使用文件导入。

```intent
// 插件导入：加载类型 + safety + axiom + 函数
import smarthome
import finance.currency

// 文件导入：引入 type、enum、function；不引入 intent、goal、example、safety、theorem、axiom
import "./types/order.intent"
import "./common/helpers.intent"
```

```ebnf
import_decl  ::= "import" import_path
import_path  ::= module_path | STRING_LITERAL
module_path  ::= IDENT ("." IDENT)*
```

**两者的区别：**

| | 插件导入 (`import smarthome`) | 文件导入 (`import "./foo.intent"`) |
|---|---|---|
| 来源 | 已安装的插件包 | 项目内的 `.intent` 文件 |
| 类型/枚举/函数 | ✅ 引入 | ✅ 引入（传递加载，依赖先于使用者） |
| intent/goal/example | — | ❌ 不引入：规则留在写它的文件里 |
| safety 规则 | ✅ 自动合并到验证条件 | ❌ 不合并（需在文件中显式声明） |
| axiom | ✅ 注入 SMT | ❌ 不注入 |
| 场景 | 领域基础设施（物理约束、行业规则） | 项目内代码组织 |

### 8.2 限定名

当多个导入引入同名类型时，使用限定名消歧：

```intent
import finance      // 定义了 Account
import user         // 也定义了 Account

// 用模块前缀消歧
intent Checkout(wallet: finance.Account, profile: user.Account, price: Int) {
  require wallet.balance >= price
  require profile.authenticated
}
```

文件导入的限定名默认为文件名（不含扩展名），可用 `as` 自定义别名：

```intent
// 默认：前缀为文件名
import "./domains/order.intent"          // 前缀 order
import "./domains/payment.intent"        // 前缀 payment

// 两个文件名相同时，用 as 消歧
import "./domains/payment/types.intent" as billing
import "./domains/user/types.intent" as user

intent ProcessOrder(o: order.Order, wallet: billing.Account, profile: user.Account) {
  require wallet.balance >= o.total
  require profile.authenticated
}
```

```ebnf
import_decl    ::= "import" import_path ("as" IDENT)?
import_path    ::= module_path | STRING_LITERAL
module_path    ::= IDENT ("." IDENT)*
type_expr      ::= qualified_type | IDENT | IDENT "<" type_expr ("," type_expr)* ">"
qualified_type ::= module_name "." IDENT
module_name    ::= IDENT
```

**规则：**

- 插件导入的限定名前缀为最后一段路径：`import finance.currency` → 前缀 `currency`
- 文件导入的限定名默认为文件名（不含 `.intent`），可用 `as` 覆盖
- 无冲突时，可直接使用类型名：`Account`
- 存在同名冲突时，必须使用限定名，否则报编译错误
- 限定名始终可用，即使无冲突

**枚举变体**是裸标识符。导入后若两个枚举有同名变体：

- 同一个文件里的两个枚举有同名变体时也一样，变体名不需要加前缀来避免冲突；
- 放在 `==` / `!=` 另一侧有类型的值旁边（`p.status == Active`）、写在 `example` 的路径上、作为函数实参时，按那一侧的类型解析；
- 没有上下文能决定时报 `E0013`，写成 `别名.Active` 或 `枚举名.Active` 消歧。

被重命名的符号在验证输出里显示为 `<模块>__<名字>`、`<枚举>__<变体>`；不冲突时保持原名。

**诊断**

| 代码 | 含义 |
|---|---|
| `E0010` | 导入的文件不存在、读不了或解析失败 |
| `E0011` | 导入成环 |
| `E0012` | 限定名的模块别名不存在，或该模块没有这个类型 / 变体 |
| `E0013` | 名字有歧义：同名类型来自两个导入、变体无法按类型解析、同一别名指向两个文件 |
| `E0014` | 重复声明：同一文件里的 type / enum / function 重名；整个程序里的 intent / safety / theorem 重名 |

### 8.3 注解

```intent
@source("PRD-2024-Q1", section: "3.2.1")
@priority(P0)
intent PaymentSafe(...) { ... }
```

```ebnf
annotation      ::= "@" IDENT ("(" annotation_args? ")")?
annotation_args ::= annotation_arg ("," annotation_arg)*
annotation_arg  ::= (IDENT ":")? expr
```

注解可以写在除 `import` 以外的任何声明前，全部保留在语法树里。参数不被解释（`@concept`、`@id` 除外）。内置注解与位置：

| 注解 | 位置 | 含义 |
|---|---|---|
| `@tobe` / `@asis` | intent | 目标行为（验证）/ 现有代码的行为（默认跳过）。两者同时出现是错误 `E0015` |
| `@source(...)` | 任意 | 需求出处 |
| `@doc("...")` | 任意 | 一句话说明 |
| `@capability("主题")` / `@guardrail("主题")` | goal | 目标的种类与主题分组 |
| `@id("<标识>")` | goal | 目标的稳定标识。目标名是给人看的句子，改了措辞后 `intent diff` 与下游靠它认出是同一个目标。必须恰好一个字符串参数，整个程序里唯一（`E0014`） |
| `@lifecycle` | enum | 声明这是一个生命周期，开启状态机检查 |
| `@concept("<概念号>")` | type、enum | 这个类型对应外部词表里的哪个概念。必须恰好一个字符串参数；工具原样带进符号清单 |

- 未知注解名报 `W0013`（警告）。项目自己的注解用 `--allow-annotation <名字>` 登记（可重复）。
- 内置注解写错位置、`@concept` 与 `@id` 参数不对报 `W0014`（警告）。
- 字段上不能写注解。

### 8.4 程序：整目录检查

`intent check <目录>` 把目录下（含子目录）所有 `.intent` 文件当作一个程序。不假设文件名和文件个数。

- **每个文件仍是一个作用域**：类型检查、验证条件、`example` 都按文件做；文件之间共享类型只靠 `import`，没有“同目录自动可见”。一个文件里的 `safety` 只附加给同一文件里的 intent。
- **程序级**做文件级看不到的检查：

| 代码 | 检查 | 级别 |
|---|---|---|
| `E0014` | intent / safety / theorem 的名字在整个程序里唯一（它们被 `realized_by` 跨文件引用，也是子句 ID 的前缀） | 错误 |
| `W0010` | `realized_by` 指向程序里不存在的声明 | 警告；`--strict` 下为错误 |
| `S0009` | goal 的 `realized_by` 为空或没写 | 警告；`--strict` 下为错误 |
| `S0001` | 程序里没有任何 goal 认领的 intent / safety | 警告；`--strict` 下为错误 |
| `S0003`–`S0008` | 每个 `@lifecycle` 枚举的状态机，合并所有用到它的文件里的 intent 一起分析 | 与单文件时相同 |

- 单文件检查（`intent check <文件>`）时，被导入的 `@lifecycle` 枚举不做状态机检查：它的迁移可能写在别的文件里，只看一个文件会报出不存在的缺陷。

---

## 9. 表达式

```ebnf
expr ::= literal | IDENT | IDENT "'"
       | "after" "(" expr ")"
       | expr "." IDENT | expr "." IDENT "'"
       | "!" expr | "-" expr
       | expr binop expr
       | "if" expr "then" expr "else" expr
       | "forall" typed_vars "," expr
       | "exists" typed_vars "," expr
       | IDENT "(" expr_list ")"
       | expr "[" expr "]"
       | "(" expr ")"

binop ::= "==" | "!=" | "<" | "<=" | ">" | ">="
        | "+" | "-" | "*" | "/" | "%"
        | "&&" | "||" | "==>"
```

### 优先级（低 → 高）

| 级别 | 运算符 | 结合性 |
|------|--------|--------|
| 1 | `==>` | 右 |
| 2 | `\|\|` | 左 |
| 3 | `&&` | 左 |
| 4 | `==`, `!=` | 无 |
| 5 | `<`, `<=`, `>`, `>=` | 无 |
| 6 | `+`, `-` | 左 |
| 7 | `*`, `/`, `%` | 左 |
| 8 | `!`, `-` (一元) | 前缀 |
| 9 | `.`, `'`, `[]` | 后缀 |

---

## 10. SMT 编码策略

### 类型映射

| intent-lang | SMT-LIB2 |
|-------------|----------|
| `Int` | `Int` |
| `Bool` | `Bool` |
| `String` | `String` |
| 结构体参数 | 每个字段单独声明前后状态常量，如 `\|o.pay\|` 和 `\|o.pay'\|` |
| enum | `(declare-datatype ...)` |
| `Seq<T>` | `(Array Int T)` |
| `Set<T>` | `(Array T Bool)` |

### Intent 验证编码（反证法）

```smt2
(assert R1)              ; require
(assert R2)
(assert E1)              ; ensure（定义后状态，被假设）
(assert E2)
(assert V1)              ; invariant (旧状态)
(assert F1)              ; frame: x' == x（frame 外状态，D2）
(assert (not (and V1_prime S1_prime)))  ; 否定 invariant' + safety'
(check-sat)
; unsat → 验证通过 | sat → 反例
```

**空洞检查（V0020，D1）**：上述结果为 unsat 时再做一次
`(assert R*) (assert E*) (assert V*) (assert F*) (check-sat)`——
若也是 unsat，说明子句集自相矛盾，报 `self-contradictory`。
sat 时得到的模型即 happy-path 见证值（D8，同一次求解两用）。

### Theorem 验证编码

```smt2
(assert (not <theorem_body>))
(check-sat)
```

---

## 11. 错误报告

下面用 rustc 风格示意诊断信息。具体输出格式以 CLI 为准：

```
error[E0001]: type mismatch
  --> transfer.intent:12:11
   |
12 |   require amount > "zero"
   |                     ^^^^^^ expected Int, found String

error[V0001]: verification failed
  --> transfer.intent:49:3
   |
49 |   ensure sender.balance' == sender.balance - amount - 1
   |   ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^ cannot be verified
   |
   = counterexample:
       sender.balance = 100, receiver.balance = 50, amount = 10
     expected: 149 == 150 (off-by-one)
```

### 隐式安全规则展示

当 intent 验证时，作用域内**参数可匹配的** `safety` 规则（见 §4）被隐式合并
到验证条件中。为避免黑盒效果（LLM 和用户看不到实际验证了什么），报告中应展示
完整约束——包括哪些规则因参数对不上而未被附加：

```
info[V0010]: verification context
  --> smarthome.intent:25:1
   |
25 | intent SetTemperature(...) { ... }
   |
   = applied safety rules:
     - HomeSafety.invariant[1]: !home.occupied ==> home.frontDoor.locked
     - HomeSafety.invariant[2]: home.frontDoor.open ==> !home.frontDoor.locked
   = effective verification condition:
     (require_1 ∧ require_2 ∧ ensure_1 ∧ safety_1 ∧ safety_2 ∧ frame) → (safety_1' ∧ safety_2')
```

用 `intent check --show-safety` 可以查看实际生效的安全规则，`--show-smt` 可以查看求解器收到的公式。
这些信息能帮助评审者和 AI 编程助手核对验证所依据的假设。
