#!/usr/bin/env python3
"""Rebuild the item name catalog the editors read (docs/EDITOR_GAPS_PLAN.md 5.4).

``game_assets/maps/item_catalog.json`` (list of {id, name, desc, icon, cat, sub, upg, buy, sell}) and
``item_names.json`` ({row: name}) feed the loot picker, chest summaries and the Items panel's categories. Both are keyed
by item **row** of ``syscmn/item`` (the "id" key is the row, which is what ``fixed_drop_param`` stores), not by the
table's own ``id`` column.

Rows the edit did not touch keep their catalog entry; changed and new rows are refreshed from the edited table: by default the Items panel's last save
(``build/table_edits/syscmn/item.bxon``), else retail. Category and subcategory of known rows are kept; new rows get a
category from their icon prefix.

    python -m tools.item_catalog [--table path/to/item.bxon]
"""
from __future__ import annotations

import argparse
import json
import shutil
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
from tools.table_edit import Table  # noqa: E402

MAPS = ROOT / "game_assets" / "maps"
EDITED = ROOT / "build" / "table_edits" / "syscmn" / "item.bxon"
RETAIL = ROOT / "game_data" / "packs" / "syscmn" / "item.bxon"


def guess_category(icon: str) -> tuple[str, str]:
    for prefix, cat in (("w_", "Weapons"), ("a_", "Armour"), ("s_", "Armour"), ("h_", "Armour"), ("i_acc", "Accessories"),
                        ("i_use", "Consumables"), ("i_mat", "Materials"), ("i_rec", "Recipes"), ("i_key", "Key Items"),
                        ("i_imp", "Key Items")):
        if icon.startswith(prefix):
            return cat, cat
    return "Other", "Other"


def flat(text: str) -> str:
    """Game text carries layout line breaks ("Strong \nantidote"); the pickers show one line."""
    return " ".join(str(text or "").split())


def build(table_path: Path) -> tuple[list[dict], dict[str, str]]:
    t = Table("syscmn/item.json", table_path.read_bytes())
    retail = Table("syscmn/item.json", RETAIL.read_bytes())
    # the shipped files are kept once as *.retail.json, so a reverted edit gets its original entry back
    for stem in ("item_catalog", "item_names"):
        keep = MAPS / f"{stem}.retail.json"
        if not keep.is_file() and (MAPS / f"{stem}.json").is_file():
            shutil.copyfile(MAPS / f"{stem}.json", keep)
    try:
        old = {e["id"]: e for e in json.loads((MAPS / "item_catalog.retail.json").read_text(encoding="utf-8"))}
    except (OSError, ValueError):
        old = {}
    f = {n: t.field(n) for n in ("name", "description", "icon", "upgrade_level", "buy_price", "sell_price")}
    try:
        names = json.loads((MAPS / "item_names.retail.json").read_text(encoding="utf-8"))   # keep rows the table has no name for
    except (OSError, ValueError):
        names = {}
    catalog = []
    for row in range(len(t)):
        name = flat(t.value(row, f["name"]))
        icon = str(t.value(row, f["icon"]) or "")
        prev = old.get(row)
        if not name and not prev:
            continue
        # the shipped catalog has names from the message files (they can differ from the table, "Mini Medals" vs
        # "Mini medal"): keep a known row as is unless the edit changed it
        if prev and row < len(retail) and all(t.value(row, x) == retail.value(row, x) for x in f.values()):
            catalog.append(prev)
            continue
        cat, sub = (prev["cat"], prev["sub"]) if prev else guess_category(icon)
        catalog.append({"id": row, "name": name, "desc": flat(t.value(row, f["description"])), "icon": icon, "cat": cat,
                        "sub": sub, "upg": int(t.value(row, f["upgrade_level"]) or 0), "buy": int(t.value(row, f["buy_price"]) or 0),
                        "sell": int(t.value(row, f["sell_price"]) or 0)})
        if name:
            names[str(row)] = name
    return catalog, names


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--table", type=Path, help="item.bxon to read (default: the Items panel's last save, else retail)")
    a = ap.parse_args()
    path = a.table or (EDITED if EDITED.is_file() else RETAIL)
    catalog, names = build(path)
    (MAPS / "item_catalog.json").write_text(json.dumps(catalog, ensure_ascii=False), encoding="utf-8")
    (MAPS / "item_names.json").write_text(json.dumps(names, ensure_ascii=False), encoding="utf-8")
    print(f"item catalog: {len(catalog)} rows, {len(names)} names from {path.relative_to(ROOT) if path.is_relative_to(ROOT) else path}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
