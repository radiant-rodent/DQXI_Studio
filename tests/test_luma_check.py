#!/usr/bin/env python3
"""Code patches must survive Luma3DS's LayeredFS code patching on a real 3DS (tools/luma_check.py).

Azahar does not write Luma's payload, so only this test catches a code cave in Luma's areas.
"""
from __future__ import annotations

import unittest

from tools import luma_check as L
from tools import table_extend as T


class LumaCheckTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.orig = L.RETAIL_CODE.read_bytes()
        cls.ex = L.EXHEADER.read_bytes()

    def test_model_matches_this_game(self):
        (start, end, _), (pstart, _pe, _) = L.regions(self.ex)
        self.assertEqual((start, end, pstart), (0x72403C, 0x72423C, 0x79AA18))
        sites = L.hook_sites(self.orig, self.ex)
        self.assertEqual(sites["fsOpenFileDirectly"] + L.BASE, 0x111AA0)
        self.assertEqual(sites["fsTryOpenFile"] + L.BASE, 0x504DB4)
        self.assertEqual(L.check(self.orig), [])

    def test_new_id_patches_are_safe(self):
        c = self.orig
        for space, n in (("map", 1455), ("item", 2876), ("monster", 1044)):
            c = T.patch_count(c, space, n)[0]
        c = T.install_kill_guard(c)[0]
        self.assertEqual(L.check(c), [])
        start, end, _ = L.regions(self.ex)[0]
        self.assertFalse(start <= T.KILL_GUARD < end)

    def test_collision_is_reported(self):
        c = bytearray(self.orig)
        c[0x724040 - L.BASE] = 1
        self.assertTrue(any("payload" in p for p in L.check(bytes(c))))
        c = bytearray(self.orig)
        c[0x111AA0 - L.BASE] ^= 1
        self.assertTrue(L.check(bytes(c)))

    def test_english_base_is_safe(self):
        from tools import game_version as gv
        p = gv.code_path("en")
        if not p.is_file():
            self.skipTest("English version not imported")
        self.assertEqual(L.check(p.read_bytes()), [])


if __name__ == "__main__":
    unittest.main()
