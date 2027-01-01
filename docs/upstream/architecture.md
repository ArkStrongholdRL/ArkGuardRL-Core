# 从 Node 规则定位 Core

游戏规则以 Stronghold Protocol 的 Node 实现为准。[reference.json](../../crates/act3/data/reference.json) 的 `stronghold_protocol` 记录当前基线。先在本地查看候选提交涉及的实现和测试，`SP_REPO` 指向已有的 Stronghold Protocol 检出目录。

```sh
python3 tools/audit_upstream.py "$SP_REPO" origin/dev
```

该命令只读本地 Git 已提交的文件，目标提交需要包含基线。也可以用 `--old <提交>` 指定起点。它按两个提交的最终内容列出变动，重命名会显示为删除和新增。确认目标版本时一起检查未映射文件、上游测试和数据差异。

相关文档包括[数据更新与对拍](commander.md)、[实机战果对拍](stronghold-bench.md)和[重构计划](refactoring-plan.md)。

## 规则入口

[审查工具](../../tools/audit_upstream.py) 直接读取下表。首列是 Node 仓库内的路径，末尾有 `/` 时按目录前缀匹配，优先使用最长匹配。Core 路径相对 [crates/act3/src](../../crates/act3/src/)。映射只提示从哪里读起。遇到未映射路径，按事件名、效果键或单位 ID 查找，再判断当前模式是否涉及。

| Node 路径 | Core 入口 | 复核点 |
| --- | --- | --- |
| `server/match/player/` | `player.rs` | 通用错误码与格子规则，动作按上游文件同名分组 |
| `server/match/player/basics.js` | `player/basics.rs` | 人口、暂存容量和到期回合 |
| `server/match/player/pieces.js` | `player/pieces.rs` | 手牌、暂存与 UID 分配 |
| `server/match/player/acquire.js` | `player/acquire.rs` | 获取、合成与奖励候选 |
| `server/match/player/economy.js` | `player/economy.rs` | 资金、层数、交易与商店随机数 |
| `server/match/player/placement.js` | `player/placement.rs` | 部署、撤回、召唤归属 |
| `server/match/player/items.js` | `player/items.rs` | 装备替换与 UID |
| `server/match/player/prep.js` | `player/prep.rs` | 领取奖励、就绪 |
| `server/match/player/commands.js` | `band.rs` | 技能抽取、选择和使用 |
| `server/match/player/diy.js` | `diy.rs` | 自选库存、抽取和候选 |
| `server/match/player/round.js` | `player/round.rs`、`game/phases.rs`、`battle/input.rs` | 重算、备战收尾及 `battleInput` |
| `server/match/bot.js` | `bot.rs`、`rehearsal.rs` | 内置布阵，区分游戏规则和候选选择策略 |
| `server/match/board.js` | `board.rs` | 可部署格与场地 |
| `server/match/pool.js` | `pool.rs` | 禁用盟约和共享卡池 |
| `server/match/bondsMeta.js` | `bonds.rs` | 局面中的盟约激活与计数 |
| `server/match/effectsMeta.js` | `effects/dispatch.rs`、`effects/context.rs` | 事件时点见 `ev.rs`，按盟约、驻防、道具和战术分派 |
| `server/match/bandCommands.js` | `band.rs` | 目标、费用、次数 |
| `server/match/bandCommandEffects.js` | `band/action.rs` | 效果键和技能链见 `band/rules.json` |
| `server/match/waves.js` | `waves/setup.rs`、`waves/template.rs`、`waves/field.rs` | 抽取与出怪序列，另查 `waves/scale.rs` 与 `waves/bounty.rs` |
| `server/match/match/phases.js` | `env/round.rs`、`game/phases.rs` | 单人阶段推进、准备与结算的顺序 |
| `server/match/match/rehearsal.js` | `rehearsal.rs`、`battle/spec.rs` | 预演输入，浏览器委托协议由上游负责 |
| `server/match/match/prep.js` | `game/phases.rs` | 暂存区清理、`PrepEnd`、玩家收尾的先后顺序 |
| `server/match/match/combat.js` | `battle/spec.rs`、`battle/normal.rs` | 普通关正式战斗和预演的输入差异 |
| `server/match/match/settle.js` | `game/settlement.rs` | `settle_normal` 的计入漏怪、扣血上限和剩余生命 |
| `server/match/match/common.js` | `game/settlement.rs` | 永久层数与临时层数 |
| `server/match/match/bossRounds.js` | `battle/spec.rs`、`battle/boss.rs`、`game/settlement.rs` | 首领血池、超时和 `finish_final` |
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
| `server/sim/battle/tiles.js` | `sim/deploy.rs`、`sim/content/devices.rs` | 分开检查 `move_redeploy` 和 `relocate`，移动后核对 `touch_infection` |
| `server/sim/content/bands/` | `band/` | 主动、被动与战斗效果 |
| `server/sim/content/bonds.js` | `sim/content/bonds.rs` | `install` 按注册顺序执行，层数更新见 `sim/content/bonds/layers.rs` |
| `server/sim/content/bonds/` | `sim/content/bonds/` | 核心、规程、附加盟约按同名文件定位 |
| `server/sim/content/bonds/lethania.js` | `sim/content/lethania.rs` | 莱塔尼亚效果 |
| `server/sim/content/bonds/addon/battle.js` | `sim/content/bonds/addon.rs` | 战斗中的附加盟约 |
| `server/sim/content/bonds/addon/meta.js` | `effects/bonds.rs` | 备战盟约 |
| `server/sim/content/items/` | `effects/items.rs`、`sim/content/items.rs` | 分开核对备战与战斗时点 |
| `server/sim/content/enemies.js` | `sim/content/enemies.rs` | 出生及触发时点 |
| `server/sim/content/enemies/` | `sim/content/enemies/registry.rs`、`sim/content/enemies/` | 按 ID 找分组，衍生单位属性见 `sim/content/enemies/helpers.rs` |
| `server/sim/content/devices.js` | `sim/content/devices.rs` | `enter_terrain` 和 `touch_infection` 的触发、续时及到期 |
| `server/sim/content/garrisons.js` | `sim/content/garrisons.rs` | 先后注册与延迟部署 |
| `server/sim/content/garrisons/meta.js` | `effects/garrisons.rs` | 备战特质，参数见 `effects/rules.rs` |
| `server/sim/content/garrisons/battle.js` | `sim/content/garrisons.rs`、`sim/content/garrisons/battle.rs` | `make_it` 的基础上限，`commandLayerCapBonus` 来自 `band/battle.rs` |
| `server/sim/content/garrisons/regulation.js` | `sim/content/garrisons/regulation.rs` | `apply_stack_max` 的乘加和舍入顺序，另查 `legacy/layercap.rs` 估算 |
| `server/sim/content/bosses.js` | `sim/content/bosses.rs`、`sim/content/bosses/spring.rs` | 按首领查 `on_spawn`，碎铳之簧看 `spring_transfer` |
| `server/sim/content/regulation-bosses.js` | `sim/content/regbosses.rs`、`sim/content/regbosses/eel.rs` | 鳍的 `kit_eel`，核对护盾时序、打断与 `realfix/timing.rs` 的步长和首领时钟 |
| `server/sim/content/enemies/leaders.js` | `sim/content/enemies/registry.rs`、`sim/content/enemies/leaders.rs` | `kit_for` 按敌人 ID 分发，如腐败骑士 `enemy_1513_dekght` 的 `ChargeAttack` 延时回调 |
| `server/sim/content/kits/` | `sim/content/kits/` | 按干员或技能 ID 查注册位置 |
| `server/sim/content/tokens.js` | `sim/content/tokens.rs` | 战斗召唤，备战归属另查 `player/placement.rs` |
| `data/versions/` | `data.rs`、`sim/defs.rs`、`waves/scale.rs` | 核对版本与导出表，普通关和首领倍率另查 `SH_ENEMY_BUFFS` 与 `realfix/timing.rs` |

## 谁负责什么

- `Game` 持有局面，`env/round.rs` 推进训练对局，`live/session/observe.rs` 按画面覆盖已读字段，`slots.rs` 对齐位置和 UID，`checkpoint.rs` 处理引擎存档。单笔交易和 Session 都调用 `live/transaction.rs` 的 `run`。动作分发见 `live/transaction/action.rs`，返回的补丁来自 `live/transaction/receipt.rs`。
- [布阵](../placement.md)的输入看 `placement/snapshot.rs`，模型统一接口看 `placement/model.rs`，生成器看 `placement/generator.rs`，校验、移动和召唤看 `placement/plan.rs`。原生模型见 `gen/native.rs`，解码与评分分别看 `gen/native/decode.rs` 和 `gen/native/scoring.rs`。`crates/act3-python/src/` 中的 `placement.rs` 处理原生布阵，`live.rs` 处理实机和会话，`pool.rs` 处理训练环境。
- `battle/input.rs` 生成玩家数据，`battle/spec.rs` 组装战场，`sim/` 逐步模拟。正式对局经 `battle.rs` 执行，由 `game/settlement.rs` 写回。波次替换由 `waves/template.rs` 统一解析，`waves/field.rs` 补充战斗字段。
- `rehearsal.rs` 在候选副本上派发 `PrepEnd`，调用 `battle/preview.rs` 逐场模拟，再按结果评分。候选无需清商店、清余额或推进准备轮数。`teach.rs` 负责训练搜索与标签，并保留旧导出。修改规则时直接查定义模块。
- AlphaArk 提供 Rust 移植参考。改条件模型输入时核对 Cond 的 `econ/tokens.rs` 和 [固定策略编号](../../crates/act3/data/strategy_ids.json)。同步 Node 时核对 `realfix.rs` 中的[实机校准](commander.md#特殊补丁)开关和 `realfix/timing.rs` 的首领时钟、步长与移速，记录与参考服有意不同的行为。

实机入口按调用链查找。屏幕局面从 `live/import.rs` 进入，波次匹配在 `live/wave.rs`，经济候选与布阵分别在 `live/decision.rs` 和 `live/layout.rs`。

## 怎样验证

先读上游变更中的断言，在对应 Rust 模块补相同场景，检查触发时点及结果。例如核对 `terrain:infection` 时，按上游用例分别检查移动离开、移回、单纯换位后的效果。改表时按[数据更新](commander.md#数据更新)复核。涉及 Python 的改动按 [CI 配置](../../.github/workflows/native-build.yml) 分别运行 `tests/test_placement.py` 和 `tests/test_live_session.py`，两者使用不同进程和资源。

批次结束后由主代理统一做[对拍](commander.md#js-逐步对拍)。经济对拍用空战斗，战斗规则需要定向案例。[整局回归](commander.md#两次构建的整局回归)比较 Core 的两次构建，无法证明新规则与 Node 一致。
