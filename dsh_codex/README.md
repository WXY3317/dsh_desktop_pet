# dsh_codex

这只桌宠以旁边的 **dsh-pet-indesktop** 为完整本体：空闲会自己动、有物理拖拽、多宠、聊天、设置页等原功能都在。

另外接上了 **CrossPet** 状态桥与「接入 AI」设置页：用旁边 `crosspet/tools/integrate.py` 给各家 AI 装钩子；本机 `*-state.json` 有更新时，她会换装、换姿态、冒气泡。

## 目录

| 路径 | 内容 |
|---|---|
| `pet/` | dsh-pet-indesktop 的完整桌宠代码 |
| `assets/` | 肥鱼动画、音效等 |
| `characters/` | CrossPet 立绘（桥接 / 自定义用，授权 CC BY-NC-SA 4.0） |
| `integrations/` | DSH / Hermes 桥接插件 |
| `resources/` | OCR 等资源 |
| `dsh_codex/` | 早期薄壳与钩子工具，保留作桥接辅助 |
| `launch.py` / `run.bat` | 启动入口（避开 Anaconda Qt 冲突） |

## 启动

双击 `run.bat`。第一次会装依赖，可能要几分钟。装完后桌宠出现在主屏幕；托盘有图标。

不要用 Anaconda 的 `python -m pet` 直接开（会撞 Qt）。一定走 `run.bat`。

## 设置

右键桌宠 → **桌宠设置**（托盘菜单里也有）。侧栏含：常规 / 桌宠 / 互动 / 菜单 / 桌面组件 / AI 与对话 / **接入 AI** / 自动化与联动 / 语音 / 文件识别 / 更新。关闭即保存。

1. 打开设置 → **接入 AI**，给用到的 AI（Codex / Claude / Cursor / DeepSeek …）点「接入」或「更新」。
2. 确认 **按 Agent 换装** 与跟随开关是开的。
3. AI 干活时：状态进 `%LOCALAPPDATA%\CrossPet\state\*-state.json`；她换立绘 / 姿态，并按角色台词冒气泡。DeepSeek 仍演肥鱼。

旧「Agent 联动」勾选菜单已改为「接入 AI…」入口；后台 JSONL 桥接仍自动登记。

立绘授权仍是 CrossPet 的 CC BY-NC-SA 4.0；动画与程序代码分别遵循 dsh-pet-indesktop / CrossPet 原仓库约定。
