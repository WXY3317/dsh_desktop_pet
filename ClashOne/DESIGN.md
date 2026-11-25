# Design System: ClashOne Qt Floating Control

The production interface lives in `src/fluent_ui.py`; `src/app.py` delegates its entry point to Qt. Legacy Tk classes in `src/legacy/` remain inactive for migration tests. The design is a quiet Windows desktop utility: an edge-docked animated blue-and-white cat, compact connection details, and a fully redesigned settings dialog. Rendering uses antialiased QPainter geometry and Qt high DPI scaling.

## Color tokens

| Token | Light | Dark |
| --- | --- | --- |
| bg | `#F5F5F5` | `#252525` |
| surface | `#FFFFFF` | `#303030` |
| ink | `#202020` | `#F3F3F3` |
| muted | `#646464` | `#B7B7B7` |
| line | `#E5E5E5` | `#424242` |
| accent | `#0067C0` | `#75B6FF` |
| soft | `#E8F2FC` | `#263D53` |
| hover | `#EEEEEE` | `#3B3B3B` |
| green | `#107C41` | `#77D9A5` |

Primary buttons use `#0067C0` with white text in both themes; hover uses `#1975C5`. Orb states use blue `#0067C0` when connected, gray `#626A76` when disconnected, amber `#A46400` while busy and red `#C42B1C` on error; dark error text uses `#FFB4AB`. Windows application theme is sampled at startup, with light mode as fallback.

## Typography and geometry

Fonts prefer Segoe UI, then Microsoft YaHei UI. Sizes are logical Qt pixels: body 13, supporting text 11-12, node 15, settings section title 14, settings title 23. Normal weight is 400 and emphasis is 600.

The Windows control is a 112x104 translucent pet window. `desktop_pet.py` draws an original vector cat: blue scarf/ears/tail while connected, with paw steps, tail motion, bobbing and blinking. Disconnected it curls up with closed eyes, subtle breathing and floating z letters; gray accents communicate sleep. Busy uses amber with a small progress arc; error uses red with an exclamation badge. Keyboard interaction enables a dotted focus border. No raster sprites or companion-app dependency are required. The pet stays visible by default. The optional collapsed window remains 16x48 with a 12x36 colored tab.

Details use a 286px window, a 12px rounded surface, transparent shadow margins, and layout margins of 28px left, 22px above, 24px right and 26px below. The compact layout contains status, latency, node and an overflow menu, plus a short error when needed. Long node names elide at 234px and expose their full text in a tooltip. It has no connection button or introductory prompt; session usage and subscription allowances appear below the node.

The settings dialog defaults to 460x480 with a 420x440 minimum, margins of 28px horizontally, 26px above and 22px below, and a scrollable source list. Explanatory copy is reduced. Source rows have 8px corners; buttons have 6px corners; inputs have 5px corners.

Soft shadows are painted within the translucent windows: seven low-opacity ellipses for the orb and nine offset rounded layers for details. No transparency-key color is used. This desktop interface has no web breakpoints.

## Interaction

Click, Space or Enter toggles connection. Movement exceeding five pixels in Manhattan distance starts dragging. On release, the orb snaps to the nearest left or right monitor work-area edge. Positions persist in `orb_position_qt` and restore within the monitor work area. The tray can reveal the orb on the primary display.

When optional auto-hide is enabled, after 900ms away from the pet, details and menu, the pet folds into an edge tab. Hover reveals the pet. Folding and expansion use a 160ms OutCubic animation. Hover opens details after 350ms; leaving details or the orb starts a 300ms dismissal timer. Moving between surfaces keeps details available. Escape hides details; opening settings suppresses hover details. The active/busy animation advances 7 degrees every 40ms; sleeping advances 3 degrees every 100ms, and connection actions are disabled while busy.

Right-click, Menu or Shift+F10 opens the Qt context menu. Settings support multiple selected subscriptions, URL entry, YAML import, source removal, direct-traffic and startup checkboxes, validation and save/cancel. Removing and saving a source persists its identity in `hidden_sources`, preventing Clash Verge discovery from restoring it. Explicitly adding that source clears its hidden identity. Removal preserves external original files. An empty selection is valid and saves `sources=[]` with `source=None`; the next connection attempt opens settings.

The startup checkbox controls a per-user Windows logon task. It waits eight seconds, uses HighestAvailable with InteractiveToken, permits battery operation and has no execution timeout. The `--startup` action opens the application without connecting automatically. `tools/setup_autostart.py` enables it with UAC; `--disable` disables it.

Closing settings does not quit the application. Menu exit and Alt+F4 on the orb invoke cleanup; `aboutToQuit`, a direct `commitDataRequest` handler and the main-loop `finally` also cover exit and session shutdown. `Core.shutdown()` sets a permanent shutdown event, attempts to disable TUN with a 0.8-second API timeout, then stops the core with a one-second termination wait and kill fallback. The event prevents later core starts or TUN enabling. Before spawning the core, a Windows kill-on-job-close Job Object binds the parent and inherited children; the non-inherited handle lets Windows terminate children when the parent dies forcibly.

Normal network and process operations run in worker threads; Qt signals deliver results to the UI. Final shutdown cleanup runs synchronously so it does not depend on a later queued callback.

## Application icon

`tools/build_icon.py` generates `assets/app-blue.ico` and `assets/app-blue.png`: a rounded blue gradient badge featuring the white-and-blue ClashOne cat portrait with pink inner ears, catchlight eyes and collar knot. The application, taskbar/tray icon and desktop shortcut use the ICO; Android uses matching adaptive vector drawables (`ic_launcher_bg.xml`, `ic_launcher_fg.xml`, `ic_launcher_mono.xml` and `ic_status.xml`).

## Verification and maintenance

`python tools/preview_ui.py` opens an offline Qt preview. `python tools/render_ui.py` renders actual Qt widgets with sample data into `.impeccable/review/`, including light and dark review boards. The light and dark renders were updated for this revision; the test suite passes 47 tests, including an isolated real parent-child termination test. Real core networking and full machine shutdown were not tested. The live Windows screenshot interface was unavailable; these artifacts do not establish live desktop behavior or real networking success.

Preserve clear state colors, compact geometry, readable status text, keyboard access and tray recovery. Keep tokens synchronized with `LIGHT`, `DARK`, `style()` and widget geometry in `src/fluent_ui.py`. Do not restore the former Tk appearance or describe illustrative renders as desktop screenshots.


## 国家选择

国家优先级使用独立的 440×500 对话框，沿用浅深色表面、蓝色选中背景和保存按钮。列表支持拖动及上移、下移；添加框支持常见国家与自定义节点关键词。悬浮详情显示状态、节点、延迟及下方的两项流量信息。
右键「切换国家」使用保存列表，手动切换失败保留当前线路；保存顺序会重建候选池，已连接时短暂重连。默认新加坡、韩国、美国，AI 出口独立测速。
验证：41 项测试通过，mihomo 临时配置静态校验通过；priority-light.png / priority-dark.png 是实际 Qt 控件离屏渲染，非桌面实拍或真实联网验证。


The `pet_auto_hide` preference defaults to false and is exposed as a checked right-click action. The animation timer uses 40ms for active/busy and 100ms for sleeping; shutdown stops it. Existing click, drag/dock, hover details, country selection, startup and exit cleanup are preserved. `tools/render_pet.py` produces the four-state Qt render board. Tests cover distinct awake/asleep rendering, animation progression, visible default and optional collapse/expand.


## 流量信息（Windows 与 Android）

悬浮详情在节点下增加「本次用量」和「订阅剩余」，沿用 12px 次级文字。多订阅逐行列出，不合并未知额度，不展示链接。Android 首页沿用节点卡片，在延迟下方增加两项文字；长内容自然换行，页面可滚动。内核统计失败保留上次读数并标记暂不可用；额度缺失与网络失败使用不同文案。
本次统计跨重连累计；Android Activity 重建和后台返回保留累计，明确退出或进程重启建立新会话。额度来自服务商，每五分钟更新，未返回时不推断无限量。


## 1.2 精简与运行优化

两端保留连接状态、节点、延迟、本次用量及逐份剩余额度。流量标签缩短为「本次」「剩余」。Windows 设置订阅行仅保留名称、勾选与移除；类型放在悬停提示中。Android 删除首页固定说明和「当前节点」「延迟」重复标题，节点与毫秒读数同排；开关缩为 144dp，节点区域圆角 16dp。更多菜单使用绘制的三点图标，保留无障碍名称与触控区域。异常原因与操作后必要的重连提示保留。

Windows 详情隐藏时跳过排版，节点轮询 10 秒、流量 5 秒，悬停后立即刷新并恢复 2 秒间隔；桌宠完全收起后停止动画，展开恢复。健康检测不重复入队。Android 空闲/已连接/忙碌分别以 2 秒/1 秒/250 毫秒更新，只修改变化的文字；退出前台停止页面刷新，通知内容不变不重发。网络与本地文件操作使用独立队列，先显示缓存额度。订阅增删按稳定 ID 或链接应用到最新快照，避免旧对话框覆盖新数据。

验证：Windows 58 项回归测试；Android 16 项 JVM 测试。实际 Qt 浅深色渲染、Android 15 模拟器浅深色和 360dp 小屏 1.3 倍字体检查；模拟器独立 UID VPN HTTPS 测试通过。隐藏窗口 2,000 次 refresh 微基准约 171ms → 3ms，仅代表此路径，不代表整机 CPU 或耗电降幅。


## 1.2.1 额度位置

Windows 悬浮详情只保留状态、节点、延迟与「本次」；剩余额度移入「订阅与设置」每条订阅名称下，异步更新按来源身份匹配，避免同名来源串行。Android 首页也只显示本次用量，剩余额度在「订阅」列表内更新。个人便携包保留隐藏来源名称，避免被移除的自动发现来源在另一台电脑重新出现；不修改第三方客户端配置。


## 1.2.2 桌宠与双端界面精修

- **Windows 桌宠 (`src/desktop_pet.py`)**：加入柔和毛色渐变、粉耳廓、双高光圆瞳、腮红、三道额纹、带结围巾、肉垫分趾与矢量绘制的睡眠呼吸 `z`；指针悬停时切换为弯眼笑脸，贴边收起态增加微弱白色竖向握持线。
- **Windows 悬浮详情与设置 (`src/fluent_ui.py`)**：悬浮卡片底色修正为 `surface`（浅色 `#FFFFFF` / 深色 `#303030`）配合向下偏移柔影；状态前加语义圆点，延迟使用软底胶囊标签，节点与本次用量之间加 1px 分隔线，错误直接展示具体恢复提示；设置页为订阅卡片补齐细描边、未勾选弱化、空状态引导与当前国家顺序摘要，并为国家下拉框补绘箭头图标。
- **Windows 右键控制面板 (`ContextMenu`)**：以 244px 圆角柔影弹出面板替代原生 `QMenu` 子菜单层级，解决桌宠贴右边缘时二级子菜单反折遮挡的问题；顶部为主连接行（已连接时直接附带毫秒读数），中部将「切换国家」与「排序…」整合为一键式国家胶囊网格并高亮当前生效国家，下部采用统一几何线框图标对齐「订阅与设置」、带右侧拨动开关的「自动贴边收起」（点击即时切换不强行收起菜单）、仅在托盘或折叠态按需出现的「归位到主屏」，以及弱化的「运行日志」和红色悬停警示的「退出 ClashOne」。
- **Android 端 (`MainActivity.java`)**：主连接按钮升级为 156dp 双层光晕触控开关（含按压缩放反馈、忙碌旋转轨道与错误色态）；信息卡片采用 1dp 细边框、状态圆点、等宽数字延迟胶囊、分隔线与柔底错误条；订阅弹窗改为圆角行卡片、主次字重分层与轻量化移除按钮。
