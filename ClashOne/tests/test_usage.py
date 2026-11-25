import sys
from pathlib import Path
import unittest
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))
from usage import SessionUsage, Allowances, parse_userinfo, allowance_text, format_bytes
import core


class UsageTests(unittest.TestCase):
    def test_monotonic_totals_reconnect_reset_and_new_core(self):
        counter = SessionUsage()
        self.assertEqual(counter.sample(100, 200, 1), 300)
        self.assertEqual(counter.sample(100, 200, 1), 300)
        self.assertEqual(counter.sample(130, 210, 1), 340)
        self.assertEqual(counter.sample(5, 7, 1), 352)
        self.assertEqual(counter.sample(1000, 2000, 2), 3352)
        self.assertEqual(SessionUsage().total, 0)

    def test_bad_sample_does_not_corrupt_total(self):
        counter = SessionUsage()
        counter.sample(10, 20, 1)
        with self.assertRaises(ValueError):
            counter.sample(-1, 30, 1)
        self.assertEqual(counter.sample(20, 40, 1), 60)

    def test_allowance_missing_exhausted_and_large_values(self):
        self.assertEqual(allowance_text(parse_userinfo(None)), "未提供")
        self.assertIsNone(parse_userinfo("upload=1; total=100"))
        self.assertIsNone(parse_userinfo("upload=-1; download=0; total=100"))
        self.assertEqual(allowance_text(parse_userinfo("upload=20; download=90; total=100")), "0 B")
        self.assertEqual(
            allowance_text(parse_userinfo("upload=0; download=0; total=1099511627776; expire=0")),
            "1.00 TB",
        )
        self.assertEqual(format_bytes(1536), "1.50 KB")

    def test_headers_cached_without_reading_body_and_error_is_not_zero(self):
        response = Mock()
        response.headers = {"Subscription-Userinfo": "upload=1;download=2;total=10"}
        opener = Mock()
        opener.return_value.__enter__ = Mock(return_value=response)
        opener.return_value.__exit__ = Mock(return_value=False)
        cache = Allowances()
        with patch("usage.urllib.request.urlopen", opener):
            self.assertEqual(cache.read("https://example.com/sub"), "7 B")
            self.assertEqual(cache.read("https://example.com/sub"), "7 B")
        opener.assert_called_once()
        response.read.assert_not_called()
        with patch("usage.urllib.request.urlopen", side_effect=OSError):
            self.assertEqual(cache.read("https://example.com/other"), "更新失败")

    def test_file_url_resolution_requires_exact_path(self):
        with (
            patch.object(
                core, "verge_profiles", return_value=[("id", "A", "https://example.com/sub")]
            ),
            patch.object(core, "verge_profile_file", return_value="C:/profiles/id.yaml"),
        ):
            self.assertEqual(
                core.subscription_url({"path": "C:/profiles/id.yaml"}), "https://example.com/sub"
            )
            self.assertEqual(core.subscription_url({"path": "C:/elsewhere/id.yaml"}), "")

    def test_core_stop_captures_final_bytes(self):
        engine = core.Core(secret="test-only")
        engine.proc = Mock()
        engine.proc.poll.return_value = None
        engine._api = Mock(return_value={"uploadTotal": 10, "downloadTotal": 40})
        engine.stop()
        self.assertEqual(engine.traffic_total(), 50)

    def test_verge_profiles_ignores_nested_fields_and_local_profiles(self):
        import os
        import tempfile

        text = (
            "current: a\n"
            "items:\n"
            "- uid: a\n"
            "  type: remote\n"
            "  name: 'Provider: A'\n"
            "  url: \"https://example.com/a?x=1\"\n"
            "  option:\n"
            "    name: nested-should-not-win\n"
            "    url: https://nested.example.com\n"
            "- uid: b\n"
            "  type: local\n"
            "  name: Local\n"
            "- uid: c\n"
            "  type: remote\n"
            "  url: https://example.com/c\n"
        )
        with tempfile.TemporaryDirectory() as root:
            base = os.path.join(root, "io.github.clash-verge-rev.clash-verge-rev")
            os.makedirs(base)
            with open(os.path.join(base, "profiles.yaml"), "w", encoding="utf-8") as f:
                f.write(text)
            with patch.dict(os.environ, {"APPDATA": root}):
                self.assertEqual(
                    core.verge_profiles(),
                    [("a", "Provider: A", "https://example.com/a?x=1"),
                     ("c", "c", "https://example.com/c")],
                )
            with open(os.path.join(base, "profiles.yaml"), "w", encoding="utf-8") as f:
                f.write("items:\n- uid: z\n  type: remote\n  name: Z\n  url: [broken\n")
            with patch.dict(os.environ, {"APPDATA": root}):
                self.assertEqual(core.verge_profiles(), [("z", "Z", "[broken")])

    def test_controller_secret_and_dns_stay_local(self):
        self.assertEqual(len(core.rand_secret()), 24)
        self.assertNotEqual(core.rand_secret(), core.rand_secret())
        text = core.build_config({"type": "http", "url": "https://example.com/s"}, secret="x")
        self.assertIn("listen: 127.0.0.1:1053", text)
        self.assertNotIn("0.0.0.0:1053", text)
