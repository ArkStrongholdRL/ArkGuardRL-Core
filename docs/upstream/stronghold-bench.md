# 实机战果对拍（StrongholdBench B）

Core 提供真实盘面的单回合结算和诊断。布阵专项、经济策略配对整局以及失败起点采集在 ArkGuardRL 的 cookbook 中执行。实机日志不自动进入训练集。

```sh
python tools/stronghold_bench.py static decisions.jsonl --round 12 --battles 16 --export-start start.json
```

输入一局单人规程 20 的完整决策日志。数据目录可以是 Static 或同版本的 Core bundle。省略 `--round` 检查整局。工具先运行一次 live_replay.Audit，再检查待补读、未识别格、触控失败和波次歧义，输出异常行号。确认售罄的空字段和正常延迟部署不影响结果。不会把奖励提交前的余额当作审计真值。只有最终开战盘面要求每个场上单位具备有效朝向，方向不明会标为 evidence，无法导出时在标准错误中说明。

`LiveEngine.benchmark(state, seed=1, battles=8, stats=stats)` 用连续种子结算同一盘面。首种子至少为 1，末种子最多为 2³²−1。单次调用默认 `battles=1` 返回原始结果。多场返回均值 `metrics` 及每项的 `ranges`（min、max、n）。布尔指标的均值为发生比例，击杀时间只统计击杀的场次。传入 Formation 可在同一队伍上评测候选，默认保留原阵。

CLI 默认 8 场。普通回合用下一回合首次独立 LP 读数算净损血，终局用 passedRounds 核对是否致死。首领用明确胜负及击杀计时。可用 `--truth measurements.json` 补录实测值，如 `{"12":{"leaks":2,"layers":4},"14":{"cleared":true,"killSeconds":71}}`。无真值标为 replay-only，仍可导出。观测超出模拟范围和容差时标为 realfix，提示复查，不能据此认定机制错误。额外容差为损血 1、永久层数增量 2、首领进度 0.05、击杀时间 3 秒，其余为 0。退出码 1 表示有疑点或证据不全，2 表示未找到回合或参数错误。

指定回合且盘面完整时，`--export-start` 输出含 `mid`、`keep`、`screen` 和 `st` 的 start 对象，需使用支持 start.screen 的训练环境。导出文件包含盘面和原始观测，请留在本地。

## 在训练进程复现

```python
import json
from pathlib import Path
from arkguardrl_core.act3 import Act3Env

start = json.loads(Path("start.json").read_bytes())
env = Act3Env("bundle", all_diy=True)
obs, done = env.reset(137, band=start["screen"]["self"]["bandId"], start=start)
```

单人规程 20 的 `screen` 必须与回合、指挥官和唯一波次匹配。它只用于新开局的准备期，不能叠加到已有存档上。要复现战斗，选择结束准备。导出时默认 `keep=true`，不会重排、补员或自动装备。要测试其他阵型，将其改成 false，使用已注册的模型或 external。关闭 keep 后直接结束准备仍沿用当前队伍。执行经营动作后再结束准备会恢复正常的自动整理和布阵。导入回合保留实机敌人倍率和首领半场，后续回合恢复模拟规则。屏幕没有记录抽牌历史，按当前持有的普通、精英和自选干员份数估算库存。导入时按已选指令、羁绊和计数器从目录原价试算。与屏幕价相符的商品继续动态计价，首购或限次优惠用完后，同排未售商品会恢复应付价。无法解释的报价按屏幕价保留到该商品被替换。隐藏信息和未来抽取由种子确定。

`all_diy=True` 使用同版本的全量自选表，需要包含相应战斗数据的 bundle。常规训练仍使用默认自选池。进程初始化后不能更换自选表或切换实局接口。自选信息不完整时应补齐源数据。

模拟研究使用 ArkGuardRL 的 cookbook。为了导出独立起点，`pool.describe(i, for_start=True)` 在经济决策时还提供头目、隐藏核心（hidden）、自选列表、带原价的商店信息及当前指令（command）。每回合选指令的指挥官需要把 command 一并写回中途起点，保留技能、费用、剩余次数和冷却。可读取本轮 PrepStart 事件实际获得的永久增层（prepStartLayers），未观测该事件的中途开局返回 null。可给 start.pieces 中已上场的干员设置 summons=true，按所属干员补齐默认召唤物，不重放获得卡牌时的其他效果，不指定摆放坐标。跨策略起点只还原公开字段。精确恢复当前分支请用 `save/load`。

布阵专项可启用 `SH_DETAIL=1`，调用 `pool.reset(..., max_rounds=1)`。若对局继续，模拟在下轮 PrepStart 之后、经营之前停止，`result` 为 null，最后一条回合记录的 `nextPrepLayers` 给出该事件的增层。若对局在上限内结束，仍返回实际终局结果。省略上限时模拟整局。
