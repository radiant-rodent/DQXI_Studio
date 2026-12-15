"""Builds the public function map (GitHub Pages) from progress/map.html.

    python tools/progress.py          # regenerates progress/map.html
    python tools/pages_map.py [OUT]   # writes build/pages/index.html (default)

Keeps the map, names and documentation of every native function. Drops everything that only
makes sense locally: the progress page links, the readable-C file of each function and the
board server note. A click pins the function's documentation in a panel.
"""
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SRC = ROOT / "progress" / "map.html"


def must_replace(text: str, old: str, new: str) -> str:
    if text.count(old) != 1:
        raise SystemExit(f"pages_map: expected one copy of {old[:60]!r} in map.html, found {text.count(old)}")
    return text.replace(old, new)


def main() -> None:
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "build" / "pages" / "index.html"
    s = SRC.read_text(encoding="utf-8")

    # data: drop the local readable-C path (field 6) and the generation time zone
    start = s.index("const DATA = ") + len("const DATA = ")
    end = s.index("</script>", start)
    data = json.loads(s[start:end].rstrip().rstrip(";"))
    data["functions"] = [f[:6] for f in data["functions"]]
    data["generated"] = data["generated"][:10]
    payload = json.dumps(data, separators=(",", ":"), ensure_ascii=False).replace("</", "<\\/")
    s = s[:start] + payload + ";\n" + s[end:]

    total = len(data["functions"])
    documented = sum(1 for f in data["functions"] if f[5])
    s = re.sub(r"<title>.*?</title>", "<title>DQXI 3DS - function map</title>", s, count=1)
    s = re.sub(r"<nav aria-label=\"Progress pages\">.*?</nav>\n", "", s, count=1, flags=re.S)
    s = re.sub(r"<h1>.*?</h1>\n<p class=\"sub\">.*?</p>",
               "<h1>Dragon Quest XI (3DS): function map</h1>\n<p class=\"sub\">"
               f"Every native function of the game's code, {total:,} in all, one cell each, grouped by "
               f"subsystem and then by address. {documented:,} have a written description. Hover a cell for "
               "its name and description, click it to keep the description open, or search names, "
               "addresses and descriptions. Names starting with <code>maybe_</code> are guesses. "
               f"Updated {data['generated']}. Part of "
               "<a href=\"https://github.com/radiant-rodent/DQXI_Disassemblr\">DQXI Disassemblr</a>.</p>",
               s, count=1, flags=re.S)
    s = s.replace("Search name, address (0x0012xxxx) or subsystem", "Search name, address (0x0012xxxx), subsystem or description")
    s = re.sub(r"<noscript>.*?</noscript>", "<noscript><p class=\"hint\">The map needs JavaScript.</p></noscript>", s, count=1, flags=re.S)
    s = re.sub(r"<p class=\"hint\">Colours:.*?</p>",
               "<p class=\"hint\">Colours: grey unnamed, amber proposed, blue named, green documented, purple "
               "matching C. Uncheck a state to hide it; search dims the cells that do not match.</p>",
               s, count=1, flags=re.S)
    s = re.sub(r"<footer>.*?</footer>", "", s, count=1, flags=re.S)
    s = must_replace(s, '  <div id="tip" role="tooltip"></div>\n</div>',
                     '  <div id="tip" role="tooltip"></div>\n</div>\n<aside id="doc" hidden aria-live="polite"></aside>')

    # documentation panel
    s = must_replace(s, "</style>", """#doc{position:fixed;right:16px;bottom:16px;z-index:60;width:min(460px,calc(100vw - 32px));
  max-height:min(60vh,520px);overflow:auto;padding:12px 14px;background:#0f1722;
  border:1px solid var(--line);border-radius:10px;box-shadow:0 10px 30px rgba(0,0,0,.5)}
#doc .d-head{display:flex;gap:8px;align-items:center;justify-content:space-between}
#doc .d-name{font-weight:700;font-size:15px;word-break:break-word;margin:4px 0 2px}
#doc .d-meta{color:var(--mut);font-size:12.5px;margin-bottom:8px}
#doc .d-text{white-space:pre-wrap;line-height:1.55}
#doc button{background:none;border:1px solid var(--line);color:var(--fg);border-radius:6px;cursor:pointer;padding:1px 8px}
</style>""")
    s = must_replace(s, """    if (f[6]){
      var open = document.createElement("div"); open.className = "t-open";
      open.textContent = "Click to open the readable C in a new tab";
      tip.appendChild(open);
    }""", """    var open = document.createElement("div"); open.className = "t-open";
    open.textContent = "Click to keep this open";
    tip.appendChild(open);""")
    s = must_replace(s, """    var file = D.functions[hit.idx][6];
    if (file){
      window.open("../decomp/readable/" + encodeURI(file), "_blank", "noopener");
    }""", """    showDoc(D.functions[hit.idx]);""")
    s = must_replace(s, """  function showTip(hit, ev){""", """  var doc = document.getElementById("doc");
  function showDoc(f){
    doc.replaceChildren();
    var head = document.createElement("div"); head.className = "d-head";
    var addr = document.createElement("span"); addr.className = "t-addr"; addr.textContent = hex8(f[0]);
    var state = document.createElement("span"); state.className = "t-state";
    state.textContent = LABELS[f[3]]; state.style.background = COLORS[f[3]];
    var close = document.createElement("button"); close.type = "button"; close.textContent = "Close";
    close.addEventListener("click", function(){ doc.hidden = true; });
    var right = document.createElement("span"); right.appendChild(state); right.appendChild(document.createTextNode(" ")); right.appendChild(close);
    head.appendChild(addr); head.appendChild(right);
    var name = document.createElement("div"); name.className = "d-name"; name.textContent = f[1];
    var meta = document.createElement("div"); meta.className = "d-meta";
    meta.textContent = fmtSize(f[2]) + " \\u00b7 subsystem: " + D.domains[f[4]].replace(/_/g, " ");
    var text = document.createElement("div"); text.className = "d-text";
    text.textContent = f[5] || "No description yet.";
    doc.appendChild(head); doc.appendChild(name); doc.appendChild(meta); doc.appendChild(text);
    doc.hidden = false;
  }
  document.addEventListener("keydown", function(ev){ if (ev.key === "Escape") doc.hidden = true; });

  function showTip(hit, ev){""")
    s = must_replace(s, """                D.domains[f[4]].toLowerCase().indexOf(low) !== -1;""",
                     """                D.domains[f[4]].toLowerCase().indexOf(low) !== -1 ||
                (low.length > 2 && f[5] && f[5].toLowerCase().indexOf(low) !== -1);""")

    for bad in ("decomp/readable", "progress.html", "tasks.html", "progress.json", "board server", "W. Europe"):
        if bad in s:
            raise SystemExit(f"pages_map: {bad!r} is still in the page")
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(s, encoding="utf-8", newline="\n")
    print(f"pages map: {total:,} functions, {documented:,} described -> {out.relative_to(ROOT) if out.is_relative_to(ROOT) else out}")


if __name__ == "__main__":
    main()
