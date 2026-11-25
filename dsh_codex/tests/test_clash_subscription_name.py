from pet.clash_integration import _subscription_host, _subscription_name_from_headers


def test_subscription_name_from_encoded_filename():
    headers = {
        "Content-Disposition":
            "attachment; filename*=UTF-8''%E4%B8%89%E6%AF%9B%E6%9C%BA%E5%9C%BA.yaml"
    }
    assert _subscription_name_from_headers(headers) == "三毛机场"


def test_generic_filename_falls_back_to_url_host():
    assert _subscription_name_from_headers(
        {"Content-Disposition": "attachment; filename=subscribe.yaml"}
    ) == ""
    assert _subscription_host("https://sub-1.smjcdh.top/api?token=secret") == "sub-1.smjcdh.top"
