# 用 Act3Env 训练策略

先按[安装说明](../README.md)装好 Python 包，再[准备数据目录](data.md)。接入实机请看 [LiveEngine](live.md)。

## 训练环境

```python
from arkguardrl_core.act3 import Act3Env

data = "/path/to/data"
env = Act3Env(data)
obs, result = env.reset(1, band="band_bonus", core="ursusShip", placement="builtin")
while obs is not None:
    action = 0                       # 候选行下标，共 obs["kc"][0] 个
    obs, result = env.step(action)   # 对局结束时 obs 为 None，result 为整局记录
```

示例每次选第一个候选，方便先跑通一局。接入策略时，让模型给当前的 `obs["kc"][0]` 个候选打分，再把选中行的下标传给 `step`。每步的候选都会变化，可以用 `env.describe()` 查看当前动作的含义。

`env.describe()["candidates"]` 与候选行一一对应，例如下面这一步传 `4` 就是买下那名干员：

```python
[['end'], ['refresh'], ['level'], ['freeze'], ['buy', 'chess_char_4_03_a']]
```

对局结束时，`result["result"]` 是战果，`result["rounds"]` 是每回合的盘面，`result["placements"]` 是每回合的布阵。战果里常用的字段：

| 字段 | 内容 |
| --- | --- |
| `win`、`dead`、`round` | 是否通过最终攻坚、是否中途阵亡、结束时的回合 |
| `hid`、`hcl` | 是否进入隐藏核心、是否击破 |
| `fa`、`hc` | 最终攻坚和隐藏核心的伤害占比，通过时为 1 |

示例用 `placement="builtin"` 保留初始阵型。省略该参数会加载数据包里的默认布阵模型。接自己的网络或回放已有阵型，见[布阵与回放](placement.md)。

## 存档与续打

在任意决策点保存状态。要比较两种选择，可以读回同一份存档，再执行另一个合法动作。

```python
obs, result = env.reset(1, placement="builtin")
state = env.save()                   # 任意决策点
obs, result = env.load(state)        # 从该决策继续
obs, result = env.load(state, {"seed": 7})   # 回到该回合开始，换后续随机数
```

## 指定开局

下面从第 12 回合开始，场上已有一名金色干员。

```python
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

## 从准备阶段中途接管

要从准备阶段中途继续模拟，给 `reset` 传入 `mid=True`。引擎先运行回合开始和准备阶段触发器，跳过本轮机变选择，再用录入值还原己方。缺失的历史随机数和未记录的触发次数无法从屏幕还原。示例中的空格保留在原位。

```python
obs, result = env.reset(1, core="ursusShip", start={
    "round": 4, "mid": True, "keep": True, "diy": [],
    "level": 4, "lp": 19, "funds": 17, "disabled": [],
    "shop": {"slots": [{"id": "chess_char_4_03_a"}, None, None, None, None, None]},
    "st": {"refreshes": 3, "buys": 2, "sells": 0, "steps": 5},
})
```

`round` 可设为隐藏核心所在回合（单人规程为 15）。此时视为已通过最终攻坚，按录入的生命和层数进入隐藏核心。`hidden` 不属于当前模式时会报错。

`keep=True` 跳过本轮的自动重排，仍可主动上下阵。给定的格子不可部署时会报错。可用 `disabled`、`stage`、`boss`、`hidden` 指定新对局的禁用盟约、地图、首领和隐藏核心。传入 `disabled` 时，卡池和核心盟约观测都按录入列表生成。省略 `shop.slots` 时，商店按录入等级抽取。

`env.load(state)` 恢复保存时的决策点。传入覆写参数时，普通回合回到回合开始，导入当回合回到录入的准备阶段，丢弃此后的操作。例如 `env.load(state, {"seed": 7})` 保留录入时的棋盘和商店，之后的刷新使用新种子。改动等级时，干员和装备分区各自保留原顺序，新增格留空，超出容量的格子移除。

`start` 的全部字段见 [`apply_start`](../crates/act3/src/seat.rs)。`env.describe()` 返回当前盘面、商店和候选动作的可读内容。

## 观测

单局时只读取第 0 局的计数。[并行采样](placement.md#并行采样)时，`pool.recv()` 把经济决策的行首尾相接，按 `tn`、`kc` 切分。布阵请求单独放在 `placements` 中。

| 字段 | 内容 |
| --- | --- |
| `env`、`round`、`phase` | 对局编号、回合、阶段（`PHASES`） |
| `tn`、`ti`、`tf` | 每局 token 数，token 的整数列与浮点列 |
| `kc`、`ct`、`cy`、`ca`、`cb`、`ci`、`cd`、`ptr` | 每局候选数，候选的类型、编号、特征和指向的 token |
| `core`、`bond` | 指定的核心盟约，及其人数、档位、是否激活、层数 |

盟约 token（`ti` 第 0 列为 3）的 `tf` 第 3 列是层数除以 100，上限 9.99，对应游戏的 999 层。旧经济网按 300 层截断训练，接入时先对这一列取 `min(x, 3.0)`。`bond` 中的层数不缩放。

列定义见 [`tokens.rs`](../crates/act3/src/econ/tokens.rs) 和 [`cands.rs`](../crates/act3/src/econ/cands.rs)。

## 战斗明细

`Act3Env(data, battle_stats=True)` 或 `load(data, battle_stats=True)` 让每回合的 `rounds[].fight` 多一个 `stats`，供训练使用。默认关闭。开关在进程内首次加载时确定，不影响战斗结果。预演中的战斗不记录。

| 字段 | 内容 |
| --- | --- |
| `units` | 每个己方单位的 `uid`、`id`、输出 `dmg`、击杀 `kills`、治疗 `heal`、承伤 `taken`、攻击次数 `attacks`，结束时是否存活 `alive`、剩余血量比例 `hp`，首次被击倒的时间 `first_death`（没有则为 `null`）。战斗中召出的单位没有 `uid` |
| `layers`、`temp_layers` | 本场各盟约增加的永久层数、临时层数 |
| `leaks` | 漏掉的敌人：`id`、剩余血量比例 `hp`、时间 `t`、是否因超时计入 `timeout`、位置 `pos` |
| `kills` | 被击杀的敌人：`id`、时间 `t`、死亡时沿路线离出口的距离 `dist`（路线没有出口则为 `null`） |

时间为战斗内的秒数。`pos` 是 `[行, 列]`，超时计入的敌人为当时所在位置，其余为出口。首领战场的行号比棋盘小 7。`counted` 为假的敌人不计入 `fight.leaked` 或 `fight.killed`，例如召唤出的小怪。

## 旧版本

旧的 0.3.3 绝境模式运行时在提交 [`6746e7c`](https://github.com/ArkStrongholdRL/ArkGuardRL-Core/tree/6746e7c) 及之前。
