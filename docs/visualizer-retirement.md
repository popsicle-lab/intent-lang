# `intent-lang-visualizer` 退役盘点

盘点日期：2026-12-30。状态：**待批准**，旧工具还在仓库里，没有删除任何东西。

结论：停止扩展旧界面。它独有的语义数据已经由 `intent` 命令导出；移除它不影响 CLI、核心库、
协议测试和三个验收适配器（见“验证”）。移除是单独一个 PR，批准后再开。

## 1. 谁在用

| 使用方 | 怎么用 | 移除前要做什么 |
|---|---|---|
| popsicle | 不链接这个库，也不调用它的命令：界面的图由 popsicle 自己解析 `.intent` 画出。只有三处提到名字：`IntentVisualizationPanel.tsx` 的来源标签、`pipeline_gate.rs` 按关键词判断 Issue 类型、`issue-author/guide.md` 的例子 | 不阻塞。popsicle 改读 `intent symbols` 时顺手清掉 |
| astra-faber | 没有引用 | 无 |
| crates.io | 反向依赖 0；0.4.0 共下载 2 次，0.1.3 共 93 次 | 已发布的版本不撤回；README 写迁移说明 |
| GitHub 公开代码 | 搜到的只有本仓库和一份 crates.io 索引镜像 | 无 |
| 未知的私有脚本 | 查不到，不能当作没有 | 移除的版本在 CHANGELOG 写明替代命令 |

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

## 3. 移除时要改的地方

- `tools/visualizer/`（约 3,600 行 Rust、5 份文档、`demo.sh`），根 `Cargo.toml` 的 `members`，`Cargo.lock`。
- `scripts/publish-crates.sh` 的发布步骤。CI 与 Release 工作流没有提到它。
- `crates/intent-lang-syntax/src/structure.rs` 里只剩旧工具使用的部分：`StateMachine`、
  `build_state_machine*`、`lifecycle_state_machines`、`dominant_state_enum`、`analyze_state_machine`、
  `terminal_states`。这是公开 API，移除属于不兼容改动，要写进 CHANGELOG。`goal` / `example` 的覆盖查询与
  `lifecycle_enums` 仍在用，留下。
- `examples/viz-demo/`（624 KB 生成物），以及 `README.md`、`README_zh.md`、`docs/lang/SPEC*.md` §6.7.1、
  `examples/dogfood/intent-lang.intent` 头部注释里的链接与命令。
- `docs/rfc-*.md` 是历史记录，不改。
- 不撤回 crates.io 上的历史版本。

## 4. 验证

在仓库的临时副本里去掉 `tools/visualizer`，其余不动：工作区剩四个包，
`cargo test --workspace` 全部通过（Python、Go、Rust 适配器都实际执行），包括协议测试与
`docs/protocol/samples` 的全部样例，其中有 I1–I3 的 `symbols` 输出。没有跑发布演练：它要等版本号确定。
