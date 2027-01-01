<img src="docs/images/title.svg" alt="ArkGuardRL-Core · 卫戍协议强化学习环境" width="100%">

《明日方舟》「卫戍协议」的 Rust 模拟器。同时负责训练和 [ArkHarness](https://github.com/ArkStrongholdRL/ArkHarness) 的模拟。

- **跑得快**　一台 Apple M5，每秒打完 52 局，每局 14 回合，全是真实战斗。
- **布阵好**　会看地图、敌人路线和干员技能来摆位，普通关布阵一次 2.2 ms，R14 首领关 4.9 ms。
- **随时用**　任意决策点都能存档、读档，也能从指定阵容或对局中途开始。

<img src="docs/images/install.svg" alt="01 安装" width="100%">

1. **装包**　Linux 和 Windows 在 [Releases](https://github.com/ArkStrongholdRL/ArkGuardRL-Core/releases) 或 [CNB 镜像](https://cnb.cool/harcochen/ArkGuardRL-Core/-/releases) 下载 wheel，用 `pip install` 安装。macOS 有需要提issue让作者编译吧，抢不到mac runner QAQ。
2. **数据**　按[数据准备](docs/data.md)下载布阵权重和游戏数据，一条命令生成数据目录。

<img src="docs/images/usage.svg" alt="02 使用" width="100%">

```python
from arkguardrl_core.act3 import Act3Env

env = Act3Env("/path/to/data")
obs, result = env.reset(1, band="band_bonus", core="ursusShip")
while obs is not None:
    action = 0                       # 换成你的模型
    obs, result = env.step(action)
```

- [训练环境](docs/usage.md)　读取候选动作、存档续打、指定开局
- [布阵与回放](docs/placement.md)　接入自己的布阵网络、回放阵型
- [实机接入](docs/live.md)　创建会话、提交动作、补充观测、恢复进度

维护游戏规则时，见[上游同步与对拍](docs/upstream/architecture.md)。

<img src="docs/images/credits.svg" alt="03 特别感谢" width="100%">

- **Archettto**　[AlphaArk](https://github.com/Archettto/alpha-ark) 的作者，本项目的引擎由它而来。
- **jiyideshenke、lucy1405**　[alpha-ark-cond](https://github.com/jiyideshenke/alpha-ark-cond) 的策略和条件输入。
- **sganggs**　[Stronghold Protocol](https://github.com/sganggs/Stronghold-Protocol) 的作者，规则和战斗模拟移植自这里。

---

代码采用 [GPL-3.0-or-later](LICENSE) 许可证，来源和素材说明见 [NOTICE](NOTICE.md)。非官方项目，与游戏运营方无关。
