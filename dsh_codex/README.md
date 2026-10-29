# dsh_codex

这只桌宠以旁边的 **dsh-pet-indesktop** 为完整本体：空闲会自己动、有物理拖拽、多宠、聊天、Agent 联动、设置页等原功能都在。

另外接上了 **CrossPet** 状态桥：只要本机 CrossPet / 钩子在写 `*-state.json`，她就会跟着干活动作（需打开设置里的 Agent 联动 → CrossPet，首次启动会自动登记）。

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

右键桌宠 → **桌宠设置**（托盘菜单里也有）。这就是 dsh-pet-indesktop 那套完整设置：常规 / 桌宠 / 互动 / 菜单 / 桌面组件 / AI 与对话 / 自动化与联动 / 语音 / 文件识别 / 更新。关闭即保存。

Agent 联动、峰谷、聊天 API、开机自启等都在这个窗口里。

1. 照常接好 CrossPet 钩子，或用 `python -m dsh_codex.hook <宿主>`。
2. 打开桌宠 → 设置 → 自动化与联动 → Agent 联动，确认 **CrossPet** 已开，并打开 **按 Agent 换装**。
3. AI 干活时：状态进 `%APPDATA%\dsh-pet-standalone*\agent-events\crosspet.jsonl`，肥鱼跟着换动作；当前 Agent 不是 DeepSeek 时，会换成对应 CrossPet 立绘（Claude / GPT / Grok …）。

立绘授权仍是 CrossPet 的 CC BY-NC-SA 4.0；动画与程序代码分别遵循 dsh-pet-indesktop / CrossPet 原仓库约定。
