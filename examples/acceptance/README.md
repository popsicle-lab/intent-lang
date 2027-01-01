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

## 带条件的规则

规则写成 `A ==> B` 时，`A` 不成立它就自动为真，测试什么也没检查到。
[retention/](retention/) 演示这种情况：三条带条件的清理规则，只有一个例子，
同样有 Python、Go、Rust 三份实现和绑定。

```sh
cd retention
intent accept run retention.intent
RETENTION_DEMO_BUGGY=1 intent accept run retention.intent
```

生成器为条件的每一种成立方式造一个场景（`||` 的两边各一个），所以“被钉住的和
校验失败的也删”这个缺陷会让 `Reclaim/kept` 与 `Reclaim/failed_kept` 失败。
条件在所有场景里都没成立过的规则报 `unexercised`，strict 门禁不通过：
补一个让条件成立的 `example`；报告说条件不可能成立时，是需求写错了。

## 失败的不一定是实现

测试没造好数据、实现崩溃、状态读不出来，都会让测试失败，但都没有观察到错误的行为。
报告只把观察到的违反记为 `failed`，其余是 `blocked`，`failure.stage` 说明错在哪一步。
[一条子句的各种失败](../../docs/protocol/samples/README.md)有现成的例子，三种语言都有：

```sh
cd docs/protocol/samples/acceptance/origin          # 从仓库根目录
SEATS_DEMO=wrong intent accept run seats.intent       # 多扣一个座位：Reserve/taken 违反
SEATS_DEMO=construct intent accept run seats.intent   # 造数据漏了字段：没有结论
SEATS_DEMO=noop intent accept run seats.intent --expect fail   # 红灯一步：占位实现什么也不做
```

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
