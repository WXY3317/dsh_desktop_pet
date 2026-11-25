"""WorkBuddy 积分：解析与文案（纯离线，不打网络）。

接口返回的原始 JSON 结构见 ``pet/workbuddy_credit.py``；这里的载荷按真实响应
抄下来（额度包以字符串给数字，``TotalCredits`` 是超长小数串），用来钉住
"解析不出负数 / 不把 0 额度包塞进副标题 / 已用满不写重复总额"这三条。
"""
from pet import workbuddy_credit as credit


_PAYLOAD = {
    "Packages": [
        {"PackageCode": "TCACA_code_007", "CycleTotalCapacity": "2100",
         "CycleRemainCapacity": "1706.49000013", "CycleUsedCapacity": "393.50999987"},
        {"PackageCode": "TCACA_code_008", "CycleTotalCapacity": "500",
         "CycleRemainCapacity": "500", "CycleUsedCapacity": "0"},
    ],
    "TotalCredits": "2206.49000013000000000000000000000000001",
    "SubscriptionPackageName": "体验版",
    "IsPaidUser": False,
    "CreditGroups": [
        {"Kind": "plan_base", "Name": "套餐基础积分", "CycleTotalCapacity": "500",
         "CycleRemainCapacity": "500", "CycleUsedCapacity": "0"},
        {"Kind": "plan_bonus", "Name": "套餐赠送积分", "CycleTotalCapacity": "0",
         "CycleRemainCapacity": "0", "CycleUsedCapacity": "0"},
        {"Kind": "addon", "Name": "购买积分", "CycleTotalCapacity": "0",
         "CycleRemainCapacity": "0", "CycleUsedCapacity": "0"},
        {"Kind": "benefit", "Name": "平台奖励积分", "CycleTotalCapacity": "2100",
         "CycleRemainCapacity": "1706.49000013", "CycleUsedCapacity": "393.50999987"},
    ],
}


def test_parse_uses_total_credits_and_skips_empty_groups():
    info = credit._parse(_PAYLOAD)
    assert round(info["total"], 2) == 2206.49
    assert info["plan"] == "体验版"
    assert info["paid"] is False
    # 全 0 的"套餐赠送 / 购买"两组不进副标题，否则一行全是 0
    assert [g["name"] for g in info["groups"]] == ["套餐基础积分", "平台奖励积分"]


def test_parse_falls_back_to_package_sum_when_total_missing():
    payload = {k: v for k, v in _PAYLOAD.items() if k != "TotalCredits"}
    info = credit._parse(payload)
    assert round(info["total"], 2) == 2206.49


def test_format_credit_puts_thousands_and_drops_trailing_zeros():
    info = credit._parse(_PAYLOAD)
    assert credit.format_credit(info) == "WorkBuddy 积分 2,206.49"
    # 整数不带小数点尾巴
    assert credit.format_credit({"total": 500.0}) == "WorkBuddy 积分 500"


def test_format_credit_detail_hides_total_when_group_is_full():
    detail = credit.format_credit_detail(credit._parse(_PAYLOAD))
    # 套餐基础已用满（500/500）→ 不写 "/ 500"；平台奖励还有余量 → 写总额
    assert detail == "体验版 · 套餐基础 500 · 平台奖励 1,706.49 / 2,100"
    assert "/ 500" not in detail


def test_format_credit_detail_without_plan_or_groups():
    assert credit.format_credit_detail({}) == ""


def test_load_credentials_prefers_isolated_dir(tmp_path, monkeypatch):
    import json

    isolated = tmp_path / "iso"
    isolated.mkdir()
    (isolated / credit.AUTH_FILENAME).write_text(
        json.dumps({"auth": {"accessToken": "tok-iso", "domain": "www.workbuddy.cn"}}),
        encoding="utf-8",
    )
    monkeypatch.setattr(credit, "_auth_dirs", lambda: [isolated])
    assert credit.load_credentials() == ("tok-iso", "www.workbuddy.cn")


def test_load_credentials_missing_token_falls_back_to_none(tmp_path, monkeypatch):
    import json

    isolated = tmp_path / "iso"
    isolated.mkdir()
    (isolated / credit.AUTH_FILENAME).write_text(
        json.dumps({"auth": {"domain": "www.workbuddy.cn"}}), encoding="utf-8")
    monkeypatch.setattr(credit, "_auth_dirs", lambda: [isolated])
    assert credit.load_credentials() is None
