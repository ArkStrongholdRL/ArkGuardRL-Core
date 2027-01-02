# 准备 Core 数据目录

安装 [Core 的 Python 包](../README.md) 后，还需要游戏数据和布阵权重。已有同版数据包可以直接[校验](#校验已有数据包)。

## 单人训练

下载 [Static 固定版本](https://github.com/ArkStrongholdRL/ArkHarness-static/tree/611521ed0aef1ada6a957d8d21f822ac51b541c7) 和 [ModelScope V3.2 权重](https://modelscope.cn/models/HarcoChen/ark-field/resolve/1763ff9c9a8b61258004e8b05c5058303124074a/placement/v3_1_2/formation-v3.2.genrs)。解压 Static 后，找到包含 `alpha-ark/` 和 `data/` 的目录，作为 `--static` 的参数。

生成脚本在 Core 仓库里，不随 wheel 安装。先取与 wheel 同版本的源码，不需要编译。把示例路径换成本地路径，`DATA` 指向一个尚不存在的输出目录。

```sh
git clone --depth 1 --branch v0.5.5 https://github.com/ArkStrongholdRL/ArkGuardRL-Core.git
cd ArkGuardRL-Core
export DATA=/path/to/act3-solo
python3 tools/prepare_data.py "$DATA" --static /path/to/ArkHarness-static --model /path/to/formation-v3.2.genrs
```

脚本会校验游戏表、配装、单人首领血池和权重，并把 V3.2 权重保存为 `models/formation-v2.genrs`。这个文件名沿用旧约定，无需手动改名。

## 校验已有数据包

将 `DATA` 设为包含 `reference.json` 的目录，在 Core 源码根目录运行以下命令。

```sh
python3 tools/prepare_data.py --check "$DATA"
```

看到 `verified against` 后，把整个目录传给 [Act3Env](usage.md#训练环境) 或 [LiveEngine](live.md)。训练默认用限定自选池，实机用全池，两者共用战斗定义。

需要多人首领规则、迁移旧数据或重新导出战斗定义时，见[完整构建流程](upstream/commander.md#准备训练数据)。
