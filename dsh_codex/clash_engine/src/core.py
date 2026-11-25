#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""
Windows mihomo controller: configuration, owned-process lifecycle and API access.
Country order is user-configurable; latency ranks nodes within each country.
Ordinary traffic uses the selected node; the AI group tests availability independently.
"""

import json
import os
import re
import secrets
import shutil
import socket
import string
import subprocess
import sys
import time
import threading
from countries import CATALOG, DEFAULT_PRIORITY, normalize_priority, regions, region_filter
import urllib.error
import urllib.parse
import urllib.request

# 源码放在 src/ 下，运行期数据仍在项目根目录（data/ logs/ core/），
# 这样源码可整体搬移而不用动已生成的数据和正在运行的内核。
SRC_DIR = os.path.dirname(os.path.abspath(__file__))
APP_DIR = (
    os.path.dirname(sys.executable) if getattr(sys, "frozen", False) else os.path.dirname(SRC_DIR)
)
DATA_DIR = os.path.join(APP_DIR, "data")
LOG_DIR = os.path.join(APP_DIR, "logs")
ASSETS_DIR = os.path.join(APP_DIR, "assets")
CORE_EXE = os.path.join(APP_DIR, "core", "verge-mihomo.exe")
CONFIG_PATH = os.path.join(DATA_DIR, "config.yaml")
PID_PATH = os.path.join(DATA_DIR, "core.pid")
SETTINGS_PATH = os.path.join(APP_DIR, "settings.json")
ICON_PATH = os.path.join(ASSETS_DIR, "app-blue.ico")

CTRL_PORT = 9091
MIXED_PORT = 7891
MAIN_GROUP = "自动选择"

TEST_URL = "https://www.gstatic.com/generate_204"

# Legacy names retained for scripts; active policy belongs to each Core instance.
REGIONS = regions()

DEFAULT_SETTINGS = {
    # 可同时启用多份订阅，节点合并进同一个池子。
    # 每项：{"type":"http","url":...} 或 {"type":"file","path":...}，均可带 "label"
    "sources": [],
    "source": None,  # 旧版单订阅字段，读取时自动并入 sources
    "discover_verge": False,  # 默认不自动读取本机第三方客户端目录，保持纯净
    "country_priority": list(DEFAULT_PRIORITY),
    "direct_cn": False,  # True: 国内域名/IP 直连；False: 全部走代理
    "gh_proxy": "",  # 预留
}

REGION_FILTER = region_filter()

# ---------------------------------------------------------------- AI 出口
# 为什么单独建一个组：
#   节点能上 Google（gstatic 200）不代表能上 OpenAI —— 不少机场的新加坡出口 IP
#   被 OpenAI 静默丢包，表现为 TLS 握手无响应。用 gstatic 做健康检查永远发现不了。
#   所以给 OpenAI 系域名单独一个组，健康检查直接打 api.openai.com，
#   期望状态码 401（没带 key 时 OpenAI 正常返回 401，说明链路是通的）。
AI_GROUP = "AI 出口"
AI_TEST_URL = "https://api.openai.com/v1/models"
AI_EXPECT_STATUS = 401

AI_DOMAINS = [
    "openai.com",
    "chatgpt.com",
    "oaistatic.com",
    "oaiusercontent.com",
    "openai.org",
    "sora.com",
    "anthropic.com",
    "claude.ai",
]


# ---------------------------------------------------------------- settings
def load_settings():
    if os.path.exists(SETTINGS_PATH):
        try:
            with open(SETTINGS_PATH, "r", encoding="utf-8") as f:
                s = json.load(f)
            merged = dict(DEFAULT_SETTINGS)
            merged.update(s or {})
            return merged
        except Exception:
            pass
    return dict(DEFAULT_SETTINGS)


def source_path(path):
    """Relative subscription paths belong to the app, not the launch directory."""
    return os.path.abspath(path if os.path.isabs(path) else os.path.join(APP_DIR, path))


def save_settings(s):
    s = dict(s)

    def portable_source(source):
        source = dict(source)
        if source.get("type") == "file" and source.get("path"):
            path = source_path(source["path"])
            try:
                if os.path.commonpath([APP_DIR, path]) == APP_DIR:
                    source["path"] = os.path.relpath(path, APP_DIR).replace("\\", "/")
            except ValueError:
                pass  # A different drive is an external subscription.
        return source

    if isinstance(s.get("sources"), list):
        s["sources"] = [portable_source(v) for v in s["sources"]]
    if isinstance(s.get("source"), dict):
        s["source"] = portable_source(s["source"])
    with open(SETTINGS_PATH, "w", encoding="utf-8") as f:
        json.dump(s, f, ensure_ascii=False, indent=2)


def normalize_sources(settings):
    """把设置里的订阅源统一成列表，兼容旧版单订阅字段 source。"""
    raw = settings.get("sources")
    if not raw:
        raw = [settings["source"]] if settings.get("source") else []
    out, seen = [], set()
    for s in raw or []:
        if not isinstance(s, dict):
            continue
        t = s.get("type")
        if t == "http" and s.get("url"):
            key = ("http", s["url"].strip())
        elif t == "file" and s.get("path"):
            s = dict(s, path=source_path(s["path"]))
            key = ("file", os.path.normcase(s["path"]))
        else:
            continue
        if key in seen:  # 同一份订阅选了两次，只算一次
            continue
        seen.add(key)
        out.append(dict(s))
    return out


def rand_secret(n=24):
    alphabet = string.ascii_letters + string.digits
    return "".join(secrets.choice(alphabet) for _ in range(n))


# ------------------------------------------------------- Clash Verge 订阅发现
def verge_profiles():
    """扫描本机 Clash Verge 的远程订阅，返回 [(uid, name, url)]。"""
    roaming = os.environ.get("APPDATA") or ""
    base = os.path.join(roaming, "io.github.clash-verge-rev.clash-verge-rev")
    pfile = os.path.join(base, "profiles.yaml")
    if not os.path.exists(pfile):
        return []
    with open(pfile, "r", encoding="utf-8", errors="replace") as f:
        text = f.read()
    try:
        return _verge_profiles_yaml(text)
    except Exception:
        return _verge_profiles_lines(text)


def _verge_profiles_yaml(text):
    import yaml

    data = yaml.safe_load(text) or {}
    items = data.get("items") if isinstance(data, dict) else None
    if not isinstance(items, list):
        raise ValueError("profiles.yaml has no items list")
    out = []
    for item in items:
        if not isinstance(item, dict) or item.get("type") != "remote" or not item.get("uid"):
            continue
        uid = str(item["uid"]).strip()
        name = str(item.get("name") or "").strip() or uid
        url = str(item.get("url") or "").strip()
        out.append((uid, name, url))
    return out


def _verge_profiles_lines(text):
    """Fallback for malformed files: tolerant line scan of top-level item fields."""
    out = []
    cur = {}
    for line in text.splitlines():
        s = line.strip()
        if s.startswith("- uid:"):
            if cur.get("uid") and cur.get("type") == "remote":
                out.append((cur["uid"], cur.get("name") or cur["uid"], cur.get("url") or ""))
            cur = {"uid": s.split(":", 1)[1].strip(), "type": "", "name": "", "url": ""}
        elif s.startswith("type:"):
            cur["type"] = s.split(":", 1)[1].strip()
        elif s.startswith("name:") and not cur.get("name"):
            cur["name"] = s.split(":", 1)[1].strip()
        elif s.startswith("url:") and not cur.get("url"):
            cur["url"] = s.split(":", 1)[1].strip()
    if cur.get("uid") and cur.get("type") == "remote":
        out.append((cur["uid"], cur.get("name") or cur["uid"], cur.get("url") or ""))
    return out


def verge_profile_file(uid):
    roaming = os.environ.get("APPDATA") or ""
    p = os.path.join(
        roaming, "io.github.clash-verge-rev.clash-verge-rev", "profiles", uid + ".yaml"
    )
    return p if os.path.exists(p) else None


# ------------------------------------------------------------------- config
def _q(s):
    """YAML 双引号字符串（转义反斜杠与引号）。"""
    return '"' + str(s).replace("\\", "\\\\").replace('"', '\\"') + '"'


def _sync_file(src, dst):
    """大小和修改时间都没变就不重复拷贝 —— 每次连接都搬 300KB 订阅没必要。"""
    try:
        ss, ds = os.stat(src), os.stat(dst)
        if ss.st_size == ds.st_size and int(ss.st_mtime) == int(ds.st_mtime):
            return
    except OSError:
        pass
    shutil.copy2(src, dst)


def build_config(sources, direct_cn=False, secret=None, tun_on=False, country_priority=None):
    """生成 mihomo 配置文本。

    sources 可以是单个 dict，也可以是列表 —— 列表时每份订阅各建一个 provider，
    所有 provider 同时挂到每个策略组上，节点合并成一个池子统一选路。

    tun_on: 默认 False —— 内核启动时先不建网卡，由程序 PATCH /configs 热开关。
    这样关开关时内核可以继续常驻，再打开是秒开。
    """
    selected_filter = region_filter(country_priority)
    secret = secret or rand_secret()
    if isinstance(sources, dict):
        sources = [sources]
    sources = [s for s in sources if isinstance(s, dict) and (s.get("url") or s.get("path"))]
    if not sources:
        raise RuntimeError("没有可用的订阅源")

    multi = len(sources) > 1
    prov_blocks = []
    prov_ids = []

    for i, src in enumerate(sources):
        pid = "sub%d" % i
        prov_ids.append(pid)

        # 多订阅时给节点加来源前缀：两份订阅出现同名节点时不会互相覆盖，
        # 界面上一眼也能看出节点来自哪家。单订阅不加，保持节点名干净。
        label = re.sub(r"^Clash Verge\s*[·:：\-]\s*", "", (src.get("label") or "")).strip()
        if not label:
            label = "源%d" % (i + 1) if multi else ""
        prefix = "[%s] " % label if (multi and label) else ""
        override = ""
        if prefix:
            override = "    override:\n      additional-prefix: %s\n" % _q(prefix)

        if src.get("type") == "http":
            block = f"""  {pid}:
    type: http
    url: {_q(src["url"])}
    path: ./providers/{pid}.yaml
    interval: 3600
    filter: {_q(selected_filter)}
    header:
      User-Agent:
        - "clash-verge/v2.4.2"
        - "mihomo/1.19.33"
{override}    health-check:
      enable: true
      url: {TEST_URL}
      interval: 600
"""
        else:
            # mihomo 的安全路径限制：file provider 必须位于 -d 目录内，
            # 因此把本地订阅复制进 data/providers/ 再引用相对路径。
            src_path = source_path(src["path"]) if src.get("path") else None
            if not src_path or not os.path.exists(src_path):
                raise RuntimeError(f"订阅文件不存在：{src_path}")
            os.makedirs(os.path.join(DATA_DIR, "providers"), exist_ok=True)
            dst = os.path.join(DATA_DIR, "providers", pid + ".yaml")
            if os.path.abspath(src_path) != os.path.abspath(dst):
                _sync_file(src_path, dst)
            block = f"""  {pid}:
    type: file
    path: ./providers/{pid}.yaml
    filter: {_q(selected_filter)}
{override}    health-check:
      enable: true
      url: {TEST_URL}
      interval: 600
"""
        prov_blocks.append(block)

    prov = "".join(prov_blocks)
    use = "[" + ", ".join(prov_ids) + "]"

    # 主组：select + 直接挂 provider 节点，由程序按「新加坡 > 韩国 > 美国」选路。
    # 为什么不用 fallback / url-test 自动组：mihomo 的自动组要等一轮完整健康检查
    # 结束才写 now，实测无论怎么调 timeout 都固定拖 10 秒（三个地区组其实 1 秒内
    # 就测完了）。换成 select 后程序一拿到延迟就 PUT 切换，1~2 秒即可用。
    groups = [
        f"""  - name: {_q(MAIN_GROUP)}
    type: select
    use: {use}
    filter: {_q(selected_filter)}
"""
    ]

    # AI 出口：健康检查直接打 api.openai.com（没带 key 返回 401 说明链路通）。
    # lazy: true —— 启动时先不测，由程序连上后后台触发，不拖慢开关。
    groups.append(f"""  - name: {_q(AI_GROUP)}
    type: url-test
    use: {use}
    filter: {_q(selected_filter)}
    url: {AI_TEST_URL}
    expected-status: {AI_EXPECT_STATUS}
    interval: 600
    tolerance: 120
    lazy: true
    timeout: 4000
""")

    rules = """rules:
  # 局域网 / 本机回环直连
  - IP-CIDR,127.0.0.0/8,DIRECT,no-resolve
  - IP-CIDR,10.0.0.0/8,DIRECT,no-resolve
  - IP-CIDR,172.16.0.0/12,DIRECT,no-resolve
  - IP-CIDR,192.168.0.0/16,DIRECT,no-resolve
  - IP-CIDR,100.64.0.0/10,DIRECT,no-resolve
  - IP-CIDR,169.254.0.0/16,DIRECT,no-resolve
  - IP-CIDR6,fe80::/10,DIRECT,no-resolve
"""
    # OpenAI / Anthropic：走「AI 出口」组（只选真正能通过的节点）
    for _d in AI_DOMAINS:
        rules += f"  - DOMAIN-SUFFIX,{_d},{AI_GROUP}\n"
    rules += f"  - DOMAIN-KEYWORD,openai,{AI_GROUP}\n"
    if direct_cn:
        rules += """  - GEOSITE,private,DIRECT
  - GEOSITE,cn,DIRECT
  - GEOIP,CN,DIRECT
"""
    rules += f"  - MATCH,{MAIN_GROUP}\n"

    return f"""# ClashOne 自动生成配置 —— 请勿手工修改（每次连接会覆盖）
mixed-port: {MIXED_PORT}
allow-lan: false
bind-address: 127.0.0.1
mode: rule
log-level: info
ipv6: false
unified-delay: true
tcp-concurrent: true
find-process-mode: "off"
keep-alive-interval: 30
# 用本地 geoip.dat / geosite.dat 作为地理库，避免启动时联网下载 MMDB
# （下载超时会让 GEOIP 规则初始化失败，导致整个内核起不来）
geodata-mode: true
geodata-loader: memconservative
geo-auto-update: false
external-controller: 127.0.0.1:{CTRL_PORT}
secret: {_q(secret)}

profile:
  store-selected: false
  store-fake-ip: true

sniffer:
  enable: true
  force-dns-mapping: true
  parse-pure-ip: true
  override-destination: false
  sniff:
    HTTP:
      ports: [80, 8080-8880]
      override-destination: true
    TLS:
      ports: [443, 8443]
    QUIC:
      ports: [443, 8443]

dns:
  enable: true
  # 仅本机监听；TUN 的 dns-hijack 在内核内部处理，不依赖对外端口。
  listen: 127.0.0.1:1053
  ipv6: false
  enhanced-mode: fake-ip
  fake-ip-range: 198.18.0.1/16
  fake-ip-filter:
    - "*.lan"
    - "*.local"
    - "*.localdomain"
    - "*.localhost"
    - "+.msftconnecttest.com"
    - "+.msftncsi.com"
    - "localhost.ptlogin2.qq.com"
    - "time.*.com"
    - "ntp.*.com"
  default-nameserver:
    - 223.5.5.5
    - 119.29.29.29
  nameserver:
    - https://doh.pub/dns-query
    - https://dns.alidns.com/dns-query
  proxy-server-nameserver:
    - https://doh.pub/dns-query
    - https://dns.alidns.com/dns-query
  nameserver-policy:
    "geosite:cn":
      - https://doh.pub/dns-query
      - https://dns.alidns.com/dns-query

tun:
  # 开关由程序通过 external-controller 热控制（PATCH /configs），
  # 内核因此可以常驻：关开关只关 TUN，再打开是秒开，不用重启内核重测速。
  enable: {"true" if tun_on else "false"}
  stack: mixed
  device: ClashOne
  auto-route: true
  auto-detect-interface: true
  strict-route: false
  dns-hijack:
    - any:53
  mtu: 9000

proxy-providers:
{prov}
proxy-groups:
{"".join(groups)}
{rules}"""


# ------------------------------------------------------------------ process
def _no_window():
    if os.name == "nt":
        return 0x08000000  # CREATE_NO_WINDOW
    return 0


def port_free(port, host="127.0.0.1"):
    s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    s.settimeout(0.4)
    try:
        return s.connect_ex((host, port)) != 0
    finally:
        s.close()


def kill_stale():
    """结束上次没退干净的实例（按 pid 文件）。"""
    if not os.path.exists(PID_PATH):
        return
    try:
        pid = int(open(PID_PATH).read().strip())
    except Exception:
        pid = 0
    if pid:
        subprocess.run(
            ["taskkill", "/PID", str(pid), "/F", "/T"],
            capture_output=True,
            creationflags=_no_window(),
        )
    try:
        os.remove(PID_PATH)
    except Exception:
        pass


def subscription_url(source):
    if source.get("url"):
        return source["url"]
    path = source.get("path")
    if path:
        for uid, _, url in verge_profiles():
            candidate = verge_profile_file(uid)
            if candidate and os.path.normcase(os.path.abspath(candidate)) == os.path.normcase(
                os.path.abspath(source_path(path))
            ):
                return url.strip("\"'")
    return ""


class Core:
    def __init__(self, secret=None):
        # secret 持久化到 settings：多次生成的配置沿用同一个 secret，
        # 这样改了订阅/策略后可以直接调 /configs 热重载，不用重启内核。
        if secret is None:
            s = load_settings()
            secret = s.get("secret")
            if not secret:
                secret = rand_secret()
                s["secret"] = secret
                save_settings(s)
        self.country_priority = normalize_priority(load_settings().get("country_priority"))
        self.source_prefixes = []
        self.secret = secret
        self.proc = None
        from usage import SessionUsage

        self.usage = SessionUsage()
        self._process_lock = threading.RLock()
        self._shutdown_event = threading.Event()
        self.log_path = os.path.join(LOG_DIR, "core.log")

    # ---- lifecycle
    def set_priority(self, priority):
        self.country_priority = normalize_priority(priority)

    def write_config(self, sources, direct_cn, tun_on=False, country_priority=None):
        os.makedirs(DATA_DIR, exist_ok=True)
        os.makedirs(os.path.join(DATA_DIR, "providers"), exist_ok=True)
        os.makedirs(LOG_DIR, exist_ok=True)
        if country_priority is not None:
            self.set_priority(country_priority)
        source_list = [sources] if isinstance(sources, dict) else sources
        self.source_prefixes = []
        if len(source_list) > 1:
            for i, source in enumerate(source_list):
                name = (
                    re.sub(r"^Clash Verge\s*[·:：\-]\s*", "", source.get("label") or "").strip()
                    or f"源{i + 1}"
                )
                self.source_prefixes.append(f"[{name}] ")
        text = build_config(
            sources,
            direct_cn=direct_cn,
            secret=self.secret,
            tun_on=tun_on,
            country_priority=self.country_priority,
        )
        with open(CONFIG_PATH, "w", encoding="utf-8", newline="\n") as f:
            f.write(text)
        self._prune_providers(sources)
        return text

    @staticmethod
    def _prune_providers(sources):
        """删掉已不再使用的 provider 缓存（订阅减少或换源时留下的旧文件）。"""
        if isinstance(sources, dict):
            sources = [sources]
        keep = {"sub%d.yaml" % i for i in range(len(sources or []))}
        pdir = os.path.join(DATA_DIR, "providers")
        try:
            for fn in os.listdir(pdir):
                if not fn.startswith("sub") or not fn.endswith(".yaml"):
                    continue
                if fn in keep:
                    continue
                try:
                    os.remove(os.path.join(pdir, fn))
                except OSError:
                    pass
        except OSError:
            pass

    def start(self):
        with self._process_lock:
            if self._shutdown_event.is_set():
                raise RuntimeError("程序正在退出")
            from win_lifecycle import ensure_process_job

            ensure_process_job()
            kill_stale()
            if not os.path.exists(CORE_EXE):
                raise RuntimeError(f"内核不存在：{CORE_EXE}")
            with open(self.log_path, "ab", buffering=0) as logf:
                logf.write(f"\n===== {time.strftime('%Y-%m-%d %H:%M:%S')} start =====\n".encode())
                self.proc = subprocess.Popen(
                    [CORE_EXE, "-d", DATA_DIR, "-f", CONFIG_PATH],
                    cwd=APP_DIR,
                    stdout=logf,
                    stderr=subprocess.STDOUT,
                    stdin=subprocess.DEVNULL,
                    creationflags=_no_window(),
                )
            try:
                with open(PID_PATH, "w") as f:
                    f.write(str(self.proc.pid))
            except OSError:
                pass
            return self.proc

    def traffic_total(self):
        with self._process_lock:
            if self.alive():
                data = self._api("/connections", timeout=1)
                self.usage.sample(data["uploadTotal"], data["downloadTotal"], self.proc)
            return self.usage.total

    def stop(self, timeout=6):
        with self._process_lock:
            proc = self.proc
            if proc is None:
                return
            if proc.poll() is None:
                try:
                    self.traffic_total()
                except Exception:
                    pass
                try:
                    proc.terminate()
                    proc.wait(timeout=timeout)
                except (OSError, subprocess.TimeoutExpired):
                    proc.kill()
                    proc.wait(timeout=1)
            self.proc = None
            # Never remove a PID belonging to another running instance.
            try:
                with open(PID_PATH) as f:
                    ours = f.read().strip() == str(proc.pid)
                if ours:
                    os.remove(PID_PATH)
            except OSError:
                pass

    def shutdown(self):
        """Permanently stop this instance, including concurrent startup attempts."""
        self._shutdown_event.set()
        try:
            if self.alive():
                self.set_tun(False, timeout=0.8)
        except Exception:
            pass
        finally:
            self.stop(timeout=1)

    def alive(self):
        return self.proc is not None and self.proc.poll() is None

    # ---- controller API
    def _api(self, path, timeout=2.5, method="GET", body=None):
        url = f"http://127.0.0.1:{CTRL_PORT}{path}"
        data = json.dumps(body).encode("utf-8") if body is not None else None
        req = urllib.request.Request(
            url,
            data=data,
            method=method,
            headers={"Authorization": f"Bearer {self.secret}", "Content-Type": "application/json"},
        )
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        with opener.open(req, timeout=timeout) as r:
            raw = r.read().decode("utf-8") or "{}"
            return json.loads(raw) if raw.strip() else {}

    def version(self):
        try:
            return self._api("/version", timeout=1.5)
        except Exception:
            return None

    def wait_ready(self, timeout=20):
        t0 = time.time()
        while time.time() - t0 < timeout:
            if self.version():
                return True
            if self.proc is not None and self.proc.poll() is not None:
                raise RuntimeError("内核启动失败，详见 logs/core.log\n" + self.tail_log())
            time.sleep(0.15)
        raise RuntimeError("内核启动超时，详见 logs/core.log\n" + self.tail_log())

    # ---- TUN 热开关（内核常驻的关键）
    def set_tun(self, on, timeout=6):
        """不重启内核，直接开关虚拟网卡。"""
        if on and self._shutdown_event.is_set():
            raise RuntimeError("程序正在退出")
        self._api("/configs", timeout=timeout, method="PATCH", body={"tun": {"enable": bool(on)}})
        if on and self._shutdown_event.is_set():
            self.stop(timeout=1)
            raise RuntimeError("程序正在退出")
        return True

    def tun_on(self):
        try:
            return bool((self._api("/configs", timeout=2).get("tun") or {}).get("enable"))
        except Exception:
            return False

    def proxies(self):
        return self._api("/proxies", timeout=3)

    # ---- 节点池 / 选路
    def provider_nodes(self):
        """{节点名: 延迟ms}；延迟为 0 表示当前不可用。

        注意：provider 里的节点不会出现在 /proxies 顶层，只能从
        /providers/proxies 读，且它的延迟就是 provider 健康检查的结果。
        """
        d = self._api("/providers/proxies", timeout=3)
        out = {}
        for _pid, pv in (d.get("providers") or {}).items():
            for px in pv.get("proxies") or []:
                name = px.get("name")
                if not name:
                    continue
                h = px.get("history") or []
                dl = (h[-1].get("delay") if h else 0) or 0
                out[name] = dl if 0 < dl < 5000 else 0
        return out

    def _node_name(self, name):
        for prefix in self.source_prefixes:
            if name.startswith(prefix):
                return name[len(prefix) :]
        return name

    @staticmethod
    def region_of(name, priority=None):
        for _k, disp, pat in regions(priority if priority is not None else [c[0] for c in CATALOG]):
            if name and re.search(pat, name):
                return disp
        return ""

    def _best_in(self, delays, priority=None):
        """Respect country order first, then choose lowest latency within it."""
        for _k, disp, pat in regions(self.country_priority if priority is None else priority):
            cand = [(v, n) for n, v in delays.items() if v and re.search(pat, self._node_name(n))]
            if cand:
                v, n = min(cand)
                return disp, n, v
        return "", "", None

    def pick_best(self, budget=2.6, need=3, priority=None):
        policy = normalize_priority(self.country_priority if priority is None else priority)
        first = regions(policy)[0][1]
        t0 = time.monotonic()
        while True:
            delays = self.provider_nodes()
            picked = self._best_in(delays, policy)
            usable = sum(1 for v in delays.values() if v)
            elapsed = time.monotonic() - t0
            # Wait the budget before falling to a lower country whose test finished first.
            if picked[1] and picked[0] == first and (usable >= need or elapsed >= budget * 0.65):
                return picked
            if elapsed >= budget:
                return picked
            time.sleep(0.1)

    def select_node(self, name):
        if not name:
            return False
        q = urllib.parse.quote(name, safe="")
        g = urllib.parse.quote(MAIN_GROUP, safe="")
        self._api(f"/proxies/{g}", timeout=4, method="PUT", body={"name": name})
        now = (self.proxies().get("proxies") or {}).get(MAIN_GROUP, {}).get("now")
        return now == name

    def warm_ai(self):
        """后台触发一次 AI 出口的健康检查，等用户真开 ChatGPT 时已经选好。"""
        try:
            g = urllib.parse.quote(AI_GROUP, safe="")
            u = urllib.parse.quote(AI_TEST_URL, safe="")
            self._api(f"/proxies/{g}/delay?timeout=4000&url={u}", timeout=12)
            return True
        except Exception:
            return False

    def state(self):
        """返回 (region_display, node_name, delay_ms, counts, ok)。"""
        data = self.proxies()
        allp = data.get("proxies") or {}
        node = (allp.get(MAIN_GROUP) or {}).get("now") or ""
        region = self.region_of(self._node_name(node), self.country_priority)
        try:
            delays = self.provider_nodes()
        except Exception:
            delays = {}
        counts = {}
        for _k, disp, pat in regions(self.country_priority):
            counts[disp] = sum(1 for n in delays if re.search(pat, self._node_name(n)))
        return region, node, delays.get(node) or None, counts, bool(node)

    def tail_log(self, n=25):
        try:
            with open(self.log_path, "rb") as f:
                f.seek(0, os.SEEK_END)
                size = f.tell()
                f.seek(max(0, size - 6000))
                lines = f.read().decode("utf-8", "replace").splitlines()
            return "\n".join(lines[-n:])
        except Exception:
            return ""


# ------------------------------------------------------------------ helpers
def probe_via_mixed(timeout=8):
    """从本机混合端口发一次探测，走的就是当前选中的节点 —— 用它判断线路是否还活着。"""
    proxy = f"http://127.0.0.1:{MIXED_PORT}"
    opener = urllib.request.build_opener(
        urllib.request.ProxyHandler({"http": proxy, "https": proxy})
    )
    try:
        req = urllib.request.Request(TEST_URL, method="HEAD")
        with opener.open(req, timeout=timeout) as r:
            return 200 <= r.status < 400
    except Exception:
        return False


def is_admin():
    if os.name != "nt":
        return True
    try:
        import ctypes

        return bool(ctypes.windll.shell32.IsUserAnAdmin())
    except Exception:
        return False


def elevate_and_run(script, args=""):
    """以管理员身份重启自身（优先使用 pythonw，避免弹黑框）。"""
    if os.name != "nt":
        return False
    exe = sys.executable
    pyw = os.path.join(os.path.dirname(exe), "pythonw.exe")
    if os.path.basename(exe).lower() == "python.exe" and os.path.exists(pyw):
        exe = pyw
    try:
        import ctypes

        params = (
            args if getattr(sys, "frozen", False) else f'"{script}"' + (f" {args}" if args else "")
        )
        rc = ctypes.windll.shell32.ShellExecuteW(None, "runas", exe, params, APP_DIR, 1)
        return rc > 32
    except Exception:
        return False


def running_conflicts():
    """检测会抢网卡的其它代理客户端。"""
    names = []
    try:
        out = subprocess.run(
            ["tasklist", "/FO", "CSV", "/NH"],
            capture_output=True,
            text=True,
            encoding="mbcs",
            errors="replace",
            creationflags=_no_window(),
        ).stdout.lower()
    except Exception:
        return names
    for proc, label in (
        ("clash-verge.exe", "Clash Verge"),
        ("verge-mihomo.exe", "Clash Verge 内核"),
    ):
        if proc in out:
            names.append(label)
    return names


if __name__ == "__main__":
    # 自检：生成配置并做 -t 语法校验
    import argparse

    ap = argparse.ArgumentParser()
    ap.add_argument(
        "--source-url", action="append", default=None, help="订阅链接，可重复传入以合并多个订阅"
    )
    ap.add_argument(
        "--source-file", action="append", default=None, help="本地订阅 YAML，可重复传入"
    )
    ap.add_argument("--settings", action="store_true", help="使用 settings.json 里已保存的订阅源")
    ap.add_argument("--test", action="store_true")
    a = ap.parse_args()

    if a.settings:
        srcs = normalize_sources(load_settings())
    else:
        srcs = [{"type": "http", "url": u} for u in (a.source_url or [])]
        srcs += [{"type": "file", "path": p} for p in (a.source_file or [])]
    if not srcs:
        srcs = normalize_sources(load_settings())

    print("sources:", [s.get("label") or s.get("path") or s.get("url") for s in srcs])
    c = Core()
    c.write_config(srcs, direct_cn=False)
    print("config written:", CONFIG_PATH)
    if a.test:
        r = subprocess.run(
            [CORE_EXE, "-t", "-d", DATA_DIR, "-f", CONFIG_PATH],
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
        )
        print("exit:", r.returncode)
        print(r.stdout[-2000:])
        print(r.stderr[-2000:])
