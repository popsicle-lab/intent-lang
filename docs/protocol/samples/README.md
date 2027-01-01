# 协议样例

每份样例都是命令行的真实输出，下游可以拿来做解析与展示的夹具，不需要读本仓库的源码。

- `cases.json`：每份样例的命令、环境变量与退出码。在仓库根目录执行 `intent --format json <args>` 即可重建，`{out}` 换成任意临时目录。
- `output/<名字>.json`：命令的输出。`tool` 记录生成它的版本与提交。
- 其余目录是样例的输入，`acceptance/pass`、`acceptance/fail` 用 `examples/acceptance/retention`。

`crates/intent-lang-cli/tests/samples.rs` 每次测试都重跑全部命令并逐字段比对（不比对 `tool`），输出变了测试就失败；`INTENT_UPDATE_SAMPLES=1 cargo test -p intent-lang-cli --test samples` 重写样例。

字段含义与从 `schema_version` 1 升级的说明见 [artifacts.md](../artifacts.md)。各工件的版本号单独计：`intent.acceptance_report`、`intent.diff`、`intent.impact` 是 2，`intent.symbols` 是 1。

| 样例 | 退出码 | 说明 |
|---|---|---|
| `acceptance/pass` | 0 | 正确的实现：全部子句通过，条件的每一种成立方式都行使过 |
| `acceptance/fail` | 1 | 实现只看到期就删：`Reclaim/kept` 与 `Reclaim/failed_kept` 失败，`detail` 与 `scenario` 指出在哪个场景 |
| `acceptance/conditions-strict` | 1 | 没有子句失败，但有条件从没成立的子句（`unexercised`），严格门禁不通过 |
| `acceptance/conditions-lenient` | 0 | 同一份结果，宽松门禁为 `pass-with-pending` |
| `acceptance/manual` | 1 | 绑定读不到 `o.cancelled`：相关子句待人工（`manual-pending`），不是通过 |
| `acceptance/origin-correct` | 0 | 正确的实现：同一条 `Reserve/taken` 转绿。下面几份的子句相同，只是出错的地方不同 |
| `acceptance/origin-wrong` | 1 | 多扣一个座位：`Reserve/taken` 是 `failed`，`failure.origin` 为 `violation`。排在它后面的子句 `blocked`，没有 `failure` |
| `acceptance/origin-accepts` | 1 | 停售的场次照样卖：该拒绝没有拒绝，`Reserve/open` 是 `violation`，`stage` 为 `call` |
| `acceptance/origin-refuses` | 1 | 合法的请求被拒绝：状态没有变成规定的样子，`Reserve/taken` 是 `violation`，`reason` 说明请求被拒绝了 |
| `acceptance/origin-construct` | 1 | 造初始数据漏了一个字段：全部子句 `blocked`，`gap` 为 `errored`，`failure.stage` 为 `construct`。没有一条 `violated` |
| `acceptance/origin-call` | 1 | 操作崩溃（没写完的实现抛异常也是这样）：`stage` 为 `call`，不是违反 |
| `acceptance/origin-read` | 1 | 操作之后的状态读不出来：`stage` 为 `read-after`，不知道结果对不对 |
| `acceptance/origin-red` | 0 | 红灯一步，占位实现什么也不做：每个测试都看到子句被违反，`--expect fail` 通过 |
| `acceptance/origin-not-red` | 1 | 红灯一步，测试准备出错：什么也没测到，`--expect fail` 不通过，`gate.errored_tests` 列出它们 |
| `acceptance/origin-external` | 1 | 手写测试失败：说明了 `origin` 的按它归因，没说明的是 `unattributed`，不算违反，也不被别的来源的通过盖住 |
| `diff/tighter` | 0 | “组织管理员或管理员”改成“仅组织管理员”：前提收紧。`potentially_breaking` 为 false，但 `excluded` 给出的调用方以后会被拒绝 |
| `diff/reworded` | 0 | 只换了写法：两部分都是 `equivalent` |
| `diff/weaker` | 0 | 去掉一条保证：结果 `weaker`，`admitted` 是现在允许的结果 |
| `diff/reject-only` | 0 | 条件没变，只加了 `else reject`：两部分都是 `unchanged`，变化在 `reject.added` |
| `diff/modifies-only` | 0 | 只扩大了 `modifies`：变化在 `frame`，新增的路径没有 `ensure` 约束，所以在 `unconstrained` 里 |
| `diff/undetermined` | 0 | 前提换了字段，比较不了：`undetermined`，`reason.code` 为 `fields-changed`；结果没变，仍能判断 |
| `diff/renamed` | 0 | 枚举值改名是推测，列在 `assumed_renames`；目标改了名字，靠 `@id` 认出是同一个 |
| `impact/reworded` | 0 | 操作只换了写法，`affected_goals` 为空；`diff` 里仍列出改动 |
| `check/safety` | 0 | 操作会破坏安全规则（`violates`，附例子）、规则依赖的字段改成什么没有说（`undescribed`），带保护的操作与只读操作不报。都是警告，不影响退出码 |
| `symbols/grouped` | 0 | 有 `product` 声明，能力按声明顺序；目标有分组、理由、衡量方式。没写是 `null`，写了空字符串是 `""` |
| `symbols/ungrouped` | 0 | 没有任何注解也合法：`kind`、`group`、`id` 都是 `null` |
| `symbols/cross-file` | 0 | 目标与操作在不同文件：`realizers[].declared_in` 指到声明处，`Archive` 没有声明所以为空。被两个文件导入的类型只在声明它的文件里列一次 |
| `symbols/lifecycles` | 0 | 状态机：多来源、带条件、自环、说不清来源的转移，声明的起点、推导的起点和没有依据的起点，同一个枚举在两个对象上是两台 |
| `symbols/no-lifecycle` | 0 | 没有 `@lifecycle` 就没有状态机：`lifecycles` 为空，不猜 |
| `explore/none-found` | 0 | 界内没有找到反例。`complete` 为 true 说明走完了这份设定允许的全部状态，仍然不等于安全：看 `faults_off`、`limits_hit` |
| `explore/violated` | 1 | 去掉次序检查：停止、解除、停止，解除最后才到。每一步有消息、状态变化和还在路上的消息 |
| `explore/exhausted` | 2 | 状态数到了上限，搜索没有做完：`resource-exhausted`，不是没有找到 |
| `explore/unsupported` | 2 | 操作的结果没有写清楚，推演不了：`unsupported`，`reason` 写明缺什么 |
| `replay/reproduced` | 1 | 有缺陷的实现走完 `explore/violated` 的轨迹，规则被违反：`reproduced`，每一步都有实现的观察值 |
| `replay/not-reproduced` | 0 | 修好的实现拒绝了迟到的解除：规则成立，`first_divergence` 指出它在哪一步和轨迹分开 |

## 怎么读验收报告

先看 `gate.verdict`，再看每条子句的 `status`：

- `passed`：检查过并且成立。带条件的子句还要看 `condition.branches[]`，没有行使过的成立方式不算验证过；
- `failed`：看到实现违反了它，`failure.origin` 为 `violation`；
- `unexercised`：条件从没成立过，什么也没检查到。原因在 `reason`：缺例子，或需求让条件不可能成立（`unreachable`）、自相矛盾（`contradictory`）；
- `manual-pending`：机器检查不了，要人来确认；
- `blocked`、`skipped`：这次没有得到结论。`blocked` 且 `failure` 非空，是测试自己出了错，`failure.stage` 说明错在哪一步。

要把“先红后绿”当证据，红灯只认 `failure.origin` 为 `violation` 的目标子句，见 [artifacts.md](../artifacts.md)。`acceptance/origin-*` 是同一条子句在各种失败下的样子，输入在 `acceptance/origin/`，那里也有 Go 与 Rust 的绑定，三者结论相同。

`exercised` 为 `null`、分支为 `undetermined`，或 `gap` 为 `condition-unknown`，都是“不知道”，不能当作已验证，也不能当作不可能。

要统计或决定下一步做什么，用 `gap`（每条子句一个原因代码）和 `summary.gaps`（各原因的条数），不要去匹配 `reason` 的文字。

## 怎么读推演结果

`verdict` 四种，只有 `violated` 和 `none-found` 是搜索做完的结论。`none-found` 只对这份设定成立，展示时要连同 `bounds`、`limits_hit`、`faults_off`、`not_modeled` 一起给出；`properties[].checked` 为 0 的性质从没检查过。`fingerprint` 相同才是同一份模型。

## 怎么读回放结果

`reproduced` 与 `not-reproduced` 之外都没有结论。`first_divergence` 不是错误：修好的实现本来就该和坏的轨迹分开。`steps[].observed` 是实现的实测值，可以单独留证。

## 怎么读规格对比

`precondition` 与 `postcondition` 分别看。`potentially_breaking` 只统计规则放松的改动；前提收紧（`tighter`）不在其中，但旧的调用方可能因此被拒绝，要单独提示。只改 `else reject` 或 `modifies` 时两部分都是 `unchanged`，变化在 `reject` 与 `frame`。
