#!/usr/bin/env bash
# 只保存 Claude Code 通过标准输入提供的额度，不读取登录令牌或发送网络请求。
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
exec python3 - "$SCRIPT_DIR" <<'PY'
import json, os, sys, tempfile, time

try:
    script_dir = sys.argv[1]
    raw = sys.stdin.read()
    if not raw.strip():
        sys.exit(0)
    data = json.loads(raw)
    id_path = os.path.join(script_dir, ".claude.json")
    if not os.path.isfile(id_path) and os.path.basename(script_dir) == ".claude":
        id_path = script_dir + ".json"
    with open(id_path, "r", encoding="utf-8-sig") as f:
        identity = json.load(f)
    account = identity.get("oauthAccount") or {}
    rl = data.get("rate_limits") or {}
    limits = {}
    for key in ("five_hour", "seven_day"):
        win = rl.get(key)
        if isinstance(win, dict):
            used = win.get("used_percentage")
            if isinstance(used, (int, float)) and not isinstance(used, bool) and 0 <= used <= 100:
                limits[key] = {"used_percentage": float(used), "resets_at": win.get("resets_at")}
    if limits and account.get("accountUuid") and account.get("organizationUuid"):
        record = {
            "version": 1,
            "account": account["accountUuid"],
            "organization": account["organizationUuid"],
            "at": int(time.time()),
            "rate_limits": limits,
        }
        out_path = os.path.join(script_dir, "daozai-usage.json")
        fd, tmp = tempfile.mkstemp(prefix=".daozai-usage-", suffix=".tmp", dir=script_dir)
        try:
            with os.fdopen(fd, "w", encoding="utf-8") as f:
                json.dump(record, f, ensure_ascii=False, separators=(",", ":"))
            os.replace(tmp, out_path)
        finally:
            if os.path.exists(tmp):
                try:
                    os.remove(tmp)
                except OSError:
                    pass
    parts = []
    model = data.get("model") or {}
    if model.get("display_name"):
        parts.append(str(model["display_name"]))
    if "five_hour" in limits:
        parts.append(f"5h: {limits['five_hour']['used_percentage']:g}%")
    if "seven_day" in limits:
        parts.append(f"7d: {limits['seven_day']['used_percentage']:g}%")
    if parts:
        print(" | ".join(parts))
except Exception:
    sys.exit(0)
PY
