import pathlib, sys, re, unittest
from unittest.mock import patch

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1] / "src"))
from countries import normalize_priority, country_pattern, region_filter
from core import Core


class CountryTests(unittest.TestCase):
    def setUp(self):
        self.core = Core.__new__(Core)
        self.core.country_priority = ["JP", "SG", "US"]
        self.core.source_prefixes = []

    def test_migration_and_dedup(self):
        self.assertEqual(normalize_priority(None), ["SG", "KR", "US"])
        self.assertEqual(normalize_priority(["日本", "jp", "US", None]), ["JP", "US"])

    def test_priority_before_latency(self):
        self.assertEqual(
            self.core._best_in({"JP 1": 200, "JP 2": 150, "SG 1": 10}), ("日本", "JP 2", 150)
        )

    def test_fallback_and_exclusion(self):
        self.assertEqual(
            self.core._best_in({"JP 1": 0, "SG 1": 90, "KR 1": 1}), ("新加坡", "SG 1", 90)
        )
        self.assertEqual(self.core._best_in({"SG 1": 90}, ["JP"]), ("", "", None))

    def test_flags_and_boundaries(self):
        self.assertIsNotNone(re.search(country_pattern("JP"), "🇯🇵 01"))
        self.assertIsNone(re.search(country_pattern("US"), "Russia 01"))

    def test_custom_keyword_is_literal(self):
        pattern = country_pattern("custom:Test [A]+")
        self.assertIsNotNone(re.search(pattern, "Test [A]+ 01"))
        self.assertIsNone(re.search(pattern, "Test AAA 01"))

    def test_source_label_does_not_override_country(self):
        self.core.source_prefixes = ["[JP provider] "]
        self.assertEqual(self.core._best_in({"[JP provider] SG 01": 50})[0], "新加坡")

    def test_filter_contains_only_selected_countries(self):
        pattern = region_filter(["JP", "DE"])
        self.assertIsNotNone(re.search(pattern, "德国 01"))
        self.assertIsNone(re.search(pattern, "新加坡 01"))

    def test_waits_for_preferred_country(self):
        with (
            patch.object(self.core, "provider_nodes", side_effect=[{"SG 01": 10}, {"JP 01": 100}]),
            patch("core.time.monotonic", side_effect=[0, 0.1, 3]),
            patch("core.time.sleep"),
        ):
            self.assertEqual(self.core.pick_best(budget=3)[0], "日本")
