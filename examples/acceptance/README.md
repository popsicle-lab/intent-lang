# 验收管线示例

演示从 `.intent` 需求到"实现是否满足需求"判定的完整链路
（`docs/rfc-executable-acceptance.md`）。同一份 `transfer.intent` 有三份实现、
三份绑定，对应三个适配器；它们也是适配器的回归夹具。

## 文件

| 文件 | 角色 |
|------|------|
| `transfer.intent` | 需求：子句标签、`modifies` frame、`else reject`、`example` 块、goal |
| `transfer.intent.bind.toml` + `bank_demo.py` | `python-pytest` 绑定与被测实现 |
| `go/transfer.intent.bind.toml` + `go/bank.go` | `go-test` 绑定与被测实现（拒绝：`errors.Is(err, ErrRejected)`） |
| `rust/transfer.intent.bind.toml` + `rust/src/lib.rs` | `rust-cargo` 绑定与被测实现（拒绝：`Err(TransferError::…)`） |

## 运行

```bash
# 需求自洽性（目标 A）：Z3 一致性 + reject 分支 + example 代入检查
intent check examples/acceptance/transfer.intent

# 验收（目标 B）：生成测试 → 执行 → 按子句 ID 归并 → 门禁
intent accept run examples/acceptance/transfer.intent                                         # Python
intent accept run examples/acceptance/transfer.intent --binding examples/acceptance/go/transfer.intent.bind.toml
intent accept run examples/acceptance/transfer.intent --binding examples/acceptance/rust/transfer.intent.bind.toml
```

预期：三个适配器都是 9 个子句级验收项全部 passed，gate[strict] = pass，退出码 0。

## 注入缺陷

```bash
BANK_DEMO_BUGGY=1 intent accept run examples/acceptance/transfer.intent [--binding …]
```

三份实现都会多扣 1 元。三个适配器的报告在子句层面一致：失败归属到
`TransferSafe/debit` 与两个 example 的期望余额，同一测试里排在后面、
没被求值的子句（`credit`、`no_overdraft`、`frame`）如实报 `blocked`，
退出码非零。`crates/intent-lang-cli/tests/adapters.rs` 对三个适配器各跑一遍
有缺陷与无缺陷的情形，比较逐子句的结论。

## 产物

`--out`（默认 `intent-accept/`）下：

- `<绑定名>/acceptance_manifest.json` — 测试 ↔ 子句稳定 ID 映射，每份绑定一份
  （绑定名：`python`、`go`、`rust`，取自 `meta.name`）；
- `acceptance_report.json` — `intent.acceptance_report` 工件，所有绑定与外部覆盖按子句合并
  （schema 见 `docs/protocol/artifacts.md`）。

三份绑定可以一次跑完、合并成一份报告，手写测试的结果用 `--coverage` 并入：

```bash
cd examples/acceptance
intent accept run transfer.intent \
  --binding transfer.intent.bind.toml \
  --binding go/transfer.intent.bind.toml \
  --binding rust/transfer.intent.bind.toml \
  --coverage e2e-junit.xml
```

生成的测试（确定性产物，勿手改）：

- Python：`<out>/python/test_acceptance.py`；
- Go：`go/transfer_intent_acceptance_test.go`（与被测代码同包）；
- Rust：`rust/tests/transfer_intent_acceptance.rs`。

## 依赖

- Python：`python3` + `pytest`；Go：`go`；Rust：`cargo`。
