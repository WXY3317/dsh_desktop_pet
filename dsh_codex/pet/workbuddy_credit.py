# -*- coding: utf-8 -*-
"""WorkBuddy 积分余额：读本机登录态，直连官方只读接口取数。

**为什么不复用 ``island/balance``**：那是 DeepSeek 的 ``/user/balance``（¥ 口径
的充值 / 赠送两栏 + 峰谷计价提示）。WorkBuddy 走的是
``/billing/meter/get-user-resource-summary``（credits 额度包 + 套餐名），请求头、
解析键、文案全不一样，塞进同一个模块只会靠 if 分叉。

**为什么不复用 ``chat/workbuddy_provider``**：那里也有凭据路径，但它连带
subprocess / CLI 启动 / 会话流一整套（千行级 + 一堆 import 副作用）。菜单每次
展开都要问一句"能不能用"（:func:`available`），为一次余额查询把它拉起来不划算。
所以本模块自带十来行路径推导，口径与 ``workbuddy_provider._isolated_auth_dir``
保持一致——**改那边的路径要回来对一遍**。

**只读红线**：本模块只发 ``get-user-resource-summary`` 这**一个**查询，绝不调
签到 / 领取 / 派遣等写接口。accessToken 只在内存里拼请求头，不落盘、不打日志、
不拼进异常文案。
"""
from __future__ import annotations

import json
import os
import ssl
import sys
import urllib.error
import urllib.request
from pathlib import Path

#: 凭据文件名（WorkBuddy 桌面端与桌宠隔离目录同一个名字）。
AUTH_FILENAME = "workbuddy-desktop.info"

#: 余额接口的网关路由**不带** ``/v2``，带 ``/v2`` 会 404。
BALANCE_PATH = "/billing/meter/get-user-resource-summary"

#: 缺 UA / Referer / Origin 三件套网关直接 403（实测：只有 Bearer 也会被拒）。
_USER_AGENT = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) CodeBuddyExtension/1.0"

DEFAULT_DOMAIN = "www.workbuddy.cn"


class WorkBuddyCreditError(RuntimeError):
    """积分查询失败（文案直接上气泡，故一律写成人话）。"""


def _isolated_auth_dir() -> Path:
    """桌宠隔离目录里的凭据路径（与 workbuddy_provider 同口径）。

    桌宠的 WorkBuddy CLI 跑在自己的 HOME 下，登录态落在
    ``~/.dsh-pet/workbuddy-home/<平台路径>``；这里优先读它，因为那才是桌宠
    自己验证过、还在续期的 token。
    """
    iso = Path.home() / ".dsh-pet" / "workbuddy-home"
    if sys.platform == "win32":
        return iso / "AppData" / "Local" / "CodeBuddyExtension" / "Data" / "Public" / "auth"
    if sys.platform == "darwin":
        return iso / "Library" / "Application Support" / "CodeBuddyExtension" / "Data" / "Public" / "auth"
    return iso / ".local" / "share" / "CodeBuddyExtension" / "Data" / "Public" / "auth"


def _auth_dirs() -> list[Path]:
    """按优先级列出可能的凭据目录：桌宠隔离目录 → 本机 WorkBuddy 桌面端。"""
    dirs = [_isolated_auth_dir()]
    local = str(os.environ.get("LOCALAPPDATA") or "").strip()
    roaming = str(os.environ.get("APPDATA") or "").strip()
    if local:
        dirs.append(Path(local) / "CodeBuddyExtension" / "Data" / "Public" / "auth")
    if roaming:
        dirs.append(Path(roaming) / "CodeBuddyExtension" / "Data" / "Public" / "auth")
    home = Path.home()
    if sys.platform == "darwin":
        dirs.append(home / "Library" / "Application Support" / "CodeBuddyExtension" / "Data" / "Public" / "auth")
    elif sys.platform != "win32":
        dirs.append(home / ".config" / "CodeBuddyExtension" / "Data" / "Public" / "auth")
        dirs.append(home / ".local" / "share" / "CodeBuddyExtension" / "Data" / "Public" / "auth")
    return dirs


def load_credentials() -> tuple[str, str] | None:
    """读 (accessToken, domain)；没有可用登录态返回 None。

    只看 ``auth.accessToken`` 与 ``auth.domain`` 两个字段：接口鉴权只要这两样
    （不要 X-User-Id，也不要账号 uid）。
    """
    for directory in _auth_dirs():
        path = directory / AUTH_FILENAME
        if not path.is_file():
            continue
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            continue
        if not isinstance(data, dict):
            continue
        auth = data.get("auth")
        if not isinstance(auth, dict):
            auth = data
        token = str(auth.get("accessToken") or "").strip()
        if not token:
            continue
        domain = str(auth.get("domain") or "").strip() or DEFAULT_DOMAIN
        return token, domain
    return None


def _number(value) -> float:
    try:
        return float(value)
    except (TypeError, ValueError):
        return 0.0


def _money(value: float) -> str:
    """2206.49 → "2,206.49"；整数不带小数点（500.0 → "500"）。"""
    text = f"{(value or 0.0):,.2f}"
    return text.rstrip("0").rstrip(".") if "." in text else text


def _parse(payload: dict) -> dict:
    """解析 ``data`` 段：总额 + 按额度包分组的明细。"""
    groups: list[dict] = []
    for item in payload.get("CreditGroups") or []:
        if not isinstance(item, dict):
            continue
        name = str(item.get("Name") or item.get("Kind") or "").strip()
        remain = _number(item.get("CycleRemainCapacity"))
        total = _number(item.get("CycleTotalCapacity"))
        # 全 0 的额度包（赠送 0 / 购买 0）不该占一行副标题
        if not name or (remain <= 0 and total <= 0):
            continue
        groups.append({"name": name, "remain": remain, "total": total})
    total_credits = _number(payload.get("TotalCredits"))
    if total_credits <= 0:
        total_credits = sum(_number(pkg.get("CycleRemainCapacity"))
                            for pkg in (payload.get("Packages") or [])
                            if isinstance(pkg, dict))
    if total_credits <= 0:
        total_credits = sum(group["remain"] for group in groups)
    return {
        "total": total_credits,
        "groups": groups,
        "plan": str(payload.get("SubscriptionPackageName") or "").strip(),
        "paid": bool(payload.get("IsPaidUser")),
    }


def fetch_credit(timeout: float = 12.0) -> dict:
    """查询一次积分余额。任何失败都抛 :class:`WorkBuddyCreditError`（人话文案）。"""
    credentials = load_credentials()
    if credentials is None:
        raise WorkBuddyCreditError("没找到 WorkBuddy 登录态，请先在「设置 → AI 与对话」登录 WorkBuddy")
    token, domain = credentials
    url = f"https://{domain}{BALANCE_PATH}"
    request = urllib.request.Request(url, data=b"{}", method="POST")
    for name, value in (
        ("Authorization", "Bearer " + token),
        ("Content-Type", "application/json"),
        ("Accept", "application/json"),
        ("Accept-Language", "zh"),
        ("User-Agent", _USER_AGENT),
        ("Referer", f"https://{domain}/"),
        ("Origin", f"https://{domain}"),
    ):
        request.add_header(name, value)
    try:
        with urllib.request.urlopen(request, timeout=timeout,
                                    context=ssl.create_default_context()) as response:
            raw = response.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as exc:
        if exc.code in (401, 403):
            raise WorkBuddyCreditError("WorkBuddy 登录态已失效，请重新登录后再查") from None
        raise WorkBuddyCreditError(f"积分接口返回 HTTP {exc.code}") from None
    except urllib.error.URLError as exc:
        raise WorkBuddyCreditError(f"连不上 {domain}：{exc.reason}") from None
    except OSError as exc:
        raise WorkBuddyCreditError(f"积分查询失败：{exc}") from None
    try:
        payload = json.loads(raw)
    except ValueError:
        raise WorkBuddyCreditError("积分接口返回的不是 JSON") from None
    if not isinstance(payload, dict):
        raise WorkBuddyCreditError("积分接口返回格式不认识")
    code = payload.get("code")
    if code not in (0, None):
        raise WorkBuddyCreditError(str(payload.get("msg") or f"积分接口返回 code={code}"))
    data = payload.get("data")
    if not isinstance(data, dict):
        raise WorkBuddyCreditError("积分接口没有返回 data")
    return _parse(data)


def format_credit(info: dict) -> str:
    """气泡主行：``WorkBuddy 积分 2,206.49``。"""
    return "WorkBuddy 积分 " + _money(_number((info or {}).get("total")))


def _group_label(name: str) -> str:
    """额度包名去掉尾巴上的"积分"：``套餐基础积分`` → ``套餐基础``。

    气泡副标题里跟在数字前面的词已经够长，再缀一个"积分"读起来像病句
    （"套餐基础积分 500"）；主行已经写明这是积分。
    """
    text = str(name or "").strip()
    if text.endswith("积分") and len(text) > 2:
        text = text[:-2]
    return text or "额度"


def format_credit_detail(info: dict) -> str:
    """气泡副标题：套餐名 + 各额度包明细。

    ``体验版 · 套餐基础 500 · 平台奖励 1,702.22 / 2,100``
    额度包已用满（剩余 = 总额）时不写 "/ 总额"，免得一行全是重复数字。
    """
    info = info or {}
    parts: list[str] = []
    plan = str(info.get("plan") or "").strip()
    if plan:
        parts.append(plan)
    for group in info.get("groups") or []:
        remain = _number(group.get("remain"))
        total = _number(group.get("total"))
        text = f"{_group_label(group.get('name'))} {_money(remain)}"
        if total > remain:
            text += f" / {_money(total)}"
        parts.append(text)
    return " · ".join(parts)
