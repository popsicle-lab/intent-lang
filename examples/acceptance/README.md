# 验收管线示例

[English](README_en.md) · **简体中文** · [示例](../README_zh.md) · [下载](../../docs/DOWNLOAD_zh.md)

演示从 `.intent` 需求到"实现是否满足需求"判定的完整链路
（`docs/rfc-executable-acceptance.md`）。同一份 `transfer.intent` 有三份实现、
三份绑定，对应三个适配器；它们也是适配器的回归夹具。

## 文件

| 文件 | 角色 |
|------|------|
| [transfer.intent](transfer.intent) | 需求：子句标签、`modifies` frame、`else reject`、`example` 块、goal |
| [Python 绑定](transfer.intent.bind.toml) + [bank_demo.py](bank_demo.py) | `python-pytest`，用 `pytest` 执行（拒绝：抛出 `TransferError`） |
| [Go 绑定](go/transfer.intent.bind.toml) + [bank.go](go/bank.go) | `go-test`，用 `go test` 执行（拒绝：`errors.Is(err, ErrRejected)`） |
| [Rust 绑定](rust/transfer.intent.bind.toml) + [lib.rs](rust/src/lib.rs) | `rust-cargo`，用 `cargo test` 执行（拒绝：`Err(TransferError::…)`） |

## 运行

从仓库根目录进入示例目录，后续命令都在 `examples/acceptance` 中执行。

```sh
cd examples/acceptance
intent check --strict transfer.intent
intent accept check --strict transfer.intent
```

`intent check` 验证需求、拒绝分支和两个示例（转账 300 元、全额转出 42 元）。
`intent accept check` 检查默认绑定 `transfer.intent.bind.toml`，不运行实现。
选择已安装工具链的语言，运行对应命令。只想生成测试而不执行时，把 `run` 换成 `gen`。

**Python**（本目录的默认绑定）

```sh
intent accept run transfer.intent
```

**Go**

```sh
intent accept run transfer.intent --binding go/transfer.intent.bind.toml
```

**Rust**

```sh
intent accept run transfer.intent --binding rust/transfer.intent.bind.toml
```

预期：三个适配器都是 9 个子句级验收项全部 passed，gate[strict] = pass，退出码 0。

## 注入缺陷

在 POSIX shell 中以 Python 绑定为例，换成 Go 或 Rust 时追加上面相应的 `--binding` 参数。

```sh
BANK_DEMO_BUGGY=1 intent accept run transfer.intent
```

三份实现都会多扣 1 元。三个适配器的报告在子句层面一致：失败归属到
`TransferSafe/debit` 与两个 example 的期望余额，同一测试里排在后面、
没被求值的子句（`credit`、`no_overdraft`、`frame`）如实报 `blocked`，
退出码非零。`crates/intent-lang-cli/tests/adapters.rs` 对三个适配器各跑一遍
有缺陷与无缺陷的情形，比较逐子句的结论。

## 同时验收三份实现

装齐三个工具链后，可以重复传入 `--binding`，把三份实现的结果合并到同一份报告中。此时要显式列出 Python 绑定。

```sh
intent accept run transfer.intent \
  --binding transfer.intent.bind.toml \
  --binding go/transfer.intent.bind.toml \
  --binding rust/transfer.intent.bind.toml
```

合并后仍是 9 个子句 ID，不是 27 个。任意一份实现失败，对应子句就失败。
需要并入手写测试结果时，用 `--coverage` 指定标有子句 ID 的 JUnit XML 或 `intent.external_coverage` JSON 文件。

## 产物

`--out`（默认 `intent-accept/`）下：

- `<绑定名>/acceptance_manifest.json` — 测试 ↔ 子句稳定 ID 映射，每份绑定一份
  （绑定名：`python`、`go`、`rust`，取自 `meta.name`）；
- `acceptance_report.json` — `intent.acceptance_report` 工件，所有绑定与外部覆盖按子句合并
  （字段见[工件协议](../../docs/protocol/artifacts.md)）。

生成的测试（确定性产物，勿手改）：

- Python：`<out>/python/test_acceptance.py`；
- Go：`go/transfer_intent_acceptance_test.go`（与被测代码同包）；
- Rust：`rust/tests/transfer_intent_acceptance.rs`。

## 依赖

- Python：`python3` + `pytest`；Go：`go`；Rust：`cargo`。
