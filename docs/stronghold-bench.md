# StrongholdBench

每个 `decisions.jsonl` 对应一局单人规程 20。需要 Harness 记录 `ledger`、原始读屏和开战时的完整状态。只在本地处理，固定数据目录和基准文件后复用。以下路径中的 `static` 也可以换成同版本的 Core 数据目录。

```sh
python tools/stronghold_bench.py static results/v1 extract logs/game*/decisions.jsonl
python tools/stronghold_bench.py static results/run1 run results/v1/cases.jsonl --formation formation-v3.genrs --adjust-positional
```

基准使用主线 [Formation V3](placement.md)。传入候选权重时，`summary.json` 的 `formation` 记录 SHA-256、是否与主线固定权重一致以及是否启用位置调整。可用同一组留出局比较不同候选。

在不展开通配符的终端逐一传入文件名。每次使用新的输出目录。提取先按局运行 `live_replay.Audit`，再检查整回合，包括最后一条回执。版本混用、缺失证据、未读格、账本或余额冲突、触控失败、波次不唯一等记录写入 `rejects.jsonl`。文件损坏时隔离整局。用首条记录的时间和模式计算局 ID，按局固定留出约 20% 为 eval，防止邻近回合泄漏。重复输入去重。小样本可用 `--split all` 自查，正式评测只用默认的 eval。

| 类别 | 固定输入和比较方式 |
| --- | --- |
| A | 同一队伍、同一波次、固定种子 1。原阵冻结为基线，检查格子、朝向、召唤物合法性，备战层数、位置收益、总增层、首领进度和通关不下降，漏怪、损血不增加。省略模型时回归引擎。 |
| B | 永远用记录的原阵。相邻准备期 LP 差是观测到的净损血，不能换算成漏怪数。首领只使用明确胜负及有击杀倒计时的计时。单次模拟有随机误差，报警用于定位，不能直接证明规则出错。 |
| C | 取通关局、失败前两回合及受损回合首个经济决策。用 `--policy my_policy` 加载调用方的可信模块，`choose(batch, actions)` 接收 LiveEngine.inputs 的数组和合法候选，返回下标。报告成功与失败样本各自的一致率，失败局的动作不作为正确答案。未提供模型时只核验合法性。用 `--min-agreement 0.8` 设置成功样本下限。 |

B 类可在单局提取时加 `--truth measurements.json`。先从提取结果取 game，再录入独立核实的值。缺测省略。以下仅展示格式。

```json
{"game":"替换为局 ID","rounds":{"9":{"leaks":1,"leaked":true,"loss":1,"layers":4},"14":{"cleared":true,"killSeconds":71,"progress":1}}}
```

`layers` 为战前至结算完成的永久层数总增量，不能混入下一次准备开始的收益。首领进度为扣除血池的比例。手工值和自动读数冲突时隔离。默认绝对误差上限为损血 1、层数 2、进度 0.05、击杀时间 3 秒，漏怪数和布尔值要求相同。可用 `--tolerance '{"loss":0}'` 覆盖。逐例结果含波次和标签，各指标单独计数，没有观测时均值为 null。运行返回 1 表示报警或执行错误，2 表示无有效数据或缺少必需分母。
