# 用 LiveEngine 接入实机

Core 保存对局状态、给出可选动作。调用方负责读画面和点击。实机用的 `LiveEngine` 和训练用的 `Act3Env` 要放在不同的 Python 进程，引擎每个进程只读一次配置。

## 创建会话

把 `data` 换成 [Core 数据目录](data.md)。下面用一份示例开局演示买入、读取余额、存档和恢复。

```python
from pathlib import Path
from arkguardrl_core.live import Formation, LiveEngine, VERSION, resource_paths

data = Path("/path/to/data")
engine = LiveEngine(*resource_paths(data))
card = {"kind": "chess", "id": "chess_char_1_07_a", "price": 2, "sold": False}
state = {
    "match": {"round": 1, "stageId": "act3autochess_m09"},
    "self": {
        "hand": [None] * 10, "board": [], "temp": [None] * 5,
        "funds": 10, "bandId": "band_bonus", "lp": 24,
        "shop": {"slots": [card] * 3, "frozen": False, "level": 1,
                 "freeRefreshes": 0, "upgradePrice": 5},
    },
}
session = engine.session(state, version=VERSION, opening=True)
result = session.issue(1, {"op": "buy", "slot": 0, "id": card["id"], "price": 2})
session.observe(1, {"self": {"funds": 8}})
session = engine.restore_session(session.save())
view = session.view()
inputs, actions = session.inputs("econ")
```

默认模式为单人规程 20，其他模式在创建引擎时传入 `mode`。

## 每一步怎么走

1. **读画面**　`session.observe(frame, state)`，只传这一帧真正读到的字段，`frame` 每次递增。
2. **补读**　看 `session.view()["needs"]`。键是缺少的字段路径，如 `/self/shop/slots`，值是原因。读到后再 `observe`。依赖缺失字段的动作不会出现在候选里。
3. **选动作**　`inputs, actions = session.inputs("econ")`。`inputs` 交给模型，列见[观测](usage.md#观测)。选中第几行，就执行 `actions` 里的第几个。
4. **点击并提交**　点击后调用 `session.issue(seq, action)`，`seq` 为 `view()["seq"] + 1`。只有 `applied` 为 `True` 才占用这个序号，否则看 `reason`，补读后用同一序号重发。
5. **进入下一回合**　选到 `end` 就结束整备。下一回合开始时，用 `observe` 传新的 `match.round` 和 `round_start=True`。

`inputs` 的候选和 `issue` 的动作写法不同，按下表转换：

| 候选 | 提交给 `issue` |
| --- | --- |
| `{"kind": "buy", "idx": 0}` | `{"op": "buy", "slot": 0, "id": 商品ID, "price": 价格}` |
| `{"kind": "sell", "uid": 5}` | `{"op": "sell", "uid": 5}` |
| `{"kind": "level"}` | `{"op": "upgrade"}` |
| `{"kind": "refresh"}`、`{"kind": "freeze"}` | `{"op": "refresh"}`、`{"op": "freeze"}` |
| `{"kind": "field", "uid": 5, "to": …}` | `{"op": "move", "uid": 5, "to": {"row": 9, "col": 6}, "dir": "RIGHT"}` |
| `{"kind": "bench", "uid": 1, "to": …}` | `{"op": "move", "uid": 1, "to": {"area": "hand", "slot": 1}}` |
| `{"kind": "equip", "item": 6, "target": 1}` | `{"op": "equip", "from": {"area": "temp", "slot": 0}, "target": {"row": 9, "col": 3}}`，两个 UID 换成所在位置 |
| `{"kind": "end"}` | 不提交，结束整备 |

全部动作见[动作参数](#动作参数)。

## state 字段

除 `match.round` 外，字段都可以省略。会话把缺少的必要字段列进 `needs`，单帧接口则按默认值计算，因此单帧调用要尽量填全。

| 字段 | 内容 | 缺少时 |
| --- | --- | --- |
| `match.round` | 当前回合 | 报错 |
| `match.stageId` | 地图 ID | 布阵返回 `fallback` |
| `match.bossId`、`hiddenBossId` | 最终攻坚和隐藏核心的首领 ID | 对应回合无法确定首领 |
| `match.disabledBonds`、`factions` | 禁用盟约、本局特殊敌人类型 | 按没有禁用、类型未知处理 |
| `self.funds`、`lp`、`bandId` | 余额、生命、指挥官 | `funds` 进入 `needs` |
| `self.shop` | `slots`、`level`、`frozen`、`freeRefreshes`、`upgradePrice` | 会话无法创建，缺单项时进入 `needs` |
| `self.hand`、`temp` | 手牌 10 格、装备栏 5 格，空格为 `None` | 进入 `needs` |
| `self.board` | 场上棋子，每个带 `row`、`col`、`dir` | 进入 `needs` |
| `self.uidBase` | 已用过的最大 UID。中途接管时传入 | 进入 `needs` |
| `self.nextEnemies` | 本回合敌人 ID | 不能布阵和模拟战斗 |
| `self.deployCap`、`deployTiles` | 部署上限、可用格 `{"行,列": {}}` | 按默认上限和整张地图处理 |
| `self.bonds`、`command`、`bounties`、`diy` | 盟约层数、指挥官技能、悬赏、自选干员 | 按没有处理 |

棋子写作 `{"kind": "chess", "id": …, "uid": 1, "items": [装备ID], "itemUids": [UID]}`，装备的 `kind` 为 `item`，召唤物为 `token` 并带 `ownerUid`。商品写作 `{"kind", "id", "price", "sold"}`。解析代码在 [`import.rs`](../crates/act3/src/live/import.rs)。

## 会话规则

Harness 识别画面并发送操作。Core 用 Game 执行动作，按 Harness 传入的观测纠正当前状态。会话不判定点击成败，不保存操作历史，也不从余额差异反推失败动作。

- 仅在第一回合首个动作前使用 `opening=True`。中途接管传已知的持仓、装备身份和 `stats`。动作序号和观测帧号独立递增，只有 `applied=True` 才消耗动作序号。它表示引擎接受了输入，实机结果以观测为准。
- 策略使用 `view()` 或 `inputs()`。同一动作中已知变化立即生效，`needs` 用路径和原因标出需要补读的部分。刷新已经扣费时，等观测到货架再买。装备待识别不影响已知费用的刷新。
- `observe` 只传本帧读到的值。数组按行替换，单格用 `hand={1: piece}`、`rack={4: None}`、`board={(2, 3): piece}`。同一区域每帧只用一种表示。省略表示没读，`None` 表示空，`{"occupied": True}` 表示占用但身份未知。会话分配新 UID，局部补读无需另传 `uidBase`。
- 正常进入紧邻的下一回合时传 `match.round` 和 `round_start=True`，返回的 `prep` 描述本轮效果。整备所需的身份未读齐时，补齐观测后执行一次，存档恢复保留这一状态。同帧实测值优先。中途接管不传该标志。只读到合成或补位结果时直接 `observe`，不再发 `gain`。
- 只修正余额会保留计数。已知计数用 `stats` 覆盖，无法确认的用 `stats={"buys": None, "spent": None, "gold": None}` 等显式置为未知。Core 不根据余额差推断历史。
- `save()` 保存当前 Game、观测上下文和序号。使用同模式、同数据版本的可信 schema 5 存档。Python 会话在创建它的线程上使用，跨线程可保存后在目标线程恢复。
- 旧 Harness 读取的 `pending` 和 `pendingAreas` 始终为空，`confirm` 不再改变状态。已移除 `missed`、`confirm_through` 和 `settled_seq`。调用方直接提交观测，不再等待冲突或回滚报告。

从存档恢复后，直接读 `view()["seq"]` 和 `view()["frame"]` 续接编号。当前指令费用见 `view()["command"]["currentCost"]`。用 `engine.enemy_scale(round)` 查询单人规程的生命、移速、攻击倍率和攻速加值，当前回合也见 `view()["enemyScale"]`。规程 20 使用 Core 的实测表，其他单人规程使用模式表。

回合末名单和装备已定时，只调用一次 `engine.layout(state, placement, fill=False)`。两种模式都先按返回的 `plan` 调整站位，再按同一方案的 `summons` 落位召唤物，每项为 `[召唤物 ID, 持有者 UID, "行,列", 朝向]`。原地不动的召唤物保留在 `plan` 中，无需另行部署。只有 `fill=True` 会补上替补、自动穿戴被动装备并返回 `equips`。`layout` 默认 `fill=False`，`evaluate` 默认 `fill=True`。

有会话时，`session.arrange(out['plan'], out['summons'])` 把目标布阵换成按顺序执行的动作，每个都能直接交给 `issue`（场上和手牌之间、场上之间的拖动，含换向），调用本身不改变会话。重构体只能拖回手牌、不能撤回，它回手牌的动作要用拖动执行。它不穿戴装备，`equips` 仍由调用方处理。

- `{status: 'ok', steps, left}`：`steps` 已在会话副本上逐个执行过。`left` 是目标没有提到、又撤不回的召唤物数量。
- `{status: 'partial', observe}`：先读这些字段。盟约待选等 `issue` 不接受走位的状态也按它的返回格式给出，带 `reason`。
- `{status: 'unsolvable', reason}`：目标违反部署规则，或没有可用的挪动顺序。

同一干员且装备相同的几份视为一样：目标只认哪个格子要哪种干员，召唤物跟随主人的格子而不是 UID。先放干员，再放召唤物。一步走不到时，先做最多两个铺垫动作：把手里的召唤物放上场腾出手牌槽，或把场上某个单位挪开、撤下（主人经别的格子中转也属于这类）。需要更多铺垫的局面会返回 `unsolvable`，不代表一定无解。不保证步数最少。可放格子取会话读到的 `deployTiles`，也可用 `deploy_tiles` 传入；移动只落在这些格子上。待部署区第 5 格之后的隐藏单位不会被拖动。

布阵计划本身不改变实局。调用方按实际执行顺序逐步 `issue`，中断后只保留已提交的步骤。

### 动作参数

| `op` | 动作参数 |
| --- | --- |
| `buy`、`sell`、`reward` | 购买和领奖可传 `slot` 或 `from={"area":"shop","slot":0}`（领奖用 `reward`）。出售传 `uid` 或 `from`。奖励道具和消耗对象可用 `sourceItem` 和 `consume` 指定位置。 |
| `choice` | 传已选战术 `card={"kind":"tactic","id":...}`。引擎执行战术，剩余升级次数和免费刷新次数见 `self.tacticUpgrades` 与 `self.shop.freeRefreshes`。 |
| `refresh`、`freeze`、`upgrade` | 刷新、冻结和升级由引擎处理。 |
| `gain` | 只在看到整批原始赠品时提交一次，数量不齐时保留原状态和序号。只看到部分最终格子时用 `observe` 逐格校准。传 `source`（prep 或 choice）和 `grants`。 |
| `move` | `from={"area":"hand","slot":0}` 和 `to={"row":9,"col":3}`、`dir="RIGHT"`，支持换位和原地转向。撤下用 `to={"area":"hand","slot":4}`。 |
| `equip`、`destroy` | 装备来源传 `from={"area":"temp","slot":4}`，穿戴目标用 `target` 指定手牌格或棋盘坐标。满装时用 `replaceSlot`（从 0 开始）或 `replaceUid`（也接受 `replace`）指定替换对象。省略时替换最早穿戴的装备，指定对象不匹配时拒绝操作。销毁只传 `from`。原 UID 参数仍可用。 |
| `command` | 从 `view()["command"]` 读取 `currentCost`、`usable`、`reason` 和 `targets`。传选中的 `target`，可带 `effectId` 和 `price`。 |

中途接管时，`stats` 要带上本回合计数和技能计数，否则 `issue` 会返回 `missing command counters`：

```python
stats = {"steps": 0, "buys": 0, "sells": 0, "refreshes": 0, "extra": {}, "counters": {}}
session = engine.session(state, version=VERSION, stats=stats)
```

只有确实知道没有触发过，才把 `extra` 和 `counters` 填成空对象。

## 从单帧获取决策和布阵

只有一帧完整盘面时，直接把 `state` 传给引擎。下面是第 9 回合，场上四名干员，敌人已读出：

```python
team = [("chess_char_4_03_a", 9, 3), ("chess_char_5_03_a", 9, 5),
        ("chess_char_3_03_a", 10, 3), ("chess_char_5_05_a", 9, 4)]
state = {
    "match": {"round": 9, "stageId": "act3autochess_m10"},
    "self": {
        "hand": [None] * 10, "temp": [None] * 5,
        "board": [{"kind": "chess", "id": i, "uid": n, "row": r, "col": c, "dir": "RIGHT"}
                  for n, (i, r, c) in enumerate(team, 1)],
        "funds": 10, "bandId": "band_bonus", "lp": 20, "deployCap": 8,
        "nextEnemies": ["enemy_1148_dssbr", "enemy_1148_dssbr_2", "enemy_1439_dslntf"],
        "shop": {"slots": [card], "frozen": False, "level": 5,
                 "freeRefreshes": 0, "upgradePrice": 5},
    },
}
stats = {"steps": 0, "buys": 0, "sells": 0, "refreshes": 0}
inputs, actions = engine.inputs(state, "econ", stats=stats)
placement = Formation(data / "models/formation-v2.genrs")
result = engine.layout(state, placement)
assert result["fallback"] is None
print(result["plan"])                # [[uid, "行,列", 朝向], …]
```

`fallback` 不为 `None` 时，模型没有给出新阵型，`plan` 是原来的站位。最常见的是 `no wave fits the enemies shown`，说明 `nextEnemies` 没读全或读错，重读敌人后再调用。

也可以用 `arkguardrl_core.live.Placement(vocabulary, decode)` 接入自己的布阵网络，网络输入由 `engine.placement(state)` 给出。

其他查询按需调用。`evaluate` 只支持普通回合，敌人对不上时会抛出 `RuntimeError`。用 `engine.kill_chance(state, bounty_card)` 计算击杀概率时，传入对应的悬赏卡牌。

```python
engine.preview(3, ["enemy_1007_slime"], factions=["FLY"], partial=True)   # 由屏幕上的敌人种类还原整波敌情
engine.layout(state, placement, fill=True)   # 先补满空位、装上被动装备，再给站位
engine.evaluate(state, placement, [{"name": "buy", "slot": 0}])   # 假设买卖后打一场，给出扣血和漏怪
engine.weakest(state)                # 整备区满时，按训练规则该卖掉的干员
engine.squad({"chess_char_5_diy1_a": {"charId": "char_1050_chen3", "skillIndex": 2}})   # 自选干员的棋子记录
```

## 实战单笔交易

连续对局用上面的会话即可。这个接口只推演一次交易，不保存状态。

实战入口统一用 `Data::supports_round` 判断回合。模式表的 `lastRound` 只表示常规末回合，另有 `hiddenRound` 的模式也接受该回合。例如常规第 14 回合后可以进入隐藏第 15 回合。是否实际触发隐藏首领由对局状态决定。

`LiveEngine.transaction(state, action, version="act3autochess@V3_1_2", stats=stats)` 使用引擎加载的模式规则。若提供 `state.config.modeId`，它必须与引擎模式一致。每次从独立的 ScreenState 推演一次已选动作，不执行设备输入，也不修改调用方的状态。交易只检查当前指挥官身份和交易前后生效的效果。后续未解锁的技能和需要手动施放的「保护」技能不阻断普通交易，未知被动效果返回 `partial`。整局模拟仍校验完整技能链。

- `state.match` 提供回合、关卡和禁用盟约等信息。`self` 提供余额、指挥官、手牌 10 格、装备栏 5 格及溢出队列、棋盘和商店。商店需要等级和 `freeRefreshes`。每件装备在持有者的 `itemUids` 中与 `items` 一一对应。`self.uidBase` 是已经分配过的最大 UID，包括已经离场的实体。
- `action` 包含 `op`、从零开始的 `slot`、`id` 和整数 `price`。`buy` 使用商店槽位，`sell` 还要传 `area`（hand 或 board）与 `uid`，槽位对应输入数组下标。`reward` 使用 `rewardOffer.slots` 的下标且价格为零。一次可多选时传入该奖励的 `picks` 和 `taken`。
- `stats` 沿用决策接口的回合计数。`extra` 是回合内的技能计数，`counters` 是跨回合计数。已知初始值时传空对象，未知时省略。远见和奇迹达到金币档位时，须在 `counters` 中显式提供已领档数 `bondaddon:visi:paid` 和 `bondaddon:mira:paid`，未领填 0。缺少对应计数时，结果省略 `funds` 和 `fundsDelta`。同回合后续交易沿用 `patch.stats`，新回合仅继承跨回合计数并重置回合计数。

返回的 `status` 为 `exact`、`partial` 或 `rejected`。只消费 `patch` 中存在的字段。持仓按变动的整行替换，`fundsDelta` 仅供解释，禁止再加到返回的余额上。`rewards` 表示队首是否消耗及新增奖励，不填充未展示的卡牌。随机抽取或缺失计数时，查看 `reason`、`observe` 及可选的 `rackSlots`、`boardSlots`。未返回的待观察行不能当作未变化。场上有多名同名干员合成时，精锐干员落在行号最大的一格，行号相同取列号最大的，朝向沿用该格原干员。领取商店奖励（`reward`）触发这种合成时，落点以画面为准：`boardSlots` 给出原来的两格，会话同时把它们列入 `needs`。调用方在同一帧读这两格，用 `observe` 的 `board` 一起提交，空格传 `None`，实际位置随会话存档。推演成功不证明输入已生效，调用方应在下一次正常观察时校准。

换货影响商店时，`observe` 包含 `shop`，调用方须丢弃旧货架缓存。随机赠装可能参与合成时，穿戴装备的区域也会列为待观察，结果不返回依赖抽取结果的持仓、UID、合成和奖励计数。

## 核对实机日志

设置 `ACT3_LIVE_DATA` 指向 Harness 的 `assets/static` 或 Core 数据包，单独运行 `python tests/test_live_session.py` 和 `python tools/live_replay.py "$ACT3_LIVE_DATA" game*/decisions.jsonl`。回放按日志中的状态纠正，未标版本的日志单列在 `unversioned`。历史快照可能含缓存值，不能用作独立实机准确率。
