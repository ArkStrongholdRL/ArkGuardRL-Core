# 布阵与回放

默认构建包含 `native-placement`。只编译不含原生布阵推理的扩展可用 `cargo build --locked -p arkguard-act3-python --no-default-features`。这条命令只编译，安装后的能力可用 `load(data).HAS_NATIVE_PLACEMENT` 查看。

旧版经济策略网络、联机策略、推理服务和分析工具放在 `stronghold_rs` 的可选特性 `legacy-tools` 中。需要复现旧实验时运行 `cargo build --locked -p stronghold_rs --features legacy-tools --bin sh_env`。使用 Rust 接口直接加载经济权重、调用 `run_game` 或 `run_game_cap` 也需要启用该特性。

## 每局选择布阵方式

先按 [使用示例](../README.md#使用) 创建 `env`，再在 `reset` 传入 `placement`。省略时使用数据目录中的 `models/formation-v2.genrs`。显式选择时，同一池里的各局可以用不同策略。

| `placement` | 行为 |
| --- | --- |
| `"builtin"` | 保留引擎的初始布阵。 |
| `"external"` | 经济决策结束后，调用方用 `env.place(plan, request_id)` 提交完整阵型。 |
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
        obs, result = env.place(request["current"], request["request_id"])
    else:
        obs, result = env.step(0)

obs, replay = env.reset(1, start=start, placement="recorded", layouts=result["placements"])
while obs is not None:
    obs, replay = env.step(0)
```

提交方案时带上发起推理时的 `request_id`。读档或重开后，旧请求的响应会触发 `ValueError`，新请求仍可提交。

请求还含 `state`、`summons`、`current`、`round`、`boss`、`core` 和独立采样用的 `seed`。方案每行为 `[uid, "行,列", "RIGHT"]`，朝向可取 `UP/RIGHT/DOWN/LEFT`。每名已上场干员必须出现一次，召唤物按可用数量填写。格式错误可修正后重新提交。格式正确但不合法的外部方案会保留初始阵型，原因记入 `fallback`。

`result["placements"]` 按回合记录实际采用的 `plan` 和 `fallback`。存档的 `state.layouts` 是已完成回合的 JSON 字符串，也能直接传给 `env.reset(..., layouts=...)`。重放需要相同开局和经济动作。仅续打请用 `env.load(state)`。旧版战斗搜索无法提供完整记录时，两者均为 `None`。

训练时可直接读取 `result["placement_fallbacks"]`。每个有回退原因的回合计一次，包含读档前完成的回合。旧版战斗搜索没有完整记录时返回 `None`。要区分非法布阵和模型自身回退，检查对应回合的 `fallback`。

### 直接布阵权重

`register_placement` 也接受直接布阵权重（bundle 内带 `formation` 段），用法与其他原生权重相同。这类权重自己给出最终阵型，引擎不再对该回合运行旧版教师搜索和战斗预演。没有该段的权重行为不变。默认布阵 `models/formation-v2.genrs` 属于这一类。

权重由 ModelScope 的 [HarcoChen/ark-field](https://modelscope.cn/models/HarcoChen/ark-field) 单独分发。按数据目录中 `reference.json` 的版本下载，核对 [SHA256SUMS](https://modelscope.cn/models/HarcoChen/ark-field/resolve/d331c965cda172627dac0396209c4c3c4def14b2/placement/SHA256SUMS) 后保存为 `models/formation-v2.genrs`。本地文件名沿用旧约定。已有数据目录需替换权重文件才能升级。

| 游戏数据 | 默认权重 | SHA-256 |
| --- | --- | --- |
| `act3autochess@V3_1_2` | [V3](https://modelscope.cn/models/HarcoChen/ark-field/resolve/d331c965cda172627dac0396209c4c3c4def14b2/placement/v3_1_2/formation-v3.genrs) | `5be2a38e5ebd22924d03be1e7a12504f6ddd730fa5e3942a141ae5612bcccda7` |
| `act3autochess@V3_1_1` | [V2](https://modelscope.cn/models/HarcoChen/ark-field/resolve/d331c965cda172627dac0396209c4c3c4def14b2/placement/v3_1_1/formation-v2.genrs) | `124c6c1ed4545a34b6d7747c9938fe6dab3cc5d79eae59c9d8493918a84b2161` |

V3 在入场 LP 大于 10 的 R2–13 和 R14 首领关使用新评分，其余回合沿用 V2。需要对照时，可另外注册 [V3.1.2 的 V2](https://modelscope.cn/models/HarcoChen/ark-field/resolve/d331c965cda172627dac0396209c4c3c4def14b2/placement/v3_1_2/formation-v2.genrs)。

验证布阵时，将 `ACT3_TEST_DATA` 指向数据目录，运行 `python -m unittest discover -s tests -p test_placement.py -v`。设置 `ACT3_SH_ENV` 为启用 `legacy-tools` 构建的 `sh_env` 可执行文件路径，还会验证单回合结算失败后能否重试。缺少权重时依赖默认权重的测试会跳过。

只需要布阵、不推进对局时，可用 `Act3Formation` 常驻加载同一份权重。它不需要数据目录，推理时释放 GIL，可跨线程共用。

```python
import json
from arkguardrl_core._act3 import Act3Formation

policy = Act3Formation("formation.genrs")
plan = json.loads(policy.place(json.dumps(snapshot)))["plan"]
```

独立快照可加 `alternatives: true`，读取 `alternatives` 中的来源和备选阵型。要使用 V3 准备期评分，在 `external` 决策处调用 `env.propose("已注册模型名", request_id)` 或 `pool.propose(i, request_id, name)`。候选由当前环境的准备期上下文计算，不推进游戏。调用方选好后仍需提交 `place`。独立 JSON 缺少计数器，不能替代这一步。

`snapshot` 可以直接传入 `external` 返回的 `obs["placement"]`，也可以传入带 `summons` 的备战盘面。两处都提供召唤物时，优先使用 `state.summons`。返回的 `plan` 格式同上。`policy.version` 是权重对应的数据版本，独立调用时，仅当盘面带 `version` 才检查两者是否一致。目前只支持单人规程的 1–15 回合，14、15 回合须为 `boss=true`。权重不随仓库分发。

### 预演选阵

注册时传 `rehearse=(候选数, 场数)`，引擎会在提交前让候选阵各打几场模拟战，再用得分最高的一个。默认关闭。

```python
env.register_placement("rehearsed", "formation-v2.genrs", rehearse=(16, 6))
obs, result = env.reset(1, placement="rehearsed")
```

- 候选依次为权重给出的阵型、基于首阵的休整期位置微调（最多两个）、引擎的初始阵型，以及直接布阵权重内部排在后面的阵型。不合法的候选直接跳过。
- 每个候选先打 2 场，前 4 名（含权重给出的阵型）打满设定的场数。只有得分严格更高时才替换权重给出的阵型。
- 普通回合按漏怪扣血、层数和击杀计分，首领回合按伤害占比和击杀时间计分。若还有下一次休整期，首领战得分相同时优先保留位置收益更高的阵型。
- 每个候选先在自己的副本上走完备战结束结算（`PrepEnd`），再开打。预演使用单独的种子，不读取本局的随机数，也不改动对局状态。结果可以照常用 `recorded` 回放。
- 每回合多打约 46 场战斗，适合评测和实战。训练采样请用不带 `rehearse` 的注册名。

实战接口由引擎完成预演，调用方只传盘面、权重和时间上限：

```python
from arkguardrl_core.live import Formation

formation = Formation("formation-v2.genrs")
answer = engine.layout(state, formation, fill=True, rehearse=(16, 6), seconds=5)
```

不预演时可用 `engine.layout(state, formation, adjustPositional=True)`，默认关闭。无预演时优先选择扰动最小的改进方案，不把高台干员移到地面。敌情未知时沿用原阵。微调尝试转向、移动或换位，只接受合法且全阵休整期位置估分严格提高的方案，不评估战斗损失。当前回合计入休整结束效果，仅在还有下一回合时计入休整开始效果。

敌人预览对应多种波次时，各场依次轮换这些波次。`source` 是选中的来源，`gain` 是得分提升。

- 联合模拟的首领回合在本席所在的半场预演（`deployField` 为 `bossRight` 时是右半场）。首领血池是本难度的一人份，倒计时和个人模拟一样快。漏怪和超时扣的生命按本席的四倍算，因为全队一起扣，而别席的生命读不到。
- `seconds` 从调用开始计时，每场模拟战前检查一次。到时后不再开打，只比较各候选都打过的场次。来不及比较时返回权重给出的阵型，`seconds=0` 不打任何模拟战。已经开打的一场会打完，因此可能略微超时。
- `enemyScale=[生命, 移速, 攻击, 攻速加成]` 用真机倍率替换本回合的默认倍率，普通回合和首领回合都生效，首领战中途召唤的敌人也包括在内。首领共享血池不随它变化。
- 无论 `fill` 取值如何，场上和等待部署的召唤物都会交给支持召唤物的权重，由它决定放哪些，留在手里的不会自动补放。权重不支持召唤物或布阵回退时，引擎自动补放。两种情况都只用 `deployTiles` 里的格子。`plan` 列出干员和原地不动的召唤物，`summons` 列出需要新放的召唤物。场上原有的召唤物如果两处都没有列出，应收回。

### 多人布阵（Rust）

启用 `legacy-tools` 后，`coop::run_coop_with_placement` 按座位接受四个 `CoopPlacement`。每席可以沿用旧配置（`Legacy`）、保留初始布阵（`Builtin`）、传入实现 `PlacementProvider` 的原生或外部策略（`Provider`），或用 `CoopPlacement::recorded` 导入该席的布阵记录。经济决策仍由多人策略提供。

多人首领战的 `state.wave.routes` 使用全场坐标，`deployMap`、棋子和返回的方案使用本席坐标。原生编码器会把路线投影到本席。外部策略自行转换时，左席本地格 `(r,c)` 对应全场 `(r-7,c)`，右席对应 `(r-7,20-c)`。右席镜像后无需再加 `colOffset`。

每席的 `GameOut.real` JSON 包含 `placements` 和 `placement_fallbacks`。回放使用相同种子、座次和经济决策，缺失、多余或非法方案均返回错误。联防沿用各席阵型，无需另交方案。

### 并行采样

`pool.recv(min=1)` 返回一部分已就绪的环境。经济观测和布阵请求可以单独出现，也可以在同一批出现，需分别处理。池接口的请求和方案使用 JSON 字符串，`reset` 的 `start`、`layouts` 以及 `load` 的 `start` 也使用 JSON 字符串。每个方案要带上对应请求的 `request_id`，以免环境重开或读档后误用旧结果。

在隐藏核心回合的第一个决策处保存 `state = pool.save(i)`，可用 `pool.load(i, state, json.dumps({"hidden": "boss_16"}))` 从同一局面改打当前模式中的其他隐藏核心。单环境写法为 `env.load(state, {"hidden": "boss_16"})`。与其他覆写参数一样，传入 `start` 会回到本回合起点（导入局为录入的准备阶段），丢弃此后的操作。省略 `start` 则恢复到存档决策点。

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

## 可选的跨回合位置收益

在完整 Game 的 formation.policy.rules[round] 中设置 `prep_head`。未设置时沿用原策略。仅在 R2–13、LP 大于 10 的普通回合启用，独立快照缺少计数器，仍走原路径。使用该策略时不要再叠加 live 的 `adjustPositional`。

- `prep_head: {}` 用于采集候选特征。第一个候选为原方案，另提供至多两个保护高台的低扰动方案。`direct: true` 用于对照直接调整的效果。
- `prep_inputs` 与 `actions` 对齐。八维依次为本次休整结束估分、下次休整开始估分、回合数除以 13、被治疗覆盖人数、被治疗覆盖的路上阻挡人数、第一阻挡点火力、第二阻挡点火力、未阻挡路线火力。评分头以首个候选为基准，用 `clip` 限制分差修正。`prep_phases` 是两阶段估分，训练时应与实际结算区分。

### 采集下次休整结算

legacy-tools 的 fixed_round 请求可加 `"next_prep": true`，只允许一个模型。普通回合按已选方案结算一次，存活且支持下一回合时继续到下次休整开始事件结束。SP 选牌取第一张合法牌，不执行后续经营或战斗。未存活或无后续回合时返回 null。

`next_prep.links` 按方向或同行位置特质记录触发者和效果。`delta` 依次记录永久层数、获得棋子数、免费刷新、特定盟约刷新、物品净变化和含待结算部分的资金变化。嵌套 Gain 由外层触发统一计入。`all_layers` 包含其他来源，仅用于排查。

单模型 cookbook 采样可指定 `label_battles`（2–64）。设置 `ECON_FORMATION_SAMPLE` 且规则含 `prep_head` 时，普通回合的 `experience.label_metrics` 与 `prep_inputs` 按候选对齐。每个合法候选在相同波次和同组种子上独立结算，返回六个均值 `[净损血, 计入漏怪数, 永久增层, 击杀数, 临时增层, 下回合位置增层]`。无效候选记为 null。永久增层自本次提交前计算至战斗结算。最后一列仅在启用 `next_prep` 时统计各分支的 `links[].delta[0]`，阵亡计零，排除无关来源。顶层 `next_prep` 仍只记录实际提交的方案。标签由训练脚本组合，线上预演评分不变。
