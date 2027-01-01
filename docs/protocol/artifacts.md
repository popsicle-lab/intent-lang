# intent-lang 工件协议（artifact protocol）

> 本文档锁定 `intent` CLI 在 `--format json` 模式下输出的所有结构，是下游消费者（工作流引擎、CI、编辑器、LLM agent）的稳定契约。
> 下游**只消费这些 JSON**，不链接解析库：语法演进时，下游不需要跟着升级。
>
> **变更纪律**：新增字段是次要版本；删除或重命名字段要升 `schema_version`。改动必须同时改本文与 CLI。
> `crates/intent-lang-cli/tests/protocol.rs` 在夹具上运行每条命令，逐个比较本文示例与实际输出的字段路径；示例由 `scripts/protocol-examples.py` 从真实输出生成（数组只保留带来新字段的元素，长字符串截断）。

---

## 公共信封

每个顶层 JSON 对象都以这三个字段开头：

| 字段 | 类型 | 说明 |
|---|---|---|
| `kind` | string | 工件类型，即本文各节标题 |
| `schema_version` | int | 工件结构版本，各工件单独计：`intent.acceptance_report`、`intent.diff`、`intent.impact` 为 `2`，其余为 `1` |
| `tool` | object | `{name, version, commit}`。`commit` 是构建时的源码提交号，从 crates.io 构建时为 `null` |

路径按命令行给出的形式输出，分隔符统一为 `/`。

诊断对象在所有工件里结构相同：

| 字段 | 类型 | 说明 |
|---|---|---|
| `level` | `error` \| `warning` \| `info` | |
| `code` | string | `E*` 类型与解析错误、`W*` 警告、`S*` 结构检查、`H*` 提示、`V*` 验证；解析失败为 `PARSE` |
| `message` | string | |
| `file` / `line` / `col` | string / int / int | 1 起算 |
| `notes` | string[] | 补充说明 |

---

## `intent.check_report`

**来源**：`intent --format json check <文件|目录> [--strict] [--include-asis] [--allow-annotation <名字>]…`

**用途**：CI 门禁、工作流引擎的规约检查。

给文件时 `mode` 为 `file`，检查这个文件和它导入的文件。给目录时 `mode` 为 `program`：目录下每个 `.intent` 文件各自检查，再做跨文件检查，结果在 `program` 段（见 SPEC 第 8.4 节）。两种模式的结构相同，`file` 模式没有 `program` 段。下例是 `program` 模式。

```json
{
  "kind": "intent.check_report",
  "schema_version": 1,
  "tool": {
    "name": "intent",
    "version": "0.5.0",
    "commit": "4442fa2"
  },
  "mode": "program",
  "root": "crates/intent-lang-cli/tests/fixtures/protocol/program",
  "strict": false,
  "include_asis": false,
  "files": [
    {
      "file": "crates/intent-lang-cli/tests/fixtures/protocol/program/concepts/catalog.intent",
      "imports": [],
      "diagnostics": [],
      "results": [],
      "structure": {
        "unclaimed_intents": [],
        "unclaimed_safeties": [],
        "intents_without_example": [],
        "safety_concerns": [],
        "lifecycles": [],
        "states_unreachable": [],
        "lifecycles_without_creation": [],
        "lifecycles_with_multiple_entries": [],
        "lifecycles_without_terminal": [],
        "states_trapped": [],
        "intents_with_conflicting_next_states": []
      },
      "ok": true
    },
    {
      "file": "crates/intent-lang-cli/tests/fixtures/protocol/program/product.intent",
      "imports": [
        {
          "path": "./concepts/catalog.intent",
          "alias": "catalog",
          "resolved": "crates/intent-lang-cli/tests/fixtures/protocol/program/concepts/catalog.intent"
        }
      ],
      "diagnostics": [
        {
          "level": "warning",
          "code": "S0002",
          "message": "intent `CreateProduct` has no `example` block",
          "file": "crates/intent-lang-cli/tests/fixtures/protocol/program/product.intent",
          "line": 3,
          "col": 1,
          "notes": [
            "an example with real business values guards against formalization drift (Z3 substitutes it into every clause) and seeds acceptance data"
          ]
        }
      ],
      "results": [
        {
          "name": "CreateProduct",
          "kind": "intent",
          "status": "verified",
          "detail": null,
          "counterexample": null,
          "lifecycle": "current"
        }
      ],
      "structure": {
        "unclaimed_intents": [],
        "unclaimed_safeties": [],
        "intents_without_example": [
          "CreateProduct"
        ],
        "safety_concerns": [],
        "lifecycles": [],
        "states_unreachable": [],
        "lifecycles_without_creation": [],
        "lifecycles_with_multiple_entries": [],
        "lifecycles_without_terminal": [],
        "states_trapped": [],
        "intents_with_conflicting_next_states": []
      },
      "ok": true
    }
  ],
  "program": {
    "diagnostics": [
      {
        "level": "warning",
        "code": "S0001",
        "message": "intent `RelabelProduct` is not claimed by any goal",
        "file": "crates/intent-lang-cli/tests/fixtures/protocol/program/release.intent",
        "line": 22,
        "col": 1,
        "notes": [
          "no `goal` in the program lists it in `realized_by` — either a goal forgot its realizer, or this rule exists without a stated purpose"
        ]
      }
    ],
    "structure": {
      "files": 4,
      "goals": 1,
      "unclaimed_intents": [
        "RelabelProduct"
      ],
      "unclaimed_safeties": [],
      "goals_without_realizer": [],
      "unknown_realizers": [],
      "duplicate_names": [],
      "product": "产品目录",
      "unknown_capabilities": [],
      "capabilities_without_goal": [],
      "capabilities_with_guardrails_only": [],
      "goals_without_capability": [],
      "safety_concerns": [],
      "lifecycles": [
        "ProductStatus"
      ],
      "states_unreachable": [],
      "lifecycles_without_creation": [],
      "lifecycles_with_multiple_entries": [],
      "lifecycles_without_terminal": [],
      "states_trapped": [],
      "intents_with_conflicting_next_states": []
    }
  },
  "summary": {
    "files": 4,
    "verified": 8,
    "failed": 0,
    "unknown": 0,
    "error": 0,
    "self_contradictory": 0,
    "skipped": 0,
    "asis_skipped": 0,
    "errors": 0,
    "warnings": 4
  },
  "ok": true
}
```

**字段语义**

| 字段 | 说明 |
|---|---|
| `files[].imports[]` | `{path, alias, resolved}`；`resolved` 为 `null` 表示没能加载（同时有 `E0010` 诊断） |
| `files[].results[].name` | intent / theorem 名；`example` 是 `<Intent> "<标题>"`（没写标题时只有 intent 名），种类看 `kind` |
| `files[].results[].kind` | `intent` \| `theorem` \| `example` |
| `files[].results[].status` | `verified` \| `failed` \| `unknown` \| `error` \| `self-contradictory` \| `skipped` \| `asis-skipped` |
| `files[].results[].lifecycle` | `tobe` \| `asis` \| `current`（无标注） |
| `files[].results[].detail` | 反例、跳过原因或错误信息；`verified` 时为 `null`。反例写成 `o.amount = 14, o.pay = 0 → -1`：操作前后不同的路径写两个值 |
| `files[].results[].counterexample` | `failed` 的 intent / theorem 的反例，每条状态路径一项 `{path, pre, post}`（按路径排序）；`pre` / `post` 是操作前 / 后的值，求解器没约束到的一侧为 `null`（标量入参没有 `post`）。其余结果为 `null` |
| `files[].structure` | 文件级结构检查的汇总；类型检查失败时没有这一段 |
| `files[].ok` | 这个文件没有错误级诊断，且所有结果都是 `verified`、`skipped` 或 `asis-skipped`；`--strict` 下 `skipped` 也算不通过（跳过的定理没有被证明） |
| `program.structure` | 程序级汇总：`unclaimed_*`（`S0001`）、`goals_without_realizer`（`S0009`）、`unknown_realizers`（`W0010`）、`duplicate_names`（`E0014`）、生命周期各项（`S0003`–`S0008`）、`product`（产品名，没有或多于一个时为 `null`）、`unknown_capabilities`（`W0015`）、`capabilities_without_goal`（`S0011`）、`capabilities_with_guardrails_only`（`S0012`）、`goals_without_capability`（`S0013`）、`safety_concerns[]`（见下） |
| `summary` | 按 `status` 计数，外加错误级与警告级诊断的条数 |
| `ok` | 所有文件 `ok`，且 `program.diagnostics` 里没有错误级诊断。为 `false` 时退出码 1 |

`safety_concerns[]`（给目录时在 `program.structure`，给文件时在 `files[].structure`）是可能破坏安全规则、又不在证明范围内的操作：`intent`、`rule`（`<Safety>/invariant[i]`）、`fields`（规则依赖、操作可能改动的字段）、`undescribed`（其中没有 `ensure` 说改成什么的）、`outcome`：

| `outcome` | 含义 | 诊断 |
|---|---|---|
| `undescribed` | 规则保得住，但依赖的字段改成什么没有说 | `S0014` 警告 |
| `may-violate` | 操作允许的结果里有的违反规则，`example` 是一个 | `S0016` 警告 |
| `violates` | 从 `example` 的前状态出发，任何允许的结果都违反规则 | `S0015` 警告，`--strict` 下错误 |
| `undetermined` | 判断不了，`reason` 写明原因；`unmatched` 非空时是规则还涉及操作没有的对象，这种只在这里列出，不出诊断 | `S0016` 提示 |

没有列出的操作，是不改动规则涉及的字段，或已经证明保得住。

`self-contradictory`（`V0020`）：intent 的子句不可满足，任何“verified”都是空洞的。`kind = "example"` 的 `failed`（`V0021`）：例子的具体值与公式矛盾。

---

## `intent.symbols`

**来源**：`intent symbols <文件|目录>`（只有 JSON 输出）

**用途**：下游需要“有哪些声明、引用了谁”时读它，而不是自己解析 `.intent`。例如工作流引擎做 goal 追溯，本体工具统计哪些概念被哪些 intent 用到。

声明按文件原样列出，每个声明只在它所在的文件里列一次，被导入多少次都一样（类型名是写法，不是重命名后的名字）。文件按路径排序，声明按源码顺序，相同输入的输出逐字节相同。声明、子句都有 `line`（1 起算）。`declared_in` 给出类型名实际声明在哪个文件；内置类型为 `null`。

```json
{
  "kind": "intent.symbols",
  "schema_version": 1,
  "tool": {
    "name": "intent",
    "version": "0.5.0",
    "commit": "7428d10"
  },
  "mode": "program",
  "root": "crates/intent-lang-cli/tests/fixtures/protocol/program",
  "product": {
    "name": "产品目录",
    "summary": "登记产品，管理它从草稿到退役",
    "file": "crates/intent-lang-cli/tests/fixtures/protocol/program/goals.intent",
    "line": 1,
    "annotations": [],
    "capabilities": [
      {
        "name": "生命周期",
        "description": "登记、发布与退役",
        "line": 3
      }
    ]
  },
  "lifecycles": [
    {
      "id": "Product.status",
      "entity": {
        "name": "Product",
        "file": "crates/intent-lang-cli/tests/fixtures/protocol/program/concepts/catalog.intent"
      },
      "field": "status",
      "enum": {
        "name": "ProductStatus",
        "file": "crates/intent-lang-cli/tests/fixtures/protocol/program/concepts/catalog.intent"
      },
      "states": [
        {
          "name": "Draft",
          "initial": true,
          "terminal": false,
          "reachable": true
        }
      ],
      "initial": {
        "states": [
          "Draft"
        ],
        "basis": "derived"
      },
      "terminal": {
        "states": [
          "Retired"
        ],
        "basis": "derived"
      },
      "transitions": [
        {
          "kind": "entry",
          "from": null,
          "to": "Draft",
          "operation": "CreateProduct",
          "lifecycle": "current",
          "file": "crates/intent-lang-cli/tests/fixtures/protocol/program/product.intent",
          "line": 3,
          "path": "p.status",
          "condition": null,
          "clauses": {
            "source": [],
            "target": [
              "CreateProduct/created"
            ],
            "guards": []
          },
          "reason": "no require names a source state: the operation creates the entity, or applies in every state"
        }
      ]
    }
  ],
  "files": [
    {
      "file": "crates/intent-lang-cli/tests/fixtures/protocol/program/concepts/catalog.intent",
      "imports": [],
      "types": [
        {
          "name": "Product",
          "line": 5,
          "annotations": [],
          "concept": null,
          "fields": [
            {
              "type": "Int",
              "declared_in": null,
              "name": "productId"
            },
            {
              "type": "ProductStatus",
              "declared_in": {
                "file": "crates/intent-lang-cli/tests/fixtures/protocol/program/concepts/catalog.intent",
                "name": "ProductStatus"
              },
              "name": "status"
            }
          ]
        }
      ],
      "enums": [
        {
          "name": "ProductStatus",
          "line": 3,
          "annotations": [
            {
              "name": "lifecycle",
              "args": []
            }
          ],
          "concept": null,
          "lifecycle": true,
          "variants": [
            "Draft"
          ]
        }
      ],
      "functions": [],
      "intents": [],
      "safeties": [],
      "theorems": [],
      "axioms": [],
      "goals": [],
      "examples": [],
      "errors": []
    },
    {
      "file": "crates/intent-lang-cli/tests/fixtures/protocol/program/goals.intent",
      "imports": [],
      "types": [],
      "enums": [],
      "functions": [],
      "intents": [],
      "safeties": [],
      "theorems": [],
      "axioms": [],
      "goals": [
        {
          "id": "product-lifecycle",
          "name": "产品可以完整走完生命周期",
          "line": 8,
          "annotations": [
            {
              "name": "id",
              "args": [
                "product-lifecycle"
              ]
            }
          ],
          "kind": "capability",
          "group": "生命周期",
          "rationale": "目录里只有当前产品",
          "measure": "没有产品停在草稿超过一周",
          "stakeholder": [
            "目录管理员"
          ],
          "realized_by": [
            "CreateProduct"
          ],
          "realizers": [
            {
              "name": "CreateProduct",
              "kind": "intent",
              "declared_in": [
                {
                  "file": "crates/intent-lang-cli/tests/fixtures/protocol/program/product.intent",
                  "line": 3
                }
              ]
            }
          ]
        }
      ],
      "examples": [],
      "errors": []
    },
    {
      "file": "crates/intent-lang-cli/tests/fixtures/protocol/program/product.intent",
      "imports": [
        {
          "path": "./concepts/catalog.intent",
          "alias": "catalog",
          "resolved": "crates/intent-lang-cli/tests/fixtures/protocol/program/concepts/catalog.intent"
        }
      ],
      "types": [],
      "enums": [],
      "functions": [],
      "intents": [
        {
          "name": "CreateProduct",
          "line": 3,
          "lifecycle": "current",
          "annotations": [],
          "params": [
            {
              "type": "catalog.Product",
              "declared_in": {
                "file": "crates/intent-lang-cli/tests/fixtures/protocol/program/concepts/catalog.intent",
                "name": "Product"
              },
              "name": "p"
            }
          ],
          "modifies": null,
          "clauses": [
            {
              "id": "CreateProduct/created",
              "line": 4,
              "kind": "ensure",
              "label": "created",
              "else_reject": false,
              "executability": "machine",
              "text": "(p.status' == Draft)",
              "written": "p.status' == Draft"
            }
          ],
          "examples": 0
        }
      ],
      "safeties": [],
      "theorems": [],
      "axioms": [],
      "goals": [],
      "examples": [],
      "errors": []
    },
    {
      "file": "crates/intent-lang-cli/tests/fixtures/protocol/program/release.intent",
      "imports": [
        {
          "path": "./concepts/catalog.intent",
          "alias": "catalog",
          "resolved": "crates/intent-lang-cli/tests/fixtures/protocol/program/concepts/catalog.intent"
        }
      ],
      "types": [],
      "enums": [],
      "functions": [],
      "intents": [
        {
          "name": "RetireProduct",
          "line": 3,
          "lifecycle": "current",
          "annotations": [],
          "params": [
            {
              "type": "catalog.Product",
              "declared_in": {
                "file": "crates/intent-lang-cli/tests/fixtures/protocol/program/concepts/catalog.intent",
                "name": "Product"
              },
              "name": "p"
            }
          ],
          "modifies": null,
          "clauses": [
            {
              "id": "RetireProduct/active",
              "line": 4,
              "kind": "require",
              "label": "active",
              "else_reject": true,
              "executability": "machine",
              "text": "(p.status == Active)",
              "written": "p.status == catalog.Active"
            }
          ],
          "examples": 1
        }
      ],
      "safeties": [
        {
          "name": "RetiredHasNoStock",
          "line": 9,
          "annotations": [],
          "params": [
            {
              "type": "catalog.Product",
              "declared_in": {
                "file": "crates/intent-lang-cli/tests/fixtures/protocol/program/concepts/catalog.intent",
                "name": "Product"
              },
              "name": "p"
            }
          ],
          "invariants": [
            {
              "id": "RetiredHasNoStock/invariant[0]",
              "line": 10,
              "text": "(p.productId >= 0)",
              "written": "p.productId >= 0"
            }
          ]
        }
      ],
      "theorems": [
        {
          "name": "IdsAreOrdered",
          "line": 22,
          "annotations": [],
          "written": "forall a: Int, a + 1 > a"
        }
      ],
      "axioms": [
        {
          "name": "NoNegativeIds",
          "line": 18,
          "annotations": [],
          "written": "forall a: Int, a >= 0 ==> a + 1 > 0"
        }
      ],
      "goals": [],
      "examples": [
        {
          "intent": "RetireProduct",
          "title": "退役一个在售产品",
          "line": 13,
          "given": [
            {
              "path": "p.productId",
              "value": 7
            }
          ],
          "expect": [
            {
              "path": "p.status'",
              "value": "Retired"
            }
          ]
        }
      ],
      "errors": []
    }
  ]
}
```

`product` 是整个程序的 `product` 声明：`name`、`summary`、`file`、`line`、`annotations`，以及按声明顺序排列的 `capabilities[]`（`name`、`description`、`line`；没写的说明与摘要为 `null`）。没有声明时为 `null`；声明了多个时也为 `null`（`intent check` 报 `E0016`），不替作者挑一个。能力的展示顺序以它为准，goal 通过 `group` 归到能力。

`lifecycles[]` 是状态机，每个类型的每个 `@lifecycle` 字段一台；没有 `@lifecycle` 时为空，不猜。它是从子句推导的数据，不含坐标与颜色。

| 字段 | 说明 |
|---|---|
| `id` | `类型.字段`，如 `Ticket.status`。程序里有两个同名类型时前面加声明它的文件：`a.intent#Ticket.status` |
| `entity`、`enum` | 类型与枚举：`name` 和声明它的 `file` |
| `states[]` | 全部状态，按声明顺序。`initial`、`terminal`、`reachable` 为 `null` 表示需求里没有依据，不是“否”。`reachable` 是图上的可达：不说明沿途条件能同时满足 |
| `initial`、`terminal` | 起点与终点的状态，`basis` 是依据：`declared`（写在 `@lifecycle(initial: …, terminal: …)` 里）\| `derived`（没有要求源态的操作设置的状态 / 没有操作离开的状态）\| `none`（没有依据） |
| `transitions[]` | 每条边一项。`operation`、`file`、`line` 是触发它的 intent，`path` 是参数里的字段；`condition` 是这条边在源态之外的附加条件（`ensure` 写成 `… ==> …` 时），没有为 `null` |
| `transitions[].kind` | `move` \| `stay`（自环）\| `entry`（没有 `require` 提到状态：创建实体，或任何状态下都适用，`from` 为 `null`）\| `undetermined`（推不出，`from` 或 `to` 为 `null`） |
| `transitions[].reason` | `from` 或 `to` 为 `null` 的原因 |
| `transitions[].clauses` | 子句 ID：`source`（说明源态的 `require`）、`target`（说明目标态的 `ensure`）、`guards`（同一操作的其它 `require`，也必须成立）。原文与位置在 `files[].intents[].clauses[]` |

给单个文件时只有这个文件里的操作，被导入的枚举的状态机可能不全。

| 字段 | 说明 |
|---|---|
| `files[].types[].concept` / `enums[].concept` | `@concept("…")` 的参数，没有时为 `null` |
| `files[].intents[].modifies` | `null`（未写，按 ensure 推断）、`"*"`，或路径数组 |
| `files[].intents[].clauses[]` | 每条子句的稳定 ID（`Intent/label`，无标签时 `Intent/kind[i]`）、`else_reject`、`executability`（`machine` \| `manual`）。`written` 是源码原文，`text` 是规范化的写法（补全括号、解析限定名），两个版本之间比较用 `text` |
| `files[].intents[].examples` | 这个 intent 的 `example` 块个数 |
| `files[].goals[].id` | `@id("…")` 的参数，没有时为 `null`。`name` 是给人看的句子，会改措辞；要跨版本认目标，用 `id` |
| `files[].goals[].kind` / `group` | `@capability("组名")` / `@guardrail("组名")` 的种类与组名；没有标注时都是 `null`，不推测 |
| `files[].goals[].rationale` / `measure` | 没写是 `null`，写了空字符串是 `""` |
| `files[].goals[].realizers[]` | `realized_by` 的每一项在给定路径里指向哪个声明：`kind` 是 `intent` \| `safety` \| `theorem`；`declared_in[]` 是声明的位置。空数组是没有找到（给单个文件时，声明可能在别的文件里），多于一个是重名，这两种情况 `kind` 为 `null` |
| `files[].theorems[]`、`axioms[]`、`examples[]` | `written` 是定理、公理内容的原文；公理是未经证明的假设，展示时要和定理分开；例子的 `given`、`expect` 是 `{path, value}` 数组 |
| `files[].errors` | 解析导入时的错误（`E0010`–`E0014`）；有错误时仍列出能列出的声明 |

---

## `intent.coverage_report`

**来源**：`intent --format json coverage <文件>`

**用途**：评审时扫“哪些维度组合还没被任何规则提到”。

```json
{
  "kind": "intent.coverage_report",
  "schema_version": 1,
  "tool": {
    "name": "intent",
    "version": "0.3.1",
    "commit": "dce1e63"
  },
  "file": "examples/requirements/access-control.intent",
  "coverages": [
    {
      "name": "permission-matrix",
      "total_combinations": 64,
      "covered": 0,
      "uncovered": [
        {
          "resource_state": "normal",
          "role": "Admin",
          "sensitivity": "Public",
          "user_state": "authenticated"
        }
      ],
      "witnessed_by": {}
    }
  ]
}
```

`uncovered[]` 的键是 `coverage` 块里的维度名；`witnessed_by` 的键是组合的文本形式。`covered` 按语法级见证判定（DECISIONS.md 决策 8），是沟通工具，不是证明。

---

## `intent.testspec`

**来源**：`intent --format json testspec <文件>`

**用途**：交给**独立的** LLM 或人写测试（反勾结：写 intent 的与写测试的不是同一个会话，见 LLM.md）。

```json
{
  "kind": "intent.testspec",
  "schema_version": 1,
  "tool": {
    "name": "intent",
    "version": "0.3.1",
    "commit": "dce1e63"
  },
  "file": "examples/acceptance/transfer.intent",
  "intents": [
    {
      "intent": "TransferSafe",
      "lifecycle": "current",
      "params": [
        "sender: Account"
      ],
      "scenarios": [
        {
          "label": "happy-path",
          "clause_ids": [
            "TransferSafe/debit"
          ],
          "executability": "machine",
          "assumptions": [
            "(amount > 0)"
          ],
          "expected": "(sender.balance' == (sender.balance - amount)) && (receiver.balance' == (receiver.balance + amount))"
        }
      ]
    }
  ]
}
```

- `scenarios[].clause_ids`：这个场景行使的子句稳定 ID。
- `scenarios[].executability`：`machine` \| `manual`（量词子句一律 `manual`）。
- 带 `else reject` 的 require，其违反场景的 `expected` 是 `"operation rejected && all state unchanged"`，且为 `machine`。

`scenarios` 是草稿，不能当作断言直接执行。

---

## `intent.diff`

**来源**：`intent --format json diff <旧> <新>`，两边都是文件，或都是目录

**用途**：评审、变更通知：每个操作是变严了、变松了、承诺多了还是少了，还是只换了写法。

给目录时 `mode` 为 `program`，目录下所有 `.intent` 文件算一个程序（同 `check <目录>`）；给文件时为 `file`，比较这个文件和它导入的声明。每个声明只算一次。声明先按“同一文件里的同名”配对，再按“两边都唯一的名字”配对，所以操作挪到别的文件不算一删一增。

```json
{
  "kind": "intent.diff",
  "schema_version": 2,
  "tool": {
    "name": "intent",
    "version": "0.5.0",
    "commit": "09ab783"
  },
  "mode": "program",
  "old": "crates/intent-lang-cli/tests/fixtures/protocol/diff-old",
  "new": "crates/intent-lang-cli/tests/fixtures/protocol/diff-new",
  "goals": [
    {
      "id": null,
      "name": "余额不透支",
      "kind": "guardrail",
      "group": "资金安全",
      "change": "modified",
      "operations": [
        "Upgrade"
      ]
    }
  ],
  "unclaimed_operations": [
    "Freeze"
  ],
  "changes": [
    {
      "kind": "removed",
      "decl_kind": "intent",
      "name": "Freeze",
      "file": "accounts.intent",
      "potentially_breaking": true,
      "details": [
        "- ensure: (a.frozen' == true)"
      ],
      "goals": []
    },
    {
      "kind": "modified",
      "decl_kind": "intent",
      "name": "Upgrade",
      "file": "tiers.intent",
      "potentially_breaking": true,
      "details": [
        "- require: (a.score >= 10)"
      ],
      "goals": [
        "余额不透支"
      ],
      "precondition": {
        "direction": "undetermined",
        "reason": {
          "code": "fields-changed",
          "message": "the old clauses use `a.score`, which the new version does not have; new there: `a.points`"
        }
      },
      "postcondition": {
        "direction": "equivalent"
      },
      "clauses": [
        {
          "change": "removed",
          "id": "Upgrade/earned",
          "clause_kind": "require",
          "text": "(a.score >= 10)",
          "else_reject": false,
          "effect": "undetermined"
        }
      ],
      "reject": {
        "added": [],
        "removed": []
      },
      "frame": {
        "added": [],
        "removed": [],
        "unconstrained": []
      }
    },
    {
      "kind": "modified",
      "decl_kind": "intent",
      "name": "Withdraw",
      "file": "accounts.intent",
      "potentially_breaking": false,
      "details": [
        "- require: (a.balance >= amount) else reject"
      ],
      "goals": [
        "余额不透支"
      ],
      "precondition": {
        "direction": "tighter",
        "excluded": [
          {
            "path": "a.balance",
            "pre": "-1",
            "post": null
          }
        ]
      },
      "postcondition": {
        "direction": "unchanged"
      },
      "clauses": [
        {
          "change": "removed",
          "id": "Withdraw/funds",
          "clause_kind": "require",
          "text": "(a.balance >= amount)",
          "else_reject": true,
          "effect": "implied"
        },
        {
          "change": "added",
          "id": "Withdraw/funds",
          "clause_kind": "require",
          "text": "((a.balance >= amount) && (amount > 0))",
          "else_reject": true,
          "effect": "changes-behavior",
          "example": [
            {
              "path": "a.balance",
              "pre": "0",
              "post": null
            }
          ]
        }
      ],
      "reject": {
        "added": [],
        "removed": []
      },
      "frame": {
        "added": [],
        "removed": [],
        "unconstrained": []
      }
    }
  ],
  "moved": [
    {
      "decl_kind": "intent",
      "name": "Audit",
      "from": "accounts.intent",
      "to": "tiers.intent"
    }
  ],
  "assumed_renames": [
    {
      "enum": "Tier",
      "from": "Gold",
      "to": "GoldTier"
    }
  ],
  "summary": {
    "added": 1,
    "removed": 1,
    "modified": 5,
    "moved": 1,
    "potentially_breaking": 2,
    "operations": {
      "compared": 2,
      "equivalent": 0,
      "undetermined": 1,
      "undetermined_reasons": {
        "fields-changed": 1
      },
      "precondition": {
        "unchanged": 0,
        "equivalent": 0,
        "tighter": 1,
        "looser": 0,
        "stronger": 0,
        "weaker": 0,
        "mixed": 0,
        "undetermined": 1
      },
      "postcondition": {
        "unchanged": 1,
        "equivalent": 1,
        "tighter": 0,
        "looser": 0,
        "stronger": 0,
        "weaker": 0,
        "mixed": 0,
        "undetermined": 0
      },
      "reject_added": 0,
      "reject_removed": 0
    },
    "solver_queries": 10
  }
}
```

`changes[]` 每项是一个有变化的声明，按种类、名字排序：

| 字段 | 说明 |
|---|---|
| `kind` | `added` \| `removed` \| `modified` |
| `decl_kind` | `intent` \| `safety` \| `theorem`（以下合称操作）\| `goal` \| `product` \| `type` \| `enum` \| `function` \| `axiom` \| `coverage` |
| `file` | 声明所在的文件，相对根目录；删除的声明是旧文件，其余是新文件 |
| `potentially_breaking` | 删除；前提变松；承诺变少；有增有减；判断不了；不再要求拒绝；可改动范围扩大而没有 `ensure` 约束它。只换写法、变严、承诺变多、类型与 goal 的修改都不算 |
| `details` | `-` / `+` 开头的行，写明改的是什么（`require`、`realized_by`、`field`、`variant`、`modifies`……） |
| `goals` | 只有操作有：认领它的 goal 名 |

修改过的操作另有：

| 字段 | 说明 |
|---|---|
| `precondition` | 前提（`require`）的方向，见下表 |
| `postcondition` | 结果（`ensure`、`invariant`，以及 `safety`、`theorem` 的内容）的方向，在新旧前提都成立的状态下比较 |
| `clauses[]` | 增删的子句。`effect`：`implied`（另一个版本的子句已经蕴含它，单独增删它不改变行为）\| `changes-behavior`（`example` 是只由它决定的状态）\| `undetermined` |
| `reject` | 规则本身没变、`else reject` 被加上（`added`）或去掉（`removed`）的子句 ID；改了内容的子句按标签配对 |
| `frame` | 可改动的状态路径的增减，`*` 表示全部。`unconstrained` 是新增路径里没有 `ensure` 约束的。frame 不参与 `postcondition` 的判断 |

| `direction` | 用在 | 含义 |
|---|---|---|
| `unchanged` | 两者 | 子句文本相同 |
| `equivalent` | 两者 | 写法变了，含义没变 |
| `tighter` / `looser` | 前提 | 有的状态不再接受 / 接受了更多状态 |
| `stronger` / `weaker` | 结果 | 有的结果不再允许（承诺更多）/ 允许了更多结果（承诺更少） |
| `mixed` | 两者 | 在不同的状态下两个方向都有 |
| `undetermined` | 两者 | 判断不了，`reason` 写明原因 |

`excluded` 是旧版本允许、新版本不允许的一个例子，`admitted` 相反；格式同 `intent.check_report` 的 `counterexample`，只列变化的子句用到的状态。

| `reason.code` | 含义 |
|---|---|
| `fields-changed` | 旧子句用到的状态在新版本里没有了 |
| `type-changed` | 同一个状态的类型变了 |
| `enum-values-changed` | 旧子句用到的枚举值没有了，新子句用了新出现的枚举值，可能是同一个值改了名字 |
| `no-common-state` | 没有状态同时满足新旧前提，结果无从比较 |
| `solver-limit` | 求解器在限额内没有答案。限额按求解器的资源计数，不随机器快慢变化 |
| `unsupported` | 求解器编码不支持的写法（函数调用、对结构体的量词等） |
| `old-contradictory` | 不是判断不了：旧的结果自相矛盾，不允许任何结果，所以 `direction` 是 `weaker` |

`goals[]` 把有变化的操作归到它们实现的 goal 下（`id` 取自 `@id("…")`，两个版本 `id` 相同就是同一个 goal，改名显示为 `modified`；一个操作可以出现在多个 goal 里，明细只在 `changes[]` 里有一份）。`kind` 与 `group` 取自 `@capability("…")` / `@guardrail("…")`；`change` 是 goal 自己的变化：`unchanged` \| `added` \| `removed` \| `modified`。新旧两版的 `realized_by` 都算。没有 goal 认领的操作在 `unclaimed_operations`。

`moved[]` 是只换了文件、内容没变的声明。`assumed_renames[]` 是被当作改名处理的枚举值：枚举值的个数没变，同一位置上新旧名字一个包含另一个（`Rejected` → `DispatchRejected`）。这是报告里唯一的假设。

`summary.operations` 统计修改过的操作：`compared`、`equivalent`（只换了写法）、`undetermined`（前提或结果至少一项判断不了）、两部分各方向的个数，以及 `undetermined_reasons`（原因 → 次数）。

**从 `schema_version` 1 升级**：`old_file` / `new_file` 改为 `old` / `new`；`changes[].classification`（`loosened` / `tightened` / `reshaped`）由 `precondition`、`postcondition` 取代；`potentially_breaking` 不再计入变严与只换写法的修改。

---

## `intent.impact`

**来源**：`intent --format json impact <旧> <新>`，两边都是文件，或都是目录

**用途**：PR 描述里列出受影响的目标与覆盖维度。

```json
{
  "kind": "intent.impact",
  "schema_version": 2,
  "tool": {
    "name": "intent",
    "version": "0.5.0",
    "commit": "09ab783"
  },
  "mode": "program",
  "old": "crates/intent-lang-cli/tests/fixtures/protocol/diff-old",
  "new": "crates/intent-lang-cli/tests/fixtures/protocol/diff-new",
  "diff": {
    "goals": [
      {
        "id": null,
        "name": "余额不透支",
        "kind": "guardrail",
        "group": "资金安全",
        "change": "modified",
        "operations": [
          "Upgrade"
        ]
      }
    ],
    "unclaimed_operations": [
      "Freeze"
    ],
    "changes": [
      {
        "kind": "removed",
        "decl_kind": "intent",
        "name": "Freeze",
        "file": "accounts.intent",
        "potentially_breaking": true,
        "details": [
          "- ensure: (a.frozen' == true)"
        ],
        "goals": []
      },
      {
        "kind": "modified",
        "decl_kind": "intent",
        "name": "Upgrade",
        "file": "tiers.intent",
        "potentially_breaking": true,
        "details": [
          "- require: (a.score >= 10)"
        ],
        "goals": [
          "余额不透支"
        ],
        "precondition": {
          "direction": "undetermined",
          "reason": {
            "code": "fields-changed",
            "message": "the old clauses use `a.score`, which the new version does not have; new there: `a.points`"
          }
        },
        "postcondition": {
          "direction": "equivalent"
        },
        "clauses": [
          {
            "change": "removed",
            "id": "Upgrade/earned",
            "clause_kind": "require",
            "text": "(a.score >= 10)",
            "else_reject": false,
            "effect": "undetermined"
          }
        ],
        "reject": {
          "added": [],
          "removed": []
        },
        "frame": {
          "added": [],
          "removed": [],
          "unconstrained": []
        }
      },
      {
        "kind": "modified",
        "decl_kind": "intent",
        "name": "Withdraw",
        "file": "accounts.intent",
        "potentially_breaking": false,
        "details": [
          "- require: (a.balance >= amount) else reject"
        ],
        "goals": [
          "余额不透支"
        ],
        "precondition": {
          "direction": "tighter",
          "excluded": [
            {
              "path": "a.balance",
              "pre": "-1",
              "post": null
            }
          ]
        },
        "postcondition": {
          "direction": "unchanged"
        },
        "clauses": [
          {
            "change": "removed",
            "id": "Withdraw/funds",
            "clause_kind": "require",
            "text": "(a.balance >= amount)",
            "else_reject": true,
            "effect": "implied"
          },
          {
            "change": "added",
            "id": "Withdraw/funds",
            "clause_kind": "require",
            "text": "((a.balance >= amount) && (amount > 0))",
            "else_reject": true,
            "effect": "changes-behavior",
            "example": [
              {
                "path": "a.balance",
                "pre": "0",
                "post": null
              }
            ]
          }
        ],
        "reject": {
          "added": [],
          "removed": []
        },
        "frame": {
          "added": [],
          "removed": [],
          "unconstrained": []
        }
      }
    ],
    "moved": [
      {
        "decl_kind": "intent",
        "name": "Audit",
        "from": "accounts.intent",
        "to": "tiers.intent"
      }
    ],
    "assumed_renames": [
      {
        "enum": "Tier",
        "from": "Gold",
        "to": "GoldTier"
      }
    ],
    "summary": {
      "added": 1,
      "removed": 1,
      "modified": 5,
      "moved": 1,
      "potentially_breaking": 2,
      "operations": {
        "compared": 2,
        "equivalent": 0,
        "undetermined": 1,
        "undetermined_reasons": {
          "fields-changed": 1
        },
        "precondition": {
          "unchanged": 0,
          "equivalent": 0,
          "tighter": 1,
          "looser": 0,
          "stronger": 0,
          "weaker": 0,
          "mixed": 0,
          "undetermined": 1
        },
        "postcondition": {
          "unchanged": 1,
          "equivalent": 1,
          "tighter": 0,
          "looser": 0,
          "stronger": 0,
          "weaker": 0,
          "mixed": 0,
          "undetermined": 0
        },
        "reject_added": 0,
        "reject_removed": 0
      },
      "solver_queries": 10
    }
  },
  "affected_goals": [
    "余额不透支"
  ],
  "affected_coverages": []
}
```

`diff` 是同样输入的 `intent.diff` 正文。`affected_goals` 来自 `goal.realized_by` 的反向索引，只算被删除和含义有变（或判断不了）的操作，只换写法的不算；`affected_coverages` 来自 `coverage` 维度值与变更子句文本的交集。

---

## `intent.explanation`

**来源**：`intent --format json explain <文件> <名字>`

**用途**：给非工程人员看的自然语言说明。

```json
{
  "kind": "intent.explanation",
  "schema_version": 1,
  "tool": {
    "name": "intent",
    "version": "0.3.1",
    "commit": "dce1e63"
  },
  "file": "examples/requirements/billing.intent",
  "target": "Transfer",
  "subject_kind": "intent",
  "plain_english": "Intent `Transfer` describes the operation that takes sender: Account, receiver: Account, amount: Int and constrains its behavior via 8 claus…",
  "satisfying_example": "(run `intent check` and inspect Z3 model — automated witnesses pending)",
  "violating_example": "(violation witness requires running with --counterexample flag)",
  "clauses": [
    {
      "kind": "precondition",
      "formal": "(amount > 0)",
      "natural": "(amount > 0)"
    }
  ]
}
```

`natural` 用模板翻译（`==>` → implies 等），不调用 LLM：解释器与生成器不能是同一个系统。

---

## `intent.trace_report`

**来源**：`intent --format json trace <文件> [--facts <facts.md>]`

**用途**：审计逆向出来的 intent 与它所依据的事实清单：哪些已确认的事实没有变成子句，哪些引用悬空或未确认。

```json
{
  "kind": "intent.trace_report",
  "schema_version": 1,
  "tool": {
    "name": "intent",
    "version": "0.3.1",
    "commit": "dce1e63"
  },
  "intent_file": "plc4x.intent",
  "facts_file": "plc4x.facts.md",
  "parsed": {
    "BEH": 38,
    "SUS": 4,
    "UNK": 2
  },
  "parsed_total": 44,
  "statuses": {
    "confirmed": 38,
    "draft": 6
  },
  "confirmed_without_clause": [],
  "undecided_suspicions": [
    {
      "id": "F-P4X-SUS-001",
      "kind": "sus",
      "status": "draft",
      "status_raw": "draft",
      "statement": "ConnectionBase.getMetadata() 默认 isRead/Write/Subscribe/BrowseSupported 均返回 true，与驱动实际能力可能不符",
      "line": 368
    }
  ],
  "dangling_references": [],
  "references_not_confirmed": [],
  "parse_warnings": []
}
```

`parsed` 与 `statuses` 的键分别是事实的种类与评审状态。

---

## `intent.acceptance_manifest`

**来源**：`intent accept gen <文件> [--binding <toml>]... [--out <目录>]`，每份绑定写到 `<目录>/<绑定名>/acceptance_manifest.json`

**用途**：生成的测试与子句的对照表；`accept run` 读它归并结果。测试的断言消息里带 `clause <ID>`，失败可以归属到子句。

`adapter` 是 `python-pytest`、`go-test` 或 `rust-cargo`；`test_file` 是生成的测试文件（Python 写在 `<目录>/<绑定名>/`，Go 写进绑定 `meta.target` 指向的包目录，Rust 写进 crate 的 `tests/`）；`tests[].name` 是测试运行器报告的名字；`binding_name` 取绑定的 `meta.name`，没写时是绑定文件名。

`conditions[]` 列出每条机器检查的带条件子句（`A ==> B`）。`branches[]` 是条件成立的每一种方式，条件里每个 `||` 的两边各一种；`tests` 是初始状态让它成立的测试，`tests_apart` 是其中该子句的其它方式都不成立的测试（需求不允许单独成立时不作要求），`undetermined_tests` 是从初始状态看不出的测试（条件用到操作之后的值，或 `construct` 没有设置的字段）：这些测试运行时把条件成没成立记下来，`accept run` 据此统计。`apart_from` 是需求允许在它成立时不成立的其它方式（下标）。`manual_items[].gap` 是原因代码，取值见 `intent.acceptance_report`；`intents_without_example` 是没写例子的 intent（`@asis` 除外）。`reach` 为 `reachable`、`unreachable`（满足所有 `require` 时条件不可能成立）、`contradictory`（条件成立时各子句的要求互相矛盾）或 `unknown`，后三种有 `reason`。

```json
{
  "kind": "intent.acceptance_manifest",
  "schema_version": 1,
  "tool": {
    "name": "intent",
    "version": "0.5.0",
    "commit": "4442fa2"
  },
  "intent_file": "examples/acceptance/retention/retention.intent",
  "binding_file": "examples/acceptance/retention/retention.intent.bind.toml",
  "binding_name": "python",
  "adapter": "python-pytest",
  "test_file": "intent-accept/python/test_acceptance.py",
  "tests": [
    {
      "name": "test_Reclaim__example_0_____",
      "scenario": "example[0]",
      "clause_ids": [
        "Reclaim/example[0]"
      ],
      "expect_reject": false
    }
  ],
  "manual_items": [],
  "machine_clause_ids": [
    "Reclaim/due"
  ],
  "conditions": [
    {
      "clause_id": "Reclaim/due",
      "branches": [
        {
          "condition": "((b.expired && (b.pinned == false)) && (b.failed == false))",
          "reach": "reachable",
          "apart_from": [],
          "tests": [
            "test_Reclaim__example_0_____"
          ],
          "tests_apart": [
            "test_Reclaim__example_0_____"
          ],
          "undetermined_tests": []
        }
      ]
    }
  ],
  "goal_clauses": {
    "到期的备份要清理，被钉住或校验失败的绝不能删": [
      "Reclaim/fresh"
    ]
  },
  "intents_without_example": []
}
```


---

## `intent.acceptance_report`

**来源**：`intent --format json accept run <文件> [--binding <toml>]... [--coverage <junit.xml|json>]... [--out <目录>] [--gate strict|lenient]`，同时写到 `<目录>/acceptance_report.json`

**用途**：验收判定的证据。报告的主语是需求子句和 goal，不是测试函数。一份报告对应一个 intent 文件，可以合并多个来源：每份绑定生成的测试（例如进程内一份、黑盒一份），以及手写测试的外部覆盖。

```json
{
  "kind": "intent.acceptance_report",
  "schema_version": 2,
  "tool": {
    "name": "intent",
    "version": "0.7.0",
    "commit": "658bce1"
  },
  "file": "examples/acceptance/retention/retention.intent",
  "sources": [
    {
      "kind": "binding",
      "name": "python",
      "file": "examples/acceptance/retention/retention.intent.bind.toml",
      "adapter": "python-pytest",
      "tests_run": 4,
      "machine_clauses": 6,
      "manual_items": 0
    },
    {
      "kind": "external",
      "name": "e2e",
      "file": "crates/intent-lang-cli/tests/fixtures/protocol/coverage.json",
      "format": "json",
      "results": 1,
      "untagged": 0
    }
  ],
  "clauses": [
    {
      "id": "Reclaim/due",
      "status": "passed",
      "gap": null,
      "failure": null,
      "scenarios": 4,
      "exercised": 1,
      "condition": {
        "branches": [
          {
            "condition": "((b.expired && (b.pinned == false)) && (b.failed == false))",
            "status": "exercised",
            "exercised": 1
          }
        ]
      },
      "sources": [
        {
          "source": "python",
          "status": "passed",
          "gap": null,
          "failure": null,
          "scenarios": 4,
          "exercised": 1
        }
      ]
    }
  ],
  "goals": [
    {
      "name": "到期的备份要清理，被钉住或校验失败的绝不能删",
      "machine": {
        "passed": 4,
        "failed": 0,
        "total": 4
      },
      "manual": {
        "confirmed": 0,
        "pending": 0
      }
    }
  ],
  "summary": {
    "passed": 6,
    "failed": 0,
    "unexercised": 0,
    "blocked": 0,
    "skipped": 0,
    "manual_pending": 0,
    "tests_run": 4,
    "tests_errored": 0,
    "conditions": {
      "clauses": 4,
      "clauses_unexercised": 0,
      "clauses_undetermined": 0,
      "branches": 5,
      "branches_exercised": 5,
      "branches_unexercised": 0,
      "branches_unreachable": 0,
      "branches_contradictory": 0,
      "branches_undetermined": 0,
      "tests_added": 2
    },
    "gaps": {},
    "intents_without_example": []
  },
  "gate": {
    "mode": "strict",
    "expect": "pass",
    "verdict": "pass"
  }
}
```

`sources[]` 列出结果的来源。`kind: binding` 是一份绑定：`adapter`、`tests_run`，以及 `machine_clauses`（生成了测试的子句数）与 `manual_items`（人工项数），两者之比就是该适配器能机器检查的比例。`kind: external` 是一份外部覆盖：`format`（`junit` | `json`）、`results`（带子句标签的结果数）、`untagged`（JUnit 里没有子句标签、被忽略的用例数）。

`clauses[].sources[]` 是每个来源对这条子句的结论（`source`、`status`、`scenarios`，失败时有 `failure`、`detail`、`scenario`，人工项与阻塞有 `reason`）；`clauses[].status` 是合并结果：任一来源看到违反即 `failed`；否则任一来源的测试出了错（`blocked` 且 `failure` 非空）即 `blocked`，别的来源通过也盖不住它；否则任一来源通过即 `passed`（一份绑定里是人工项、另一份里机器通过，算已覆盖）；否则依次是 `unexercised`、`blocked`（更早的断言先失败）、`skipped`、`manual-pending`。`failure`、`detail`、`scenario`、`reason` 取自决定合并结果的第一个来源。

`scenarios` 是求值过这条子句的场景数；`exercised` 是其中子句的条件成立的场景数，没有条件的子句等于 `scenarios`。条件不成立时 `A ==> B` 自动为真，这样的场景什么也没检查到。条件用到操作之后的值时，由测试在运行中记录成没成立。没有场景确定成立、又有场景没留下记录时 `exercised` 为 `null`，状态仍按场景结果给出，`gap` 为 `condition-unknown`，`summary.conditions.clauses_undetermined` 计数。外部覆盖的用例一律算行使过。

| `clauses[].status` | 含义 | 算作通过 |
|---|---|---|
| `passed` | 行使这条子句的所有场景都通过 | 是 |
| `failed` | 至少一个场景里看到实现违反了它（`failure.origin` 为 `violation`；`detail`、`scenario` 定位） | — |
| `unexercised` | 场景都通过，但子句的条件在其中从没成立过，等于没有检查（`reason` 写明是缺例子，还是需求本身让条件不可能成立） | 否 |
| `blocked` | 没有结论，绝不显示为通过：该检查它的测试自己出了错（`failure` 非空），或从未被求值（同一测试里更早的断言先失败了），或只在条件不成立的场景里求值过 | 否 |
| `skipped` | 只有被跳过的外部用例声称覆盖它 | 否 |
| `manual-pending` | 不能机器检查，进人工清单 | 否 |

`failure` 说明测试为什么没通过（`clauses[]` 与 `sources[]` 都有，没有失败时为 `null`）：

```text
"failure": {
  "origin": "error",
  "stage": "construct",
  "test": "test_Reserve__happy",
  "message": "KeyError: 'sold'",
  "location": "docs/protocol/samples/acceptance/origin/seats_demo.py:37"
}
```

| `origin` | 含义 | 子句的 `status` / `gap` |
|---|---|---|
| `violation` | 操作执行了，观察到的结果违反子句：该拒绝的没有拒绝、拒绝了但状态变了、读回来的值不对 | `failed` / `violated` |
| `error` | 测试自己出了错，没有检查到子句 | `blocked` / `errored`；测试没有执行时是 `not-run`，`stage` 为 `null` |
| `unknown` | 测试失败了，但没有说明是上面哪一种 | `blocked` / `unattributed` |

`stage` 是测试当时走到哪一步，三个适配器相同：

| `stage` | 在做什么 | 出错时先查 |
|---|---|---|
| `setup`、`teardown` | 夹具的 `setup`、`teardown` | 环境、夹具 |
| `construct` | 造初始数据（`types.*.construct`） | 绑定、装配代码 |
| `read-before`、`read-after` | 操作之前、之后读状态（`state.*.read`） | 绑定、装配代码 |
| `call` | 调用操作（`ops.*.call`） | `origin` 为 `error`：实现崩溃，或返回了没有声明为拒绝的错误；为 `violation`：该拒绝的没有拒绝 |
| `check` | 在读回来的值上计算子句 | `violation`：实现；`error`：读回来的值类型不对 |

`location` 是抛出错误的位置 `<文件>:<行>`（Rust 还有列），相对当前目录，在当前目录之外时只有文件名；违反与返回的错误没有这一项，为 `null`。归因依据是测试运行时自己留下的记录，不看退出码，也不看异常的文字。合法的输入被拒绝时，照样读出操作之后的状态来检查：状态没有变成规定的样子，就是相应 `ensure` 的违反，`reason` 说明请求被拒绝了；状态恰好都满足时，是 `call` 阶段的 `error`。

**红灯只认 `violation`。** 下游要证明“实现之前目标子句确实不成立”，条件是 `schema_version` 为 `2`、`status` 为 `failed`、`gap` 为 `violated`，并且 `failure.origin` 为 `violation`。四项缺一不可；读到不认识的取值按“不是红灯”处理。没有报告、退出码非零、报告里只有别的子句失败，都不是这条子句的红灯。

`clauses[].condition.branches[]`（只有带条件的子句有）是条件成立的每一种方式：`exercised` 是求值过、且只有这一种方式成立的场景数（需求不允许单独成立时，成立就算）；`status` 为：

| `status` | 含义 |
|---|---|
| `exercised` | 至少一个场景 |
| `unexercised` | 没有场景 |
| `unreachable` | 满足所有 `require` 时不可能成立，多半是需求写错了 |
| `contradictory` | 它成立时各子句的要求互相矛盾 |
| `undetermined` | 从初始状态看不出，运行时也没有记录 |

只要有一种方式行使过，子句就可以是 `passed`；其余方式看这里。`summary.conditions` 是合计：带条件的子句数（`clauses`）、从没行使过与看不出的子句数、各状态的方式数，以及为了让条件成立而生成的测试数（`tests_added`）。

`gap` 说明为什么还不能说这条子句成立，确实成立时为 `null`。它决定下一步做什么；`reason` 是给人看的说明，措辞会变。`summary.gaps` 是各代码的条数，要不要因此拦下由项目决定。

| `gap` | 含义 | 出路 |
|---|---|---|
| `violated` | 观察到实现违反了它 | 修实现 |
| `errored` | 该检查它的测试自己出了错 | 看 `failure.stage` |
| `unattributed` | 外部用例失败了，没说明是不是违反了它 | 让用例写明（见下） |
| `no-binding` | 绑定里没有这个操作 | 写 `ops` |
| `manual-by-decision` | 绑定用 `[manual.X]` 留给人工 | 人工确认 |
| `not-observable` | 绑定读不到子句用到的状态，或没写拒绝长什么样 | 补 `state` / `reject_signal` |
| `not-translatable` | 子句或它需要的值在测试语言里写不出来 | 手写测试，用 `--coverage` 并入 |
| `quantified` | 带量词的子句不做机器检查 | 同上 |
| `no-scenario` | 求不出测试的初始状态 | 写 `example` |
| `not-run` | 生成的测试没有执行 | 查运行环境 |
| `blocked` | 更早的断言先失败了 | 先修前面的失败 |
| `skipped` | 只有被跳过的外部用例声称覆盖它 | 让用例真正跑起来 |
| `condition-unexercised` | 条件在场景里从没成立 | 写一个让它成立的 `example` |
| `condition-unreachable` | 满足所有 `require` 时条件不可能成立 | 多半是需求写错了 |
| `condition-contradictory` | 条件成立时各子句的要求互相矛盾 | 改需求 |
| `condition-unknown` | 不知道条件成没成立、能不能成立 | 手写测试 |

`summary.intents_without_example` 列出需求里没有写 `example` 的 intent。这是规格的缺口，不是子句的结论：它们的子句仍可能由求解出的场景检查过。

特殊 ID：`<Intent>/frame`（frame 断言）、`<Intent>/example[i]`（例子期望）。

门禁：默认 `strict`。`failed`、`blocked` 或 `summary.tests_errored`（自己出错或没有执行的生成测试数，`gate.errored_tests` 列出它们，只在非空时出现）大于 0 时，两种模式的 `verdict` 都是 `fail`、退出码 1。此外 `strict` 下 `manual_pending`、`skipped` 或 `unexercised` 大于 0 也是 `fail`，`lenient` 下是 `pass-with-pending`。

`--expect fail`（`gate.expect: fail`）用于先写测试、后实现的规约流程：测试在实现之前生成，此刻应当全部看到违反。至少有一个生成的测试、且每一个都看到子句被违反时 `verdict` 为 `pass`；否则为 `fail`，`gate.unexpected_passes` 列出已经通过的测试（`<绑定名>:<测试名>`，只在非空时出现），`gate.errored_tests` 列出自己出错的测试。外部覆盖与人工项不参与这一判定，子句的 `status` 照常如实报告。被测接口要先存在，占位写成什么也不做、正常返回（Python `pass`、Go `return nil`、Rust `Ok(())`）；抛异常、`panic`、`todo!()` 的占位什么行为也没有表现出来，不算红灯。“什么也不做”本来就满足的子句（例如“被钉住的不删”）在占位上就会通过，列在 `unexpected_passes` 里：要接受这种情况，不看退出码，逐条子句判断目标子句是不是红灯。

基础设施错误（测试运行器缺失或编译失败、绑定非法、外部覆盖的标签悬挂、需求加载或类型检查失败）退出码 2，`--format json` 时 stdout 是一个 `intent.error`。此时没有报告：`<目录>/acceptance_report.json` 在开始时就删掉了，不会留下上一次的。

**从 `schema_version` 1 升级**：`status` 多一个取值 `unexercised`，此前这些子句是 `passed`；`summary` 多 `unexercised` 与 `conditions`；`clauses[]` 与 `sources[]` 多 `exercised`。

**从 0.6.0 升级**：0.6.0 及更早的报告没有 `failure`。那时任何没通过的测试都记成 `failed` / `violated`，包括测试准备出错，所以它们的 `failed` 来源不明：可以照旧当作门禁没有通过，不能当作红灯，需要时用新版重跑。有没有 `failure` 这个键就能分辨（新版没有失败时也写成 `null`）。`schema_version` 仍是 `2`：字段只增不减，只读旧字段的下游不会把出错误认成违反，因为它们现在是早已有的 `blocked`。`schema_version` 为 `1` 的报告同样不能当作红灯；更高的版本不认识就拒绝。

下游按这个次序升级：

1. 先让读报告的一侧按上面的四项条件判断红灯，并把没有 `failure` 的报告当作来源不明。新旧报告都读得了，可以先合并；
2. 换成写 `failure` 的 `intent`（0.7.0 起），连同它的绑定技能一起换：红灯一步的占位从抛异常、`panic`、`todo!()` 改成什么也不做、正常返回；
3. 再让手写测试的结果带 `origin`、`stage`。0.6.0 及更早的 `intent` 遇到这两个字段会报错，退出码 2；
4. 用旧版得到的红灯证据重跑，不改写、不追认。重跑前分不出哪些是真的违反。

每份绑定的清单写在 `<目录>/<绑定名>/acceptance_manifest.json`，绑定名取 `meta.name`（没写时是绑定文件名），多份绑定的名字必须不同。

### 外部覆盖（`--coverage`）

手写测试（模拟、系统场景、浏览器测试）按子句 ID 打标签后，结果并进同一份报告。两种输入：

- JUnit XML（`.xml`）：用例的 `<property name="intent" value="<子句 ID>"/>` 声明它覆盖的子句，可以有多个。pytest 用 `record_property("intent", "<子句 ID>")`；Playwright 的 JUnit reporter 会把 `type` 为 `intent` 的 annotation 写成这样的 property。没有标签的用例只计数。
- JSON（`.json`），格式如下；`source` 可省略，省略时用文件名；`status` 是 `passed` | `failed` | `skipped`，`detail` 是失败原因，`origin`、`stage` 说明失败的性质（取值同上，可省略）。

```text
{
  "kind": "intent.external_coverage",
  "source": "e2e",
  "results": [
    { "clause": "TransferSafe/debit", "test": "test_transfer_end_to_end", "status": "passed" },
    { "clause": "TransferSafe/funds", "test": "test_overdraft", "status": "failed", "origin": "violation", "detail": "accepted an overdraft" }
  ]
}
```

手写测试失败，不说明子句被违反：可能是数据没造好，也可能是同一个用例里别的断言。用例自己要说明，否则这条子句是 `blocked` / `unattributed`，门禁不通过，但不算违反：

- JUnit：断言之前写 `<property name="intent.violated" value="<子句 ID>"/>`（pytest 里在判断出违反时 `record_property("intent.violated", "<子句 ID>")`，再让断言失败）。用例失败时，这条子句是违反，用例标的其它子句是 `blocked`。runner 报成 `<error>` 的用例是 `error`。
- JSON：`"origin": "violation"`，或 `"error"`（可带 `stage`）。

标签必须是需求里存在的 ID（子句 ID、`<Intent>/frame`、`<Intent>/example[i]`）。指向不存在的子句的标签是 `B0008` 错误：`accept check --coverage` 报出它，`accept run` 在生成任何测试之前以退出码 2 停下。

---

## `intent.exploration`

**来源**：`intent --format json explore <文件> [--config <toml>] [--without <子句 ID>]...`，设定默认是 `<文件>.explore.toml`

**用途**：规格阶段找操作之间的问题：消息乱序、重发、丢失、断线时，有没有一个操作序列会破坏安全规则。

```json
{
  "kind": "intent.exploration",
  "schema_version": 1,
  "tool": {
    "name": "intent",
    "version": "0.5.0",
    "commit": "fd19383"
  },
  "file": "examples/explore/estop/estop.intent",
  "config": "examples/explore/estop/estop.intent.explore.toml",
  "fingerprint": "sha256:6344b66b91c353d40eb9b65ba62ed3c785b3d0161372384e864a8b025b06610b",
  "bounds": {
    "max_depth": 9,
    "max_states": 200000
  },
  "verdict": "violated",
  "reason": null,
  "complete": true,
  "limits_hit": [
    "actions.PressRelease.max"
  ],
  "faults_off": [
    "channels.control.drops"
  ],
  "without": [
    "ApplyControl/newer"
  ],
  "not_modeled": [],
  "objects": {
    "console1": "Console",
    "console2": "Console",
    "device1": "Device",
    "device2": "Device"
  },
  "properties": [
    {
      "rule": "StopIsNotUndone/invariant[0]",
      "text": "((((d.id == c.target) && c.wantsStop)) ==> d.stopped)",
      "scope": "quiescent",
      "violated": true,
      "checked": 155
    }
  ],
  "counterexamples": [
    {
      "kind": "property",
      "rule": "LastCommandWins/invariant[0]",
      "text": "((d.id == c.target) ==> (d.stopped == c.wantsStop))",
      "objects": {
        "c": "console1",
        "d": "device1"
      },
      "initial": [
        {
          "path": "console1.target",
          "value": "1"
        }
      ],
      "steps": [
        {
          "n": 1,
          "kind": "action",
          "operation": "PressStop",
          "channel": null,
          "objects": {
            "c": "console1",
            "m": "control#1"
          },
          "inputs": [],
          "message": null,
          "sent": {
            "label": "control#1",
            "fields": [
              {
                "path": "device",
                "value": "1"
              }
            ]
          },
          "repeats": false,
          "rejected_by": [],
          "changes": [
            {
              "path": "console1.seq",
              "pre": "0",
              "post": "1"
            }
          ],
          "pending": [
            "control#1"
          ]
        },
        {
          "n": 3,
          "kind": "deliver",
          "operation": "ApplyControl",
          "channel": "control",
          "objects": {
            "d": "device1",
            "m": "control#2"
          },
          "inputs": [],
          "message": {
            "label": "control#2",
            "fields": [
              {
                "path": "device",
                "value": "1"
              }
            ]
          },
          "sent": null,
          "repeats": false,
          "rejected_by": [],
          "changes": [
            {
              "path": "device1.lastSeq",
              "pre": "0",
              "post": "2"
            }
          ],
          "pending": [
            "control#1"
          ]
        }
      ]
    }
  ],
  "stats": {
    "states": 1384,
    "transitions": 3612,
    "depth": 9,
    "quiescent_states": 155,
    "operations": {
      "ApplyControl": {
        "applied": 2858,
        "rejected": 0
      },
      "PressRelease": {
        "applied": 258,
        "rejected": 0
      },
      "PressStop": {
        "applied": 568,
        "rejected": 0
      }
    }
  }
}
```

`fingerprint` 是需求（含导入的文件）与设定内容的 SHA-256：相同才是同一份模型。`bounds` 是设定的搜索范围，`without` 是这次故意去掉的子句。

| `verdict` | 含义 | 退出码 |
|---|---|---|
| `violated` | 找到反例 | 1 |
| `none-found` | 界内没有找到。只对这份设定成立，不等于安全 | 0 |
| `resource-exhausted` | 状态数到了 `max_states`，搜索没有做完 | 2 |
| `unsupported` | 模型里有推演不了的写法或设定有错，`reason` 写明是哪条 | 2 |

| 字段 | 说明 |
|---|---|
| `complete` | 设定允许的状态是否全部走到。为 `false` 时是被 `max_depth` 或 `max_states` 截断 |
| `limits_hit[]` | 挡住过搜索的上限，如 `actions.PressStop.max`、`channels.control.capacity`、`max_depth` |
| `faults_off[]` | 设定里没有打开的故障，这份结果没有说它们会怎样 |
| `not_modeled[]` | 需求里有、设定没有用到的 intent |
| `properties[]` | 检查的规则。`scope`：`always`（每一步之后）\| `quiescent`（没有消息在路上、没有断线、没有待执行的重连操作时）。`checked` 是检查过的次数，为 0 表示从没检查过，不算通过 |
| `counterexamples[]` | 每条规则最短的一个，短的在前。`kind`：`property`（规则被违反）\| `unspecified`（消息到了，操作的 `require` 不成立，又没有写 `else reject`）\| `no-outcome`（前提成立，但没有结果能满足全部 `ensure`） |
| `counterexamples[].objects` | 规则的参数各是哪个对象 |
| `counterexamples[].initial[]`、`steps[].changes[]` | 初始状态，以及每一步改变的字段（`对象名.字段`） |
| `steps[].kind` | `action`（有人发起操作）\| `deliver`（消息送到）\| `drop`（消息丢失）\| `disconnect` \| `reconnect` \| `resync`（重连后必须执行的操作） |
| `steps[].message`、`sent` | 这一步送到（或丢失）的消息、发出的消息。`label` 是 `通道#第几条`；`repeats` 为 `true` 表示这条消息之后还会再到一次 |
| `steps[].rejected_by[]` | 不成立的 `else reject` 子句；操作被拒绝，状态不变 |
| `steps[].pending[]` | 这一步之后还在路上的消息 |
| `stats.operations` | 每个操作执行与被拒绝的次数。`applied` 为 0 的操作从没执行过，多半是设定的问题 |

设定文件的写法见 [RFC](../rfc-bounded-exploration.md) D1。

---

## `intent.replay`

**来源**：`intent --format json replay <intent.exploration 的 JSON> [--binding <toml>] [--rule <规则 ID>] [--out <目录>]`，绑定默认是 `<文件>.bind.toml`

**用途**：把推演找到的反例放到真实实现上逐步执行，看实现是不是也会坏；修好之后用同一条轨迹确认。

```json
{
  "kind": "intent.replay",
  "schema_version": 1,
  "tool": {
    "name": "intent",
    "version": "0.5.0",
    "commit": "fd19383"
  },
  "file": "examples/explore/estop/estop.intent",
  "binding": "examples/explore/estop/estop.intent.bind.toml",
  "adapter": "python-pytest",
  "fingerprint": "sha256:6344b66b91c353d40eb9b65ba62ed3c785b3d0161372384e864a8b025b06610b",
  "without": [
    "ApplyControl/newer"
  ],
  "replays": [
    {
      "rule": "LastCommandWins/invariant[0]",
      "verdict": "not-reproduced",
      "reason": null,
      "holds": true,
      "violated_at": null,
      "first_divergence": {
        "step": 4,
        "path": "outcome",
        "expected": "applied",
        "observed": "rejected"
      },
      "unobserved": [],
      "initial": [
        {
          "path": "console1.seq",
          "value": "0"
        }
      ],
      "steps": [
        {
          "n": 1,
          "kind": "action",
          "operation": "PressStop",
          "expected_outcome": "applied",
          "observed_outcome": "applied",
          "observed": [
            {
              "path": "console1.seq",
              "value": "1"
            }
          ]
        }
      ]
    }
  ]
}
```

需求与设定的内容和 `fingerprint` 对不上时不执行，要重新推演。不写 `--rule` 时回放全部 `property` 反例，`replays[]` 每条一份。`without` 照抄推演结果：不为空时，轨迹来自故意去掉规则的需求，正确的实现本来就该和它分歧。

| `verdict` | 含义 |
|---|---|
| `reproduced` | 实现走完轨迹，规则被违反；`violated_at` 是第几步之后 |
| `not-reproduced` | 实现走完轨迹，规则成立。只说明这条轨迹上没有问题 |
| `unsupported` | 绑定执行不了或读不到需要的状态，`reason` 写明缺什么。例如轨迹里有断线，绑定却没有 `[environment]` |
| `error` | 没有走完：初始数据没造好（`reason` 以 `the replay could not be set up` 开头），或实现中途抛出了不是拒绝信号的错误。不说明规则被违反 |

| 字段 | 说明 |
|---|---|
| `holds` | 用实现的观察值重新计算的规则真假；没有结论时为 `null` |
| `first_divergence` | 实现第一次和轨迹不一致的地方：`step`（0 是起点）、`path`（字段，或 `outcome` 表示执行还是拒绝）、`expected`、`observed`。没有分歧为 `null`。分歧本身不是错误，之后的步骤照样执行 |
| `unobserved[]` | 绑定读不到、所以没有比较的字段 |
| `initial[]`、`steps[].observed[]` | 从实现读回的全部字段。都是实测值，不用模型的值代替 |
| `steps[].expected_outcome`、`observed_outcome` | `applied` \| `rejected`；不是操作的步骤为 `null` |

消息的先后、重发、丢失由回放程序控制：没有交给实现就是没送到。断线与重连要实现配合，在绑定里写：

```toml
[environment]
disconnect = "demo.cut({channel})"
reconnect = "demo.mend({channel})"
```

生成的程序执行后移到 `<out>/<绑定名>/`，以 `.txt` 结尾，不留在实现的测试目录里。

---

## `intent.binding_check`

**来源**：`intent --format json accept check <文件> [--binding <toml>] [--coverage <junit.xml|json>]... [--strict]`

**用途**：不生成、不执行，只核对绑定文件与需求是否还对得上。需求改名或拆分后，旧名字会在绑定里变成死条目，新名字的 intent 因为没有操作绑定而变成人工项；两头都不报错，验收覆盖就悄悄缩水。`accept gen` / `accept run` 在生成前也跑这项检查，有错误时退出码 2。

```json
{
  "kind": "intent.binding_check",
  "schema_version": 1,
  "tool": {
    "name": "intent",
    "version": "0.3.1",
    "commit": "dce1e63"
  },
  "file": "examples/acceptance/transfer.intent",
  "binding": "crates/intent-lang-cli/tests/fixtures/protocol/transfer-dead.bind.toml",
  "strict": true,
  "findings": [
    {
      "level": "error",
      "code": "B0001",
      "entry": "ops.NoSuchIntent",
      "message": "no intent `NoSuchIntent` in the requirements"
    }
  ],
  "summary": {
    "ops_bound": 1,
    "manual": 1,
    "unbound_intents": [],
    "dead_entries": 2,
    "errors": 3,
    "warnings": 0
  },
  "ok": false
}
```

| 代码 | 级别 | 含义 |
|---|---|---|
| `B0001` | 错误 | `ops.X`：需求里没有 intent `X` |
| `B0002` | 错误 | `types.T` / `enums.E`：需求里没有类型 `T` / 枚举 `E`（被导入的也算） |
| `B0003` | 错误 | 模板占位符不是该类型的字段 / 该 intent 的参数；`read` 里只能用 `{self}`，`variant` 里只能用 `{variant}`；有 `[fixture]` 时各模板还可以用 `{world}`（`setup` 除外） |
| `B0004` | 错误 | `state."T.f"`：没有类型 `T`，或 `T` 没有字段 `f` |
| `B0005` | 警告；`--strict` 下错误 | `@tobe` 或无标注的 intent 既没有 `ops` 也没有 `manual` 条目 |
| `B0006` | 错误 | `manual.X`：没有 intent `X`，或 `X` 同时有 `ops` 条目 |
| `B0007` | 错误 | 适配器生成不了的写法：另一个适配器的 `reject_signal`，`go-test` 下的 `async` 夹具 |
| `B0008` | 错误 | `--coverage` 的子句标签指向需求里不存在的 ID（`entry` 是 `coverage."<来源>"`） |

故意留给人工验收的 intent 写成 `[manual.X] reason = "…"`。`summary.dead_entries` 是指向不存在名字的条目数，`summary.unbound_intents` 是验收覆盖的缺口。退出码：`ok` 为 `true` 时 0，否则 1；绑定文件读不了或 TOML 非法时 2。

---

## `intent.error`

**来源**：`--format json` 下，除 `check` 以外的命令在加载、解析或解析导入失败时，以及 `accept run`、`accept gen` 没有得到结果时，输出到 stdout（`check` 把这类失败写进 `intent.check_report` 的文件诊断）。

```json
{
  "kind": "intent.error",
  "schema_version": 1,
  "tool": {
    "name": "intent",
    "version": "0.3.1",
    "commit": "dce1e63"
  },
  "file": "crates/intent-lang-cli/tests/fixtures/protocol/broken.intent",
  "diagnostics": [
    {
      "level": "error",
      "code": "PARSE",
      "message": "expected expression, found `}`",
      "file": "crates/intent-lang-cli/tests/fixtures/protocol/broken.intent",
      "line": 3,
      "col": 1,
      "notes": []
    }
  ]
}
```


---

## 退出码

| 命令 | 0 | 1 | 2 |
|---|---|---|---|
| `check` | `ok` 为 `true` | `ok` 为 `false` | 目录读不了 |
| `symbols` | 生成成功 | 根文件无法加载 | — |
| `parse` | 解析成功 | 解析失败 | — |
| `coverage`、`diff`、`impact`、`testspec`、`explain`、`trace` | 生成成功 | 文件无法加载、导入有错、名字不存在 | — |
| `explore` | 界内没有反例 | 有反例 | 搜索没有做完、推演不了、设定有错、文件无法加载 |
| `replay` | 全部轨迹走完，规则都成立 | 实现违反了规则 | 有轨迹执行不了或判断不了、轨迹已过期、文件无法加载 |
| `accept check` | 绑定与需求一致 | 有错误级发现 | 绑定文件读不了 |
| `accept gen` | 生成成功 | 文件无法加载 | 类型检查错误、绑定非法或 `accept check` 有错误 |
| `accept run` | 门禁通过 | 门禁不通过 | 基础设施错误、文件无法加载 |
