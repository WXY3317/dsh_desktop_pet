# 参与开发

欢迎反馈兼容性问题、修复 bug 或完善使用说明。提交较大的功能前，先开 Issue 说明具体场景与预期行为。

有新功能、已有分支或 PR 想迁成插件，可从[插件作者入门与 PR 迁移](docs/plugins/author-guide.md)开始。

## 本地开发

安装 Rust stable、Visual Studio C++ 构建工具和 Windows SDK，克隆仓库后运行：

```powershell
cargo build --locked --bin daozai
cargo test --locked --all-targets --features record -- --test-threads=1
```

为开发实例指定独立目录，避免覆盖日常使用数据：

```powershell
$env:DAOZAI_DATA_DIR = Join-Path $env:TEMP 'daozai-development'
cargo run --locked --bin daozai
```

常规测试使用合成数据。带 `#[ignore]` 的真实账号测试或截图导出测试须按需要显式运行；不要在公共 CI 中连接私人账号。

## 代码导航

| 目录／文件 | 内容 |
| --- | --- |
| `src/main.rs` | Windows 外壳、系统状态和后台服务衔接 |
| `src/app.rs`、`src/app/`、`src/pages.rs` | 状态与主界面；`app/unread.rs` 未读胶囊与入口，`app/media.rs` 媒体进度与歌词状态 |
| `src/pet_chat/` | 独立 AI 对话窗口与 WorkBuddy、DSH、Antigravity、OpenAI 四个后端 |
| `src/desktop_pet.rs`、`src/desktop_pet/` | 原生桌宠引擎，子模块分管物理、素材、多屏、绘制和窗口 |
| `src/desktop_pet_ui.rs`、`src/desktop_pet_ui/` | 桌宠与对话窗口调度、快捷键设置及桌宠/代理/聊天设置页 |
| `src/clash_proxy.rs`、`src/clash_proxy/` | Clash/Mihomo 代理控制，子模块分管提权、订阅节点、直连绕过和系统代理 |
| `src/calendar.rs`、`src/calendar_ui.rs` | CalDAV、重复日程、月历与列表 |
| `src/mail.rs`、`src/mail_reader.rs` | IMAP、MIME、验证码与邮件阅读 |
| `src/quota*.rs` 及 provider 模块 | AI 额度与连接 |
| `src/native.rs`、`src/system.rs` | 原生窗口、输入、拖放和系统事件 |
| `src/ui_tests.rs` | 无窗口交互与布局回归测试 |
| `src/bin/daozai-record` | 合成数据演示与软件渲染器 |
| `vendor/` | 少量必要的上游补丁，见依赖说明 |
| `installer/`、`scripts/` | 安装、卸载与打包 |

### 消息、桌宠、代理与对话模块

以下 5 个模块已按职责拆分：`pet_chat/` 以 `mod.rs` 为入口，其余 4 个保留根文件作为模块入口，具体职责分散在同名目录中：

- **AI 对话 `src/pet_chat/`**
  - `mod.rs`：对外接口、流式对话与会话调度
  - `config.rs`、`sessions.rs`：配置读写与会话持久化
  - `ui.rs`、`composer.rs`、`pickers.rs`、`voice_bar.rs`、`widgets.rs`、`attachments.rs`：对话窗口、输入区、选择器、语音栏、通用控件与附件
  - `workbuddy.rs`、`workbuddy_worker.rs`、`dsh.rs`、`dsh_worker.rs`、`antigravity.rs`、`antigravity_worker.rs`、`openai.rs`：四个后端引擎（前三者各有常驻 worker）
  - `workbuddy_models.rs`、`context.rs`、`process.rs`、`tool_status.rs`、`vision.rs`、`dsh_tests.rs`：模型目录、上下文、进程树、工具状态、视觉分析与测试
- **原生桌宠 `src/desktop_pet.rs` + `src/desktop_pet/`**
  - `desktop_pet.rs`：引擎状态、物理模拟与行为机
  - `physics.rs`：物理与弹弓数学；`assets.rs`：素材扫描；`monitors.rs`：多屏与 DPI 坐标；`drawing.rs`：绘制与点击命中；`window.rs`：窗口查找与点击穿透
- **桌宠与设置界面 `src/desktop_pet_ui.rs` + `src/desktop_pet_ui/`**
  - `desktop_pet_ui.rs`：桌宠与 AI 对话窗口调度、全局快捷键及设置页公共样式
  - `proxy_page.rs`：岛内代理页；`pet_settings.rs`：桌宠设置；`proxy_settings.rs`：代理设置；`chat_settings.rs`：AI 对话设置
- **代理控制 `src/clash_proxy.rs` + `src/clash_proxy/`**
  - `clash_proxy.rs`：mihomo 启停、配置与订阅管理、测速与切换
  - `elevation.rs`：管理员提权；`providers.rs`：订阅节点与测速；`bypass.rs`：自定义直连绕过；`system_proxy.rs`：WinINET 系统代理
- **灵动岛主体 `src/app.rs` + `src/app/`**
  - `app.rs`：状态、悬停形变、切页、顶栏与公共层
  - `unread.rs`：未读消息胶囊与入口；`media.rs`：媒体进度与歌词状态

## 提交要求

修 bug 时提供能复现的测试；界面变更附不含私人信息的截图。保持改动聚焦，不把个人配置、授权码、Cookie、编译产物或真实账号数据提交到仓库。

源码贡献按仓库 MIT 许可提交；第三方素材须同时提交准确的来源与许可声明。不要修改或移除 vendored 依赖的原始版权声明。
