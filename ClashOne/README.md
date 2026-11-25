# ClashOne (Windows)

轻量的 mihomo 桌面客户端，提供蓝白小猫桌宠控制、国家优先级自动选路与悬浮快捷面板。

![Windows 桌宠状态](docs/images/windows-pet-states.png)

## 功能特点

- 连接时小猫摇尾、踏步、眨眼，指针悬停微笑；断开时蜷卧睡觉。
- 单击连接或断开，拖动后自动贴边，悬停查看当前节点、延迟与本次流量。
- 右键打开悬浮快捷面板：一键切换国家、调整顺序、管理订阅、自动贴边收起或退出。
- 支持同时启用多个订阅（HTTPS 链接与本地 Clash YAML 文件），OpenAI / Claude 等 AI 域名独立测速选路。
- 可选当前用户登录自启；正常退出与异常崩溃均通过 Windows Job Object 自动清理内核与虚拟网卡。

## 从源码运行

环境要求：Windows 10/11 x64，Python 3.11+。

`powershell
python -m pip install -r requirements.txt
python tools/fetch_dependencies.py windows
python src/app.py
`

若目录下已包含 core/verge-mihomo.exe 与 data/geoip.dat、data/geosite.dat，安装完 
equirements.txt 后直接双击 启动.bat 即可运行。首次运行请允许管理员权限，并在「订阅与设置」中添加自己的订阅。

## 打包便携版 EXE

`powershell
python -m pip install -r requirements-build.txt
python tools/build_portable.py
`

生成的独立便携版位于 
elease/日期时间/，解压后双击 ClashOne.exe 即可在无 Python 环境的电脑上使用。

## 开发与测试

`powershell
python -m unittest discover -s tests -v
python tools/preview_ui.py
`

## 许可证

[GPL-3.0](LICENSE)。第三方组件说明见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。本项目不提供任何代理服务或订阅。
