"""Machine-local paths: where the ROM dump and the translation toolkit live.

A fresh clone knows neither. The first-run setup (``python -m tools.setup_project``, or the
setup wizard DQXI Studio opens when the project has no game data yet) writes them to
``local_paths.json`` in the repository root. That file is per machine and never committed.

Lookup order, first hit wins:

* ROM:        ``DQXI_ROM`` env var  ->  ``local_paths.json["rom"]``  ->  ``original/DQXI.3ds``
              ->  ``<translation toolkit>/DQXI.3ds``
* toolkit:    ``DQXI_TRANSLATE_ROOT`` env var  ->  ``local_paths.json["translate_root"]``
              ->  ``third_party/dq-xi-3ds-translation-tool``  ->  ``../3DS_Translate``

The toolkit is the public DQ XI 3DS translation tool; this project imports its ``dq11tool``
package (cartridge reader, SARC, BFFNT, BLZ) and its ``emutest`` emulator harness.
"""

from __future__ import annotations

import json
import os
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
CONFIG = REPO / "local_paths.json"
TRANSLATE_URL = "https://github.com/radiant-rodent/dq-xi-3ds-translation-tool.git"
TRANSLATE_CLONE = REPO / "third_party" / "dq-xi-3ds-translation-tool"


def load() -> dict:
    try:
        return json.loads(CONFIG.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {}


def save(**values) -> dict:
    data = load()
    for key, value in values.items():
        if value is None:
            data.pop(key, None)
        else:
            data[key] = str(value)
    CONFIG.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
    return data


def _candidates_translate() -> list[Path]:
    out = []
    env = os.environ.get("DQXI_TRANSLATE_ROOT")
    if env:
        out.append(Path(env))
    cfg = load().get("translate_root")
    if cfg:
        out.append(Path(cfg))
    out += [TRANSLATE_CLONE, REPO.parent / "3DS_Translate"]
    return out


def is_toolkit(path: Path) -> bool:
    return (path / "dq11tool" / "ctr" / "formats.py").is_file()


def translate() -> Path:
    """The translation toolkit checkout (may not exist; check with ``is_toolkit``)."""
    cands = _candidates_translate()
    for p in cands:
        if is_toolkit(p):
            return p
    return cands[0]


def add_translate_to_syspath() -> Path:
    root = str(translate())
    if root not in sys.path:
        sys.path.insert(0, root)
    return Path(root)


def rom() -> Path:
    """The retail cartridge dump (decrypted ``.3ds``); may not exist."""
    cands = []
    env = os.environ.get("DQXI_ROM")
    if env:
        cands.append(Path(env))
    cfg = load().get("rom")
    if cfg:
        cands.append(Path(cfg))
    cands += [REPO / "original" / "DQXI.3ds", translate() / "DQXI.3ds"]
    for p in cands:
        if p.is_file():
            return p
    return cands[0]


def project_db() -> Path:
    """The translation toolkit's text database (optional: dialogue speaker names, labels)."""
    return translate() / "workspace" / "project.db"


def emutest() -> Path:
    return translate() / "emutest"


if __name__ == "__main__":
    print(json.dumps({"config": str(CONFIG), "rom": str(rom()), "translate_root": str(translate()),
                      "toolkit_found": is_toolkit(translate())}, indent=2))
