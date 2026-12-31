# ArkGuardRL-Core 重构计划

本轮以 [Core v0.4.5](https://github.com/ArkStrongholdRL/ArkGuardRL-Core/tree/v0.4.5)（`4e6fb81`）为行为基线。目标是让第一次接手的 Agent 拿到 Stronghold Protocol 的改动后，能从上游文件、事件名或单位 ID 查到 Core 的实现，说明受影响的入口，找到对应测试。游戏规则在一个地方修改，训练、实战和预演复用结果。

本文记录目标结构、迁移顺序和验收办法。**阶段进度以各自的 GitHub issue 为准。** P0–P7 表示阶段顺序。目录树中的名称是目标位置，迁移中查找现有实现请使用各 issue 的 v0.4.5 源码链接。

## 阶段索引

| 阶段 | 任务 | 前置 | 风险 |
| --- | --- | --- | --- |
| [P0 · #35](https://github.com/ArkStrongholdRL/ArkGuardRL-Core/issues/35) | 固定 v0.4.5 的行为、接口与性能基线 | 无 | 低 |
| [P1 · #36](https://github.com/ArkStrongholdRL/ArkGuardRL-Core/issues/36) | 建立 Node 到 Core 的规则导航和本地差异工具 | P0 | 低 |
| [P2 · #37](https://github.com/ArkStrongholdRL/ArkGuardRL-Core/issues/37) | 按 Node 职责拆分玩家动作与备战效果 | P0 | 中 |
| [P3 · #38](https://github.com/ArkStrongholdRL/ArkGuardRL-Core/issues/38) | 从 teach 拆出回合阶段、波次、战斗构造与结算 | P0 | 高 |
| [P4 · #39](https://github.com/ArkStrongholdRL/ArkGuardRL-Core/issues/39) | 按 Node 内容分组拆分敌人、盟约、首领与驻防实现 | P1 | 中高 |
| [P5 · #40](https://github.com/ArkStrongholdRL/ArkGuardRL-Core/issues/40) | 分离布阵生成、预演选择、模型推理与历史训练工具 | P3 | 中 |
| [P6 · #41](https://github.com/ArkStrongholdRL/ArkGuardRL-Core/issues/41) | 收拢实机观测、Session、存档和 Python 接口边界 | P2、P3、P5 | 高 |
| [P7 · #42](https://github.com/ArkStrongholdRL/ArkGuardRL-Core/issues/42) | 统一资源构建，完成整批对拍、性能与维护性验收 | P0–P6 | 中 |

P0 完成后，P1、P2、P3 可以并行。P1 完成后就可启动 P4，P3 完成后可启动 P5。P6 等待玩家规则、战斗执行和布阵接口稳定。P7 统一集成，覆盖此前全部阶段。

## 上游和兼容边界

| 来源 | 权威范围 | 迁移约束 |
| --- | --- | --- |
| [Stronghold Protocol r129](https://github.com/sganggs/Stronghold-Protocol/tree/318f1ce57811f1d79c4451b842e34dda46c9396d) | 游戏规则、事件顺序、对应版本的数据语义 | 直接追踪 Node。参考提交和 V3_1_2 数据树见 [reference.json](../../crates/act3/data/reference.json) |
| [AlphaArk v0.3.2](https://github.com/Archettto/alpha-ark/tree/7fe74d65d6de1d714be5e34b2bdf54d84c04758b) | Rust 移植及训练实现参考 | 可复用已有实现。同步 Node 不必等待 AlphaArk 发版 |
| [AlphaArk Cond](https://github.com/jiyideshenke/alpha-ark-cond/tree/b2dc669abdbcca8a5cc58f16fdbeacd179997a1e) | 条件模型、特征与策略编号 | 冻结 [strategy_ids.json](../../crates/act3/data/strategy_ids.json) 中已有编号、候选顺序、Token 布局和各维度 |
| Core | 状态生命周期、模拟、外部决策接口、实机校准 | 保留有证据的[特殊补丁](commander.md#特殊补丁)，逐项注明与参考服的差异及验证方法 |
| ArkGuardRL 与 Harness | 外部策略、训练调度、实机读取和操作 | Core 提供可继续运行的引擎状态。调用方决定下一步动作或重读哪些字段 |
| Static 与 ModelScope | 共用资源及模型权重 | 记录版本、来源和摘要。资源与权重独立发布，Core 仓库保存读取、准备和核验逻辑 |

保持现有两个 Rust crate、Python 包、公开 API 和特性开关。结构迁移冻结游戏规则、模型权重、存档兼容范围及随机数消耗顺序。发现历史行为与上游有差异时，先区分版本差异、实机校准和移植缺陷，再独立安排规则变更。

## 目标结构与调用关系

沿用 `foo.rs` 配合 `foo/` 的 Rust 模块组织方式。保留单一 `Game`，按职责跨模块实现 `impl Game`。只有发生职责混杂或上游同步困难时才拆文件。已有清晰入口的模块继续沿用。

```text
crates/act3/src/
├── game/          对局阶段、状态、场地、正式结算
├── player/        玩家动作与合法性
├── effects/       备战事件派发、盟约、驻防、道具与战术效果
├── band/          指挥官注册、主动、被动与战斗效果
├── waves/         抽取、模板、敌人替换、倍率、悬赏与完整波次
├── battle/        玩家输入、战场构造、普通关、首领与候选单场执行
├── sim/           逐帧模拟及具体内容实现
├── econ/          候选、特征、评分与模型输入
├── placement/     布阵快照、提供者适配、校验及执行
├── gen/           生成器模型解析与推理
├── rehearsal.rs   候选筛选、预算、截止时间与评分
├── env/           单人训练流程、暂停、恢复与输出
├── live/          实机观测、会话、存档、动作及协议
├── coop/          共享池、联合防御和多人首领流程
└── legacy/        逐步隔离的历史训练工具和诊断入口

crates/act3-python/src/    PyO3 环境、会话、实机、布阵和格式转换
src/arkguardrl_core/       Python 参数、资源加载和用户接口
```

### 玩家规则与备战效果

`player.rs` 在基线中已经分成八段。按下表迁移，保留方法和错误语义。跨文件调用先缩到必要的可见范围，避免把所有内部方法改成公开 API。

| Node 的 `server/match/player/` | 目标 `player/` | 重点检查 |
| --- | --- | --- |
| `basics.js`、`pieces.js` | `basics.rs`、`pieces.rs` | 位置、UID、手牌、暂存与召唤归属 |
| `acquire.js`、`economy.js` | `acquire.rs`、`economy.rs` | 获得、合成、买卖、刷新、升级和随机抽取 |
| `placement.js`、`items.js` | `placement.rs`、`items.rs` | 单次移动、撤回、装备与卸载 |
| `prep.js`、`round.js` | `prep.rs`、`round.rs` | 玩家就绪、回合状态、羁绊重算及玩家收尾 |

`game/phases.rs` 决定比赛推进顺序，`player/` 执行该玩家的操作。`effects/dispatch.rs` 管触发顺序、递归和延迟合成，`context.rs` 管共享操作，其余按盟约、驻防、道具和战术分组。复用 `band/` 现有规则表。基线的 `command.rs` 主要承载兼容导出和对拍用例，保留其测试入口。

### 战斗与结算

```text
waves/ 生成波次   +   battle/input 生成玩家输入
                         ↓
                battle/spec 组装 BattleSpec
                         ↓
                    sim/ 逐帧模拟
                    ↙           ↘
    正式对局写回 game/settlement   候选结果交给 rehearsal 评分
```

| 关注点 | 正式对局 | 候选预演 |
| --- | --- | --- |
| 棋盘与羁绊 | 正式局面 | 候选副本或独立棋盘 |
| 种子和场地标识 | 按对局派生 | 由预演指定，同轮候选使用可比的种子和波次 |
| 准备结束 | 按顺序派发、记录、清店与处理余额 | 对候选副本应用准备结束效果，保留正式局面的商店、余额和轮数 |
| 倍率和首领 | 应用模式表及既有校准，使用正式血池和队伍 LP | 接受已知实机倍率，使用候选血池与可见信息 |
| 战斗结果 | 推进扣血、奖励、层数和淘汰 | 产出候选指标，只有最终选中的阵型可以应用到正式局面 |

共用模板展开、玩家输入和战场构造，显式保留不同的事件时点、模拟时限和计分方式。简化波次与完整波次使用同一套替换规则，完整波次另带路线、悬赏与动作编号。

`sim/content/ekits.rs` 优先沿 Node 的 `enemies/` 分组。先分 helpers、archetypes、leaders、regulation 等边界，再按真实变更频率迁移其他内容。按 ID 的分发入口、别名和回退路径一起验证。已有清晰职责的攻击、位移、状态与干员套件模块保持原布局。

### 模型、布阵与实战

- `econ/` 枚举候选并编码。实际买卖、升级、装备与合成都经玩家规则执行。历史经济网络受 `legacy-tools` 控制。
- `placement/snapshot` 准备输入，`PlacementProvider` 接收内置、V2 或外部方案。直接采用及预演选出的方案均由 `placement/plan` 处理校验、移动和召唤。参见[布阵与回放](../placement.md)。
- `battle/preview` 只执行单场。`rehearsal` 管候选和预算。训练可以复用单场能力，正式运行路径应能脱离教师搜索和诊断工具。
- Harness 观测经 `live/` 导入或覆盖 `Game`。未读字段保留，显式空按协议清空，已读字段覆盖预测。Session 保存继续执行所需的引擎状态，保留必要的身份提示，兼容补丁只用于输出。无法确认时沿用现有重读提示，避免额外账本、回滚链和历史交易推断。
- `Act3Env` 的 reset、step、place、save、load、register_placement 和 `LiveEngine` 的 session、restore_session、transaction、inputs、layout、evaluate 等保持调用兼容。绑定负责转换、资源和错误表达，游戏行为归引擎。

## 八个阶段的实施范围

### P0　固定 v0.4.5 的行为、接口与性能基线　[#35](https://github.com/ArkStrongholdRL/ArkGuardRL-Core/issues/35)

让后续迁移有明确的比较对象。先把哪些行为必须保留、怎样复现以及怎样判定退化写清楚。

1. 锁定 Core `4e6fb81`、Node r129 `318f1ce5`、V3_1_2 数据树与摘要，核对自选池、对应表、敌人倍率、战斗定义和 V2 权重来源。保留可独立运行的基线构建。
2. 列出 `Act3Env`、`LiveEngine`、Session、布阵提供者和公开 Rust 路径。标明请求与返回字段、错误语义、存档兼容范围、候选顺序、策略编号和 Token 维度。
3. 固定回归场景，包含常规开局、中途导入、R14→R15、R15 直开、读档、装备和召唤物、预演与观测纠正。标记六条 RNG 流和有意保留的实机校准。
4. 定义同环境 release 基准的输入、预热、重复次数和统计方式。覆盖训练吞吐、普通与首领模拟、V2 推理、固定场数预演、Session 延迟及构建耗时。机器信息和原始日志留在仓库外。

**验收条件**

- 交付可复用的接口清单、测试矩阵、资源摘要和基线构建步骤。其他维护者仅凭仓库内说明即可准备同版输入。
- 记录已有差异，例如 `band_kazimier` 的层数规则。基线准备不启动 JS 对拍、固定种子整局回放或新旧构建比较。

**回退方式**　撤销新增的基准配置或说明即可。此阶段不改变运行路径、模型或规则。

#### v0.4.5 兼容检查表

| 接口 | 固定行为 | 复核点 |
| --- | --- | --- |
| 单局训练 | `reset/step/place/load` 返回观测或终局结果。外部布阵仍需回传原请求 ID | 错误的动作索引或过期请求不得消费当前请求。训练存档保留回合起点和后续重放语义 |
| 批量训练 | `Act3Pool` 继续区分决策、布阵、终局和错误，保留 `env/tn/kc` 分段顺序 | `ti` 为 int16 × 17，`tf` 为 float32 × 32，`ptr` 为 int16 × 2，`bond` 为 float32 × 4，`cd` 为 float32 × 48 或开启形态特征后的 92 |
| 实机 | `issue(seq, action)`、`observe(frame, …)`、`view` 与 `inputs` | 同版本、同模式的可信 JSON 存档使用 schema 3，旧接口的空 pending 字段只用于输出。保留 partial 和需要重读的字段 |
| Rust | `Game`、`PlacementProvider`、`teach` 导出、`env::sim_ctx`、`live::prep_end` 与 `live::LiveView` | 旧路径兼容。setup、shop、waves、draft、bots、meta 六条随机流各自保持消耗顺序 |

#### 复现条件

1. 分开检出 `v0.4.5` 与候选提交，使用相同 Rust 工具链、Python 和 release 配置。各自构建 `python -m pip wheel . --no-deps` 并安装到独立环境，用 `arkguardrl_core._act3.__file__` 核对实际加载位置。
2. 按[数据准备](commander.md#准备训练数据)生成独立数据目录，核对 `reference.json` 的数据树、来源和 SHA-256。训练使用小池，实机使用全池。v0.4.5 的 Static 输入固定在 `4c51b1fbfe3f9513f2b42d5b33ccc32c9aceb1b8`，V2 权重 SHA-256 为 `5c8475d20d13caad1a403d75df954d1c57f0d5f6ebcbab6d4e2d02c699265a33`。
3. P7 才执行整批验证。用 `--placement default --leaders --seeds 137` 覆盖真实 V2、局中导入和两种 R14→R15 布阵。同一组还包含 R15 直开，外部布阵另用 `test_hidden_start`。固定批次测试需要设置 `ACT3_SH_ENV` 指向启用 `legacy-tools` 的 `sh_env`。
4. 性能测量使用相同数据、固定候选和场数，模型加载与热路径分开。先预热，再交替运行两版，至少五轮取中位数并报告范围。构建时间分空目标目录与无修改的再次构建。无法独立测量的阶段标注为端到端数据，不能据此推断纯模拟耗时。

### P1　建立 Node 到 Core 的规则导航和本地差异工具　[#36](https://github.com/ArkStrongholdRL/ArkGuardRL-Core/issues/36)

给定一个 Node 提交，让维护者直接找到受影响的 Rust 入口、数据和上游测试，同时看到还没有映射的文件。

1. 在 `docs/upstream/architecture.md` 维护一张可供人和工具共用的路径表。记录 Node 文件或目录、当前 Core 入口及复核点。根目录 `AGENTS.md` 只放入口链接。
2. 实现 `tools/audit_upstream.py`。从 `reference.json` 读取默认起点，接受本地 Node 检出目录、目标提交和可选 `--old`。只读本地提交树，不切分支、不拉取、不自动改写 Rust。
3. 按最终差异列出规则、数据、上游测试和其他变更。精确路径优先，目录采用最长匹配。新增、删除、重命名和未映射路径均须可见。
4. 为路径失效、重复映射、非法提交范围、空差异、临时增删和工作区未提交变更补测试。P2–P6 移动文件时同步更新这张表。

**验收条件**

- 用 r129 `318f1ce5` 到 r130 `9a1ffcc4` 做静态定位验收，能列出 8 个规则文件、2 个配置文件和 22 个测试文件，逐项说明 6 个上游 PR 应从哪里查起。
- 全部 Core 路径存在。未映射项单列，错误输入返回非零退出码。结果不代表规则已移植，基线仍为 r129。

**回退方式**　工具、入口链接和映射可以独立撤销，不影响引擎构建与执行。

### P2　按 Node 职责拆分玩家动作与备战效果　[#37](https://github.com/ArkStrongholdRL/ArkGuardRL-Core/issues/37)

让玩家动作和备战效果可以按上游文件定位，同时保留单一 `Game`、动作语义和事件顺序。

1. 沿 `player.rs` 已有八处分段拆为 `basics`、`pieces`、`acquire`、`economy`、`placement`、`items`、`prep`、`round`。保留 `impl Game`、错误码与公开入口。
2. 拆出效果派发、上下文、盟约、驻防、道具及战术处理。明确 `dispatch_skip`、延迟合成和递归触发的执行顺序，复用已有 `band/` 注册表。
3. 区分玩家的单步移动规则与 `placement/` 的整套阵型策略。P3 负责比赛阶段调度，本阶段只迁移玩家动作和效果。与 P1 交接新路径。
4. 补定向测试，覆盖购买触发合成、装备随 UID 移动、召唤归属、暂存区到期、拒绝动作副作用和钩子顺序。

**验收条件**

- 八个 Node 玩家模块都有明确 Rust 入口。动作仍通过既有 `Game` 方法执行，生产调用方没有新增一套经济逻辑。
- 定向测试及相关特性编译通过。状态布局、抽取顺序和存档字段不变，正式对拍留到 P7。

**回退方式**　玩家和效果分别提交，按模块撤回。若发现旧规则问题，另行记录，避免与文件迁移混为一次行为变更。

### P3　从 teach 拆出回合阶段、波次、战斗构造与结算　[#38](https://github.com/ArkStrongholdRL/ArkGuardRL-Core/issues/38)

正式对局和预演共用波次展开及战斗输入，让游戏规则不再依赖训练搜索。保留两条运行路径有意存在的差异。

1. 将比赛阶段与正式结算归入 `game/`，统一准备结束和战斗开始事件的派发位置。保留暂存处理、记录奖励、清店、结算和层数写入的时序。
2. 在 `waves/` 共用模板展开、敌人替换和数量计算。完整波次补路线、倍率与悬赏动作，保留地空不匹配时的原始动作索引。
3. 将 `SimCtx`、玩家输入、`BattleSpec`、普通关与首领执行、单场预演收归 `battle/`。明确 seed、fieldId、血池、实机倍率、时间限制和正式写回的差异。
4. 迁移训练、多人、预演及历史工具的调用方，旧公开 Rust 路径保留兼容导出。候选使用独立棋盘，不污染正式对局。
5. 补测试覆盖同阵型的共享输入、预演不清商店和余额、首领倍率、悬赏计时、漏怪扣血上限及永久与临时层数。

**验收条件**

- 普通关与首领战都能从玩家输入追踪到执行和结果。正式结算只有一个写回位置，单场预演无需构造 `Teacher`。
- 默认、最小和全部特性可以编译，定向测试通过。清楚列出候选评分与正式结算之间保留的差异。

**回退方式**　按阶段、波次、输入、执行、结算分批提交。出现时序或确定性差异时撤回对应提取，不增加兼容补丁掩盖差异。

### P4　按 Node 内容分组拆分敌人、盟约、首领与驻防实现　[#39](https://github.com/ArkStrongholdRL/ArkGuardRL-Core/issues/39)

让维护者能从上游内容文件或单位 ID 直接定位具体行为，并保留战斗模拟的注册、触发与更新顺序。

1. 优先把 `ekits.rs` 中的敌人能力按 `server/sim/content/enemies/` 的 helpers、archetypes、leaders、regulation 等实际分组迁移。保留按敌人 ID 查找的统一入口。
2. 第二步拆盟约战斗效果，再区分首领、规程首领、驻防战斗和驻防规程规则。共享函数就近放置，保持事件注册和数值运算顺序。
3. 保留已有清晰的 `attack`、`deploy`、`status`、`summons` 等模拟器入口。干员 `kits/` 按遇到的同步难点调整，避免全目录机械重排。
4. 核对迁移前后的 ID 分发清单、别名和回退逻辑。补 r129 场景的定向测试，覆盖伤害传递、施法中断、护盾、层数上限和移动离格。同步维护 P1 导航。

**验收条件**

- 从敌人 ID 可追到唯一有效的实现，移出的能力均有可达注册入口。关键事件测试通过，记录有意保留的实机校准。
- 能指出 r130 中对应首领、敌人、驻防和地形修复的位置。此阶段只整理 r129，不提前引入新规则。

**回退方式**　按敌人、盟约、首领、驻防独立提交，注册表变更与对应实现一起撤回，避免留下一半注册。

### P5　分离布阵生成、预演选择、模型推理与历史训练工具　[#40](https://github.com/ArkStrongholdRL/ArkGuardRL-Core/issues/40)

让训练、实战和 Python 外部布阵复用同一条阵型执行与单场预演路径。模型输入和旧权重继续兼容。

1. 在 `placement/` 分开快照与位置特征、阵型校验和执行、生成器适配。内置、V2 和 Python 外部方案继续走 `PlacementProvider`，共享召唤物处理。
2. `gen/` 负责模型加载和推理。`rehearsal.rs` 负责候选、预算、截止时间与评分，调用 P3 的单场执行。保留现有采样、直接采用与回退语义。
3. 让生产调用方直接引用所属模块。将教师搜索、训练标签和诊断工具与公共运行路径分开，先核对依赖再调整 `legacy-tools`，保留公开导出。
4. 核对 Cond 策略编号、Token 布局、候选顺序与维度。`econ/` 负责候选和模型输入，实际经济动作继续交给 `Game`。
5. 补定向用例覆盖召唤物、非法阵型、预演截止、未知首领直接采用、同分保留原阵及候选副本隔离。

**验收条件**

- 默认仍为 V2。常规 Python 和实机布阵无需依赖教师搜索配置，可关闭原生布阵特性编译。
- 已有模型无需转换。阵型协议、请求 ID、召唤物所有权和模型输入契约保持兼容。完整读档回放与性能对比留到 P7。

**回退方式**　先保留原有入口转发，模型适配、候选执行、训练隔离分别可撤回。不得用调整评分或缩小预算掩盖性能变化。

### P6　收拢实机观测、Session、存档和 Python 接口边界　[#41](https://github.com/ArkStrongholdRL/ArkGuardRL-Core/issues/41)

Harness 负责读取画面和执行操作。Core 维护一份引擎局面，用观测纠正已读字段。保留现有上层调用方式。

1. 按职责拆出状态导入、部分观测覆盖、波次识别、决策输入、布阵预演与协议导出。保留 Session 的生命周期和引擎存档，明确未读、显式空、已读三种输入。
2. 保持单笔交易和连续 Session 共用既有动作执行入口，调用 P2 的 `Game` 方法。兼容补丁仅用于输出，无法确认时沿用现有重读提示。
3. 区分稳定的 UID、装备与召唤物归属和临时位置提示。保留必要的槽位映射，删除前先证明相关测试和调用方仍满足契约。不增加第二套账本、回滚链或历史交易推断。
4. 按现有职责整理 PyO3 的环境、实机、Session、布阵和转换。Python 只处理参数、格式、加载与错误表达。保持 `Act3Env`、`LiveEngine` 的签名和返回结构。
5. 覆盖整行与单格同时观测、显式清空、装备 UID 保留、道具消耗后观测纠正、存档恢复、未知波次及未知首领安全回退。

**验收条件**

- 相同输入走单笔或连续入口时遵守同一引擎规则。未观测字段不会被无依据清空，新观测能够覆盖预测。
- 同版本、同模式存档可恢复，Harness 无需改调用方式。提交接口测试清单，P7 分进程验证训练与实机入口。

**回退方式**　按导入、覆盖、执行、导出和绑定分别迁移。存档或观测契约出现回归时撤回对应改动，保留原兼容入口。

### P7　统一资源构建，完成整批对拍、性能与维护性验收　[#42](https://github.com/ArkStrongholdRL/ArkGuardRL-Core/issues/42)

完成资源与模块整理后，由主代理统一验证重构结果，给出能否合入的证据。规则升级和发版另行安排。

1. 梳理 Node、AlphaArk、Static 和 ModelScope 输入。收拢 `prepare_data.py` 与 CI 重复的资源组装逻辑，核对版本和摘要、小池与自选表、全池战斗定义、首领规则、`enemy_buffs_single20.json` 与 V2 权重。
2. 清理已无内部调用的过渡代码并保留公开兼容路径。检查规则导航、数据覆盖、默认与最小特性、全部特性和历史工具构建。
3. 使用独立进程运行布阵和实机 Python 测试，逐项确认资源生效和用例实际执行。列出缺资源跳过的项目，不能把跳过计为通过。
4. 所有计划内改动收齐后，由主代理统一跑一轮 r129 指挥官与经济对拍、定向战斗验证和 v0.4.5 对候选版整局回放。覆盖 V2、存档恢复、R14→R15 与 R15 直开。分别报告直接一致、参考规则重放一致和新增差异。
5. 按 P0 约定在同环境 release 构建测吞吐和延迟。用 r130 六个 PR 做只读定位演练，逐项给出入口、影响、测试和校准冲突。记录结果与未覆盖项。

**验收条件**

- 无新增未解释的行为差异，公开 API、策略编号与模型输入兼容。经济对拍、实际战斗和版本回放分别给出证据。
- 汇总性能数据和波动。建议稳定退化超过 3% 时调查，达到 5% 时暂停合入复核，门槛需评审确认。
- 新接手者可按导航完成六个样本的定位。交付合入建议、遗留问题与回退点，Node 基线仍为 r129。

**回退方式**　按首个差异定位到迁移提交，回退受影响模块及其依赖。资源组装单独回退，保留原数据和权重引用，不通过放宽断言或修改版本号消除差异。

## 并行实施与交接

主代理负责工作树、公共模块、接口冻结、跨域调用方、最终集成和对拍。按依赖安排工作，以下为三个并行执行槽位的示例。前置阶段未通过时，后续人员可先读源码和准备测试清单。

| 批次 | 主代理 | 子任务 A | 子任务 B | 子任务 C |
| --- | --- | --- | --- | --- |
| 准备 | P0 汇总行为与性能口径 | 接口和存档清单 | 数据和上游版本 | 测试与性能场景 |
| 第一轮 | 锁定跨模块接口，协调 P3 提取边界 | P1 导航与差异工具 | P2 玩家动作 | P2 备战效果 |
| 第二轮 | P3 统一编辑原 `teach.rs` 和公共导出 | P3 波次与战斗执行 | P3 阶段及结算 | P4 战斗内容 |
| 第三轮 | P5 集成完成后再启动 P6 | P5 布阵与策略 | P5 模型和历史依赖 | P4 内容注册与测试收尾 |
| 第四轮 | P6 接口核对，P7 资源与验收 | P6 观测和存档 | P6 动作和导出 | P6 Python 绑定 |
| 收尾 | P7 统一验证和合入建议 | 静态复核导航 | 静态复核资源 | 静态复核兼容性 |

- 同一个源文件在同一轮只交给一个写入者。拆大文件时由负责人移出原代码，其他人分别在目标模块工作。跨模块导出和共享路径表由集成者合并。
- 每项交接说明改动文件、调用方、保留差异、定向测试、未覆盖场景与撤回边界。先移动实现，再单独去重，避免混入无关格式化或平衡调整。
- 每阶段可独立评审和回退。依赖阶段已合入时按逆序撤回受影响的提交，共享注册与对应实现一起撤回。发现行为偏差先定位首个差异。

## 验收与上游同步

### 资源与验证节奏

以 [prepare_data.py](../../tools/prepare_data.py) 统一资源组装。核对版本清单、游戏数据、战斗定义、配装、小池及配套自选表、全池实机资源、首领规则、倍率表与权重摘要。将 CI 和开发环境的重复组装逻辑收回一个入口。详细命令见[数据准备与测试](commander.md)。

| 验证 | 执行时机 | 验收证据 |
| --- | --- | --- |
| 静态、编译、定向单测 | 各阶段 | 受影响的模块编译，分发和边界场景通过 |
| 默认、最小特性、全部特性和 legacy 工具 | 集成时 | 生产路径无需历史工具，旧调用路径可用 |
| Python 布阵与实机 | P7 分进程 | `tests/test_placement.py` 和 `tests/test_live_session.py` 各自有执行数、失败数、跳过原因 |
| [JS 对拍](commander.md#js-逐步对拍) | P7 主代理 | 分开报告原轨迹、参考层数重放、未解释差异和 JS 错误。经济对拍使用空战斗 |
| 战斗规则 | 定向单测，P7 汇总 | 伤害与生命流失、层数上限、移动离格、召唤、前摇中断、血池、超时、倍率和事件时序 |
| [整局回放](commander.md#两次构建的整局回归) | P7 主代理 | 记录基线并校验候选版的决策输入、动作、布阵、读档、逐回合详情与结局 |
| 性能 | P0 定口径，P7 比较 | 同环境 release 构建、相同数据和模型，报告重复次数、中位数与波动。吞吐与延迟分别判断 |

遵守 [AGENTS.md](../../AGENTS.md)。一批计划内改动全部完成后，主代理统一跑一轮对拍。子代理、单项修复、阶段提交均不单独触发。基准建议跟踪 decisions/s、games/s、普通及首领单场耗时、V2 推理、固定候选及场数的预演耗时、Session 的 observe 和 issue 延迟、冷构建与增量构建耗时。性能百分比为评审建议，尚未设为 CI 门槛。

### 用 r130 做维护性验收

P1 工具完成后，向它提供本地已有的 Node 检出目录和候选提交。以下命令只审查已提交文件的差异，不升级游戏版本。

```sh
python3 tools/audit_upstream.py "$SP_REPO" 9a1ffcc4
```

使用 [r129 到 r130 的变更](https://github.com/sganggs/Stronghold-Protocol/compare/318f1ce57811f1d79c4451b842e34dda46c9396d...9a1ffcc4aa0de0067794478abfefd9653a1b6f4b) 检验首次接手者能否定位六个真实案例。表中的函数或 ID 供搜索；预期行为须回到对应上游提交和测试核对。

| 上游 PR | 关注点 | 从 Core 哪里查 | 验收时能说明的具体问题 |
| --- | --- | --- | --- |
| [#1123](https://github.com/sganggs/Stronghold-Protocol/pull/1123) | 层数上限 | 驻防 `make_it`、`apply_stack_max`、`garrisons/layer_tests.rs` 和诊断估算 | 基础上限、倍率和指挥官加成的运算顺序 |
| [#1125](https://github.com/sganggs/Stronghold-Protocol/pull/1125) | 单人等级 15–19 的倍率 | 配置表、`data.rs`、`sim/defs.rs` 和波次倍率 | 两版配置各影响哪些等级，是否与实机倍率覆盖冲突 |
| [#1126](https://github.com/sganggs/Stronghold-Protocol/pull/1126) | 碎铳之簧 | `bosses/spring.rs` 的 `spring_transfer` 与 `bosses/tests.rs` | 生命流失传递给谁，是否影响其他部件 |
| [#1127](https://github.com/sganggs/Stronghold-Protocol/pull/1127) | 鳍与鳍·隐 | `regbosses/eel.rs` 的 `kit_eel` 与 `bosses/tests.rs` | 护盾轮询、技能前摇与时间步长如何相互作用 |
| [#1128](https://github.com/sganggs/Stronghold-Protocol/pull/1128) | 腐败骑士 | `enemies/registry.rs` 的 `kit_for`、`enemy_1513_dekght` 与 `enemies/tests.rs` | 硬控在哪个阶段取消蓄力攻击 |
| [#1129](https://github.com/sganggs/Stronghold-Protocol/pull/1129) | 活性源石 | `sim/deploy.rs`、地形效果 `terrain:infection` | 移动离开、移回和单纯换位是否走相同路径 |

以后升级时，先按文件和上游断言区分规则、数据、客户端及网络协议，再核对实机校准并移植相关逻辑与测试。整批验收通过后才更新规则引用和数据清单。建议将保持 r129 行为的架构重构与 r130 规则升级分别安排为 v0.5.0 和 v0.5.1，具体版本与发布另行决定。
