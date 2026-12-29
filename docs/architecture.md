# 从 Node 规则定位 Core

游戏规则以 Stronghold Protocol 的 Node 实现为准。[reference.json](../crates/act3/data/reference.json) 的 `stronghold_protocol` 记录当前基线。先在本地查看候选提交涉及的实现和测试，`SP_REPO` 指向已有的 Stronghold Protocol 检出目录。

```sh
python3 tools/audit_upstream.py "$SP_REPO" origin/dev
```

该命令只读本地 Git 已提交的文件，目标提交需要包含基线。也可以用 `--old <提交>` 指定起点。它按两个提交的最终内容列出变动，重命名会显示为删除和新增。确认目标版本时一起检查未映射文件、上游测试和数据差异。

## 规则入口

[审查工具](../tools/audit_upstream.py) 直接读取下表。首列是 Node 仓库内的路径，末尾有 `/` 时按目录前缀匹配，优先使用最长匹配。Core 路径相对 [crates/act3/src](../crates/act3/src/)。映射只提示从哪里读起。遇到未映射路径，按事件名、效果键或单位 ID 查找，再判断当前模式是否涉及。

| Node 路径 | Core 入口 | 复核点 |
| --- | --- | --- |
| `server/match/player/` | `player.rs` | 买卖、合成、装备与移动，核对对应动作和 UID |
| `server/match/player/commands.js` | `band.rs` | 技能抽取、选择和使用 |
| `server/match/player/diy.js` | `diy.rs` | 自选库存、抽取和候选 |
| `server/match/player/round.js` | `game/phases.rs`、`battle/input.rs` | 玩家回合开始、备战收尾及 `battleInput` |
| `server/match/bot.js` | `bot.rs`、`rehearsal.rs` | 内置布阵，区分游戏规则和候选选择策略 |
| `server/match/board.js` | `board.rs` | 可部署格与场地 |
| `server/match/pool.js` | `pool.rs` | 禁用盟约和共享卡池 |
| `server/match/bondsMeta.js` | `bonds.rs` | 局面中的盟约激活与计数 |
| `server/match/effectsMeta.js` | `effects.rs` | 事件分发，时点见 `ev.rs` |
| `server/match/bandCommands.js` | `band.rs` | 目标、费用、次数 |
| `server/match/bandCommandEffects.js` | `band/action.rs` | 效果键和技能链见 `band/rules.json` |
| `server/match/waves.js` | `waves.rs`、`waves/field.rs` | 抽取与完整出怪序列、倍率、悬赏 |
| `server/match/match/phases.js` | `env/round.rs`、`game/phases.rs` | 单人阶段推进、准备与结算的顺序 |
| `server/match/match/rehearsal.js` | `rehearsal.rs`、`battle/spec.rs` | 预演输入，浏览器委托协议由上游负责 |
| `server/match/match/prep.js` | `game/phases.rs` | 暂存区清理、`PrepEnd`、玩家收尾的先后顺序 |
| `server/match/match/combat.js` | `battle/spec.rs` | 普通关正式战斗和预演的输入差异 |
| `server/match/match/settle.js` | `game/settlement.rs` | `settle_normal` 的计入漏怪、扣血上限和剩余生命 |
| `server/match/match/common.js` | `game/settlement.rs` | 永久层数与临时层数 |
| `server/match/match/bossRounds.js` | `battle/spec.rs`、`battle.rs`、`game/settlement.rs` | 首领血池、超时和 `finish_final` |
| `server/match/fields.js` | `battle/spec.rs` | 区分客户端结果校验和战斗规则，层数上限另查 `sim/content/garrisons.rs` |
| `server/sim/spec.js` | `battle/spec.rs`、`battle/input.rs` | 战斗参数、单位及指挥官修正 |
| `server/sim/rehearsal.js` | `battle/preview.rs`、`rehearsal.rs` | 单场模拟时限与结果，Core 自定候选、预算和评分 |
| `server/sim/attack.js` | `sim/attack.rs` | 战斗伤害入口 |
| `server/sim/attack/` | `sim/attack.rs` | 伤害、生命流失、治疗 |
| `server/sim/battle/deploy.js` | `sim/deploy.rs` | 部署、撤退与退场 |
| `server/sim/battle/displacement.js` | `sim/displacement.rs` | 推拉与强制位移 |
| `server/sim/battle/hooks.js` | `sim/hooks.rs` | 事件优先级、注册和移除 |
| `server/sim/battle/lifecycle.js` | `sim/lifecycle.rs` | 开场、推进和结束条件 |
| `server/sim/battle/queries.js` | `sim/queries.rs` | 选敌和范围判断 |
| `server/sim/battle/spawns.js` | `sim/spawns.rs` | 实际出怪时点和属性 |
| `server/sim/battle/status.js` | `sim/status.rs` | 状态叠加、免疫与持续时间 |
| `server/sim/battle/summons.js` | `sim/summons.rs` | 召唤物的战斗行为 |
| `server/sim/battle/tiles.js` | `sim/deploy.rs` | 分开检查 `move_redeploy` 和 `relocate` |
| `server/sim/content/bands/` | `band/` | 主动、被动与战斗效果 |
| `server/sim/content/devices.js` | `sim/content/devices.rs` | 地形效果施加和离开格子时的清除 |
| `server/sim/content/garrisons/meta.js` | `effects.rs` | 备战特质，参数见 `effects/rules.rs` |
| `server/sim/content/garrisons/battle.js` | `sim/content/garrisons.rs` | `make_it` 的基础上限与指挥官加成 |
| `server/sim/content/garrisons/regulation.js` | `sim/content/garrisons.rs` | `apply_stack_max` 的乘加和舍入顺序，另查 `layercap.rs` 估算 |
| `server/sim/content/bosses.js` | `sim/content/bosses.rs` | 按技能定位，如碎铳之簧的 `spring_transfer` |
| `server/sim/content/regulation-bosses.js` | `sim/content/regbosses.rs` | 鳍的 `kit_eel`，核对护盾时序、打断和实机校准 |
| `server/sim/content/enemies/leaders.js` | `sim/content/ekits.rs` | `kit_for` 按敌人 ID 分发，如腐败骑士 `enemy_1513_dekght` |
| `server/sim/content/kits/` | `sim/content/kits/` | 按干员或技能 ID 查注册位置 |
| `server/sim/content/tokens.js` | `sim/content/tokens.rs` | 战斗召唤，备战归属另查 `player.rs` |
| `data/versions/` | `data.rs`、`sim/defs.rs` | 核对目标数据版本和导出表，按数据更新流程检查效果键 |

## 谁负责什么

- `Game` 持有局面，`env/round.rs` 推进训练对局，`live/session.rs` 用观测覆盖已读字段。交易和事件共用引擎规则。
- [布阵](placement.md)的输入看 `placement/snapshot.rs`，生成器看 `placement/generator.rs`，校验、移动和召唤看 `placement/plan.rs`。Python 入口在 `crates/act3-python/src/placement.rs`。
- `battle/input.rs` 生成玩家数据，`battle/spec.rs` 组装战场，`sim/` 逐步模拟。正式对局经 `battle.rs` 执行，由 `game/settlement.rs` 写回。波次替换由 `waves.rs` 统一解析，`waves/field.rs` 补充战斗字段。
- `rehearsal.rs` 在候选副本上派发 `PrepEnd`，调用 `battle/preview.rs` 逐场模拟，再按结果评分。候选无需清商店、清余额或推进准备轮数。`teach.rs` 负责训练搜索与标签，并保留旧导出。修改规则时直接查定义模块。
- AlphaArk 提供 Rust 移植参考。改条件模型输入时核对 Cond 的 `econ/tokens.rs` 和 [固定策略编号](../crates/act3/data/strategy_ids.json)。同步 Node 时保留有依据的[实机校准](commander.md#特殊补丁)，记录与参考服有意不同的行为。

## 怎样验证

先读上游变更中的断言，在对应 Rust 模块补相同场景，检查触发时点及结果。例如核对 `terrain:infection` 时，按上游用例分别检查移动离开、移回、单纯换位后的效果。改表时按[数据更新](commander.md#数据更新)复核。涉及 Python 的改动按 [CI 配置](../.github/workflows/native-build.yml) 分别运行 `tests/test_placement.py` 和 `tests/test_live_session.py`，两者使用不同进程和资源。

批次结束后由主代理统一做[对拍](commander.md#js-逐步对拍)。经济对拍用空战斗，战斗规则需要定向案例。[整局回归](commander.md#两次构建的整局回归)比较 Core 的两次构建，无法证明新规则与 Node 一致。
