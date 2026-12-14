#!/usr/bin/env python3
"""The save extension (tools/save_ext.py) patches only what it expects and stays safe on a real 3DS."""
from __future__ import annotations

import struct
import unittest

from tools import luma_check
from tools import save_ext as S
from tools import table_extend as T


def _word(code: bytes, a: int) -> int:
    return struct.unpack_from("<I", code, a - S.BASE)[0]


class SaveExtTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.retail = luma_check.RETAIL_CODE.read_bytes()

    def _bases(self):
        out = [("retail", self.retail)]
        from tools import game_version as gv
        p = gv.code_path("en")
        if p.is_file():
            out.append(("en", p.read_bytes()))
        return out

    def test_installs_and_passes_real_3ds_checks(self):
        for name, code in self._bases():
            with self.subTest(name):
                code = T.install_kill_guard(code)[0]
                out, _log = S.install(code)
                self.assertTrue(S.installed(out))
                self.assertEqual(S.check(out), [])
                # idempotent
                self.assertEqual(S.install(out)[0], out)

    def test_every_site_now_forms_the_new_offset(self):
        out = S.install(self.retail)[0]
        for hi_a, lo_a, arr, base in S.SITES:
            hi = S._dec_imm(_word(out, hi_a) & 0xFFF)
            lo = S._dec_imm(_word(out, lo_a) & 0xFFF)
            want = S.NEW[arr] + (S.PARTY_IN_OBJ if base == "obj" else 0)
            self.assertEqual(hi + lo, want, f"{hi_a:#x}")

    def test_changes_nothing_else(self):
        out = S.install(self.retail)[0]
        allowed = {a for h, l, _a, _b in S.SITES for a in (h, l)}
        allowed |= {S.COPY_EPILOGUE} | {a for a, _t, _arr in S.RESET_SITES}
        stub_ranges = [(S.CAVE, S.CAVE_END), (S.CAVE_B, S.CAVE_B + 12), (S.CAVE_C, S.CAVE_C_END)]
        for o in range(0, len(out), 4):
            if out[o:o + 4] != self.retail[o:o + 4]:
                a = S.BASE + o
                self.assertTrue(a in allowed or any(x <= a < y for x, y in stub_ranges), f"unexpected change at {a:#x}")

    def test_layout_fits_the_free_save_area(self):
        self.assertLessEqual(S.EXT_START, S.NEW["obtained"])
        self.assertLessEqual(S.NEW["forged"] + S.CAPACITY // 8, S.EXT_START + S.EXT_SIZE)
        self.assertLessEqual(S.NEW["obtained"] + S.CAPACITY // 8, S.NEW["forged"])
        self.assertLessEqual(S.NEW["forged"] + S.CAPACITY // 8, S.NEW["treasure"])
        self.assertLessEqual(S.NEW["treasure"] + S.TREASURE_CAPACITY // 8, S.EXT_START + S.EXT_SIZE)

    def test_item_count_patch_caps_the_mask_loops(self):
        code = T.patch_count(self.retail, "item", 3000)[0]
        for addr in T.CAPPED_SITES:
            self.assertEqual(T.site_count(code, addr, "lit"), T.ITEM_SAVE_LIMIT)
        self.assertEqual(T.site_count(code, 0x14F78C, "lit"), 3000)

    def test_chest_count_patch_raises_every_bound(self):
        self.assertEqual([T.site_count(self.retail, a, k) for a, k, _ in T.CHEST_COUNT_SITES], [774] * 4)
        code = T.patch_count(self.retail, "chest", 1984)[0]
        self.assertEqual([T.site_count(code, a, k) for a, k, _ in T.CHEST_COUNT_SITES], [1984] * 4)

    def test_chest_bits_move_with_the_extension(self):
        out = S.install(self.retail)[0]
        for hi_a, lo_a, arr, _base in S.SITES:
            if arr == "treasure":
                hi = S._dec_imm(_word(out, hi_a) & 0xFFF)
                lo = S._dec_imm(_word(out, lo_a) & 0xFFF)
                self.assertEqual(hi + lo, S.NEW["treasure"], f"{hi_a:#x}")
        self.assertEqual(sum(1 for *_x, arr, _b in S.SITES if arr == "treasure"), 2)


if __name__ == "__main__":
    unittest.main()
