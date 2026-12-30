# 实机战果对拍（StrongholdBench B）

Core 提供真实盘面的单回合结算和诊断。布阵专项、经济策略配对整局以及失败起点采集在 ArkGuardRL 的 cookbook 中执行。实机日志不自动进入训练集。

```sh
python tools/stronghold_bench.py static decisions.jsonl --round 12 --battles 16 --export-start start.json
```

输入一局单人规程 20 的完整决策日志。数据目录可以是 Static 或同版本的 Core bundle。省略 `--round` 检查整局。工具先运行一次 live_replay.Audit，再检查待补读、未识别格、触控失败和波次歧义，输出异常行号。确认售罄的空字段和正常延迟部署不影响结果。不会把奖励提交前的余额当作审计真值。

`LiveEngine.benchmark(state, seed=1, battles=8, stats=stats)` 用连续种子结算同一盘面。单次调用默认 `battles=1` 返回原始结果。多场返回均值 `metrics` 及每项的 `ranges`（min、max、n）。布尔指标的均值为发生比例，击杀时间只统计击杀的场次。传入 Formation 可在同一队伍上评测候选，默认保留原阵。

CLI 默认 8 场。普通回合用下一回合首次独立 LP 读数算净损血，终局用 passedRounds 核对是否致死。首领用明确胜负及击杀计时。可用 `--truth measurements.json` 补录实测值，如 `{"12":{"leaks":2,"layers":4},"14":{"cleared":true,"killSeconds":71}}`。无真值标为 replay-only，仍可导出。观测超出模拟范围和容差时标为 realfix，提示复查，不能据此认定机制错误。额外容差为损血 1、永久层数增量 2、首领进度 0.05、击杀时间 3 秒，其余为 0。退出码 1 表示有疑点或证据不全，2 表示未找到回合或参数错误。

指定回合且盘面完整时，`--export-start` 输出含 `mid`、`keep`、`screen` 和 `st` 的 start 对象，需使用支持 start.screen 的训练环境。导出文件包含盘面和原始观测，请留在本地。
