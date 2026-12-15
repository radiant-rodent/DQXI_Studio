# Reading and changing native code

## The four trees

| Tree | Status | Use it for |
|---|---|---|
| `asm/` | complete, bit-matching | the canonical instruction stream and the safe fallback |
| `decomp/readable/` | **the human-facing source**: 18,737 `.c` files with names, summaries and evidence | reading the engine, finding a function to change |
| `decomp/ghidra/` | raw Ghidra export (one `.c` per entry point) + the function catalogue | tracing decompiler output, regenerating the readable tree |
| `decomp/functions/` | legacy register-level pseudo-C | comparison only; not the readable source |

The assembly tree reassembles to the retail `code.bin` with 0 differences:

```powershell
python -m tools.build
```

```
  [PASS] Reconstructed code.bin bit-matches original uncompressed code.bin (0 differences)!
```

That check is the gate for every native-code change in this project. Do not weaken it.

## The readable tree

`decomp/readable/functions/` (18,151 files) and `decomp/readable/recovered/` (586) are generated
from the raw Ghidra export plus the merged naming proposals. Every file starts with a doc comment:

```c
/*
 * Battle_Update - Main per-frame battle update: clears finished command objects, runs the
 * queued action processing, executes the AI pass …, and advances the phase/action counters.
 * Recovered: N_039, confidence 0.55, address 0x0016E3E0 (arm, 636 bytes).
 * Signature: void Battle_Update(BattleManager* self)
 * Evidence: …
 */
```

- **`maybe_` prefix = confidence below 0.50.** Read the evidence, not the name, until the body
  agrees.
- 18,787 entry points, **15,807 named (84%)**, 18,327 with a description (December 2026). Every
  function with its name and description is on the [function map](https://radiant-rodent.github.io/DQXI_Disassemblr/).
- `symbols.json` is the address → name/signature/summary/confidence catalogue (18,804 entries);
  `symbols_recovered.json` is the function subset with mode and size.
- `decomp/ghidra/functions_index.json` and `functions_merged.jsonl` are what DQXI Studio's Code
  section and most tooling read.

The readable tree is regenerated with:

```powershell
python -m tools.merge_names           # validate proposals -> symbols -> decomp/readable
python -m tools.merge_names --check   # validate only
python -m tools.readable_c            # rewrite decomp/readable from the existing catalogue
```

`readable_c.py` also prints the noise counts (`--stats`) that the merge reports: placeholder
types, unresolved callees and pointer-arithmetic fields should go *down*, not up, after a naming
batch.

## Finding your way around

1. **Know the area.** [Project tour §3](PROJECT_TOUR.md#3-which-subsystem-is-which) maps name
   prefixes (`Ui_`, `Battle_`, `Field_`, `Script_`, `Fs_`, …) and address ranges to subsystems.
2. **Search the catalogue.** `symbols.json` is plain JSON (address → name, signature, summary,
   confidence); DQXI Studio's **Search** section queries it together with assets and text.
3. **Open the file** under `decomp/readable/functions/` or `recovered/`. The header names the
   callees; follow those links rather than jumping into disassembly first.
4. **Check the bytes** when the C looks wrong. `python -m tools.disasm --help` prints the
   instruction listing; `asm/` has the commented, address-labelled source of the same range.
5. **Structs are hypotheses.** `include/recovered_types.h` declares 992 opaque types with no field
   layouts yet. `include/dqxi.h` adds presentation typedefs. A field offset is only real when call
   sites agree on it.

### In DQXI Studio (Code and Scripts sections)

The C, assembly and Squirrel views share one code view (`viewer_rs/src/ui/code_view.rs`):

| Action | Keys |
| --- | --- |
| Navigate like IntelliJ. On a **use**: go to its declaration: local variable or parameter (Squirrel `local`, function and `foreach` parameters; C locals and parameters), else the definition of the function, `func_XXXXXXXX`, branch target, global (`globals.h`), struct (`structs.h`), Squirrel function or native. On a **declaration** (a `local`, a parameter, `function Name(`, a C function's own signature, an `extern`): list its usages, jumping straight there when there is only one. The list is a popup: ↑/↓, Enter, Esc or click | Ctrl+Click, F12, right-click menu |
| Documentation for the word under the mouse: signature, readable-file header, address; ARM mnemonics and registers; Squirrel opcodes and keywords; for a local variable its declaration and number of uses | hover |
| Back / forward through jumps, including jumps inside the same file | Alt+Left / Alt+Right, mouse side buttons, the arrow buttons |
| Find in the open text (match case, whole word) | Ctrl+F, then F3 / Shift+F3 or Enter / Shift+Enter |
| Go to line (`line` or `line:col`) | Ctrl+G |
| Toggle line comment, duplicate line (editable views) | Ctrl+/, Ctrl+D |
| Autocomplete while typing (Squirrel: this script's functions, engine natives, built-ins, keywords, functions of other packs, words in the file; listing: opcodes). Matches prefixes and initials (`gsf` finds GetScenarioFlag) | opens as you type, Ctrl+Space; ↑/↓, Enter/Tab, Esc |
| Parameter hint inside a call: the current parameter is underlined with its type (`Int32`, `Float32`, `String`, `Bool` …), value range and how many calls it was seen in. Squirrel has no types, so these are inferred from every call site in the 769 decompiled scripts (`viewer_rs/src/data/script_types.rs`); `any` means the game only ever passes expressions or variables there | automatic |
| Find Usages: every function in the decompiled C that calls or references a function or global (index of `decomp/readable/functions/`, built in the background at start-up); click a row to open it at that line. The **Usages (N)** button shows it for the selected function. In Scripts it opens the Callers tab | Alt+F7, right-click menu |

The view also highlights the current line, other uses of the word under the caret and the
matching bracket, and auto-indents new lines in the editable views. Compile errors show as red
dots in the Scripts gutter. A Squirrel native jumps to its C binding in the Code section.

## Raw Ghidra export

The decompiler ran on a raw ARMv6 import:

- binary: `original/exefs/code.decompressed.bin`
- base: `0x00100000`
- language: `ARM:LE:32:v6`, `BinaryLoader`
- function seeds: `decomp/function_seed.tsv` (18,787 entry points with ARM/Thumb mode)
- project: `decomp/ghidra_project/DQXI`

`tools/ghidra_scripts/ExportDQXI.java` creates missing functions, sets Thumb mode where needed,
decompiles, and writes one `.c` per function. `tools/ghidra_scripts/DiagnoseMissing.java` recovers
entry points that overlap an existing body. Coverage details (18,748 decompiled, 38 covered by a
containing function, 1 unresolved at `0x003D7BC8`) are in `decomp/ghidra/COVERAGE.md`, regenerated
by `python -m tools.organize_ghidra`.

`python -m tools.check_ghidra_c --sample 100` compiles a random sample against the presentation
header. Failures are expected and useful: they expose decompiler artifacts (undeclared `DAT_`
globals, mismatched signatures, vector helpers). This is a reading tree, not a buildable target
yet; functions move from reading to buildable one at a time (below).

## Patched game versions

On the English version (`python -m tools.game_version use en`, see
[GAME_VERSIONS.md](../GAME_VERSIONS.md)) `asm/` holds the patched instructions, and `tools.build`
must reproduce `versions/en/code/code.decompressed.bin`. The decompiled C stays retail.
`versions/en/code_changes.json` lists every function and code cave the patch touches.
`python -m tools.code_edit` edits any of them into `mod/code/code.bin`.

## Changing a function

Two paths, both under the bit-matching gate:

1. **Verified C replacement (recommended).** Write the function in clean C under
   `src/replacements/`, compile it with the ARMv6K toolchain and assert the bytes are identical to
   retail, then let `tools.build` splice the fragment into the assembly. Four functions are
   verified this way today (`InitBss`, `GetTalkPartyNoIndex`, `GetTalkPartyPageSize`,
   `GetTalkPartyYesIndex`). Step-by-step: [SOURCE_REPLACEMENT.md](SOURCE_REPLACEMENT.md).
2. **Assembly edit.** Change `asm/` directly and run `python -m tools.build`. This is the
   byte-exact path the emulator/IPS proofs use. For anything exported, keep the code
   ARMv6K/VFPv2-only: `python -m tools.check_armv6k` scans the changed words and the exporter
   refuses a patch that would crash on real hardware.

`src/` also holds 19 hand-oriented subsystem models (memory, save, UI, battle, field, audio,
graphics, kernel, input). They are readable explanations, not yet the canonical build source; see
`src/README.md`.
