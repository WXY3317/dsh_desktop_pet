"""Session byte counters and provider-reported subscription allowances."""

import re
import time
import urllib.request


def format_bytes(value):
    amount = max(0, value)
    for unit in ("B", "KB", "MB", "GB", "TB", "PB"):
        if amount < 1024 or unit == "PB":
            return f"{amount:.0f} {unit}" if unit == "B" else f"{amount:.2f} {unit}"
        amount /= 1024


class SessionUsage:
    def __init__(self):
        self.total = 0
        self.last = (0, 0)
        self.generation = None

    def sample(self, upload, download, generation):
        values = (upload, download)
        if any(isinstance(v, bool) or not isinstance(v, int) or v < 0 for v in values):
            raise ValueError("Invalid traffic counters")
        previous = self.last if generation == self.generation else (0, 0)
        self.total += sum(v - old if v >= old else v for v, old in zip(values, previous))
        self.last, self.generation = values, generation
        return self.total


def parse_userinfo(header):
    values = {}
    for field in (header or "").split(";"):
        key, sep, raw = field.strip().partition("=")
        if (
            sep
            and key.lower() in ("upload", "download", "total", "expire")
            and re.fullmatch(r"[0-9]+", raw.strip())
        ):
            values[key.lower()] = int(raw.strip())
    if not all(k in values for k in ("upload", "download", "total")):
        return None
    return values


def allowance_text(info):
    if info is None:
        return "未提供"
    return format_bytes(max(0, info["total"] - info["upload"] - info["download"]))


class Allowances:
    def __init__(self):
        self.cache = {}

    def read(self, address):
        if not address:
            return "未提供"
        now = time.monotonic()
        old = self.cache.get(address)
        if old and now - old[0] < 300:
            return old[1]
        try:
            request = urllib.request.Request(address, headers={"User-Agent": "clash-verge/v2.4.2"})
            # GET headers work with providers that do not implement HEAD; no body is consumed.
            with urllib.request.urlopen(request, timeout=8) as response:
                result = allowance_text(
                    parse_userinfo(response.headers.get("Subscription-Userinfo"))
                )
        except Exception:
            result = "更新失败"
        self.cache[address] = (now, result)
        return result
