"""桌宠内置的代理引擎（原 ClashOne 的运行时部分）。

只保留桌宠真正用到的四个模块：

* ``core``           mihomo 配置生成、进程生命周期、控制 API、订阅设置读写
* ``countries``      国家优先级与节点名匹配
* ``usage``          订阅额度解析与本次流量
* ``win_lifecycle``  Windows Job Object，桌宠退出时连带清理内核

``core.APP_DIR`` 取自 ``SRC_DIR`` 的父目录，也就是本包的上一级
``clash_engine/``，因此 ``settings.json`` / ``core/`` / ``data/`` / ``logs/``
都落在那里。这四个模块只依赖标准库和 PyYAML，彼此之间用顶层模块名互相
import（例如 ``from countries import ...``），所以导入时要把本目录加进
``sys.path``，见 ``pet.clash_integration._modules``。

换机器后用 ``clash_engine/tools/fetch_dependencies.py`` 补回内核与地理库。
"""
