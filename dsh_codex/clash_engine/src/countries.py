"""Name-based country matching and user-ordered fallback policy."""

import re

DEFAULT_PRIORITY = ["SG", "KR", "US"]
CATALOG = [
    ("SG", "新加坡", "新加坡|狮城|singapore|sgp"),
    ("KR", "韩国", "韩国|首尔|korea|seoul"),
    (
        "US",
        "美国",
        "美国|洛杉矶|圣何塞|西雅图|硅谷|纽约|达拉斯|united states|america|usa|los angeles|san jose|seattle",
    ),
    ("JP", "日本", "日本|东京|大阪|埼玉|japan|tokyo|osaka"),
    ("HK", "香港", "香港|hong kong|hongkong"),
    ("TW", "台湾", "台湾|台灣|台北|taiwan|taipei"),
    ("GB", "英国", "英国|伦敦|united kingdom|britain|london|(?<![a-z])uk(?![a-z])"),
    ("DE", "德国", "德国|法兰克福|germany|frankfurt|berlin"),
    ("FR", "法国", "法国|巴黎|france|paris"),
    ("CA", "加拿大", "加拿大|多伦多|温哥华|canada|toronto|vancouver"),
    ("AU", "澳大利亚", "澳大利亚|澳洲|悉尼|墨尔本|australia|sydney|melbourne"),
    ("NL", "荷兰", "荷兰|阿姆斯特丹|netherlands|amsterdam"),
    ("CH", "瑞士", "瑞士|苏黎世|switzerland|zurich"),
    ("SE", "瑞典", "瑞典|斯德哥尔摩|sweden|stockholm"),
    ("FI", "芬兰", "芬兰|赫尔辛基|finland|helsinki"),
    ("NO", "挪威", "挪威|奥斯陆|norway|oslo"),
    ("IT", "意大利", "意大利|米兰|italy|milan"),
    ("ES", "西班牙", "西班牙|马德里|spain|madrid"),
    ("RU", "俄罗斯", "俄罗斯|莫斯科|russia|moscow"),
    ("TR", "土耳其", "土耳其|伊斯坦布尔|turkey|turkiye|istanbul"),
    ("IN", "印度", "印度|孟买|india|mumbai"),
    ("TH", "泰国", "泰国|曼谷|thailand|bangkok"),
    ("VN", "越南", "越南|河内|vietnam|hanoi"),
    ("MY", "马来西亚", "马来西亚|吉隆坡|malaysia|kuala lumpur"),
    ("ID", "印度尼西亚", "印度尼西亚|印尼|雅加达|indonesia|jakarta"),
    ("PH", "菲律宾", "菲律宾|马尼拉|philippines|manila"),
    ("NZ", "新西兰", "新西兰|奥克兰|new zealand|auckland"),
    ("AE", "阿联酋", "阿联酋|迪拜|united arab emirates|dubai"),
    ("BR", "巴西", "巴西|圣保罗|brazil|sao paulo"),
    ("AR", "阿根廷", "阿根廷|argentina"),
    ("MX", "墨西哥", "墨西哥|mexico"),
    ("ZA", "南非", "南非|south africa"),
    ("MO", "澳门", "澳门|澳門|macau|macao"),
]
BY_CODE = {code: (name, aliases) for code, name, aliases in CATALOG}


def normalize_priority(values=None):
    if not isinstance(values, (list, tuple)):
        return list(DEFAULT_PRIORITY)
    out = []
    for value in values:
        if not isinstance(value, str):
            continue
        value = value.strip()
        if not value or len(value) > 64 or any(ord(c) < 32 for c in value):
            continue
        code = value.upper()
        if code not in BY_CODE:
            code = next(
                (k for k, n, a in CATALOG if value == n or value.lower() in a.lower().split("|")),
                None,
            )
        if not code:
            keyword = value[7:].strip() if value.startswith("custom:") else value
            if not keyword:
                continue
            code = "custom:" + keyword
        if code not in out:
            out.append(code)
    return out or list(DEFAULT_PRIORITY)


def country_name(code):
    if code in BY_CODE:
        return BY_CODE[code][0]
    return code[7:] if code.startswith("custom:") else code


def country_pattern(code):
    if code not in BY_CODE:
        value = country_name(code)
        return "(?i)(" + re.sub(r"([\\.^$*+?{}\[\]()|])", r"\\\1", value) + ")"
    name, aliases = BY_CODE[code]
    flag = "".join(chr(0x1F1E6 + ord(c) - ord("A")) for c in code)
    return f"(?i)({aliases}|{flag}|(?<![a-z]){code.lower()}(?![a-z]))"


def regions(priority=None):
    return [
        (code, country_name(code), country_pattern(code)) for code in normalize_priority(priority)
    ]


def region_filter(priority=None):
    return (
        "(?i)(" + "|".join(country_pattern(code)[4:] for code in normalize_priority(priority)) + ")"
    )
