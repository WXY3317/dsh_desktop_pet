# dsh_codex

Codex 联动补充：除 CrossPet 钩子外，桌宠会每秒读取一次本机
`CODEX_HOME/sessions`（默认 `~/.codex/sessions`）的近期活动元数据。
钩子未传来事件时，使用会话中的开始、工具调用和结束事件跟随换装；
不保存提示词、推理正文或工具参数。超过 180 秒的活动不再作为工作状态。
Windows 下还会在后台发现正在运行的 WSL 发行版，通过
`\\wsl.localhost\<发行版>\home\<用户>\.codex\sessions` 同步 Codex 活动，
因此 VS Code Remote WSL 中的 Codex 也能触发换装。

这只桌宠以旁边的 **dsh-pet-indesktop** 为完整本体：空闲会自己动、有物理拖拽、多宠、聊天、设置页等原功能都在。

另外接上了 **CrossPet** 状态桥与「接入 AI」设置页：使用内置 `tools/integrate.py` 与 `integrations/` 模板给各家 AI 装钩子；本机 `*-state.json` 有更新时，她会换装、换姿态、冒气泡。

## 目录

| 路径 | 内容 |
|---|---|
| `pet/` | dsh-pet-indesktop 的完整桌宠代码 |
| `assets/` | 肥鱼动画、音效等 |
| `characters/` | CrossPet 立绘（桥接 / 自定义用，授权 CC BY-NC-SA 4.0） |
| `tools/` | AI 钩子接入脚本（`integrate.py`） |
| `integrations/` | 各家 AI 钩子模板 + DSH / Hermes 桥接插件 |
| `resources/` | OCR 等资源 |
| `dsh_codex/` | 早期薄壳与钩子工具，保留作桥接辅助 |
| `launch.py` / `run.bat` | 启动入口（避开 Anaconda Qt 冲突） |

## 启动

### Windows

双击 `run.bat`（需要本机已安装 Python 3.10+）。第一次会自动创建 `.venv` 并安装全部依赖（含 `deepseek-harness-sdk` 与内置 DSH 运行时，无需额外安装 Node.js），可能要几分钟。装完后桌宠出现在主屏幕；托盘有图标。

不要用 Anaconda 的 `python -m pet` 直接开（会撞 Qt）。一定走 `run.bat`。

### Ubuntu 22.04 / Linux

```bash
cd dsh_codex
./setup_ubuntu22.sh          # 首次安装 Qt6 xcb / OpenGL / python3-venv 等系统库（可加 --desktop 生成桌面应用图标）
./run.sh                     # 自动建 .venv、装全部依赖（含 DSH SDK Linux 运行时）并启动
./run.sh --bg                # 后台静默启动（日志在 ~/.cache/dsh_codex/pet.log）
```

> 说明：Ubuntu 22.04 GNOME 默认 Wayland 会话下，`run.sh` / `launch.py` 在检测到 XWayland（`DISPLAY` 存在）时会自动启用 `QT_QPA_PLATFORM=xcb`，以保证透明悬浮窗定位、全局光标检测与逐像素点击穿透正常；如需原生 Wayland 可显式设置 `QT_QPA_PLATFORM=wayland`。
> Linux 下 CrossPet 钩子脚本与数据默认位于 `~/.local/share/CrossPet`（可通过 `CROSSPET_DATA_DIR` 覆盖），状态文件位于 `/tmp/crosspet` 与 `~/.config/dsh_codex/state`。

### 开启 DSH 对话

1. 右键桌宠 → **桌宠设置** → **AI 与对话**。
2. 将当前 Provider 的 **对话后端** 切换为 **DSH Agent**，填入你的 DeepSeek API Key，按需设置工作目录与权限模式。
3. 点击 **测试连接** 验证通过后保存即可在聊天窗口使用 DSH 对话。

## 设置

右键桌宠 → **桌宠设置**（托盘菜单里也有）。侧栏含：常规 / 桌宠 / 互动 / 菜单 / 桌面组件 / AI 与对话 / **接入 AI** / 自动化与联动 / 语音 / 文件识别 / 更新。关闭即保存。

1. 打开设置 → **接入 AI**，给用到的 AI（Codex / Claude / Cursor / DeepSeek …）点「接入」或「更新」。
2. 确认 **按 Agent 换装** 与跟随开关是开的。
3. AI 干活时：状态进 `%LOCALAPPDATA%\CrossPet\state\*-state.json`；她换立绘 / 姿态，并按角色台词冒气泡。DeepSeek 仍演肥鱼。

旧「Agent 联动」勾选菜单已改为「接入 AI…」入口；后台 JSONL 桥接仍自动登记。

立绘授权仍是 CrossPet 的 CC BY-NC-SA 4.0；动画与程序代码分别遵循 dsh-pet-indesktop / CrossPet 原仓库约定。
