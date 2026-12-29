# 指挥官规则维护与对拍

以下命令从 Core 根目录运行，只用 CPU。按[安装说明](../README.md#安装)准备同版数据。JS 对拍还需要 Node.js 和独立的 Stronghold Protocol 检出目录。

## 固定参考服

参考服固定在 `dev` 的 [r129 · 318f1ce5](https://github.com/sganggs/Stronghold-Protocol/commit/318f1ce57811f1d79c4451b842e34dda46c9396d)。对拍与数据准备共用[版本清单](../crates/act3/data/reference.json)。升级时一并审查提交号、数据树和 [SHA-256 清单](../tools/reference/act3autochess-v3_1_2.sha256)。

## 准备训练数据

需要 Git、Node.js 和 [AlphaArk v0.3.2](https://github.com/Archettto/alpha-ark/tree/v0.3.2) 的 Git 检出目录。使用独立的参考服检出目录，输出路径必须尚不存在。

```sh
export SP_REPO=/path/to/Stronghold-Protocol
export DATA=/path/to/act3-data
git -C "$SP_REPO" switch --detach 318f1ce57811f1d79c4451b842e34dda46c9396d
python3 tools/prepare_data.py "$DATA" --alphaark /path/to/alpha-ark
python3 tools/prepare_data.py --check "$DATA"
```

迁移已有训练包时，在生成命令后加 `--source /path/to/old-data`，沿用原技能、模组、自选池、经济表和敌方增益记录。工具从参考服复制 16 份游戏表，用固定版本的 AlphaArk 脚本重建布阵表、自选表和战斗数据。可选的 `models/*.genrs` 按原名复制，权重不计入校验。准备完成后，把 `$DATA` 传给 `Act3Env`。运行模拟器无需两个上游仓库。

V3_1_2 沿用 AlphaArk 的 V3_1_1 训练输入。训练读取限定自选池，实战读取全池，两者共用全池战斗定义。联合模拟按模式设置 `SH_BOSSRULES`，例如 `$DATA/data/bossrules_mode_multi_abyss.json`。资源更新保留 Core 的战斗时钟，未移植 r129 的攻击计帧逻辑。

## 运行 Rust 测试

```sh
export ECON_VERSION=act3autochess@V3_1_2
export SH_DATA_DIR="$DATA/data/stronghold-protocol/act3autochess-v3_1_2"
export SH_SOLO_MOVE=training
export SH_TABLES="$DATA/engine/tables_v3_1_2.json"
export SH_LOADOUT="$DATA/data/loadout_v3_1_2.json"
export SH_ECON_DIR="$DATA/training/econ"
export SH_SIMDATA="$DATA/data/simdata_v3_1_2_diy_p1.json"
export SH_LOADOUT_ID=0
cargo test --locked -p stronghold_rs --lib
```

## 数据更新

```sh
python3 tools/coverage.py "$SH_DATA_DIR" --upstream "$SP_REPO" --prev "$SP_REPO/data/versions/act3autochess-v3_1_1"
cargo test --locked -p stronghold_rs --lib garrison_audit -- --nocapture
```

先看 `[CHECK]`（退出码 1），再看 `[NEW]` 和 `[CHANGED]` 的新增键和参数名变化。指挥官扫描与引擎共用 [rules.json](../crates/act3/src/band/rules.json)。其他领域主要靠源码字符串匹配，触发时机和数值仍需对拍。

第二条命令只读 `SH_DATA_DIR` 下的 `garrisons.json`，可直接指向候选版本。经济侧特质按引擎的时点映射和[参数表](../crates/act3/src/effects/rules.rs)检查。未知键、无法分发的时点、未支持的参数或枚举值会使测试失败。输出中的 `desc` 标出依赖描述文本的记录，更新文案时需复核。测试不检查战斗特质、动态 ID 的有效性或实际结算结果。

加载时，Rust 的 `Data.unresolved_garrisons` 和 Python 的 `env.pool.unresolved_garrisons` 统计无法匹配处理时点的经济特质记录。非零时会打印汇总警告，仍可开局。计数为零时也要运行参数审计，并单独核对装备池数量、敌人倍率等数值变化。

- 新指挥官复用已支持的效果时，由 [support.rs](../crates/act3/src/band/support.rs) 按模式和整条技能链判定可用性。数值、目标和升级关系由游戏数据提供。
- 新效果键在 `buffs` 中映射到主动指令、被动或战斗处理器。标记引用的效果放在 `marks`，技能字段取值放在 `fields`，暂未支持的键在 `unsupported` 注明原因。新增行为还需扩展 [registry.rs](../crates/act3/src/band/registry.rs) 的枚举和对应 Rust 分支。注册表编译进引擎，改后需重新构建。
- Python 用 `env.pool.bands` 读取当前数据可用的指挥官。`load(data).BANDS` 和 Rust 的 `PORTED_BANDS` 保留 V3_1_1 兼容快照。模型 token 编号由 [strategy_ids.json](../crates/act3/data/strategy_ids.json) 固定。新 ID 暂按名称排序追加，正式固化时只追加并保留旧编号。

开局选人按当前模式过滤。追随者和骰子的技能池按上游顺序遍历所有可执行的技能链。单人局禁用的 `band_protect` 仍可从第 4 回合起抽到「献身护卫」，使用时没有其他玩家可选，会在扣费和扣次数前失败。多人模式下该效果仍未实现。

## 特殊补丁

[补丁清单](../crates/act3/src/fixes.rs)只列出[真机校准](../crates/act3/src/realfix.rs)和[准备结束的盟约层数](../crates/act3/src/livefix.rs)。每项在对应模块声明一次名称、位号和说明。新增补丁保留已有位号。普通构建默认启用，`audit-switches` 构建才完整解析 `SH_REAL_FIXES` 和 `SH_LIVE_LAYERS`，空值会关闭对应组。

[真机计时与移速](../crates/act3/src/realfix/timing.rs)有独立开关。

| 开关 | 作用 |
| --- | --- |
| `bossclock` | 单人首领倒计时和超时扣血按每现实秒 1.5 个模拟秒换算。多人沿用 `bossRules.timeScale`。 |
| `bossstep` | 首领和隐藏关每模拟秒 20 步，普通战斗 30 步。 |
| `fixedstep` | 用 2⁻³² 秒为单位表示步长。 |
| `solomove` | 单人规程 20 使用记录的敌方效果时，按「急行军」修正移速。 |

Python 的 [load()](../src/arkguardrl_core/act3.py) 使用 `SH_REAL_FIXES=all,-solomove` 和 `SH_SOLO_MOVE=training`。训练补丁只在数据版本为 V3_1_1、单人规程 20 第 3–15 回合把基础移速倍率 1.0 调为 1.3。V3_1_2 使用表内倍率。已有的 1.3 和其他自定义倍率保持原值。波次、首领战中途召唤和布阵估算共用此规则，真机时钟独立控制。

普通 Rust 构建还可选 `SH_SOLO_MOVE=0` 沿用表内移速，或 `1` 按记录的敌方效果校准。换表时一起记录 `SH_DATA_DIR`、`SH_SIMDATA` 与 `SH_ENEMY_BUFFS` 的来源。同一版本的波次表和首领召唤表可能来自不同数据包。

## JS 逐步对拍

```sh
unset PARITY_ANY_REF PARITY_STRICT
cargo test --locked -p stronghold_rs --lib js_parity -- --ignored --nocapture
PARITY_STRICT=1 cargo test --locked -p stronghold_rs --lib econ_walk_js_parity -- --ignored --nocapture
```

第一条运行定向案例和经济阶段逐步对拍。JS 选择动作，Rust 重放，每例报告首个差异。可用 `PARITY_BANDS=band_equipment,band_bonus` 缩小范围，或用 `PARITY_SEEDS` 增加种子数。

`original matches` 统计原轨迹完全一致的用例。准备结束时若仅盟约或层数不同，默认从原种子按[参考层数规则](../crates/act3/src/livefix.rs)重跑，全程一致才计入 `reference-only matches`。两类状态比较次数也分开统计。严格模式关闭重跑，原轨迹有差异即失败。逐步对拍关闭禁用盟约，使用空战斗完美结算，未覆盖机变选取、实际战斗和完整环境循环。

## 两次构建的整局回归

在两个独立 Python 环境分别安装基线版和候选版，保持架构、Python 版本和数据一致。基线文件使用新路径。

```sh
mkdir -p .local
BEFORE=/path/to/baseline/bin/python
AFTER=/path/to/candidate/bin/python
"$BEFORE" tools/episode_parity.py record .local/before.json.gz --data "$DATA" --leaders
"$AFTER" tools/episode_parity.py check .local/before.json.gz --data "$DATA"
```

脚本用内置布阵和真实战斗，按记录的动作索引比较决策输入、局面、布阵、逐回合详情和结局，忽略耗时。部分用例还检查读档和布阵回放。`--leaders` 追加两局从第 14 回合打到第 15 回合的用例，分别保留和重排导入阵型。整局回归仅检查两次构建在这些轨迹上的一致性，不加载神经网络权重。

用当前脚本调用旧版（如 `ad9733c`）时，脚本在创建环境前清除 `ECON_GEN_RS`，基线标记为 `placements=false`。跨版本检查只排除旧版没有的布阵记录，候选版仍须提供布阵记录并在读档用例中独立验证回放。反向用旧版检查含布阵记录的基线会报错。

录制时加 `--placement default` 走环境的默认原生布阵路径。若数据包里的权重文件名不同，可显式加 `--model NAME.genrs`，从 `DATA/models/` 选择。检查时自动读取录制策略，并验证权重摘要和关键规则开关。经济动作仍由脚本选择。

新版基线记录游戏表、战斗数据、配装和经济输入文件的 SHA-256，仅保存数据包内的相对路径。检查时若有变动会先列出文件并停止。只有专门验证换表影响时才在 `check` 加 `--allow-data-change`。旧版基线缺少文件指纹，读取时会警告。

## 实战单笔交易

实战入口统一用 `Data::supports_round` 判断回合。模式表的 `lastRound` 只表示常规末回合，另有 `hiddenRound` 的模式也接受该回合。例如常规第 14 回合后可以进入隐藏第 15 回合。是否实际触发隐藏首领由对局状态决定。

`LiveEngine.transaction(state, action, version="act3autochess@V3_1_2", stats=stats)` 使用引擎加载的模式规则。若提供 `state.config.modeId`，它必须与引擎模式一致。每次从独立的 ScreenState 推演一次已选动作，不执行设备输入，也不修改调用方的状态。交易只检查当前指挥官身份和交易前后生效的效果。后续未解锁的技能和需要手动施放的「保护」技能不阻断普通交易，未知被动效果返回 `partial`。整局模拟仍校验完整技能链。

- `state.match` 提供回合、关卡和禁用盟约等信息。`self` 提供余额、指挥官、手牌 10 格、装备栏 5 格及溢出队列、棋盘和商店。商店需要等级和 `freeRefreshes`。每件装备在持有者的 `itemUids` 中与 `items` 一一对应。`self.uidBase` 是已经分配过的最大 UID，包括已经离场的实体。
- `action` 包含 `op`、从零开始的 `slot`、`id` 和整数 `price`。`buy` 使用商店槽位，`sell` 还要传 `area`（hand 或 board）与 `uid`，槽位对应输入数组下标。`reward` 使用 `rewardOffer.slots` 的下标且价格为零。一次可多选时传入该奖励的 `picks` 和 `taken`。
- `stats` 沿用决策接口的回合计数。`extra` 是回合内的技能计数，`counters` 是跨回合计数。已知初始值时传空对象，未知时省略。远见和奇迹达到金币档位时，须在 `counters` 中显式提供已领档数 `bondaddon:visi:paid` 和 `bondaddon:mira:paid`，未领填 0。缺少对应计数时，结果省略 `funds` 和 `fundsDelta`。同回合后续交易沿用 `patch.stats`，新回合仅继承跨回合计数并重置回合计数。

返回的 `status` 为 `exact`、`partial` 或 `rejected`。只消费 `patch` 中存在的字段。持仓按变动的整行替换，`fundsDelta` 仅供解释，禁止再加到返回的余额上。`rewards` 表示队首是否消耗及新增奖励，不填充未展示的卡牌。随机抽取、缺失计数和合成位置不唯一时，查看 `reason`、`observe` 及可选的 `rackSlots`、`boardSlots`。未返回的待观察行不能当作未变化。推演成功不证明输入已生效，调用方应在下一次正常观察时校准。

换货影响商店时，`observe` 包含 `shop`，调用方须丢弃旧货架缓存。随机赠装可能参与合成时，穿戴装备的区域也会列为待观察，结果不返回依赖抽取结果的持仓、UID、合成和奖励计数。

## 实局连续推演

每局通过同一个 `LiveEngine` 创建独立 Rust 会话。连续动作由同一个 Game 推进，资金、合成、持仓和计数由引擎计算。ScreenState 供设备观测和模型读取。实测值改变状态或出现不可预测的抽取时，会话丢弃失效的预测，下一次推演从校准后的视图构造 Game。模型和布阵继续使用这台引擎，无需加载训练环境。设备输入和识别仍由 Harness 负责。

```python
session = engine.session(screen, version="act3autochess@V3_1_2", opening=True)
# Harness 已发出刷新。seq 是这笔输入的持久序号，重试传同一个值。
result = session.issue(1, {"op": "refresh", "price": 1})
if result.get("applied"):
    checkpoint = session.save()  # 随 Harness 断点一起原子保存
    session = engine.restore_session(checkpoint)
    # 从正常流程的下一帧读取，示例假设已看到刷新生效
    report = session.observe(1, {"self": {"shop": {"slots": visible_slots}}}, confirm=True)
    view = session.view()
    if not report["divergence"] and not view["needs"]:
        arrays, actions = session.inputs("econ")
        placement_input = engine.placement(view["state"])
```

- 仅开局第一笔输入前设置 `opening=True`，初始化 UID 分配进度和计数。中途接管传已知的 `stats`、`self.uidBase` 和装备身份。缺失的历史不会写成零，`stats.gold` 为累计花费。正刷新价可确定免费次数为零，零价不能确定剩余次数。
- `buy`、`sell`、`reward` 沿用单笔格式。装备触发的领奖传 `sourceItemUid`。「信标」还会销毁目标干员，需同时传入该干员的 `consumeUid`。已识别的赠送用 `op="gain"` 和 `grants=[{"kind":"item","id":item_id,"slot":4}]` 应用一次，合成由 Core 处理，不计设备动作。另有 `refresh`、`freeze`（切换）、`upgrade`，刷新和升级可传整数报价。序号从 1 递增，只有 `applied=True` 消耗序号。重复序号返回 `duplicate`。未应用时先看 `reason` 和 `observe`，若设备已经执行，用后续实测状态重建，不得重发输入或把旧状态当成已校准。
- `partial` 可能已应用。只读取 `view()` 的当前值，禁止再叠加 patch。`needs` 用 JSON Pointer 标明不可依赖的字段或槽位。刷新后新商品待观察。单装备商店扩一格时按原卡屏幕坐标映射动作索引，保留未读格标记，`rewardQueue` 记录已推演出的奖励，`rewardOffer` 由实际展示补入。出现单格赠装时可用 `session.observe(frame, {"self": {"uidBase": high}}, rack={4: item})` 只补装备格和分配进度。推理前检查所需字段，未知区域不能按空格解释。
- 帧号独立递增。传入 ScreenState 增量，省略未读字段，数组按整行替换。已知无后续奖励传 `rewardOffer=None`。仅在正常观察确认待处理批次时传 `confirm=True`。动作前可补入点击帧实际读到的字段，不能把缓存的模型输入整份写回。若看到冲突，会话从批次起点用引擎查找符合读数的动作前缀，丢弃后续预测，再合入实测值。若没有符合读数的前缀，只保留明确确认的部分。奖励弹窗遮挡的付费槽位和冻结状态不参与校准。检查 `divergence` 和 `rolledBack`。只有最终帧时无法唯一反推出哪次点击失败，已知漏点可指定 `missed=seq`。撤回的序号和分配过的 UID 均不再发放。
- 进入下一回合前需结清待确认动作。传 `{"match": {"round": n}, "self": ...}`，明确处于紧邻回合开始时加 `round_start=True` 重置回合计数。跨回合保留已确认的持仓、累计花费和技能计数。未传确认时，指定漏点及其后续动作列入 `rolledBack`，此前仍待确认的动作列入 `unconfirmed`，两组预测均撤回。结算收入、商店与外部部署结果通过观察更新。
- `sync_layout` 同步已执行的布阵，不确认待处理交易。回滚时保留与交易无关的移动。若移动涉及交易改变的区域，按 `needs` 重读相关区域。只有 `observe` 提交的实测整行才能解除该行的重读要求。回滚前已确认的装备 UID 仅在干员 UID、干员 ID 和装备列表均一致时沿用，不恢复原位置。
- `save()` 返回可 JSON 序列化的 schema 2 存档，包含模式、数据版本、当前视图、引擎状态、序号、帧号和 UID 上界。每批只保留一个可信起点，待确认动作只保存序号和参数。加载不重发设备输入。仅恢复同模式、同版本的可信 schema 2 存档。旧存档需重新观测后接管。
- Python 会话由创建它的线程使用。跨线程交接时，在原线程调用 `save()`，在目标线程调用 `restore_session()`。

### 局部校准与回滚

`session.observe(frame, state, ...)` 的可选参数如下。一次调用内所有变更一起生效，同一帧重放不重复入账。每个区域在一帧内只能选整行或局部读数之一。

| 参数 | 坐标与含义 |
|---|---|
| `hand`、`rack` | 以从零开始的物理槽号为键。手牌 10 格，装备架 5 格。 |
| `board` | 以 `(row, col)` 为键，按坐标更新棋盘。三连落点不确定时只补 `boardSlots` 中的格子。 |
| `confirm_through` | 只确认截至该动作序号的前缀。更晚的动作继续等待证据。 |
| `settled_seq` | 输入已执行但预测未应用时，先结清之前的待确认动作，再随实测持仓提交下一序号。只有实际采纳的完整行或有身份的单格可结清。未实读的资金、付费货架、计数和奖励状态标为未知。 |

整行待重读时，该区域的单格读数会被跳过。若没有其他有效持仓证据，结清返回 `status="unapplied"`，不提交这帧，也不消耗序号。可保存恢复后用同一 `settled_seq` 和实读整行重试，无需重发设备输入。上一次未投影的设备动作随存档保留。若购买前有一次性升星权益，结清时未实读 `self.tacticUpgrades` 会暂停后续购买推演。实测已用完传入 `{}`。明确换过同款装备时，回滚后须补读装备 UID。

招募使用 `sourceItemUid` 或 `consumeUid` 时，结清还需确认来源已经消耗。若来源仍在持仓或未认清的槽位中，返回 `unapplied` 和 `sourceUid`。把来源格的实读结果与招募结果一起提交，使用原结清序号，不要再次点击。

省略格子表示没有读到，`None` 表示实测为空，`{"occupied": True}` 表示占用但身份未知。此时旧 UID 只作补认线索，不能用于出售。认清后传入含 `kind`、`id` 的实体，已知 UID 和穿戴信息应一并传入。只读五格装备架会保留隐藏队列。已知溢出实体进入手牌时，将其 UID 随目标格传入，同一次校准会移除队列中的该 UID。

实测值会同步到未改动对应字段或格子的回滚快照。布阵缓存不能替代实测。回放按已执行的移动回执同步布局，跳过延迟意图。刷新、升级和冻结的 `after` 是预期值，不能确认点击。后续独立读数的确认数见 `confirmed_by_next_read`。

已提交但未推演的购买和领奖按顺序等待同回合的手牌校准。旧 UID 换槽不能证明获得新牌。无 UID 时，实读同款数量须超过操作前全部持仓中的同款数量。整行和单格按同一套物理坐标匹配，只有唯一的搬动解释时才沿用原 UID。新分配的 UID 是会话内编号。回放跨帧记录用过的 UID 和同回合已确认的同款数量，重复校准不能再次结清。成功结清的行号、槽位和 UID 见 `settlements`。

无法从手牌校准结清的输入单列在 `gaps`，计入 `unsettled`。后续读到完整的持仓、余额和付费货架时开启新回放段，序号在段内递增，保留 UID 上界，缺失的历史计数保持未知。重启次数见 `resumed_from_snapshot`。等待校准期间或中断后缺少完整快照时，单独推演的动作分别计入 `isolated_while_waiting` 和 `isolated_after_gap`，不延续推演结果。

实战验证时将 `ACT3_LIVE_DATA` 指向 Harness 的 `assets/static`，单独运行 `python tests/test_live_session.py` 和 `python tools/live_replay.py "$ACT3_LIVE_DATA" game*/decisions.jsonl`。两者直接读取与 Harness 相同的 V3_1_2 游戏表和 AlphaArk 资源，也接受完整 Core 数据包。

回放使用从首回合开始的完整决策日志。主统计只纳入声明相同 `gameData` 的日志，未标版本的历史轨迹单列在 `unversioned`，其他版本和混合日志列在 `skipped`。旧版 `*-trajectory.jsonl` 缺少部分装备回执。工具分别统计单笔快照、连续交易和商店动作，比较回执与预测字段，另列下一次快照校准冲突。快照可能含 Harness 自身维护的状态，不能作为独立实机准确率。
