The decompiler core of Ghidra 12.2 (https://github.com/NationalSecurityAgency/ghidra), Apache License 2.0
(`LICENSE`, `NOTICE`), and the part of zlib 1.3.1 it comes with (zlib licence, at the top of `zlib/zlib.h`).

- `cpp/`: `Ghidra/Features/Decompiler/src/decompile/cpp`, only the files the core needs, unchanged
- `zlib/`: `Ghidra/Features/Decompiler/src/decompile/zlib`, unchanged
- `spec/`: from `Ghidra/Processors/ARM/data/languages`; `ARM.ldefs` is shortened to the one language used here

`../src/bridge.cc` is DQXI Studio's own code around it.
