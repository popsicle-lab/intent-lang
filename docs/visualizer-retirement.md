# `intent-lang-visualizer` 退役与迁移

旧的可视化工具（命令行 `intent-lang-visualizer`、同名 Rust 库、HTML / Mermaid / DOT 输出）已从仓库移除，
从 0.6.0 起不再发布。crates.io 上的历史版本不撤回，仍能安装，但读不懂之后新增的语法（例如 `product`）。

它独有的语义数据改由 `intent` 命令导出，见第 2 节；画图不再有替代，由下游自己决定怎么展示。

## 1. 移除前的使用方

盘点日期 2026-12-30。

| 使用方 | 怎么用 | 处理 |
|---|---|---|
| popsicle | 不链接这个库，也不调用它的命令：界面的图由 popsicle 自己解析 `.intent` 画出。只有三处提到名字：`IntentVisualizationPanel.tsx` 的来源标签、`pipeline_gate.rs` 按关键词判断 Issue 类型、`issue-author/guide.md` 的例子 | 不阻塞。popsicle 改读 `intent symbols` 时顺手清掉 |
| 另一个使用 intent-lang 的项目 | 没有引用 | 无 |
| crates.io | 反向依赖 0；0.4.0 共下载 2 次，0.1.3 共 93 次 | 已发布的版本不撤回 |
| GitHub 公开代码 | 搜到的只有本仓库和一份 crates.io 索引镜像 | 无 |
| 未知的私有脚本 | 查不到，不能当作没有 | CHANGELOG 写明替代命令 |

## 2. 保留语义 / 迁移消费方 / 退役展示

| 旧能力 | 处理 | 替代 |
|---|---|---|
| 状态机推导、可达性（`--type state-machine`、`--check-states`） | 语义保留 | `intent symbols` 的 `lifecycles[]`；检查用 `intent check`（`S0003`–`S0008`） |
| 目标图（goal → intent / safety / theorem） | 语义保留 | `symbols` 的 `goals[].realizers[]`、`product.capabilities[]` |
| 每个声明的契约（`DocModel`：子句原文、行号、参数、所属目标） | 语义保留 | `symbols` 的 `intents[].clauses[].written`、`line`、`params`；所属目标由 `realizers[]` 反查 |
| 公理节点 | 语义保留（本次补上） | `symbols` 的 `axioms[]` |
| 覆盖矩阵 | 语义保留 | `intent coverage`。旧工具的“已覆盖”恒为 0，从未计算过 |
| 安全规则网络（safety ↔ 类型） | 语义保留 | `symbols` 的 `safeties[].params[].declared_in` |
| 意图关系图（共用类型的 intent 相连） | 语义保留 | `symbols` 的 `intents[].params[].declared_in` |
| 没有 `@lifecycle` 时猜一个枚举画状态机 | **没有替代** | 有意不做：猜错会画出不存在的生命周期。需要的话标 `@lifecycle` |
| Mermaid、DOT、SVG、交互式 HTML | **没有替代** | 展示归下游，本仓库不再画图 |
| 业务流程图（flowchart）、验证流程图 | **没有替代** | 同上；数据来自 `lifecycles[]`，验证流程图是固定的示意 |
| 源码高亮网页 | **没有替代** | `tools/grammar` 的 TextMate 语法可用于任何编辑器 |

## 3. 一起移除的 Rust API

`intent_lang_syntax::structure` 里只有旧工具使用的部分：`StateMachine`、`StateTransition`、`StateConflict`、
`StateMachineReport`、`build_state_machine`、`build_state_machine_for`、`lifecycle_state_machines`、
`dominant_state_enum`、`analyze_state_machine`、`terminal_states`、`doc_of`。
状态机改用 `intent_lang_core::lifecycle::machines`，按“类型的字段”各算一台。
