# ArkGuardRL-Core

《卫戍协议：盟约》单人规程 20（`act3autochess@V3_1_1`，`mode_single_20`）的强化学习环境。Rust 引擎跑完整对局，买牌、升级、上阵、装备等决策交给 Python。策略研究在 [ArkGuardRL](https://github.com/HarcoChen/ArkGuardRL)。

## 安装

需要 Python 3.10+ 和 Rust stable，支持 Linux、macOS 和 Windows。

```sh
git clone https://github.com/ArkStrongholdRL/ArkGuardRL-Core.git
cd ArkGuardRL-Core
python -m pip install .
```

请自备 [AlphaArk v0.3.2](https://github.com/Archettto/alpha-ark/tree/v0.3.2) 的 `data/`、`engine/`、`training/econ/`，另把游戏数据放在 `data/stronghold-protocol/act3autochess-v3_1_1/`。默认布阵还需要 `models/placement-v0.2.0.genrs`。使用内置规则、外部布阵或回放时无需权重。

默认构建包含 `native-placement`。只编译不含原生布阵推理的扩展可用 `cargo build --locked -p arkguard-act3-python --no-default-features`。这条命令只编译，安装后的能力可用 `load(data).HAS_NATIVE_PLACEMENT` 查看。

默认构建由调用方提供经济动作。冻结布阵策略可以通过 `register_placement` 注册，由调用方在每局开始时指定模型。关闭原生布阵后仍可使用内置规则、外部布阵和已记录方案。

旧版经济策略网络、联机策略、推理服务和分析工具放在 `stronghold_rs` 的可选特性 `legacy-tools` 中。需要复现旧实验时运行 `cargo build --locked -p stronghold_rs --features legacy-tools --bin sh_env`。使用 Rust 接口直接加载经济权重、调用 `run_game` 或 `run_game_cap` 也需要启用该特性。

## 使用

```python
from arkguardrl_core.act3 import Act3Env, load

data = "/path/to/data"
env = Act3Env(data)
obs, result = env.reset(1, band="band_bonus", core="ursusShip", placement="builtin")
while obs is not None:
    action = 0                       # 候选行下标，共 obs["kc"][0] 个
    obs, result = env.step(action)   # 对局结束时 obs 为 None，result 为整局记录
```

存档、续打和指定阵容开局：

```python
obs, result = env.reset(1, placement="builtin")
state = env.save()                   # 任意决策点
obs, result = env.load(state)        # 从该决策继续
obs, result = env.load(state, {"seed": 7})   # 回到该回合开始，换后续随机数
obs, result = env.reset(1, core="ursusShip", start={
    "round": 12, "level": 5, "lp": 20, "layers": {"ursusShip": 60},
    "pieces": [{"id": "chess_char_4_03_a", "golden": True, "at": "field"}]})
```

自选干员在 `diy` 里指定，之后用 `charId` 当棋子 ID。现在只有莫菲丝和赤刃明霄陈（三技能）能用，每阶最多带 2 个：

```python
obs, result = env.reset(1, core="yanShip", start={
    "round": 12, "level": 5, "diy": [{"id": "char_1050_chen3", "tier": 5}],
    "pieces": [{"id": "char_1050_chen3", "golden": True, "at": "field"}]})
```

要从准备阶段中途继续模拟，给 `reset` 传入 `mid=True`。引擎先运行回合开始和准备阶段触发器，跳过本轮机变选择，再用录入值还原己方。缺失的历史随机数和未记录的触发次数无法从屏幕还原。示例中的空格保留在原位。

```python
obs, result = env.reset(1, core="ursusShip", start={
    "round": 4, "mid": True, "keep": True, "diy": [],
    "level": 4, "lp": 19, "funds": 17, "disabled": [],
    "shop": {"slots": [{"id": "chess_char_4_03_a"}, None, None, None, None, None]},
    "st": {"refreshes": 3, "buys": 2, "sells": 0, "steps": 5},
})
```

`keep=True` 跳过本轮的自动重排，仍可主动上下阵。给定的格子不可部署时会报错。可用 `disabled`、`stage`、`boss` 指定新对局的禁用盟约、地图和首领。传入 `disabled` 时，卡池和核心盟约观测都按录入列表生成。省略 `shop.slots` 时，商店按录入等级抽取。

`env.load(state)` 恢复保存时的决策点。传入覆写参数时，普通回合回到回合开始，导入当回合回到录入的准备阶段，丢弃此后的操作。例如 `env.load(state, {"seed": 7})` 保留录入时的棋盘和商店，之后的刷新使用新种子。改动等级时，干员和装备分区各自保留原顺序，新增格留空，超出容量的格子移除。

`start` 的全部字段见 [`apply_start`](crates/act3/src/seat.rs)。`env.describe()` 返回当前盘面、商店和候选动作的可读内容。

## 每局选择布阵方式

在 `reset` 传入 `placement`。省略时沿用旧版环境变量配置。显式选择时，同一池里的各局可以用不同策略。

| `placement` | 行为 |
| --- | --- |
| `"builtin"` | 保留引擎的初始布阵。 |
| `"external"` | 经济决策结束后，调用方用 `env.place(plan)` 提交完整阵型。 |
| `"recorded"` | 按回合应用 `layouts` 里的布阵。缺少所需回合或方案不合法会报错。 |
| 注册名 | 用 `env.register_placement(name, leader, normal=None, scorer=None)` 或同名池方法注册权重路径。首领回合用 `leader`，普通回合用 `normal`（省略时用 `leader`），可选评分器只用于普通回合。调用方根据任务选择注册名，`core` 不自动切换模型。 |

引擎先执行初始布阵和链接，再请求方案。场上没有干员或导入当回合指定 `keep=True` 时跳过请求。示例沿用请求中的初始阵型，然后按同样的经济动作回放。

```python
start = {"mid": True, "round": 4, "diy": [], "disabled": [],
         "pieces": [{"id": "chess_char_4_03_a", "at": "field"}]}
obs, result = env.reset(1, start=start, placement="external")
while obs is not None:
    if "placement" in obs:
        request = obs["placement"]
        obs, result = env.place(request["current"])
    else:
        obs, result = env.step(0)

obs, replay = env.reset(1, start=start, placement="recorded", layouts=result["placements"])
while obs is not None:
    obs, replay = env.step(0)
```

请求含 `state`、`summons`、`current`、`round`、`boss`、`core` 和独立采样用的 `seed`。方案每行为 `[uid, "行,列", "RIGHT"]`，朝向可取 `UP/RIGHT/DOWN/LEFT`。每名已上场干员必须出现一次，召唤物按可用数量填写。格式错误可修正后重新提交。格式正确但不合法的外部方案会保留初始阵型，原因记入 `fallback`。

`result["placements"]` 按回合记录实际采用的 `plan` 和 `fallback`。存档的 `state.layouts` 是已完成回合的 JSON 字符串，也能直接传给 `env.reset(..., layouts=...)`。重放需要相同开局和经济动作。仅续打请用 `env.load(state)`。旧版战斗搜索无法提供完整记录时，两者均为 `None`。

### 并行采样

`pool.recv(min=1)` 返回一部分已就绪的环境。经济观测和布阵请求可以单独出现，也可以在同一批出现，需分别处理。池接口的请求、方案及 `reset` 的 `start` 和 `layouts` 使用 JSON 字符串。每个方案要带上对应请求的 `request_id`，以免环境重开或读档后误用旧结果。

```python
import json

pool = load(data).Act3Pool(2)
for i, policy in enumerate(["external", "builtin"]):
    pool.reset(i, i + 1, start=json.dumps(start), placement=policy)
remaining = 2
while remaining:
    batch, done, errors = pool.recv()
    if errors:
        raise RuntimeError(errors)
    remaining -= len(done)
    if batch is None:
        continue
    if "env" in batch:
        ids = batch["env"].tolist()
        pool.act(ids, [0] * len(ids))
    if "placements" in batch:
        ids, requests = zip(*batch["placements"])
        rows = [json.loads(req) for req in requests]
        plans = [json.dumps(row["current"]) for row in rows]
        pool.place(list(ids), plans, [row["request_id"] for row in rows])
```

## 实战决策

`LiveEngine` 不推进对局。它按屏幕上读到的局面还原座位，用训练时的同一套候选和特征给出模型输入与合法动作，在 Python 进程内运行。无需启用 `native-placement` 或加载原生模型。调用方提供布阵词表和解码函数。

```python
from arkguardrl_core.live import LiveEngine, Placement

engine = LiveEngine("/path/to/alpha-ark", "/path/to/act3autochess-v3_1_1")
inputs, actions = engine.inputs(state, "econ", stats={"steps": 3, "buys": 1, "sells": 0, "refreshes": 0})
# inputs 是各列数组，列名同下文「观测」；actions 与候选一一对应：[{"kind": "buy", "idx": 2}, …]

# vocabulary 是 .genrs 文件头里的 tab（JSON 字符串），decode(inputs) 返回每个棋子的部署格序号和朝向
placement = Placement(vocabulary, decode)
engine.layout(state, placement)      # 回合末的站位：{"plan": [[uid, "行,列", 朝向], …], "changed": …, "fallback": …}
engine.placement(state)              # 站位生成器的输入
```

它还回答对局中的引擎问题：

```python
engine.preview(3, ["enemy_1007_slime"], factions=["FLY"], partial=True)   # 由屏幕上的敌人种类还原整波敌情
engine.layout(state, placement, fill=True)   # 先补满空位、装上被动装备，再给站位
engine.evaluate(state, placement, [{"name": "buy", "slot": 2}])   # 假设买卖后打一场，给出扣血和漏怪
engine.kill_chance(state, card)      # 当前阵容击杀悬赏目标的概率
engine.weakest(state)                # 整备区满时，按训练规则该卖掉的干员
engine.squad({"chess_char_5_diy1_a": {"charId": "char_1050_chen3", "skillIndex": 2}})   # 自选干员的棋子记录
```

默认按单人 20 级读数据，多人对局传 `mode="mode_multi_abyss"` 等模式名。`state` 和其余字段见 [`live.rs`](crates/act3/src/live.rs)。引擎开关每个进程只读一次，因此 `LiveEngine` 和 `Act3Env` 不能放在同一进程。

## 观测

`recv` 把经济决策的行首尾相接，按 `tn`、`kc` 切分。布阵请求单独放在 `placements` 中。

| 字段 | 内容 |
| --- | --- |
| `env`、`round`、`phase` | 对局编号、回合、阶段（`PHASES`） |
| `tn`、`ti`、`tf` | 每局 token 数，token 的整数列与浮点列 |
| `kc`、`ct`、`cy`、`ca`、`cb`、`ci`、`cd`、`ptr` | 每局候选数，候选的类型、编号、特征和指向的 token |
| `core`、`bond` | 指定的核心盟约，及其人数、档位、是否激活、层数 |

列定义见 [`tokens.rs`](crates/act3/src/econ/tokens.rs) 和 [`cands.rs`](crates/act3/src/econ/cands.rs)。

## 规则维护与对拍

`env.pool.bands` 返回当前数据和模式可用的指挥官。新增指挥官可复用已有规则，开局时会检查技能链、目标和引用的效果。旧接口 `BANDS` 保留 V3_1_1 的兼容列表。

[维护说明](tools/README.md)包含参考服版本、效果覆盖扫描、JS 逐步对拍和两次构建之间的整局回归。

## 许可

代码 GPL-3.0-or-later，引擎来自 AlphaArk 与 alpha-ark-cond，规则移植自 Stronghold Protocol，见 [NOTICE](NOTICE.md)。非官方项目，与游戏运营方无关。旧的 0.3.3 绝境模式运行时在提交 [`6746e7c`](https://github.com/ArkStrongholdRL/ArkGuardRL-Core/tree/6746e7c) 及之前。
