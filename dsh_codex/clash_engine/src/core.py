"""Clash Verge Rev-style mihomo lifecycle, profile merging, and system proxy control.

Architecture modeled after clash-verge-rev:
- Sidecar mihomo core (`verge-mihomo.exe`) running on mixed-port + external-controller
- Preserves subscription YAML (`proxies`, `proxy-groups`, `rules`, `proxy-providers`)
  and merges control-plane/runtime settings on top (no destructive config rewrite)
- Validates generated config with `verge-mihomo.exe -t` before applying
- Default connection uses Windows WinINET System Proxy (no administrator required)
- Optional TUN mode (off by default, requires administrator)
- Supports Rule / Global / Direct proxy modes and native group/node selection
"""

from __future__ import annotations

import atexit
import base64
import copy
import ctypes
import hashlib
import json
import os
import re
import secrets
import shutil
import socket
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request

import yaml

from countries import (
    CATALOG,
    DEFAULT_PRIORITY,
    country_name,
    country_pattern,
    normalize_priority,
    region_filter,
    regions,
)
import sysproxy as _sysproxy
from win_lifecycle import ensure_process_job

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DATA_DIR = os.path.join(
    os.environ.get("LOCALAPPDATA") or os.path.expanduser("~"), "ClashOne"
)
RUNTIME_DIR = os.path.join(DATA_DIR, "runtime")
PROFILES_DIR = os.path.join(RUNTIME_DIR, "profiles")
SETTINGS_PATH = os.path.join(DATA_DIR, "settings.json")
CHECK_CONFIG_NAME = "clash-verge-check.yaml"
RUNTIME_CONFIG_NAME = "clash-verge.yaml"

MIXED_PORT = 7891
CTRL_PORT = 9091
VALID_MODES = ("rule", "global", "direct")
GROUP_TYPES = {"Selector", "URLTest", "Fallback", "LoadBalance", "Relay"}
BUILTINS = {"DIRECT", "REJECT", "REJECT-DROP", "PASS", "COMPATIBLE"}
DEFAULT_DELAY_URL = "https://www.gstatic.com/generate_204"
VERGE_UA = "clash-verge/v2.4.2"

# Keys that conflict with our managed mixed-port / controller on Windows.
STRIPPED_PROFILE_KEYS = (
    "port",
    "socks-port",
    "redir-port",
    "tproxy-port",
    "external-controller-unix",
    "external-controller-pipe",
)


def is_admin() -> bool:
    if os.name != "nt":
        return os.geteuid() == 0
    try:
        return bool(ctypes.windll.shell32.IsUserAnAdmin())
    except Exception:
        return False


def core_path() -> str:
    return os.path.join(ROOT, "core", "verge-mihomo.exe")


def ensure_runtime_dir() -> str:
    os.makedirs(PROFILES_DIR, exist_ok=True)
    # Seed GeoIP / GeoSite / MMDB databases from bundled clash_engine/data, core/,
    # and Clash Verge Rev's AppData directory if present so mihomo never blocks on
    # downloading geoip.metadb from GitHub before the proxy is up.
    appdata = os.environ.get("APPDATA") or ""
    search_dirs = [
        os.path.join(ROOT, "data"),
        os.path.join(ROOT, "core"),
    ]
    if appdata:
        search_dirs.append(os.path.join(appdata, "io.github.clash-verge-rev.clash-verge-rev"))

    db_names = (
        "GeoIP.dat",
        "GeoSite.dat",
        "geoip.dat",
        "geosite.dat",
        "Country.mmdb",
        "country.mmdb",
        "ASN.mmdb",
    )
    for src_dir in search_dirs:
        if not os.path.isdir(src_dir):
            continue
        for name in db_names:
            src = os.path.join(src_dir, name)
            dst = os.path.join(RUNTIME_DIR, name)
            if os.path.isfile(src) and not os.path.isfile(dst):
                try:
                    shutil.copy2(src, dst)
                except OSError:
                    pass
    return RUNTIME_DIR


def default_settings() -> dict:
    return {
        "sources": [],
        "source": None,
        "country_priority": list(DEFAULT_PRIORITY),
        "direct_cn": True,
        "proxy_mode": "rule",
        "tun_mode": True,
        "allow_lan": False,
        "system_proxy_bypass": "",
        "selected_nodes": {},
    }


def valid_source(source) -> bool:
    if not isinstance(source, dict):
        return False
    kind = source.get("type")
    if kind == "http":
        url = str(source.get("url") or "").strip()
        return url.startswith(("http://", "https://"))
    if kind == "file":
        return bool(str(source.get("path") or "").strip())
    return False


def source_key(source: dict) -> str:
    if not isinstance(source, dict):
        return ""
    if source.get("type") == "http":
        return "http:" + str(source.get("url") or "").strip()
    if source.get("type") == "file":
        return "file:" + str(source.get("path") or "").strip()
    return ""


def subscription_url(source: dict) -> str:
    if isinstance(source, dict) and source.get("type") == "http":
        return str(source.get("url") or "").strip()
    return ""


def source_path(path: str) -> str:
    return os.path.abspath(os.path.expanduser(str(path or "").strip()))


def normalize_sources(raw_sources=None, legacy_source=None) -> list[dict]:
    if isinstance(raw_sources, dict):
        legacy_source = raw_sources.get("source")
        raw_sources = raw_sources.get("sources")
    items = []
    seen = set()
    candidates = list(raw_sources) if isinstance(raw_sources, list) else []
    if legacy_source and valid_source(legacy_source):
        candidates.append(legacy_source)
    for item in candidates:
        if not valid_source(item):
            continue
        key = source_key(item)
        if key in seen:
            continue
        seen.add(key)
        entry = dict(item)
        entry["enabled"] = bool(entry.get("enabled", True))
        items.append(entry)
    return items


def active_source(settings: dict) -> dict | None:
    sources = normalize_sources(settings.get("sources"), settings.get("source"))
    for item in sources:
        if item.get("enabled", True):
            return item
    return sources[0] if sources else None


def load_settings() -> dict:
    data = default_settings()
    try:
        with open(SETTINGS_PATH, "r", encoding="utf-8") as fh:
            raw = json.load(fh)
        if isinstance(raw, dict):
            data.update(raw)
    except (OSError, json.JSONDecodeError):
        pass
    data["sources"] = normalize_sources(data.get("sources"), data.get("source"))
    data["country_priority"] = normalize_priority(data.get("country_priority"))
    data["direct_cn"] = bool(data.get("direct_cn", True))
    mode = str(data.get("proxy_mode") or "rule").strip().lower()
    data["proxy_mode"] = mode if mode in VALID_MODES else "rule"
    data["tun_mode"] = bool(data.get("tun_mode", True))
    data["allow_lan"] = bool(data.get("allow_lan", False))
    data["system_proxy_bypass"] = str(data.get("system_proxy_bypass") or "")
    if not isinstance(data.get("selected_nodes"), dict):
        data["selected_nodes"] = {}
    return data


def save_settings(settings: dict) -> dict:
    merged = default_settings()
    if isinstance(settings, dict):
        merged.update(settings)
    merged["sources"] = normalize_sources(merged.get("sources"), merged.get("source"))
    merged["country_priority"] = normalize_priority(merged.get("country_priority"))
    mode = str(merged.get("proxy_mode") or "rule").strip().lower()
    merged["proxy_mode"] = mode if mode in VALID_MODES else "rule"
    merged["tun_mode"] = bool(merged.get("tun_mode", False))
    merged["allow_lan"] = bool(merged.get("allow_lan", False))
    merged["system_proxy_bypass"] = str(merged.get("system_proxy_bypass") or "")
    if not isinstance(merged.get("selected_nodes"), dict):
        merged["selected_nodes"] = {}
    os.makedirs(os.path.dirname(SETTINGS_PATH), exist_ok=True)
    tmp = SETTINGS_PATH + ".tmp"
    with open(tmp, "w", encoding="utf-8") as fh:
        json.dump(merged, fh, ensure_ascii=False, indent=2)
    os.replace(tmp, SETTINGS_PATH)
    return merged


def detect_region(node_name: str) -> str:
    """Infer a human-readable Chinese region label from a proxy node name."""
    name = str(node_name or "").strip()
    if not name or name in BUILTINS:
        return ""
    for code, label, _ in CATALOG:
        if re.search(country_pattern(code), name):
            return label
    return ""


def _profile_cache_path(source: dict) -> str:
    ensure_runtime_dir()
    digest = hashlib.sha256(source_key(source).encode("utf-8")).hexdigest()[:16]
    return os.path.join(PROFILES_DIR, f"profile_{digest}.yaml")


def _try_parse_clash_yaml(raw_text: str) -> dict | None:
    """Parse raw text (or base64-wrapped YAML) into a Clash config mapping."""
    text = (raw_text or "").lstrip("\ufeff").strip()
    if not text:
        return None
    for candidate in (text, _try_base64_decode(text)):
        if not candidate:
            continue
        try:
            parsed = yaml.safe_load(candidate)
        except yaml.YAMLError:
            continue
        if isinstance(parsed, dict) and any(
            k in parsed for k in ("proxies", "proxy-groups", "proxy-providers", "rules")
        ):
            return parsed
    return None


def _try_base64_decode(text: str) -> str:
    compact = "".join(text.split())
    if len(compact) < 16 or ":" in compact[:40]:
        return ""
    padded = compact + "=" * (-len(compact) % 4)
    try:
        decoded = base64.b64decode(padded, validate=True).decode("utf-8")
        return decoded
    except Exception:
        return ""


def _download_subscription(url: str, timeout: float = 15.0) -> str:
    """Download subscription text directly (bypassing any stale system proxy first)."""
    req = urllib.request.Request(url, headers={"User-Agent": VERGE_UA})
    direct_opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    try:
        with direct_opener.open(req, timeout=timeout) as resp:
            return resp.read().decode("utf-8", errors="replace")
    except Exception as first_err:
        # If direct download failed (e.g. blocked subscription domain), retry via local proxy if up.
        try:
            proxy_opener = urllib.request.build_opener(
                urllib.request.ProxyHandler(
                    {"http": f"http://127.0.0.1:{MIXED_PORT}", "https": f"http://127.0.0.1:{MIXED_PORT}"}
                )
            )
            with proxy_opener.open(req, timeout=timeout) as resp:
                return resp.read().decode("utf-8", errors="replace")
        except Exception:
            raise first_err


def load_profile_config(source: dict, force_refresh: bool = False) -> dict | None:
    """Load and parse a subscription profile as a Clash YAML dict (with local cache)."""
    if not valid_source(source):
        return None
    kind = source.get("type")
    if kind == "file":
        path = str(source.get("path") or "").strip()
        if not os.path.isfile(path):
            raise FileNotFoundError(f"订阅文件不存在: {path}")
        with open(path, "r", encoding="utf-8", errors="replace") as fh:
            return _try_parse_clash_yaml(fh.read())

    cache_path = _profile_cache_path(source)
    if not force_refresh and os.path.isfile(cache_path):
        try:
            with open(cache_path, "r", encoding="utf-8", errors="replace") as fh:
                cached = _try_parse_clash_yaml(fh.read())
            if cached is not None:
                return cached
        except OSError:
            pass

    url = str(source.get("url") or "").strip()
    try:
        raw = _download_subscription(url)
    except Exception:
        if os.path.isfile(cache_path):
            with open(cache_path, "r", encoding="utf-8", errors="replace") as fh:
                cached = _try_parse_clash_yaml(fh.read())
            if cached is not None:
                return cached
        raise

    parsed = _try_parse_clash_yaml(raw)
    if parsed is not None:
        try:
            tmp = cache_path + ".tmp"
            with open(tmp, "w", encoding="utf-8") as fh:
                fh.write(raw)
            os.replace(tmp, cache_path)
        except OSError:
            pass
    return parsed


def build_fallback_provider_config(settings: dict) -> dict:
    """Fallback Clash config using proxy-providers when a subscription isn't full Clash YAML."""
    src = active_source(settings)
    if not src:
        raise ValueError("未配置代理订阅源")
    provider: dict = {
        "type": src["type"],
        "path": "./providers/sub.yaml",
        "health-check": {
            "enable": True,
            "url": DEFAULT_DELAY_URL,
            "interval": 300,
        },
    }
    if src["type"] == "http":
        provider["url"] = src["url"]
        provider["interval"] = 3600
        provider["header"] = {"User-Agent": [VERGE_UA]}
    else:
        provider["path"] = src["path"]

    rules = [
        "IP-CIDR,127.0.0.0/8,DIRECT,no-resolve",
        "IP-CIDR,192.168.0.0/16,DIRECT,no-resolve",
        "IP-CIDR,10.0.0.0/8,DIRECT,no-resolve",
        "IP-CIDR,172.16.0.0/12,DIRECT,no-resolve",
    ]
    if settings.get("direct_cn", True):
        rules.append("GEOIP,CN,DIRECT")
    rules.append("MATCH,节点选择")

    return {
        "proxy-providers": {"default": provider},
        "proxy-groups": [
            {
                "name": "节点选择",
                "type": "select",
                "proxies": ["自动选择", "DIRECT"],
                "use": ["default"],
            },
            {
                "name": "自动选择",
                "type": "url-test",
                "use": ["default"],
                "url": DEFAULT_DELAY_URL,
                "interval": 300,
                "tolerance": 50,
            },
        ],
        "rules": rules,
    }


def _ensure_groups_and_rules(config: dict, settings: dict) -> dict:
    """Ensure a profile that only defines `proxies` still has usable groups & rules."""
    has_groups = isinstance(config.get("proxy-groups"), list) and len(config["proxy-groups"]) > 0
    has_rules = isinstance(config.get("rules"), list) and len(config["rules"]) > 0
    if not has_groups and isinstance(config.get("proxies"), list) and config["proxies"]:
        names = [
            p["name"] for p in config["proxies"] if isinstance(p, dict) and p.get("name")
        ]
        if names:
            config["proxy-groups"] = [
                {"name": "节点选择", "type": "select", "proxies": ["自动选择", *names, "DIRECT"]},
                {
                    "name": "自动选择",
                    "type": "url-test",
                    "proxies": names,
                    "url": DEFAULT_DELAY_URL,
                    "interval": 300,
                    "tolerance": 50,
                },
            ]
            has_groups = True
    if not has_rules and has_groups:
        primary = config["proxy-groups"][0].get("name", "DIRECT")
        rules = []
        if settings.get("direct_cn", True):
            rules.append("GEOIP,CN,DIRECT")
        rules.append(f"MATCH,{primary}")
        config["rules"] = rules
    return config


def merge_verge_config(
    profile_cfg: dict,
    settings: dict,
    secret: str,
    tun_enable: bool = False,
) -> dict:
    """Merge Clash Verge Rev control-plane & runtime settings over a subscription profile.

    Mirrors clash-verge-rev's `IClashTemp::template()` + `enhance::merge_default_config()`:
    preserves the subscription's `proxies`, `proxy-groups`, `rules`, `rule-providers`,
    and `proxy-providers` while enforcing safe local ports, external-controller, mode,
    and TUN configuration.
    """
    config = copy.deepcopy(profile_cfg) if isinstance(profile_cfg, dict) else {}
    config = _ensure_groups_and_rules(config, settings)

    for key in STRIPPED_PROFILE_KEYS:
        config.pop(key, None)

    mode = str(settings.get("proxy_mode") or "rule").strip().lower()
    if mode not in VALID_MODES:
        mode = "rule"

    config["mixed-port"] = MIXED_PORT
    config["allow-lan"] = bool(settings.get("allow_lan", False))
    config["mode"] = mode
    config["log-level"] = "info"
    config["ipv6"] = True
    config["unified-delay"] = True
    # Use bundled GeoIP.dat / GeoSite.dat instead of trying to download geoip.metadb from GitHub.
    config["geodata-mode"] = True
    config["external-controller"] = f"127.0.0.1:{CTRL_PORT}"
    config["secret"] = secret

    profile_section = config.get("profile")
    if not isinstance(profile_section, dict):
        profile_section = {}
    profile_section.setdefault("store-selected", True)
    profile_section.setdefault("store-fake-ip", True)
    config["profile"] = profile_section

    existing_tun = config.get("tun") if isinstance(config.get("tun"), dict) else {}
    tun_cfg = dict(existing_tun)
    tun_cfg["enable"] = bool(tun_enable)
    tun_cfg.setdefault("stack", "mixed")
    tun_cfg.setdefault("auto-route", True)
    tun_cfg.setdefault("strict-route", False)
    tun_cfg.setdefault("auto-detect-interface", True)
    tun_cfg.setdefault("dns-hijack", ["any:53"])
    config["tun"] = tun_cfg

    return config


def _extract_selector_order(config: dict) -> list[str]:
    groups = config.get("proxy-groups")
    if not isinstance(groups, list):
        return []
    out = []
    for item in groups:
        if isinstance(item, dict) and item.get("name"):
            gtype = str(item.get("type") or "").lower()
            if gtype == "select":
                out.append(str(item["name"]))
    return out


class ClashCore:
    """Manages the bundled verge-mihomo.exe sidecar, REST API, and Windows system proxy."""

    def __init__(self):
        self.proc: subprocess.Popen | None = None
        self.secret: str = secrets.token_hex(16)
        self.generation: int = 0
        self.sysproxy_active: bool = False
        self.tun_active: bool = False
        self._selector_order: list[str] = []
        self._lock = threading.RLock()
        self._cleanup_registered = False

    @property
    def controller_url(self) -> str:
        return f"http://127.0.0.1:{CTRL_PORT}"

    def is_admin(self) -> bool:
        return is_admin()

    def is_running(self) -> bool:
        return self.proc is not None and self.proc.poll() is None

    def _register_atexit(self) -> None:
        if not self._cleanup_registered:
            self._cleanup_registered = True
            atexit.register(self._safe_atexit)

    def _safe_atexit(self) -> None:
        try:
            self.stop()
        except Exception:
            pass

    def api(self, method: str, path: str, body=None, timeout: float = 5.0):
        """Send a request to mihomo's external-controller REST API (always bypassing proxies)."""
        url = f"{self.controller_url}{path}"
        headers = {"Authorization": f"Bearer {self.secret}"}
        data = None
        if body is not None:
            data = json.dumps(body).encode("utf-8")
            headers["Content-Type"] = "application/json"
        req = urllib.request.Request(url, data=data, headers=headers, method=method)
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        with opener.open(req, timeout=timeout) as resp:
            raw = resp.read()
            if not raw:
                return {}
            try:
                return json.loads(raw.decode("utf-8"))
            except json.JSONDecodeError:
                return {"raw": raw.decode("utf-8", errors="replace")}

    def _wait_ready(self, timeout: float = 10.0) -> None:
        deadline = time.monotonic() + timeout
        last_err = None
        while time.monotonic() < deadline:
            if not self.is_running():
                code = self.proc.poll() if self.proc else None
                raise RuntimeError(f"mihomo 内核启动失败（退出码 {code}）")
            try:
                self.api("GET", "/version", timeout=1.0)
                return
            except Exception as exc:
                last_err = exc
                time.sleep(0.15)
        raise RuntimeError(f"mihomo 控制端口未就绪: {last_err}")

    def validate_config_file(self, config_path: str) -> None:
        """Validate a YAML config with `verge-mihomo.exe -t`, mirroring clash-verge-rev."""
        exe = core_path()
        if not os.path.isfile(exe):
            raise FileNotFoundError(f"缺少内核文件: {exe}")
        kwargs = {}
        if os.name == "nt":
            kwargs["creationflags"] = getattr(subprocess, "CREATE_NO_WINDOW", 0x08000000)
        proc = subprocess.run(
            [exe, "-t", "-d", RUNTIME_DIR, "-f", config_path],
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=15,
            **kwargs,
        )
        if proc.returncode != 0:
            detail = (proc.stderr or proc.stdout or "").strip()
            lines = [line for line in detail.splitlines() if "level=error" in line or "error" in line.lower()]
            summary = lines[-1] if lines else (detail.splitlines()[-1] if detail else f"exit={proc.returncode}")
            raise RuntimeError(f"配置校验失败: {summary}")

    def prepare_runtime_config(
        self,
        settings: dict,
        *,
        force_refresh: bool = False,
        tun_enable: bool = False,
    ) -> str:
        """Fetch/merge/validate runtime YAML and write `clash-verge.yaml`."""
        ensure_runtime_dir()
        src = active_source(settings)
        if not src:
            raise ValueError("请先在「代理设置」中添加并启用一条订阅")

        profile_cfg = load_profile_config(src, force_refresh=force_refresh)
        if profile_cfg is None:
            profile_cfg = build_fallback_provider_config(settings)

        merged = merge_verge_config(
            profile_cfg,
            settings,
            secret=self.secret,
            tun_enable=tun_enable,
        )
        self._selector_order = _extract_selector_order(merged)

        yaml_text = "# Generated by Clash Verge style engine\n\n" + yaml.safe_dump(
            merged,
            allow_unicode=True,
            sort_keys=False,
        )
        check_path = os.path.join(RUNTIME_DIR, CHECK_CONFIG_NAME)
        runtime_path = os.path.join(RUNTIME_DIR, RUNTIME_CONFIG_NAME)
        with open(check_path, "w", encoding="utf-8") as fh:
            fh.write(yaml_text)

        self.validate_config_file(check_path)

        with open(runtime_path, "w", encoding="utf-8") as fh:
            fh.write(yaml_text)
        return runtime_path

    def start(self, settings: dict | None = None, *, force_refresh: bool = False) -> None:
        with self._lock:
            settings = settings if settings is not None else load_settings()
            ensure_process_job()
            self._register_atexit()
            # Clear any orphaned system proxy left by a previous crashed run.
            if not self.sysproxy_active:
                _sysproxy.cleanup_stale_proxy("127.0.0.1", MIXED_PORT)

            tun_enable = bool(settings.get("tun_mode", True)) and self.is_admin()
            config_path = self.prepare_runtime_config(
                settings,
                force_refresh=force_refresh,
                tun_enable=tun_enable,
            )

            if self.is_running():
                try:
                    self.api("PUT", "/configs?force=true", {"path": config_path}, timeout=10.0)
                    self.tun_active = tun_enable
                    self._restore_selected_nodes(settings)
                    return
                except Exception:
                    self._terminate_process()

            exe = core_path()
            if not os.path.isfile(exe):
                raise FileNotFoundError(f"缺少内核文件: {exe}")

            self._wait_port_free(CTRL_PORT)
            kwargs = {
                "stdout": subprocess.DEVNULL,
                "stderr": subprocess.DEVNULL,
                "cwd": RUNTIME_DIR,
            }
            if os.name == "nt":
                kwargs["creationflags"] = getattr(subprocess, "CREATE_NO_WINDOW", 0x08000000)

            self.proc = subprocess.Popen(
                [exe, "-d", RUNTIME_DIR, "-f", config_path],
                **kwargs,
            )
            self.generation += 1
            self._wait_ready()
            self.tun_active = tun_enable
            self._restore_selected_nodes(settings)

    def _wait_port_free(self, port: int, timeout: float = 2.0) -> None:
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
                sock.settimeout(0.2)
                if sock.connect_ex(("127.0.0.1", port)) != 0:
                    return
            time.sleep(0.1)

    def _restore_selected_nodes(self, settings: dict) -> None:
        selected = settings.get("selected_nodes")
        if not isinstance(selected, dict) or not selected:
            return
        try:
            proxies = self.get_proxies()
        except Exception:
            return
        for group, node in selected.items():
            info = proxies.get(group)
            if (
                isinstance(info, dict)
                and info.get("type") == "Selector"
                and node in (info.get("all") or [])
            ):
                try:
                    self.select_node(group, node)
                except Exception:
                    pass

    def connect(self, settings: dict | None = None, *, force_refresh: bool = False) -> None:
        """Start mihomo (if needed) and enable Windows System Proxy (no admin required)."""
        with self._lock:
            settings = settings if settings is not None else load_settings()
            if not self.is_running() or force_refresh:
                self.start(settings, force_refresh=force_refresh)

            bypass = _sysproxy.format_bypass(
                use_default=True,
                custom_bypass=settings.get("system_proxy_bypass", ""),
            )
            _sysproxy.enable_system_proxy("127.0.0.1", MIXED_PORT, bypass=bypass)
            self.sysproxy_active = True

            if settings.get("tun_mode") and self.is_admin() and not self.tun_active:
                try:
                    self.api("PATCH", "/configs", {"tun": {"enable": True}})
                    self.tun_active = True
                except Exception:
                    pass

    def disconnect(self) -> None:
        """Disable Windows System Proxy (and TUN if active) while keeping core warm."""
        with self._lock:
            try:
                _sysproxy.disable_system_proxy()
            finally:
                self.sysproxy_active = False

            if self.tun_active and self.is_running():
                try:
                    self.api("PATCH", "/configs", {"tun": {"enable": False}})
                except Exception:
                    pass
                self.tun_active = False

    def _terminate_process(self) -> None:
        proc = self.proc
        self.proc = None
        if proc is None:
            return
        try:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=3.0)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait(timeout=2.0)
        except Exception:
            pass

    def stop(self) -> None:
        with self._lock:
            if self.sysproxy_active or _sysproxy.is_our_proxy(
                _sysproxy.get_system_proxy(), "127.0.0.1", MIXED_PORT
            ):
                try:
                    _sysproxy.disable_system_proxy()
                except Exception:
                    pass
            self.sysproxy_active = False
            if self.tun_active and self.is_running():
                try:
                    self.api("PATCH", "/configs", {"tun": {"enable": False}}, timeout=2.0)
                except Exception:
                    pass
            self.tun_active = False
            self._terminate_process()

    def is_connected(self) -> bool:
        if not self.is_running():
            return False
        return bool(self.sysproxy_active or self.tun_active)

    def set_mode(self, mode: str) -> str:
        mode = str(mode or "rule").strip().lower()
        if mode not in VALID_MODES:
            raise ValueError(f"不支持的代理模式: {mode}")
        if self.is_running():
            self.api("PATCH", "/configs", {"mode": mode})
        return mode

    def get_mode(self) -> str:
        if not self.is_running():
            return load_settings().get("proxy_mode", "rule")
        try:
            cfg = self.api("GET", "/configs", timeout=2.0)
            mode = str(cfg.get("mode") or "rule").strip().lower()
            return mode if mode in VALID_MODES else "rule"
        except Exception:
            return load_settings().get("proxy_mode", "rule")

    def set_tun(self, enabled: bool) -> bool:
        enabled = bool(enabled)
        if enabled and not self.is_admin():
            raise PermissionError("TUN 模式需要管理员权限；默认的系统代理无需管理员权限即可使用")
        if self.is_running():
            self.api("PATCH", "/configs", {"tun": {"enable": enabled}})
        self.tun_active = enabled if self.is_running() else False
        return self.tun_active

    def get_proxies(self) -> dict:
        if not self.is_running():
            return {}
        data = self.api("GET", "/proxies", timeout=3.0)
        return data.get("proxies") or {}

    def primary_group(self, proxies: dict | None = None, mode: str | None = None) -> str:
        """Select the main user-facing Selector group, Clash Verge Rev style."""
        proxies = proxies if proxies is not None else self.get_proxies()
        if not proxies:
            return ""
        current_mode = (mode or self.get_mode()).lower()
        if current_mode == "global" and "GLOBAL" in proxies:
            return "GLOBAL"

        # Prefer the first Selector group in the loaded profile's order.
        for name in self._selector_order:
            info = proxies.get(name)
            if isinstance(info, dict) and info.get("type") == "Selector":
                return name

        # Fallback: any Selector group other than GLOBAL.
        for name, info in proxies.items():
            if name != "GLOBAL" and isinstance(info, dict) and info.get("type") == "Selector":
                return name

        return "GLOBAL" if "GLOBAL" in proxies else ""

    def resolve_active_node(
        self, proxies: dict | None = None, group: str | None = None
    ) -> tuple[str, str, int | None]:
        """Follow `now` pointers from the primary group down to the active leaf node."""
        proxies = proxies if proxies is not None else self.get_proxies()
        if not proxies:
            return ("", "", None)

        mode = self.get_mode()
        if mode == "direct":
            return ("直连", "DIRECT", None)

        current = group or self.primary_group(proxies, mode=mode)
        seen = set()
        while current and current not in seen and current in proxies:
            seen.add(current)
            info = proxies[current]
            if info.get("type") not in GROUP_TYPES:
                break
            nxt = info.get("now")
            if not nxt or nxt in BUILTINS:
                current = nxt or current
                break
            current = nxt

        if not current:
            return ("", "", None)
        if current == "DIRECT":
            return ("直连", "DIRECT", None)
        if current in BUILTINS:
            return ("", current, None)

        info = proxies.get(current) or {}
        delay = _latest_delay(info)
        region = detect_region(current)
        return (region, current, delay)

    def list_nodes(self, group: str | None = None) -> tuple[str, str, list[dict]]:
        """Return `(group_name, current_selection, [{name, type, delay}, ...])`."""
        proxies = self.get_proxies()
        target = group or self.primary_group(proxies)
        if not target or target not in proxies:
            return ("", "", [])
        info = proxies[target]
        current = str(info.get("now") or "")
        nodes = []
        for name in info.get("all") or []:
            node_info = proxies.get(name) or {}
            nodes.append(
                {
                    "name": name,
                    "type": str(node_info.get("type") or ""),
                    "delay": _latest_delay(node_info),
                }
            )
        return (target, current, nodes)

    def select_node(self, group: str, node_name: str) -> None:
        encoded = urllib.parse.quote(group, safe="")
        self.api("PUT", f"/proxies/{encoded}", {"name": node_name}, timeout=5.0)

    def test_group_delay(
        self,
        group: str | None = None,
        url: str = DEFAULT_DELAY_URL,
        timeout: int = 5000,
    ) -> dict:
        target = group or self.primary_group()
        if not target:
            return {}
        encoded = urllib.parse.quote(target, safe="")
        query = urllib.parse.urlencode({"url": url, "timeout": timeout})
        return self.api("GET", f"/group/{encoded}/delay?{query}", timeout=timeout / 1000.0 + 3.0)

    def test_node_delay(
        self,
        node_name: str,
        url: str = DEFAULT_DELAY_URL,
        timeout: int = 5000,
    ) -> int | None:
        encoded = urllib.parse.quote(node_name, safe="")
        query = urllib.parse.urlencode({"url": url, "timeout": timeout})
        try:
            data = self.api(
                "GET", f"/proxies/{encoded}/delay?{query}", timeout=timeout / 1000.0 + 2.0
            )
            delay = data.get("delay")
            return int(delay) if isinstance(delay, (int, float)) and delay > 0 else None
        except Exception:
            return None

    def get_connections_traffic(self) -> tuple[int, int]:
        if not self.is_running():
            return (0, 0)
        try:
            data = self.api("GET", "/connections", timeout=2.0)
            return (
                int(data.get("uploadTotal") or 0),
                int(data.get("downloadTotal") or 0),
            )
        except Exception:
            return (0, 0)


def _latest_delay(proxy_info: dict) -> int | None:
    history = proxy_info.get("history")
    if isinstance(history, list) and history:
        last = history[-1]
        if isinstance(last, dict):
            delay = last.get("delay")
            if isinstance(delay, (int, float)) and delay > 0:
                return int(delay)
    return None


Core = ClashCore
