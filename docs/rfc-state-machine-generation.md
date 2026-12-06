# RFC: 从一组 intent 生成状态机测试（R12）

Status: Draft —— 只做决策记录，代码在 `rust-cargo` 适配器（0.4）之后
Created: 2026-12-07
Authors: intent-lang contributors
Source: 下游设备平台的测试体系设计（"T0c intent 状态机"一层），2026-12
Related:
- `docs/rfc-executable-acceptance.md`（验收管线、子句 ID、binding）
- `docs/rfc-modeling-integrity.md`（`modifies`、`else reject`、`example`）
- `docs/rfc-workflow-hardening.md`（`@lifecycle`）
- `docs/protocol/artifacts.md`（`intent.acceptance_manifest`、`intent.acceptance_report`）
- proptest-state-machine（0.9）：`ReferenceStateMachine`、`StateMachineTest`、`prop_state_machine!`

---

## 1. 摘要

`intent accept` 现在生成的是**单步**测试：每个用例构造一个前态、调用一次操作、检查后态。
单条 intent 本来就是单步契约，所以单步测试写不出两类性质：

- **两步之间的关系**："同一个随机数只接受一次"——先发一次被接受、再发同一个被拒绝；
- **跨操作的不变式**：`safety` 在任何操作序列之后都成立，而不只是在每个操作各自的前后。

本 RFC 决定：从**同一份 binding 里绑定的全部 intent** 生成一台参考状态机与一份
proptest-state-machine 测试，`intent accept gen --emit state-machine` 输出 Rust 代码，
失败归属到"违反的子句 + 收缩后的最短转移序列"。不加新语法。

## 2. 动机与现场证据

### 2.1 单步契约挡不住的缺陷

下游项目有一条 `NonceAcceptedOnce`：需求原文是"同一证书的同一随机数在窗口内只接受一次"，
公式是"见过 ⇒ 不放行"。Z3 报 verified，但**一个拒绝所有请求的网关也满足它**。补一条
"没见过 ⇒ 放行"能修好单步契约，可"只接受一次"仍是两步之间的关系：第一次放行之后，
第二次必须拒绝。单步测试每次都从一个新构造的前态开始，永远测不到"第一次放行有没有把
随机数记下来"。

同类：实现把某个字段缓存在内部，第一次调用后不再读真实状态。每个单步用例都用新对象，
缓存总是新鲜的，全部通过；只有连续两次调用才暴露。

### 2.2 `safety` 现在只在单步里被检查

`safety` 被合并进每条 intent 的验证条件（Z3 层面），验收层面只出现在单步用例的后态断言里。
"任意操作序列之后 `safety` 都成立"没有任何可执行的检查。

## 3. 设计原则

1. **不加语法**。现有的 `require`、`ensure`、`modifies`、`else reject`、`safety`、`example`
   足够描述转移；状态机是这些构造的另一种执行方式，不是新的建模概念。
2. **判定在运行时用被测系统的真实前态求值**。参考模型只负责两件事：生成转移序列、
   给出确定字段的期望值。是否应拒绝、后置条件是否成立，一律对"被测系统读回的前态 +
   被测系统读回的后态"求值（D3）。这样后置条件不唯一确定后态时也不需要在循环里调 Z3。
3. **失败的主语仍是子句**。报告不出现"状态机测试失败"，只出现"`X/y` 在序列
   `[A(..), B(..)]` 之后被违反"。
4. **复用 R5 的 binding**。构造、读取、调用、拒绝信号、夹具都已经在 binding 里，
   状态机不另起一份映射。

## 4. 决策

### D1 一台状态机 = 一份 binding 里绑定的全部 intent

状态变量是这些 intent 的**结构体类型参数**，按参数名统一（与 `safety` 的按名字绑定同一条规则：
同一个状态在全文件里用同一个名字）。名字相同、类型不同是错误。其余参数（标量、
不在状态里的结构体）是转移参数，由策略生成。

binding 增加一个可选段，只在默认推断不合适时写：

```toml
[machine]
state = ["account"]     # 状态变量；默认：被两条以上已绑定 intent 共用的结构体参数名
steps = "1..20"         # 每个用例的转移数，默认 1..20
```

不选"每个结构体类型一台状态机"：同一类型的两个参数（`sender`、`receiver`）是两个状态变量，
按类型合并会把它们混成一个。

### D2 映射

| intent 构造 | proptest-state-machine |
|---|---|
| 状态变量的字段（有 `state.*` 读取的） | `ReferenceStateMachine::State` 的字段，类型是 `Known(v) \| Unknown`（D3） |
| 每条已绑定的 intent | `Transition` 的一个变体，字段是它的转移参数 |
| `require`（不带 `else reject`） | `preconditions`：模型能判定为假时不生成这个转移 |
| `require … else reject` | 不进 `preconditions`；转移照常生成，运行时判定为假则期望拒绝信号且状态不变 |
| `ensure` 中形如 `x' == e` 的等式（`e` 只含前态与参数）| 参考模型 `apply` 求出 `x` 的新值 |
| `modifies` 以外的字段 | `apply` 保持不变 |
| `ensure` 中其他形式的子句 | 模型里该字段变成 `Unknown`；运行时对真实前后态求值 |
| `safety`（参数名都是状态变量） | `check_invariants`，对读回的被测状态求值 |
| `example` 的 `given` 投影到状态变量 | `init_state` 的种子（没有 `example` 时用类型默认值） |
| binding 的 `[fixture]` | `init_test` 里 `setup`，`teardown` 里 `teardown` |

### D3 模型只生成，不裁决

proptest-state-machine 先用参考模型生成整条转移序列，再在被测系统上执行。参考模型的 `apply`
是纯函数，看不到被测系统，所以后置条件不唯一确定的字段（`id' > ids.last`）在模型里无法求值。

决定：

- 模型字段是 `Known(v) | Unknown`。等式 `ensure` 让字段保持 `Known`；其他写法让它变 `Unknown`；
  一旦 `Unknown`，依赖它的等式结果也是 `Unknown`。
- `preconditions` 只在模型能判定为假时排除转移；`Unknown` 视为可能成立。
- `StateMachineTest::apply` 先读被测系统的前态，再用**前态**判定：
  - caller contract（不带 `else reject` 的 `require`）在真实前态上不成立 → 这一步不调用
    （行为未规定，见 rfc-modeling-integrity D3），记为跳过的转移；
  - 某条 `else reject` 的 `require` 不成立 → 期望拒绝信号与全部读得到的状态不变，失败归属
    这条 `require`；
  - 否则调用，读后态，逐条检查 `ensure`、`invariant`、frame，失败归属对应子句；
- 然后比较：模型里 `Known` 的字段必须等于读回的值，不等时归属到决定这个值的 `ensure`
  （它在本步不成立，或在前面某一步已经算错——收缩会把序列缩到第一处）。

不选"每一步用 Z3 求一个满足后置条件的后态"：生成与运行都慢，求出的后态与实现的选择
不一致时报的是假失败，失败也更难读。将来若需要覆盖非等式字段参与的前置条件，再评估（§8 Q2）。

### D4 失败归属与报告

生成的测试在失败时 panic，消息是单步测试已有的 `clause <ID> violated: …`，后面跟
proptest 收缩后的最小序列。清单里状态机测试是一条
`{ "name": …, "scenario": "state-machine", "clause_ids": [参与的全部子句与 safety 子句] }`；
报告按消息里的子句 ID 归属，与单步测试相同。

报告的 `clauses[].sources[]` 增加可选字段 `trace`（最小转移序列的文本），只出现在状态机来源
的失败上。`safety` 子句第一次成为验收对象，ID 沿用 `clause_index` 的 `<Safety>/<label>`。

### D5 只做 `rust-cargo`

proptest-state-machine 是 Rust 库。`--emit state-machine` 只接受 `adapter = "rust-cargo"` 的 binding，
其他适配器报 `B0007`。生成文件写到 crate 的 `tests/<binding>_machine.rs`，需要被测 crate 的
dev-dependencies 里有 `proptest` 与 `proptest-state-machine`（生成器不改 `Cargo.toml`，缺依赖时
`cargo test` 编译失败，按基础设施错误退出码 2）。

### D6 转移参数的策略

整数参数不用 `any::<i64>()`：几乎所有值都会被 `else reject` 拒掉，正常路径很少被走到。
策略取自需求本身：intent 子句、`example` 与当前模型状态里出现的整数常量 `c`，取
`c - 1`、`c`、`c + 1`，加一个小区间；布尔取两值；枚举取全部变体；字符串取 `example` 里出现的
字面值加一个固定值。生成器把常量表写进生成文件，评审能看到。

### D7 生命周期覆盖是指标，不是门禁

有 `@lifecycle` 枚举的状态变量，测试结束时打印到达过的状态集合；从未到达的状态进报告
（`summary` 之外的统计字段），不让门禁失败。静态可达性已经由 `S0004` 检查；运行时没到达
多半是策略或步数问题，不是实现缺陷。

## 5. Telemetry 与 Eval

**指标**（随报告输出）：

- 每个状态机来源：生成的用例数、执行的转移数、被跳过的转移数（caller contract 不成立）、
  期望拒绝的转移占比、到达的 `@lifecycle` 状态数 / 声明数；
- 拒绝占比高于 80% 说明策略偏了（D6），要看常量表；
- 跳过占比高说明 `require` 写成了 caller contract 而策略生成不出满足它的输入。

**Eval**（回归夹具，与 R5 的 transfer 夹具放在一起）：

- 一个"只接受一次"的被测实现，注入缺陷"第一次放行后不记录随机数"：单步测试全部通过，
  状态机测试失败并归属到"拒绝重复随机数"的 `require`，最小序列长度为 2；
- 一个"缓存过期"的被测实现：第二次调用读到第一次之前的余额；单步全过，状态机失败归属到
  `debit`，最小序列长度为 2；
- 一个 `safety` 被违反的实现（某个操作允许余额变负）：归属到该 `safety` 子句。

## 6. 落地顺序

| 步 | 内容 | 前置 | 完成标志 |
|---|---|---|---|
| M1 | 等式转移 + `Known/Unknown` 模型 + 运行时裁决（D2、D3）+ 失败归属（D4 不含 `trace`）| 0.4 的 `rust-cargo` | §5 的前两个夹具：单步全过、状态机失败、归属正确 |
| M2 | `safety` 进 `check_invariants`，`safety` 子句进报告 | M1 | 第三个夹具 |
| M3 | 报告的 `trace` 字段、§5 的指标 | M1 | `docs/protocol/artifacts.md` 更新，协议测试通过 |
| M4 | `@lifecycle` 到达统计（D7） | M1 | 指标出现在报告里 |

## 7. 明确不做

| 不做 | 理由 |
|---|---|
| 新语法（`transition`、`sequence` 之类） | 原则 1；现有构造足够 |
| 并发与时序（`concurrent` 模式、超时、崩溃恢复） | 不在 intent-lang 的定位内；proptest-state-machine 也只支持顺序执行 |
| 每步调 Z3 | D3 |
| Go、Python 的状态机生成 | D5；见 Q1 |
| 集合与多实体（"任意多个账户"） | 需求语言目前没有状态级的集合语义；先等 `state` 语义 RFC |

## 8. 开放问题

1. **Go**：`pgregory.net/rapid` 有状态机测试（`rapid.Check` + `t.Repeat`），映射大体相同。
   等第一个 Go 使用方出现再定。
2. **非等式字段参与前置条件**：例如 `require id > ids.last else reject`，而 `ids.last` 是
   `Unknown`。D3 的运行时裁决保证不误报，但策略无法有意生成"正好越界"的输入。
   是否为此在生成阶段调 Z3，等 M1 的指标（拒绝占比、跳过占比）出来再看。
3. **状态变量的默认推断**（D1）是否够用：两条 intent 共用一个结构体参数名的约定在实际
   需求文件里的符合率未统计。M1 先实现推断与 `[machine] state` 两种方式，用 telemetry 看
   有多少 binding 需要显式写。
