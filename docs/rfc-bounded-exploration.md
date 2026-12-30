# RFC: 有界状态推演与反例回放

Status: Accepted（随实现一起落地）
Created: 2026-12-30
Related:
- `docs/rfc-state-machine-generation.md`（R12：从 intent 生成 proptest 状态机，仍是 Draft）
- `docs/rfc-executable-acceptance.md`（binding、适配器）
- `docs/lang/SPEC.md` §4（safety）、§6.7.2（生命周期）
- `docs/protocol/artifacts.md`（`intent.exploration`、`intent.replay`）

## 1. 问题

`intent check` 逐个操作证明 safety：操作前成立，操作后也成立。有一类缺陷不在任何一个操作里，
而在操作之间：平台发出停止 1、解除 2、停止 3，设备按 1、3、2 收到，迟到的解除盖掉了后来的停止。
每一步都合规，合起来急停没了。订单取消后迟到的发货、工单关闭后迟到的转派是同一类问题。

需要两件事：在规格阶段把操作和消息的各种次序走一遍，找出最短的坏序列；在实现阶段把这条序列放到
真实实现上，看它是不是也会坏。

## 2. 决定

### D1 单独的推演配置，不加语法

操作的含义已经在 `.intent` 里。推演还需要的是：有几个对象、从什么状态开始、谁会发起操作、消息怎么传、
搜多远。这些是一次推演的设定，不是需求；同一份需求可以有好几份设定。所以写在
`<文件>.explore.toml`，由 `intent explore` 读取。沿用 R12 的原则：不加语法。

```toml
[model]
intent_file = "estop.intent"
max_depth = 8            # 最多几步
max_states = 100000

[objects.operator]       # 每个对象：类型和初始状态，字段要写全
type = "Operator"
init = { seq = 0, wantsStop = false, target = 1 }

[objects.device]
type = "Device"
init = { id = 1, stopped = false, lastSeq = 0 }

[actions.PressStop]      # 随时可能发生的操作
max = 2                  # 最多发生几次

[channels.control]
message = "ControlMessage"
capacity = 3
send = { PressStop = "m", PressRelease = "m" }     # 操作的哪个参数是发出的消息
deliver = { ApplyControl = "m" }                   # 收到消息时执行的操作
route = "m.device == d.id"                         # 送给哪个对象
reorder = true                                     # 乱序
duplicates = 1                                     # 重发次数上限
drops = 0                                          # 丢失次数上限
disconnects = 1                                    # 断线次数上限
in_flight = "keep"                                 # 断线时在途消息：keep | lose
on_reconnect = ["Resync"]                          # 重连后必须执行的操作

[domains]                # ensure 没有唯一确定、又不是布尔或枚举的字段，可以取哪些值
"Device.level" = [0, 1, 2]

[properties]
always = ["NeverBoth"]           # 每一步之后都成立
quiescent = ["LastCommandWins"]  # 没有待处理的消息时成立
```

性质就是 `.intent` 里的 `safety`，不另写公式。

### D2 消息是操作的一个参数

发送操作用 `ensure m.x' == …` 说明消息的内容，后状态的 `m` 进队列；接收操作的 `m` 是它的输入，
不能改。延迟不需要单独建模：消息可以在队列里待任意多步。次序号、去重窗口都写在需求里，
推演工具不知道它们的存在。

### D3 逐状态执行，不用求解器

广度优先搜索，第一次遇到的反例就是最短的。操作的后状态从 `ensure` 算出来：等式直接赋值；
没有唯一确定的布尔、枚举、`[domains]` 里的字段逐个取值，留下满足全部 `ensure` 的。算不出来时
整个推演的结论是 `unsupported`，不猜。

支持布尔、枚举、整数、字符串字段和嵌套结构体；不支持量词、`Seq`、`Set`、函数调用。

### D4 四种结论，不说“安全”

| `verdict` | 含义 |
|---|---|
| `violated` | 找到反例 |
| `none-found` | 界内没有找到。`complete` 说明是否走完了这份设定允许的全部状态；`limits_hit` 列出是哪些上限挡住了搜索 |
| `resource-exhausted` | 状态数到了上限，搜索没有做完 |
| `unsupported` | 模型里有推演不了的写法，`reason` 写明是哪条 |

界内没有找到只对这份设定成立。没有列进设定的操作（`not_modeled`）、没有打开的故障、从没检查到的性质
（`checked` 为 0）都写在报告里。

除了性质被违反，还有两种发现：消息送到时操作的前提不成立、而前提没有写 `else reject`
（`unspecified`，需求没说这时会怎样）；前提成立但没有任何后状态满足 `ensure`（`no-outcome`）。

### D5 用删规则检验规则

`--without <子句 ID>` 去掉一条子句再推演。去掉次序检查应当得到反例，加回来应当得不到；去掉一条
规则而结论不变，说明这份设定检验不到它。

### D6 回放：观察值由实现给出

`intent replay <推演结果> --binding <绑定>` 复用验收绑定（构造、读取、调用、拒绝信号）和三个适配器，
生成一段按轨迹逐步执行的测试。测试只记录每一步的观察值，比较与判断在 `intent` 里做：

- 与轨迹的预期逐步比较，记录第一个分歧；
- 性质用实现的观察值重新计算。轨迹走完后性质被违反是 `reproduced`，成立是 `not-reproduced`。

实现和模型不一致时不停下来：修好的实现正是在“拒绝迟到的解除”那一步和坏模型分歧，后面还要走完。
消息的先后、重发、丢失由回放程序决定（它不把消息交给实现就是没送到）；断线与重连要实现配合，绑定
没有写 `[environment]` 时结论是 `unsupported`，不用模型的输出代替。

## 3. 与 R12 的关系

R12 用随机序列测实现，不需要设定，能覆盖长序列；这里用穷举找规格的最短反例，再拿去实现上放一遍。
两者共用绑定。R12 仍是 Draft，不依赖它。

## 4. 不做

- 时间、概率、公平性；活性性质（“最终会……”）。
- 自动推断环境：故障要在设定里打开。
- 状态空间约简。先看真实模型的规模。

## 5. Telemetry 与 Eval

报告的 `stats`：状态数、转移数、到达深度、静止状态数、每条性质检查的次数、每个操作执行与被拒绝的次数。
从没执行过的操作是设定的问题，也在里面看得出来。

回归夹具：`examples/explore/estop`（有次序检查：界内未发现；去掉：停止、解除、停止按 1、3、2 送达的
反例）、`examples/explore/orders`（取消后迟到的发货）。各有一份正确实现和一份带缺陷开关的实现。
