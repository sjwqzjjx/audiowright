# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors

import unittest
from unittest.mock import patch
from dialogue_compare import eligible, groups, units, error_counts


class DialogueTests(unittest.TestCase):
    def test_review_requires_all_languages_and_valid_ratings(self):
        from dialogue_measure import winners
        base = dict(late_cer=.03, missed=0, bad_cuts=0, peak_mb=3800, swaps=0, flow=3)
        rows = {lang + "-" + mode: dict(base, flow=3 if mode == "line" else 4)
                for lang in ("zh", "en") for mode in ("line", "short", "full")}
        self.assertEqual(winners(rows), ["short", "full"])
        rows["zh-full"]["swaps"] = None
        rows["en-short"]["flow"] = 7
        self.assertEqual(winners(rows), [])

    def test_balanced_blocks_cover_every_turn(self):
        for size in (10, 12):
            blocks = groups(size, "short")
            self.assertEqual([i for block in blocks for i in block], list(range(size)))
            self.assertTrue(all(4 <= len(block) <= 6 for block in blocks))

    def test_no_automatic_win_without_complete_blind_review(self):
        base = dict(late_cer=.03, missed=0, bad_cuts=0, peak_mb=3800, swaps=0, flow=3)
        improved = dict(base, flow=4)
        self.assertTrue(eligible(base, improved, 8192))
        for bad in [dict(improved, late_cer=.04), dict(improved, missed=1), dict(improved, swaps=1),
                    dict(improved, peak_mb=8000), dict(improved, flow=None), dict(improved, bad_cuts=1),
                    dict(improved, flow=3), dict(improved, swaps=None), dict(improved, peak_mb=None)]:
            self.assertFalse(eligible(base, bad, 8192))

    def test_manual_alignment_needs_explicit_local_permission(self):
        from dialogue_measure import align_local
        from pathlib import Path
        with self.assertRaises(PermissionError):
            align_local(Path("missing.wav"), Path("missing.json"), "en", Path("."), False)

    def test_human_miss_can_only_increase_detected_count(self):
        from dialogue_measure import reviewed
        measured = dict(missed=1, bad_cuts=0)
        self.assertEqual(reviewed(measured, dict(missed=0, swaps=0, flow=4))["missed"], 1)
        self.assertEqual(reviewed(measured, dict(missed=2, swaps=0, flow=4))["missed"], 2)
        self.assertIsNone(reviewed(measured, dict(swaps=0, flow=4))["missed"])

    def test_english_and_chinese_units(self):
        self.assertEqual(units("You're late.", "en"), ["You're", "late"])
        self.assertEqual(units("嗯……风大。", "zh"), ["嗯", "风", "大"])
        self.assertEqual(units("Wait — the café… ... “naïve”", "en"), ["Wait", "the", "café", "naïve"])
        self.assertEqual(units("Didn’t he - oh", "en"), ["Didn't", "he", "oh"])
        self.assertEqual(units("cafe\u0301", "en"), ["café"])
        self.assertEqual(units("去 café 喝 2 杯 '", "zh"), ["去", "café", "喝", "2", "杯"])
        self.assertEqual(error_counts("你好！", "你 好"), (0, 2))
        self.assertEqual(error_counts("Both cups", ""), (8, 8))

    def test_asset_locations_have_no_builtin_default(self):
        import dialogue_compare
        from pathlib import Path
        self.assertNotIn("/" + "Volumes", Path(dialogue_compare.__file__).read_text(encoding="utf-8"))
        with patch.dict("os.environ", {}, clear=True):
            for run in (dialogue_compare.environment, lambda: dialogue_compare.generate(Path("missing"))):
                with self.assertRaises(SystemExit) as failure:
                    run()
                self.assertRegex(str(failure.exception), "HF_HUB_CACHE|AW_SOULX_WEIGHTS")


if __name__ == "__main__":
    unittest.main()
