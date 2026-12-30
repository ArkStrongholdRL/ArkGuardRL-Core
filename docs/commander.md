# 指挥官规则维护与对拍

以下命令从 Core 根目录运行，只用 CPU。按[安装说明](../README.md#安装)准备同版数据。JS 对拍还需要 Node.js 和独立的 Stronghold Protocol 检出目录。

## 固定参考服

参考服固定在 `dev` 的 [r130 · 9a1ffcc4](https://github.com/sganggs/Stronghold-Protocol/commit/9a1ffcc4aa0de0067794478abfefd9653a1b6f4b)。对拍与数据准备共用[版本清单](../crates/act3/data/reference.json)。升级时一并审查提交号、数据树和 [SHA-256 清单](../tools/reference/act3autochess-v3_1_2.sha256)。

## 准备训练数据

单人开发与 CI 共用 [Static 固定版本](https://github.com/ArkStrongholdRL/ArkHarness-static/tree/611521ed0aef1ada6a957d8d21f822ac51b541c7) 和 [ModelScope V2 权重](https://modelscope.cn/models/HarcoChen/ark-field/resolve/961bea573522fc1b8fb1c103faec6213d8454a23/placement/v3_1_2/formation-v2.genrs)。以下命令在新目录组装训练包，校验游戏表、配装摘要、单人首领血池和权重。工具保留全池实机表，另按 `diy_pool.json` 的顺序从全池选择对应技能。倍率表直接来自 Static 的 `alpha-ark/training/econ/full/enemy_buffs_single20.json`。

```sh
export DATA=/path/to/act3-solo
python3 tools/prepare_data.py "$DATA" --static /path/to/ArkHarness-static --model /path/to/formation-v2.genrs
python3 tools/prepare_data.py --check "$DATA"
```

需要多人首领规则或重新导出战斗定义时，使用完整构建流程。需要 Git、Node.js 和 [AlphaArk v0.3.2](https://github.com/Archettto/alpha-ark/tree/v0.3.2) 的 Git 检出目录。使用独立的参考服检出目录，输出路径必须尚不存在。

```sh
export SP_REPO=/path/to/Stronghold-Protocol
export DATA=/path/to/act3-data
git -C "$SP_REPO" switch --detach 9a1ffcc4aa0de0067794478abfefd9653a1b6f4b
python3 tools/prepare_data.py "$DATA" --alphaark /path/to/alpha-ark
python3 tools/prepare_data.py --check "$DATA"
```

迁移已有训练包时，在生成命令后加 `--source /path/to/old-data`，沿用原技能、模组、自选池、经济表和敌方增益记录。工具从参考服复制 16 份游戏表，用固定版本的 AlphaArk 脚本重建布阵表、自选表和战斗数据。可选的 `models/*.genrs` 按原名复制，权重不计入校验。准备完成后，把 `$DATA` 传给 `Act3Env`。运行模拟器无需两个上游仓库。

V3_1_2 沿用 AlphaArk 的 V3_1_1 训练输入。训练读取限定自选池，实战读取全池，两者共用全池战斗定义。联合模拟按模式设置 `SH_BOSSRULES`，例如 `$DATA/data/bossrules_mode_multi_abyss.json`。r130 更新单人等级 15–19 的敌方倍率，等级 20 不变。保留 Core 的战斗时钟，未移植 r129 的通用攻击计帧逻辑。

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

Python 的 [load()](../src/arkguardrl_core/act3.py) 使用 `SH_REAL_FIXES=all,-solomove` 和 `SH_SOLO_MOVE=training`。数据版本为 V3_1_1 或 V3_1_2 时，训练补丁在单人规程 20 第 3–15 回合把基础移速倍率 1.0 调为 1.3。已有的 1.3 和其他自定义倍率保持原值。波次、首领战中途召唤和布阵估算共用此规则，真机时钟独立控制。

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

脚本默认用内置布阵和真实战斗，按记录的动作索引比较决策输入、局面、布阵、逐回合详情和结局，忽略耗时。部分用例还检查读档和布阵回放。`--leaders` 追加两局从第 14 回合打到第 15 回合的用例，分别保留和重排导入阵型，另加一局直接从第 15 回合开始。记录时加 `--placement default` 可使用训练包内的 V2 权重，校验时沿用记录的布阵方式和用例。整局回归仅检查两次构建在这些轨迹上的一致性。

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

Harness 识别画面并发送操作。Core 用 Game 执行动作，按 Harness 传入的观测纠正当前状态。会话不判定点击成败，不保存操作历史，也不从余额差异反推失败动作。

```python
session = engine.session(screen, version="act3autochess@V3_1_2", opening=True)
result = session.issue(1, {"op": "refresh", "price": 1})
# 下一帧只读到了余额和货架，其他字段保持原值。
session.observe(1, {"self": {"funds": funds, "shop": {"slots": visible_slots}}})
view = session.view()
checkpoint = session.save()
session = engine.restore_session(checkpoint)
```

- 仅在第一回合首个动作前使用 `opening=True`。中途接管传已知的持仓、装备身份和 `stats`。动作序号和观测帧号独立递增，只有 `applied=True` 才消耗动作序号。它表示引擎接受了输入，实机结果以观测为准。
- 策略使用 `view()` 或 `inputs()`。同一动作中已知变化立即生效，`needs` 用路径和原因标出需要补读的部分。刷新已经扣费时，等观测到货架再买。装备待识别不影响已知费用的刷新。
- `observe` 只传本帧读到的值。数组按行替换，单格用 `hand={1: piece}`、`rack={4: None}`、`board={(2, 3): piece}`。同一区域每帧只用一种表示。省略表示没读，`None` 表示空，`{"occupied": True}` 表示占用但身份未知。会话分配新 UID，局部补读无需另传 `uidBase`。
- 正常进入紧邻的下一回合时传 `match.round` 和 `round_start=True`，返回的 `prep` 描述本轮效果。整备所需的身份未读齐时，补齐观测后执行一次，存档恢复保留这一状态。同帧实测值优先。中途接管不传该标志。只读到合成或补位结果时直接 `observe`，不再发 `gain`。
- 只修正余额会保留计数。已知计数用 `stats` 覆盖，无法确认的用 `stats={"buys": None, "spent": None, "gold": None}` 等显式置为未知。Core 不根据余额差推断历史。
- `save()` 保存当前 Game、观测上下文和序号。使用同模式、同数据版本的可信 schema 5 存档。Python 会话在创建它的线程上使用，跨线程可保存后在目标线程恢复。

从存档恢复后，直接读 `view()["seq"]` 和 `view()["frame"]` 续接编号。当前指令费用见 `view()["command"]["currentCost"]`。用 `engine.enemy_scale(round)` 查询单人规程的生命、移速、攻击倍率和攻速加值，当前回合也见 `view()["enemyScale"]`。规程 20 使用 Core 的实测表，其他单人规程使用模式表。

回合末名单和装备已定时，只调用一次 `engine.layout(state, placement, fill=False)`。两种模式都先按返回的 `plan` 调整站位，再按同一方案的 `summons` 落位召唤物，每项为 `[召唤物 ID, 持有者 UID, "行,列", 朝向]`。原地不动的召唤物保留在 `plan` 中，无需另行部署。只有 `fill=True` 会补上替补、自动穿戴被动装备并返回 `equips`。`layout` 默认 `fill=False`，`evaluate` 默认 `fill=True`。

布阵计划本身不改变实局。调用方按实际执行顺序逐步 `issue`，中断后只保留已提交的步骤。

| `op` | 动作参数 |
| --- | --- |
| `buy`、`sell`、`reward` | 购买和领奖可传 `slot` 或 `from={"area":"shop","slot":0}`（领奖用 `reward`）。出售传 `uid` 或 `from`。奖励道具和消耗对象可用 `sourceItem` 和 `consume` 指定位置。 |
| `choice` | 传已选战术 `card={"kind":"tactic","id":...}`。引擎执行战术，剩余升级次数和免费刷新次数见 `self.tacticUpgrades` 与 `self.shop.freeRefreshes`。 |
| `refresh`、`freeze`、`upgrade` | 刷新、冻结和升级由引擎处理。 |
| `gain` | 只在看到整批原始赠品时提交一次，数量不齐时保留原状态和序号。只看到部分最终格子时用 `observe` 逐格校准。传 `source`（prep 或 choice）和 `grants`。 |
| `move` | `from={"area":"hand","slot":0}` 和 `to={"row":9,"col":3}`、`dir="RIGHT"`，支持换位和原地转向。撤下用 `to={"area":"hand","slot":4}`。 |
| `equip`、`destroy` | 装备来源传 `from={"area":"temp","slot":4}`，穿戴目标用 `target` 指定手牌格或棋盘坐标。满装时用 `replaceSlot`（从 0 开始）或 `replaceUid`（也接受 `replace`）指定替换对象。省略时替换最早穿戴的装备，指定对象不匹配时拒绝操作。销毁只传 `from`。原 UID 参数仍可用。 |
| `command` | 从 `view()["command"]` 读取 `currentCost`、`usable`、`reason` 和 `targets`。传选中的 `target`，可带 `effectId` 和 `price`。 |

- 旧 Harness 读取的 `pending` 和 `pendingAreas` 始终为空，`confirm` 不再改变状态。已移除 `missed`、`confirm_through` 和 `settled_seq`。调用方直接提交观测，不再等待冲突或回滚报告。

设置 `ACT3_LIVE_DATA` 指向 Harness 的 `assets/static` 或 Core 数据包，单独运行 `python tests/test_live_session.py` 和 `python tools/live_replay.py "$ACT3_LIVE_DATA" game*/decisions.jsonl`。回放按日志中的状态纠正，未标版本的日志单列在 `unversioned`。历史快照可能含缓存值，不能用作独立实机准确率。
