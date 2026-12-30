## 注意

+ 在做任何事情前考虑temtmetry和eval
+ 技能产物要结构化，标准化
+ extract-facts和write-intent技能主要是供外部项目使用，本项目主要是维护测试，不要在技能中引用本项目的东西，并且技能要自包含，不要使用项目里的信息
## 测试

+ `cargo test --workspace`；验收适配器的回归夹具（`crates/intent-lang-cli/tests/adapters.rs`）需要 `python3 -m pytest`、`go`、`cargo`，缺工具链时跳过，设置 `INTENT_REQUIRE_PYTEST=1` / `INTENT_REQUIRE_GO=1` 后缺失即失败（CI 都设了）
+ 改了 JSON 工件就同步 `docs/protocol/artifacts.md`（`scripts/protocol-examples.py` 生成示例），`tests/protocol.rs` 会比对字段
+ `docs/protocol/samples` 是真实输出，`tests/samples.rs` 每次重跑比对；输出有意改动后用 `INTENT_UPDATE_SAMPLES=1 cargo test -p intent-lang-cli --test samples` 重写并审过
+ 生成代码的形状由 `crates/intent-lang-accept/tests/golden/*.txt` 固定；不一致时实际输出写到 `target/golden/`，审过再拷回
