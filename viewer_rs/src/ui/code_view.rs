//! IDE-style code view shared by the Code and Scripts panels.
//!
//! * whole-text syntax colouring (ui/syntax.rs) refined by a symbol table, cached per text
//! * Ctrl+click / F12 go to definition, hover documentation, Ctrl-hover link underline
//! * find bar (Ctrl+F, F3 / Shift+F3, case and whole-word), go to line (Ctrl+G)
//! * fixed line-number gutter with error markers, current-line, bracket-match and
//!   occurrence highlighting, back/forward (Alt+Left/Right, mouse side buttons)
//! * editable mode: auto-indent, Ctrl+/ toggle comment, Ctrl+D duplicate line
//! * files over [`LARGE`] bytes use a virtualised read-only view with the same hover,
//!   go-to-definition, find and gutter

use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui;
use egui::text::{CCursor, CCursorRange, LayoutJob};
use egui::{Color32, Galley, Id, Rect, Shape, TextBuffer};

use crate::theme;
use crate::ui::navigate;
use crate::ui::syntax::{self, Tok, Token};
use crate::ui::Lang;

/// Read-only texts above this size use the virtualised view.
pub const LARGE: usize = 400_000;
const FONT_SIZE: f32 = 12.5;

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// 1-based line in the open document
    Line(usize),
    /// a function (or address inside one) of the executable
    Function(u32),
    /// a function's readable source at a 1-based line (a usage)
    FunctionLine(u32, usize),
    /// the first place in a function's readable source where the named one is called
    FunctionCall(u32, String),
    /// a byte range in the open document (local variable declaration or use)
    Range(usize, usize),
    Script { area: String, line: usize },
    File { path: PathBuf, line: usize },
}

#[derive(Clone, Default, Debug)]
pub struct Hover {
    /// what the word is: "function", "native", "global", "struct", "opcode" ...
    pub kind: String,
    /// signature / declaration, shown monospace
    pub title: String,
    pub doc: String,
    /// where it lives: address, file, line
    pub location: String,
    pub target: Option<Target>,
    /// further definitions (overloads in other script packs ...)
    pub others: Vec<(String, Target)>,
    /// per-parameter notes for the parameter hint (`type: Int32 · values 0–53 · ...`)
    pub params: Vec<String>,
}

/// What the view knows about names. Implemented per panel over the loaded indexes.
pub trait Symbols {
    /// Re-colour a token the tokenizer guessed (e.g. a known native, global or struct).
    fn refine(&self, _word: &str, kind: Tok) -> Tok {
        kind
    }
    /// Hover text and definition of a token.
    fn lookup(&self, _word: &str, _kind: Tok, _text: &str) -> Option<Hover> {
        None
    }
    /// Bump when the table changes so cached colouring is rebuilt.
    fn generation(&self) -> u64 {
        0
    }
    /// Every place outside this document's locals that uses a function / global named `word`.
    /// None when the symbol is not one the table tracks (or its index is still building).
    fn usages(&self, _word: &str, _kind: Tok, _text: &str) -> Option<Vec<UsageItem>> {
        None
    }
    /// Completion candidates whose label matches `prefix` (see [`match_score`]).
    fn completions(&self, _prefix: &str, _text: &str) -> Vec<Completion> {
        Vec::new()
    }
}

/// One row of the usage chooser.
#[derive(Clone, Debug)]
pub struct UsageItem {
    /// where: `Caller:65`, `line 12`
    pub label: String,
    /// the source line
    pub snippet: String,
    pub target: Target,
}

/// One autocomplete entry.
#[derive(Clone, Debug, Default)]
pub struct Completion {
    pub label: String,
    /// short text on the right: `(func, ...)`, `native`, `3 packs` ...
    pub detail: String,
    /// shown under the list for the selected entry
    pub doc: String,
    pub kind: Option<Tok>,
    /// callable: accepting inserts `()`; true when it takes arguments (caret goes inside)
    pub call: Option<bool>,
    /// lower sorts first among equally good matches
    pub group: u8,
}

/// How well `prefix` matches `label`: 0 case-exact prefix, 1 prefix, 2 camel-hump initials
/// (`gsf` -> GetScenarioFlag), 3 substring; None when it does not match.
pub fn match_score(prefix: &str, label: &str) -> Option<u8> {
    if prefix.is_empty() {
        return Some(4);
    }
    if label.starts_with(prefix) {
        return Some(0);
    }
    let (p, l) = (prefix.to_ascii_lowercase(), label.to_ascii_lowercase());
    if l.starts_with(&p) {
        return Some(1);
    }
    let mut humps = String::new();
    let mut prev: Option<char> = None;
    for c in label.chars() {
        let start = match prev {
            None => true,
            Some(p) => (c.is_ascii_uppercase() && !p.is_ascii_uppercase()) || (p == '_' && c != '_'),
        };
        if start && c != '_' {
            humps.push(c.to_ascii_lowercase());
        }
        prev = Some(c);
    }
    if humps.starts_with(&p) || (p.len() >= 2 && humps.contains(&p)) {
        return Some(2);
    }
    if p.len() >= 2 && l.contains(&p) {
        return Some(3);
    }
    None
}

/// Sort, de-duplicate and cap candidates for `prefix`.
pub fn rank_completions(prefix: &str, mut items: Vec<Completion>, limit: usize) -> Vec<Completion> {
    let mut scored: Vec<(u8, Completion)> = items
        .drain(..)
        .filter(|c| c.label != prefix)
        .filter_map(|c| match_score(prefix, &c.label).map(|s| (s, c)))
        .collect();
    scored.sort_by(|a, b| {
        (a.0, a.1.group, a.1.label.len(), &a.1.label).cmp(&(b.0, b.1.group, b.1.label.len(), &b.1.label))
    });
    let mut seen = std::collections::HashSet::new();
    scored
        .into_iter()
        .map(|(_, c)| c)
        .filter(|c| seen.insert(c.label.clone()))
        .take(limit)
        .collect()
}

/// The "choose a usage" popup (IntelliJ's Ctrl+Click on a declaration).
#[derive(Clone)]
struct Chooser {
    title: String,
    items: Vec<UsageItem>,
    selected: usize,
    pos: egui::Pos2,
}

/// What Ctrl+Click / F12 does on a token.
enum NavAction {
    Jump(Target),
    Choose(String, Vec<UsageItem>),
    Message(String),
}

fn pick_usage(word: &str, mut items: Vec<UsageItem>) -> NavAction {
    match items.len() {
        0 => NavAction::Message(format!("No usages of {word}")),
        1 => NavAction::Jump(items.remove(0).target),
        n => NavAction::Choose(format!("Usages of {word} ({n})"), items),
    }
}

#[derive(Clone)]
struct CompletionState {
    /// byte where the word being completed starts
    start: usize,
    items: Vec<Completion>,
    selected: usize,
}

pub struct NoSymbols;
impl Symbols for NoSymbols {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nav {
    Back,
    Forward,
}

#[derive(Default)]
pub struct CodeViewOutput {
    pub goto: Option<Target>,
    pub nav: Option<Nav>,
    pub changed: bool,
    /// 1-based (line, column) of the caret while the view has focus
    pub caret: Option<(usize, usize)>,
    pub selection: Option<String>,
    /// Find Usages was asked for this word (Alt+F7 or the context menu)
    pub find_usages: Option<String>,
}

/// A gutter marker: 1-based line, colour, tooltip.
#[derive(Clone)]
pub struct Marker {
    pub line: usize,
    pub color: Color32,
    pub text: String,
}

// ---------------------------------------------------------------------------
// persistent state (egui memory)
// ---------------------------------------------------------------------------

#[derive(Clone, Default)]
struct ViewState {
    find_open: bool,
    find: String,
    case: bool,
    whole: bool,
    focus_find: bool,
    matches: Arc<Vec<(usize, usize)>>,
    matches_key: u64,
    current: Option<usize>,
    goto_open: bool,
    goto_text: String,
    focus_goto: bool,
    hover: Option<(usize, usize, u64, Option<Hover>)>,
    /// byte range to select and scroll to on the next frame
    reveal: Option<(usize, usize)>,
    /// large view: scroll so this 0-based line is visible
    scroll_line: Option<usize>,
    /// last caret (byte) seen, for the large view and F12
    caret: Option<usize>,
    /// open autocomplete popup
    completion: Option<CompletionState>,
    /// entry clicked in the popup, inserted next frame
    accept: Option<usize>,
    /// byte range of the token that was right-clicked (the context menu acts on it)
    menu_token: Option<(usize, usize)>,
    /// open "choose a usage" popup
    chooser: Option<Chooser>,
    /// Back / Forward inside this document (local variable jumps), with the text they belong to
    local_back: Vec<usize>,
    local_fwd: Vec<usize>,
    local_key: u64,
    /// (document key, token start, local occurrences) for the caret's token
    occ_cache: Option<(u64, usize, Option<Arc<Vec<(usize, usize)>>>)>,
    /// vertical scroll offset requested by clicking/dragging the minimap
    minimap_scroll_y: Option<f32>,
}

fn load(ctx: &egui::Context, id: Id) -> ViewState {
    ctx.data(|d| d.get_temp::<ViewState>(id)).unwrap_or_default()
}

fn store(ctx: &egui::Context, id: Id, state: ViewState) {
    ctx.data_mut(|d| d.insert_temp(id, state));
}

/// Put the caret at the start of a 1-based line and scroll there (next frame).
pub fn reveal_line(ctx: &egui::Context, id: Id, text: &str, line: usize) {
    let start = line_start_of(text, line.max(1));
    let end = text[start..].find('\n').map(|n| start + n).unwrap_or(text.len());
    let mut state = load(ctx, id);
    state.reveal = Some((start, start));
    state.scroll_line = Some(line.saturating_sub(1));
    let _ = end;
    store(ctx, id, state);
    ctx.request_repaint();
}

/// Open the find bar with `query` and jump to its first match.
pub fn find(ctx: &egui::Context, id: Id, query: &str) {
    let mut state = load(ctx, id);
    state.find_open = true;
    state.find = query.to_string();
    state.matches_key = 0;
    state.current = None;
    store(ctx, id, state);
    ctx.data_mut(|d| d.insert_temp(id.with("find_jump"), true));
}

fn line_start_of(text: &str, line: usize) -> usize {
    if line <= 1 {
        return 0;
    }
    let mut seen = 1;
    for (i, b) in text.bytes().enumerate() {
        if b == b'\n' {
            seen += 1;
            if seen == line {
                return i + 1;
            }
        }
    }
    text.len()
}

// ---------------------------------------------------------------------------
// cached layout
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Laid {
    key: u64,
    galley: Option<Arc<Galley>>,
    tokens: Arc<Vec<Token>>,
    lines: Arc<Vec<usize>>,
    ascii: bool,
}

fn text_hash(text: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.len().hash(&mut h);
    if text.len() <= 256 * 1024 {
        text.hash(&mut h);
    } else {
        // big read-only texts: sample instead of hashing megabytes every frame
        let b = text.as_bytes();
        b[..4096].hash(&mut h);
        b[b.len() - 4096..].hash(&mut h);
        let mut i = 4096;
        while i < b.len() {
            b[i].hash(&mut h);
            i += 997;
        }
    }
    h.finish()
}

fn layout_key(text: &str, lang: Lang, generation: u64) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text_hash(text).hash(&mut h);
    (lang as u8).hash(&mut h);
    generation.hash(&mut h);
    h.finish()
}

fn mono() -> egui::FontId {
    egui::FontId::monospace(FONT_SIZE)
}

fn format_for(kind: Option<Tok>) -> egui::TextFormat {
    egui::TextFormat {
        font_id: mono(),
        color: kind.map(syntax::color).unwrap_or(theme::MONO),
        italics: kind == Some(Tok::Comment),
        ..Default::default()
    }
}

fn tokens_for(text: &str, lang: Lang, symbols: &dyn Symbols) -> Vec<Token> {
    let mut tokens = syntax::tokenize(text, lang);
    for t in &mut tokens {
        if matches!(t.kind, Tok::Ident | Tok::Function | Tok::Global | Tok::Constant | Tok::String | Tok::Field) {
            t.kind = symbols.refine(&text[t.start..t.end], t.kind);
        }
    }
    tokens
}

fn line_starts(text: &str) -> Vec<usize> {
    let mut v = vec![0];
    v.extend(text.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(i, _)| i + 1));
    v
}

/// Colour `text[from..to]` (one or more whole lines) using `tokens`.
fn build_job(text: &str, tokens: &[Token], from: usize, to: usize) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    let mut at = from;
    let first = tokens.partition_point(|t| t.end <= from);
    let push = |job: &mut LayoutJob, piece: &str, kind: Option<Tok>| {
        if piece.is_empty() {
            return;
        }
        let fmt = format_for(kind);
        if let Some(last) = job.sections.last_mut() {
            // whitespace joins the previous section; equal formats merge
            if last.format == fmt || piece.bytes().all(|b| b == b' ' || b == b'\t' || b == b'\n' || b == b'\r') {
                job.text.push_str(piece);
                last.byte_range.end += piece.len();
                return;
            }
        }
        job.append(piece, 0.0, fmt);
    };
    for t in &tokens[first..] {
        if t.start >= to {
            break;
        }
        let s = t.start.max(from);
        let e = t.end.min(to);
        if s > at {
            push(&mut job, &text[at..s], None);
        }
        push(&mut job, &text[s..e], Some(t.kind));
        at = e;
    }
    if at < to {
        push(&mut job, &text[at..to], None);
    }
    if job.sections.is_empty() {
        job.append("", 0.0, format_for(None));
    }
    job
}

fn laid(ctx: &egui::Context, id: Id, text: &str, lang: Lang, symbols: &dyn Symbols, with_galley: bool) -> Laid {
    let key = layout_key(text, lang, symbols.generation());
    let cache_id = id.with("laid");
    if let Some(l) = ctx.data(|d| d.get_temp::<Laid>(cache_id))
        && l.key == key && (!with_galley || l.galley.is_some()) {
            return l;
        }
    let tokens = tokens_for(text, lang, symbols);
    let galley = with_galley.then(|| {
        let job = build_job(text, &tokens, 0, text.len());
        ctx.fonts_mut(|f| f.layout_job(job))
    });
    let l = Laid {
        key,
        galley,
        tokens: Arc::new(tokens),
        lines: Arc::new(line_starts(text)),
        ascii: text.is_ascii(),
    };
    ctx.data_mut(|d| d.insert_temp(cache_id, l.clone()));
    l
}

fn line_of(lines: &[usize], byte: usize) -> usize {
    lines.partition_point(|s| *s <= byte).saturating_sub(1)
}

fn char_to_byte(text: &str, ascii: bool, ci: usize) -> usize {
    if ascii {
        ci.min(text.len())
    } else {
        text.char_indices().nth(ci).map(|(b, _)| b).unwrap_or(text.len())
    }
}

fn byte_to_char(text: &str, ascii: bool, b: usize) -> usize {
    if ascii { b } else { text[..b.min(text.len())].chars().count() }
}

fn col_of(text: &str, ascii: bool, line_start: usize, byte: usize) -> usize {
    if ascii { byte - line_start } else { text[line_start..byte].chars().count() }
}

fn byte_at_col(text: &str, line_start: usize, line_end: usize, col: usize) -> usize {
    text[line_start..line_end]
        .char_indices()
        .nth(col)
        .map(|(b, _)| line_start + b)
        .unwrap_or(line_end)
}

// ---------------------------------------------------------------------------
// find
// ---------------------------------------------------------------------------

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

pub fn find_matches(text: &str, query: &str, case: bool, whole: bool) -> Vec<(usize, usize)> {
    if query.is_empty() {
        return Vec::new();
    }
    let (hay, needle) = if case {
        (std::borrow::Cow::Borrowed(text), std::borrow::Cow::Borrowed(query))
    } else {
        (
            std::borrow::Cow::Owned(text.to_ascii_lowercase()),
            std::borrow::Cow::Owned(query.to_ascii_lowercase()),
        )
    };
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = hay[from..].find(needle.as_ref()) {
        let s = from + at;
        let e = s + needle.len();
        let ok = !whole
            || ((s == 0 || !is_word_byte(bytes[s - 1])) && (e >= bytes.len() || !is_word_byte(bytes[e])));
        if ok {
            out.push((s, e));
            if out.len() >= 20_000 {
                break;
            }
        }
        from = if e > s { e } else { s + 1 };
        while from < text.len() && !text.is_char_boundary(from) {
            from += 1;
        }
    }
    out
}

fn update_matches(state: &mut ViewState, text: &str) {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text_hash(text).hash(&mut h);
    state.find.hash(&mut h);
    state.case.hash(&mut h);
    state.whole.hash(&mut h);
    let key = h.finish() | 1;
    if state.matches_key != key {
        state.matches = Arc::new(if state.find_open {
            find_matches(text, &state.find, state.case, state.whole)
        } else {
            Vec::new()
        });
        state.matches_key = key;
        if state.current.is_some_and(|c| c >= state.matches.len()) {
            state.current = None;
        }
    }
}

fn step_match(state: &mut ViewState, forward: bool) {
    let n = state.matches.len();
    if n == 0 {
        return;
    }
    let caret = state.caret.unwrap_or(0);
    let next = match state.current {
        Some(c) => {
            if forward { (c + 1) % n } else { (c + n - 1) % n }
        }
        None => {
            if forward {
                state.matches.iter().position(|m| m.0 >= caret).unwrap_or(0)
            } else {
                state.matches.iter().rposition(|m| m.0 < caret).unwrap_or(n - 1)
            }
        }
    };
    state.current = Some(next);
    state.reveal = Some(state.matches[next]);
}

/// Find / go-to-line bars above the text. Returns true when a jump was requested.
fn bars(ui: &mut egui::Ui, id: Id, state: &mut ViewState, text: &str, lines: &[usize]) {
    if state.find_open {
        update_matches(state, text);
        ui.horizontal(|ui| {
            ui.label(theme::faint_label("Find"));
            let field = ui.add(
                egui::TextEdit::singleline(&mut state.find)
                    .id(id.with("find_field"))
                    .hint_text("text\u{2026}")
                    .desired_width(220.0),
            );
            if state.focus_find {
                field.request_focus();
                state.focus_find = false;
            }
            if field.changed() {
                state.current = None;
                update_matches(state, text);
                // jump to the first match at or after the caret as you type
                step_match(state, true);
            }
            if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                let back = ui.input(|i| i.modifiers.shift);
                step_match(state, !back);
                field.request_focus();
            }
            if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::ArrowUp, true, "Previous match (Shift+F3)").clicked() {
                step_match(state, false);
            }
            if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::ArrowDown, true, "Next match (F3 / Enter)").clicked() {
                step_match(state, true);
            }
            let before = (state.case, state.whole);
            ui.toggle_value(&mut state.case, "Aa").on_hover_text("Match case");
            ui.toggle_value(&mut state.whole, "W").on_hover_text("Whole words");
            if before != (state.case, state.whole) {
                state.current = None;
                update_matches(state, text);
            }
            let n = state.matches.len();
            let label = if state.find.is_empty() {
                String::new()
            } else if n == 0 {
                "no matches".to_string()
            } else {
                match state.current {
                    Some(c) => format!("{} of {}{}", c + 1, n, if n >= 20_000 { "+" } else { "" }),
                    None => format!("{n} matches"),
                }
            };
            ui.label(
                egui::RichText::new(label)
                    .size(11.0)
                    .color(if n == 0 && !state.find.is_empty() { theme::ERR } else { theme::TEXT_DIM }),
            );
            if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::Close, true, "Close (Esc)").clicked() {
                state.find_open = false;
                update_matches(state, text);
            }
        });
    }
    if state.goto_open {
        ui.horizontal(|ui| {
            ui.label(theme::faint_label(format!("Go to line (1\u{2013}{})", lines.len())));
            let field = ui.add(
                egui::TextEdit::singleline(&mut state.goto_text)
                    .id(id.with("goto_field"))
                    .hint_text("line[:column]")
                    .desired_width(100.0),
            );
            if state.focus_goto {
                field.request_focus();
                state.focus_goto = false;
            }
            let go = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if go || crate::ui::widgets::btn_small(ui, "Go").clicked() {
                let mut parts = state.goto_text.trim().split(':');
                let line = parts.next().and_then(|v| v.trim().parse::<usize>().ok());
                let col = parts.next().and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(1);
                if let Some(line) = line {
                    let l = line.clamp(1, lines.len()) - 1;
                    let start = lines[l];
                    let end = lines.get(l + 1).map(|e| e - 1).unwrap_or(text.len());
                    let at = byte_at_col(text, start, end, col.saturating_sub(1));
                    state.reveal = Some((at, at));
                    state.scroll_line = Some(l);
                }
                state.goto_open = false;
            }
            if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::Close, true, "Close").clicked() {
                state.goto_open = false;
            }
        });
    }
}

// ---------------------------------------------------------------------------
// the view
// ---------------------------------------------------------------------------

pub struct CodeView<'a> {
    id: Id,
    lang: Lang,
    symbols: &'a dyn Symbols,
    markers: &'a [Marker],
}

impl<'a> CodeView<'a> {
    pub fn new(id: Id, lang: Lang, symbols: &'a dyn Symbols) -> Self {
        Self { id, lang, symbols, markers: &[] }
    }

    pub fn markers(mut self, markers: &'a [Marker]) -> Self {
        self.markers = markers;
        self
    }

    /// Show read-only text.
    pub fn show_read_only(self, ui: &mut egui::Ui, text: &str) -> CodeViewOutput {
        if text.len() > LARGE {
            return self.show_large(ui, text);
        }
        let mut buf: &str = text;
        self.show_impl(ui, &mut buf)
    }

    /// Show an editable buffer.
    pub fn show_editable(self, ui: &mut egui::Ui, text: &mut String) -> CodeViewOutput {
        self.show_impl(ui, text)
    }

    fn comment_prefix(&self) -> &'static str {
        match self.lang {
            Lang::Python => "# ",
            Lang::Asm => "; ",
            _ => "// ",
        }
    }

    /// Shortcuts shared by both views. `active`: pointer over the view or one of its fields focused.
    fn shortcuts(&self, ui: &egui::Ui, state: &mut ViewState, active: bool, selection: Option<String>,
                 out: &mut CodeViewOutput) {
        if !active {
            return;
        }
        let (find, goto, f3, shift, esc, back, fwd, f12) = ui.input(|i| {
            (
                i.modifiers.command && i.key_pressed(egui::Key::F),
                i.modifiers.command && i.key_pressed(egui::Key::G),
                i.key_pressed(egui::Key::F3),
                i.modifiers.shift,
                i.key_pressed(egui::Key::Escape),
                (i.modifiers.alt && i.key_pressed(egui::Key::ArrowLeft))
                    || i.pointer.button_pressed(egui::PointerButton::Extra1),
                (i.modifiers.alt && i.key_pressed(egui::Key::ArrowRight))
                    || i.pointer.button_pressed(egui::PointerButton::Extra2),
                i.key_pressed(egui::Key::F12),
            )
        });
        if find {
            state.find_open = true;
            state.focus_find = true;
            if let Some(sel) = selection.filter(|s| !s.is_empty() && !s.contains('\n')) {
                state.find = sel;
                state.current = None;
            }
        }
        if goto {
            state.goto_open = true;
            state.focus_goto = true;
            state.goto_text.clear();
        }
        if f3 {
            if !state.find_open {
                state.find_open = true;
            }
            step_match(state, !shift);
        }
        if esc {
            state.find_open = false;
            state.goto_open = false;
        }
        if back {
            out.nav = Some(Nav::Back);
        }
        if fwd {
            out.nav = Some(Nav::Forward);
        }
        if f12 {
            ui.ctx().data_mut(|d| d.insert_temp(self.id.with("f12"), true));
        }
        if ui.input(|i| i.modifiers.alt && i.key_pressed(egui::Key::F7)) {
            ui.ctx().data_mut(|d| d.insert_temp(self.id.with("alt_f7"), true));
        }
    }

    /// The language the in-document navigation understands.
    fn nav_lang(&self) -> Lang {
        match self.lang {
            Lang::C | Lang::Nut => self.lang,
            _ => Lang::Plain,
        }
    }

    fn line_text(text: &str, byte: usize) -> (usize, String) {
        let line = text[..byte].bytes().filter(|b| *b == b'\n').count() + 1;
        let start = text[..byte].rfind('\n').map(|n| n + 1).unwrap_or(0);
        let end = text[byte..].find('\n').map(|n| byte + n).unwrap_or(text.len());
        (line, text[start..end].trim().chars().take(160).collect())
    }

    /// Hover card for a local variable or parameter (declaration or use).
    fn local_hover(&self, text: &str, toks: &[Token], ti: usize) -> Option<Hover> {
        let lang = self.nav_lang();
        if lang == Lang::Plain {
            return None;
        }
        let decl = if navigate::is_local_declaration(text, toks, lang, ti) {
            ti
        } else {
            navigate::declaration_of(text, toks, lang, ti)?
        };
        let d = toks[decl];
        let (line, decl_line) = Self::line_text(text, d.start);
        let is_param = match lang {
            Lang::Nut => decl == 0 || &text[toks[decl - 1].start..toks[decl - 1].end] != "local",
            _ => !text[..d.start].rsplit('\n').next().unwrap_or("").starts_with([' ', '\t']),
        };
        let uses = navigate::local_usages(text, toks, lang, decl).len();
        Some(Hover {
            kind: if is_param { "parameter".into() } else { "local variable".into() },
            title: decl_line,
            doc: format!("{uses} use(s) in scope \u{b7} Ctrl+Click the declaration to list them"),
            location: format!("line {line}"),
            target: (decl != ti).then_some(Target::Range(d.start, d.end)),
            ..Default::default()
        })
    }

    /// Byte ranges of a local variable's declaration and uses when token `ti` is one of them
    /// (cached per document and declaration: the caret sits on it for many frames).
    fn local_occurrences(&self, state: &mut ViewState, doc_key: u64, text: &str, toks: &[Token], ti: usize)
        -> Option<Arc<Vec<(usize, usize)>>> {
        let lang = self.nav_lang();
        if lang == Lang::Plain {
            return None;
        }
        if let Some((k, start, ranges)) = &state.occ_cache
            && *k == doc_key && *start == toks[ti].start {
                return ranges.clone();
            }
        let decl = if navigate::is_local_declaration(text, toks, lang, ti) {
            Some(ti)
        } else {
            navigate::declaration_of(text, toks, lang, ti)
        };
        let ranges = decl.map(|d| {
            let mut v = vec![(toks[d].start, toks[d].end)];
            v.extend(navigate::local_usages(text, toks, lang, d).into_iter().map(|k| (toks[k].start, toks[k].end)));
            Arc::new(v)
        });
        state.occ_cache = Some((doc_key, toks[ti].start, ranges.clone()));
        ranges
    }

    /// Can Ctrl+Click do something on this token beyond the symbol table's definition?
    fn navigable(&self, text: &str, toks: &[Token], ti: usize) -> bool {
        let lang = self.nav_lang();
        lang != Lang::Plain
            && (navigate::is_symbol_declaration(text, toks, lang, ti)
                || navigate::is_local_declaration(text, toks, lang, ti)
                || navigate::declaration_of(text, toks, lang, ti).is_some())
            || toks[ti].kind == Tok::Definition
    }

    /// IntelliJ rules: on a declaration list its usages (jump if there is one); on a use go to
    /// the declaration (local first, then the symbol table's definition).
    fn nav_action(&self, state: &mut ViewState, text: &str, toks: &[Token], ti: usize) -> Option<NavAction> {
        let lang = self.nav_lang();
        let tok = toks[ti];
        let word = &text[tok.start..tok.end];
        if lang != Lang::Plain && navigate::is_local_declaration(text, toks, lang, ti) {
            let items = navigate::local_usages(text, toks, lang, ti)
                .into_iter()
                .map(|k| {
                    let (line, snippet) = Self::line_text(text, toks[k].start);
                    let col = text[..toks[k].start].rsplit('\n').next().map(|l| l.chars().count() + 1).unwrap_or(1);
                    UsageItem { label: format!("line {line}:{col}"), snippet, target: Target::Range(toks[k].start, toks[k].end) }
                })
                .collect();
            return Some(pick_usage(word, items));
        }
        if lang != Lang::Plain
            && let Some(d) = navigate::declaration_of(text, toks, lang, ti) {
                return Some(NavAction::Jump(Target::Range(toks[d].start, toks[d].end)));
            }
        let declaration = tok.kind == Tok::Definition
            || (lang != Lang::Plain && navigate::is_symbol_declaration(text, toks, lang, ti));
        if declaration {
            let bare = word.trim_matches(|c| c == '\'' || c == '"');
            return Some(match self.symbols.usages(word, tok.kind, text) {
                Some(items) => pick_usage(bare, items),
                None => NavAction::Message(format!("No usages known for {bare} (the index may still be building)")),
            });
        }
        self.hover_for(state, text, &tok).and_then(|h| h.target).map(NavAction::Jump)
    }

    fn apply_nav(&self, state: &mut ViewState, out: &mut CodeViewOutput, action: Option<NavAction>, anchor: egui::Pos2) {
        match action {
            Some(NavAction::Jump(Target::Range(s, e))) => {
                if let Some(c) = state.caret {
                    state.local_back.push(c);
                }
                state.local_fwd.clear();
                state.reveal = Some((s, e));
            }
            Some(NavAction::Jump(target)) => out.goto = Some(target),
            Some(NavAction::Choose(title, items)) => {
                state.chooser = Some(Chooser { title, items, selected: 0, pos: anchor });
            }
            Some(NavAction::Message(m)) => {
                state.chooser = Some(Chooser { title: m, items: Vec::new(), selected: 0, pos: anchor });
            }
            None => {}
        }
    }

    /// Keys for the usage chooser (consumed before the text field sees them).
    fn chooser_keys(&self, ui: &egui::Ui, state: &mut ViewState, out: &mut CodeViewOutput) {
        let Some(c) = state.chooser.as_mut() else { return };
        let n = c.items.len().max(1);
        let (down, up, enter, esc) = ui.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
            )
        });
        if down {
            c.selected = (c.selected + 1) % n;
        }
        if up {
            c.selected = (c.selected + n - 1) % n;
        }
        if esc {
            state.chooser = None;
        } else if enter {
            let target = c.items.get(c.selected).map(|i| i.target.clone());
            state.chooser = None;
            if let Some(t) = target {
                self.apply_nav(state, out, Some(NavAction::Jump(t)), egui::Pos2::ZERO);
            }
        }
    }

    fn chooser_ui(&self, ctx: &egui::Context, state: &mut ViewState, out: &mut CodeViewOutput) {
        let Some(c) = state.chooser.clone() else { return };
        let id = self.id.with("chooser");
        let mut picked = None;
        let area = egui::Area::new(id)
            .order(egui::Order::Foreground)
            .fixed_pos(c.pos)
            .constrain(true)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).inner_margin(egui::Margin::same(6)).show(ui, |ui| {
                    ui.set_min_width(420.0);
                    ui.set_max_width(760.0);
                    ui.label(egui::RichText::new(&c.title).size(12.0).color(theme::TEXT));
                    if c.items.is_empty() {
                        return;
                    }
                    ui.separator();
                    let row_h = 20.0;
                    egui::ScrollArea::vertical()
                        .id_salt(id.with("scroll"))
                        .max_height(row_h * 14.0)
                        .auto_shrink([false, true])
                        .show_rows(ui, row_h, c.items.len(), |ui, range| {
                            for i in range {
                                let item = &c.items[i];
                                let (rect, resp) =
                                    ui.allocate_exact_size(egui::vec2(ui.available_width(), row_h), egui::Sense::click());
                                if i == c.selected {
                                    ui.painter().rect_filled(rect, 2.0, theme::BG_SELECT);
                                } else if resp.hovered() {
                                    ui.painter().rect_filled(rect, 2.0, theme::BG_HOVER);
                                }
                                let painter = ui.painter().with_clip_rect(rect);
                                painter.text(
                                    egui::pos2(rect.left() + 6.0, rect.center().y),
                                    egui::Align2::LEFT_CENTER,
                                    crate::utils::elide(&item.label, 40),
                                    egui::FontId::proportional(12.0),
                                    theme::COL_FUNC,
                                );
                                painter.text(
                                    egui::pos2(rect.left() + 250.0, rect.center().y),
                                    egui::Align2::LEFT_CENTER,
                                    &item.snippet,
                                    egui::FontId::monospace(11.5),
                                    theme::TEXT_DIM,
                                );
                                if resp.clicked() {
                                    picked = Some(i);
                                }
                            }
                        });
                    ui.label(
                        egui::RichText::new("\u{2191}\u{2193} choose \u{b7} Enter open \u{b7} Esc close")
                            .size(9.5)
                            .color(theme::TEXT_FAINT),
                    );
                });
            });
        if let Some(i) = picked {
            let target = c.items[i].target.clone();
            state.chooser = None;
            self.apply_nav(state, out, Some(NavAction::Jump(target)), egui::Pos2::ZERO);
            ctx.request_repaint();
            return;
        }
        // a click anywhere else closes it (not the click that opened it: that one is released)
        let clicked_outside = ctx.input(|i| i.pointer.any_pressed())
            && ctx.input(|i| i.pointer.interact_pos()).is_some_and(|p| !area.response.rect.contains(p));
        if clicked_outside {
            state.chooser = None;
        }
    }

    fn hover_for(&self, state: &mut ViewState, text: &str, token: &Token) -> Option<Hover> {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        text[token.start..token.end].hash(&mut h);
        token.kind.hash(&mut h);
        self.symbols.generation().hash(&mut h);
        let key = h.finish();
        if let Some((s, e, k, hover)) = &state.hover
            && *s == token.start && *e == token.end && *k == key {
                return hover.clone();
            }
        let hover = self.symbols.lookup(&text[token.start..token.end], token.kind, text);
        state.hover = Some((token.start, token.end, key, hover.clone()));
        hover
    }

    fn show_impl(self, ui: &mut egui::Ui, text: &mut dyn TextBuffer) -> CodeViewOutput {
        let ctx = ui.ctx().clone();
        let id = self.id;
        let te_id = id.with("text");
        let mut out = CodeViewOutput::default();
        let mut state = load(&ctx, id);
        let editable = text.is_mutable();

        let lines_now = laid(&ctx, id, text.as_str(), self.lang, self.symbols, false).lines;
        let focused_any = ctx.memory(|m| {
            m.focused().is_some_and(|f| f == te_id || f == id.with("find_field") || f == id.with("goto_field"))
        });
        let view_rect = ui.available_rect_before_wrap();
        let hovered_view = ui.rect_contains_pointer(view_rect);
        let selection = egui::TextEdit::load_state(&ctx, te_id)
            .and_then(|s| s.cursor.char_range())
            .filter(|r| !r.is_empty())
            .map(|r| {
                let t = text.as_str();
                let ascii = t.is_ascii();
                let (a, b) = (r.primary.index.0.min(r.secondary.index.0), r.primary.index.0.max(r.secondary.index.0));
                t[char_to_byte(t, ascii, a)..char_to_byte(t, ascii, b)].to_string()
            });
        self.shortcuts(ui, &mut state, focused_any || hovered_view, selection.clone(), &mut out);
        // Back / Forward walk this document's local jumps first, then the panel's history
        let doc_key = text_hash(text.as_str());
        if state.local_key != doc_key {
            if !state.local_back.is_empty() || !state.local_fwd.is_empty() {
                state.local_back.clear();
                state.local_fwd.clear();
            }
            state.local_key = doc_key;
        }
        match out.nav {
            Some(Nav::Back) if !state.local_back.is_empty() => {
                let to = state.local_back.pop().unwrap_or(0);
                if let Some(c) = state.caret {
                    state.local_fwd.push(c);
                }
                state.reveal = Some((to, to));
                out.nav = None;
                ui.ctx().data_mut(|d| d.insert_temp(egui::Id::NULL.with("code_view_nav_consumed"), true));
            }
            Some(Nav::Forward) if !state.local_fwd.is_empty() => {
                let to = state.local_fwd.pop().unwrap_or(0);
                if let Some(c) = state.caret {
                    state.local_back.push(c);
                }
                state.reveal = Some((to, to));
                out.nav = None;
                ui.ctx().data_mut(|d| d.insert_temp(egui::Id::NULL.with("code_view_nav_consumed"), true));
            }
            _ => {}
        }
        if state.chooser.is_some() {
            out.nav = None;
            self.chooser_keys(ui, &mut state, &mut out);
        }
        if ctx.data_mut(|d| d.remove_temp::<bool>(id.with("find_jump"))).is_some() {
            update_matches(&mut state, text.as_str());
            step_match(&mut state, true);
        }

        // ---- autocomplete keys (consumed before the TextEdit sees them) ----
        let te_focused = editable && ctx.memory(|m| m.has_focus(te_id));
        let mut typed_word = false;
        let mut ctrl_space = false;
        if editable && (te_focused || state.accept.is_some()) {
            ctrl_space = ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Space));
            let mut accept = state.accept.take();
            if let Some(c) = state.completion.as_mut() {
                let n = c.items.len().max(1);
                let (down, up, enter, tab, esc, pgdn, pgup) = ui.input_mut(|i| {
                    (
                        i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                        i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                        i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
                        i.consume_key(egui::Modifiers::NONE, egui::Key::Tab),
                        i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
                        i.consume_key(egui::Modifiers::NONE, egui::Key::PageDown),
                        i.consume_key(egui::Modifiers::NONE, egui::Key::PageUp),
                    )
                });
                if down {
                    c.selected = (c.selected + 1) % n;
                }
                if up {
                    c.selected = (c.selected + n - 1) % n;
                }
                if pgdn {
                    c.selected = (c.selected + 8).min(n - 1);
                }
                if pgup {
                    c.selected = c.selected.saturating_sub(8);
                }
                if enter || tab {
                    accept = Some(c.selected);
                }
                if esc {
                    state.completion = None;
                }
            }
            if let Some((index, c)) = accept.and_then(|i| state.completion.take().map(|c| (i, c)))
                && let Some(item) = c.items.get(index) {
                    let caret = egui::TextEdit::load_state(&ctx, te_id)
                        .and_then(|s| s.cursor.char_range())
                        .map(|r| r.primary.index.0);
                    if let Some(caret_c) = caret {
                        let t = text.as_str();
                        let ascii = t.is_ascii();
                        let start_c = byte_to_char(t, ascii, c.start.min(t.len()));
                        // replace the whole word under the caret, not only the typed prefix
                        let caret_b = char_to_byte(t, ascii, caret_c);
                        let word_end_b = caret_b
                            + t[caret_b..].bytes().take_while(|b| b.is_ascii_alphanumeric() || *b == b'_').count();
                        let end_c = byte_to_char(t, ascii, word_end_b);
                        let next_is_paren = t[word_end_b..].starts_with('(');
                        let (insert, back) = match item.call {
                            Some(args) if !next_is_paren => {
                                (format!("{}()", item.label), if args { 1 } else { 0 })
                            }
                            _ => (item.label.clone(), 0),
                        };
                        text.delete_char_range(egui::text::CharIndex(start_c)..egui::text::CharIndex(end_c));
                        text.insert_text(&insert, egui::text::CharIndex(start_c));
                        let at = start_c + insert.chars().count() - back;
                        set_caret(&ctx, te_id, at, at);
                        ctx.memory_mut(|m| m.request_focus(te_id));
                        out.changed = true;
                    }
                }
            typed_word = te_focused
                && ui.input(|i| {
                    i.events.iter().any(|e| matches!(e, egui::Event::Text(s)
                        if s.chars().all(|c| c.is_alphanumeric() || c == '_')))
                });
            let typed_other = ui.input(|i| {
                i.events.iter().any(|e| matches!(e, egui::Event::Text(s)
                    if !s.chars().all(|c| c.is_alphanumeric() || c == '_')))
            });
            if typed_other {
                state.completion = None;
            }
        }

        // ---- editing helpers (before the TextEdit sees the events) ----
        let mut auto_indent = false;
        if editable && ctx.memory(|m| m.has_focus(te_id)) {
            let tab_indent = state.completion.is_none()
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Tab));
            let tab_outdent = state.completion.is_none()
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::SHIFT, egui::Key::Tab));
            if (tab_indent || tab_outdent)
                && let Some(range) = egui::TextEdit::load_state(&ctx, te_id).and_then(|s| s.cursor.char_range())
            {
                if let Some((new_text, a, b)) = indent_selection(text.as_str(), range, tab_outdent) {
                    text.replace_with(&new_text);
                    set_caret(&ctx, te_id, a, b);
                    out.changed = true;
                }
            }
            let (enter, slash, dup) = ui.input(|i| {
                (
                    i.key_pressed(egui::Key::Enter) && i.modifiers.is_none(),
                    i.modifiers.command && i.key_pressed(egui::Key::Slash),
                    i.modifiers.command && i.key_pressed(egui::Key::D),
                )
            });
            auto_indent = enter;
            if (slash || dup)
                && let Some(range) = egui::TextEdit::load_state(&ctx, te_id).and_then(|s| s.cursor.char_range()) {
                    let new = if slash {
                        toggle_comment(text.as_str(), range, self.comment_prefix())
                    } else {
                        duplicate_line(text.as_str(), range)
                    };
                    if let Some((new_text, caret)) = new {
                        text.replace_with(&new_text);
                        set_caret(&ctx, te_id, caret, caret);
                        out.changed = true;
                    }
                }
        }
        bars(ui, id, &mut state, text.as_str(), &lines_now);

        // pending reveal: select the range now so the TextEdit paints it this frame
        let reveal = state.reveal.take();
        if let Some((s, e)) = reveal {
            let t = text.as_str();
            let ascii = t.is_ascii();
            set_caret(&ctx, te_id, byte_to_char(t, ascii, s.min(t.len())), byte_to_char(t, ascii, e.min(t.len())));
            if !state.find_open || s == e {
                ctx.memory_mut(|m| m.request_focus(te_id));
                // a click elsewhere (list, usages panel) this frame takes focus back: ask again
                ctx.data_mut(|d| d.insert_temp(id.with("focus_next"), true));
            }
        } else if ctx.data_mut(|d| d.remove_temp::<bool>(id.with("focus_next"))).is_some() {
            ctx.memory_mut(|m| m.request_focus(te_id));
        }

        // ---- layout: fixed gutter + scrolling text + VS Code minimap ----
        let len_before = text.as_str().len();
        let full = ui.available_rect_before_wrap();
        let digits = (lines_now.len().max(1) as f32).log10().floor() as usize + 1;
        let gutter_w = 18.0 + digits.max(3) as f32 * 7.2;
        let minimap_w = if full.width() >= 420.0 { 66.0 } else { 0.0 };
        ui.painter().rect_filled(full, 0.0, theme::BG_INPUT);
        let body = Rect::from_min_max(
            egui::pos2(full.min.x + gutter_w, full.min.y),
            egui::pos2(full.max.x - minimap_w, full.max.y),
        );
        let symbols = self.symbols;
        let lang = self.lang;
        let mut layouter = |ui: &egui::Ui, buf: &dyn TextBuffer, _wrap: f32| -> Arc<Galley> {
            laid(ui.ctx(), id, buf.as_str(), lang, symbols, true).galley.expect("galley")
        };
        let mut geometry = None;
        let minimap_scroll_y = state.minimap_scroll_y.take();
        let scroll = ui
            .scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
                let mut sa = egui::ScrollArea::both()
                    .id_salt(id.with("scroll"))
                    .auto_shrink([false, false]);
                if let Some(y) = minimap_scroll_y {
                    sa = sa.vertical_scroll_offset(y);
                }
                sa.show(ui, |ui| {
                        let bg = ui.painter().add(Shape::Noop);
                        let output = egui::TextEdit::multiline(text)
                            .id(te_id)
                            .frame(egui::Frame::NONE)
                            .desired_width(f32::INFINITY)
                            .desired_rows(1)
                            .lock_focus(true)
                            .layouter(&mut layouter)
                            .show(ui);
                        let clip = ui.clip_rect();
                        // reveal: the scroll request must be made inside the ScrollArea, which
                        // reads it before the frame ends (later requests are dropped)
                        if let Some((s, _)) = reveal {
                            let t = text.as_str();
                            let line = t[..s.min(t.len())].bytes().filter(|b| *b == b'\n').count();
                            if let Some(row) = output.galley.rows.get(line) {
                                let top_left = output.galley_pos + row.pos.to_vec2();
                                let r = Rect::from_min_size(top_left, egui::vec2(40.0, row.size.y));
                                ui.scroll_to_rect(r, Some(egui::Align::Center));
                            }
                        }
                        geometry = Some((output.galley.clone(), output.galley_pos, clip));
                        (bg, output)
                    })
            })
            .inner;
        ui.advance_cursor_after_rect(full);
        let viewport = scroll.inner_rect;
        let (bg, output) = scroll.inner;
        let (galley, gpos, clip) = geometry.expect("text edit ran");
        let response = output.response.response.clone();
        if response.changed() {
            out.changed = true;
        }

        // auto-indent: the TextEdit inserted "\n"; copy the previous line's indentation
        if auto_indent && response.changed()
            && let Some(range) = output.cursor_range {
                let t = text.as_str().to_string();
                let ascii = t.is_ascii();
                let caret_b = char_to_byte(&t, ascii, range.primary.index.0);
                if caret_b > 0 && t.as_bytes()[caret_b - 1] == b'\n' {
                    let prev_start = t[..caret_b - 1].rfind('\n').map(|n| n + 1).unwrap_or(0);
                    let prev = &t[prev_start..caret_b - 1];
                    let mut indent: String = prev.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
                    let trimmed = prev.trim_end();
                    if trimmed.ends_with('{') || trimmed.ends_with('(') || (lang == Lang::Python && trimmed.ends_with(':')) {
                        indent.push_str("    ");
                    }
                    if !indent.is_empty() {
                        text.insert_text(&indent, range.primary.index);
                        let c = range.primary.index.0 + indent.chars().count();
                        set_caret(&ctx, te_id, c, c);
                    }
                }
            }

        let t = text.as_str();
        let info = laid(&ctx, id, t, lang, symbols, false);
        let tokens = info.tokens.clone();
        let lines = info.lines.clone();
        let ascii = info.ascii;
        update_matches(&mut state, t);

        let row_h = galley.rows.first().map(|r| r.size.y).unwrap_or(FONT_SIZE + 3.0).max(1.0);
        let first_vis = (((clip.top() - gpos.y) / row_h).floor().max(0.0)) as usize;
        let last_vis = ((((clip.bottom() - gpos.y) / row_h).ceil()).max(0.0) as usize).min(galley.rows.len());
        let range_rect = |s: usize, e: usize| -> Option<Rect> {
            let l = line_of(&lines, s);
            let row = galley.rows.get(l)?;
            let ls = lines[l];
            let c0 = col_of(t, ascii, ls, s);
            let c1 = col_of(t, ascii, ls, e.min(lines.get(l + 1).map(|n| n - 1).unwrap_or(t.len())).max(s));
            let x = |c: usize| row.glyphs.get(c).map(|g| g.pos.x).unwrap_or(row.size.x);
            let x0 = gpos.x + row.pos.x + x(c0);
            let x1 = (gpos.x + row.pos.x + x(c1)).max(x0 + 2.0);
            Some(Rect::from_min_max(egui::pos2(x0, gpos.y + row.pos.y), egui::pos2(x1, gpos.y + row.pos.y + row.size.y)))
        };

        // caret
        let caret_b = output.cursor_range.map(|r| char_to_byte(t, ascii, r.primary.index.0));
        if let Some(b) = caret_b {
            state.caret = Some(b);
            let l = line_of(&lines, b);
            out.caret = Some((l + 1, col_of(t, ascii, lines[l], b) + 1));
        }
        out.selection = output
            .cursor_range
            .filter(|r| !r.is_empty())
            .map(|r| {
                let (a, b) = (r.primary.index.0.min(r.secondary.index.0), r.primary.index.0.max(r.secondary.index.0));
                t[char_to_byte(t, ascii, a)..char_to_byte(t, ascii, b)].to_string()
            });

        // ---- background overlays ----
        let mut shapes = Vec::new();
        let vis_from = lines.get(first_vis).copied().unwrap_or(t.len());
        let vis_to = lines.get(last_vis).copied().unwrap_or(t.len());
        // Subtle vertical indent guide lines (every 4 spaces)
        let char_w = galley
            .rows
            .iter()
            .find_map(|r| r.glyphs.get(1).map(|g| g.pos.x - r.glyphs[0].pos.x))
            .filter(|w| *w > 2.0 && *w < 20.0)
            .unwrap_or(7.5);
        let guide_stroke = egui::Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 16));
        for l in first_vis..last_vis {
            let ls = lines[l];
            let le = lines.get(l + 1).map(|n| n.saturating_sub(1)).unwrap_or(t.len());
            let mut cols = 0usize;
            for b in t[ls..le].bytes() {
                match b {
                    b' ' => cols += 1,
                    b'\t' => cols += 4 - (cols % 4),
                    _ => break,
                }
            }
            let y0 = gpos.y + l as f32 * row_h;
            let mut stop = 4usize;
            while stop <= cols {
                let x = (gpos.x + stop as f32 * char_w).round() + 0.5;
                shapes.push(Shape::line_segment(
                    [egui::pos2(x, y0), egui::pos2(x, y0 + row_h)],
                    guide_stroke,
                ));
                stop += 4;
            }
        }
        if let Some(b) = caret_b {
            let l = line_of(&lines, b);
            let y = gpos.y + l as f32 * row_h;
            shapes.push(Shape::rect_filled(
                Rect::from_min_max(egui::pos2(clip.left(), y), egui::pos2(clip.right(), y + row_h)),
                0.0,
                theme::CODE_LINE,
            ));
            // occurrences of the symbol under the caret
            let at = syntax::token_at(&tokens, b).or_else(|| b.checked_sub(1).and_then(|p| syntax::token_at(&tokens, p)));
            if let Some(ti) = at {
                let tok = tokens[ti];
                let word = &t[tok.start..tok.end];
                let sel_is_word = out.selection.as_deref().is_none_or(|s| s == word);
                if syntax::is_symbol(tok.kind) && tok.kind != Tok::String && word.len() > 1 && sel_is_word {
                    // a local variable: only its declaration and the uses in its scope
                    let scoped = self.local_occurrences(&mut state, info.key, t, &tokens, ti);
                    match scoped {
                        Some(ranges) => {
                            for (s, e) in ranges.iter().filter(|(s, e)| *e > vis_from && *s < vis_to) {
                                if let Some(r) = range_rect(*s, *e) {
                                    shapes.push(Shape::rect_filled(r, 2.0, theme::CODE_OCCURRENCE));
                                }
                            }
                        }
                        None => {
                            let from = tokens.partition_point(|x| x.end <= vis_from);
                            for x in &tokens[from..] {
                                if x.start >= vis_to {
                                    break;
                                }
                                if &t[x.start..x.end] == word
                                    && let Some(r) = range_rect(x.start, x.end) {
                                        shapes.push(Shape::rect_filled(r, 2.0, theme::CODE_OCCURRENCE));
                                    }
                            }
                        }
                    }
                }
                // bracket pair
                let bracket = [Some(ti), b.checked_sub(1).and_then(|p| syntax::token_at(&tokens, p))]
                    .into_iter()
                    .flatten()
                    .find_map(|i| syntax::matching_bracket(t, &tokens, i).map(|m| (i, m)));
                if let Some((a, m)) = bracket {
                    for i in [a, m] {
                        if let Some(r) = range_rect(tokens[i].start, tokens[i].end) {
                            shapes.push(Shape::rect_filled(r, 2.0, theme::CODE_BRACKET));
                        }
                    }
                }
            }
        }
        if state.find_open {
            let from = state.matches.partition_point(|m| m.1 <= vis_from);
            for (i, m) in state.matches[from..].iter().enumerate() {
                if m.0 >= vis_to {
                    break;
                }
                if let Some(r) = range_rect(m.0, m.1) {
                    let current = state.current == Some(from + i);
                    shapes.push(Shape::rect_filled(r, 2.0, if current { theme::CODE_FIND_CURRENT } else { theme::CODE_FIND }));
                }
            }
        }
        ui.painter().set(bg, Shape::Vec(shapes));

        if reveal.is_some() {
            ctx.request_repaint();
        }

        // ---- hover / ctrl+click ----
        let command = ui.input(|i| i.modifiers.command);
        let pointer = ui.input(|i| i.pointer.hover_pos()).filter(|p| viewport.contains(*p));
        let mut hovered_token = None;
        if let (Some(p), true) = (pointer, response.hovered()) {
            let l = ((p.y - gpos.y) / row_h).floor();
            if l >= 0.0 && (l as usize) < galley.rows.len() {
                let l = l as usize;
                let row = &galley.rows[l];
                let lx = p.x - gpos.x - row.pos.x;
                if lx >= 0.0 && lx < row.size.x {
                    let col = row.glyphs.iter().position(|g| lx < g.pos.x + g.advance_width).unwrap_or(row.glyphs.len());
                    let ls = lines[l];
                    let le = lines.get(l + 1).map(|n| n - 1).unwrap_or(t.len());
                    let b = byte_at_col(t, ls, le, col);
                    hovered_token = syntax::token_at(&tokens, b).filter(|i| syntax::is_symbol(tokens[*i].kind));
                }
            }
        }
        if ctx.data_mut(|d| d.remove_temp::<bool>(id.with("alt_f7"))).is_some() {
            let at = caret_b.and_then(|b| syntax::token_at(&tokens, b).or_else(|| b.checked_sub(1).and_then(|p| syntax::token_at(&tokens, p))));
            out.find_usages = at.filter(|i| syntax::is_symbol(tokens[*i].kind)).map(|i| t[tokens[i].start..tokens[i].end].to_string());
        }
        let f12 = ctx.data_mut(|d| d.remove_temp::<bool>(id.with("f12"))).is_some();
        if f12
            && let Some(ti) = caret_b.and_then(|b| syntax::token_at(&tokens, b).or_else(|| b.checked_sub(1).and_then(|p| syntax::token_at(&tokens, p)))) {
                let anchor = range_rect(tokens[ti].start, tokens[ti].end).map(|r| r.left_bottom()).unwrap_or(viewport.center());
                let action = self.nav_action(&mut state, t, &tokens, ti);
                self.apply_nav(&mut state, &mut out, action, anchor);
            }
        if let Some(ti) = hovered_token {
            let tok = tokens[ti];
            let hover = self.hover_for(&mut state, t, &tok).or_else(|| self.local_hover(t, &tokens, ti));
            let can_nav = hover.as_ref().is_some_and(|h| h.target.is_some()) || self.navigable(t, &tokens, ti);
            if command && can_nav {
                if let Some(r) = range_rect(tok.start, tok.end) {
                    ui.painter().with_clip_rect(viewport).line_segment(
                        [egui::pos2(r.left(), r.bottom() - 1.0), egui::pos2(r.right(), r.bottom() - 1.0)],
                        egui::Stroke::new(1.0, theme::COL_FUNC),
                    );
                }
                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                if response.clicked() {
                    let anchor = ui.input(|i| i.pointer.interact_pos()).unwrap_or(viewport.center());
                    let action = self.nav_action(&mut state, t, &tokens, ti);
                    self.apply_nav(&mut state, &mut out, action, anchor + egui::vec2(0.0, 8.0));
                }
            } else if !command && state.chooser.is_none()
                && let Some(h) = &hover {
                    egui::Tooltip::for_enabled(&response).at_pointer().gap(14.0).show(|ui| hover_ui(ui, h, lang));
                }
        }
        self.chooser_ui(&ctx, &mut state, &mut out);

        // ---- autocomplete popup ----
        let focused_now = editable && ctx.memory(|m| m.has_focus(te_id));
        if !focused_now && state.accept.is_none() {
            // keep it while the pointer is on the popup (a click moves focus away first)
            let over_popup = ctx.data(|d| d.get_temp::<Rect>(id.with("completion_rect")))
                .zip(ui.input(|i| i.pointer.hover_pos()))
                .is_some_and(|(r, p)| r.contains(p));
            if !over_popup {
                state.completion = None;
            }
        }
        if let Some(b) = caret_b.filter(|_| focused_now) {
            let word_start = b - t[..b].bytes().rev().take_while(|c| c.is_ascii_alphanumeric() || *c == b'_').count();
            let prefix = &t[word_start..b];
            let in_comment = b
                .checked_sub(1)
                .and_then(|p| syntax::token_at(&tokens, p))
                .is_some_and(|i| matches!(tokens[i].kind, Tok::Comment | Tok::String | Tok::Number | Tok::Address));
            let starts_digit = prefix.bytes().next().is_some_and(|c| c.is_ascii_digit());
            // typing is detected from the edit itself: on Windows the IME can deliver
            // characters without plain Text events
            let grew = t.len().saturating_sub(len_before);
            let typed_here = response.changed()
                && (1..=4).contains(&grew)
                && b > 0
                && (t.as_bytes()[b - 1].is_ascii_alphanumeric() || t.as_bytes()[b - 1] == b'_');
            let refresh = ctrl_space
                || ((typed_word || typed_here) && !in_comment && !starts_digit)
                || (state.completion.is_some() && (out.changed || response.changed()));
            let moved_away = state.completion.as_ref().is_some_and(|c| c.start != word_start);
            if moved_away || (state.completion.is_some() && prefix.is_empty() && !ctrl_space) {
                state.completion = None;
            }
            if refresh && (!prefix.is_empty() || ctrl_space) {
                let mut items = self.symbols.completions(prefix, t);
                // words already in this text, after the symbol table's entries
                let mut seen = std::collections::HashSet::new();
                for tok in tokens.iter() {
                    if tok.start == word_start
                        || !matches!(tok.kind, Tok::Ident | Tok::Function | Tok::Field | Tok::Global | Tok::Constant | Tok::Native | Tok::Definition)
                    {
                        continue;
                    }
                    let w = &t[tok.start..tok.end];
                    if w.len() < 3 || !seen.insert(w) || match_score(prefix, w).is_none() {
                        continue;
                    }
                    items.push(Completion {
                        label: w.to_string(),
                        detail: "in this file".into(),
                        kind: Some(tok.kind),
                        group: 6,
                        ..Default::default()
                    });
                }
                let items = rank_completions(prefix, items, 60);
                state.completion = if items.is_empty() {
                    None
                } else {
                    let keep = state
                        .completion
                        .as_ref()
                        .and_then(|c| c.items.get(c.selected))
                        .and_then(|old| items.iter().position(|i| i.label == old.label))
                        .unwrap_or(0);
                    Some(CompletionState { start: word_start, items, selected: keep })
                };
            }
        }
        if let (Some(c), Some(b)) = (state.completion.as_ref(), caret_b)
            && let Some(anchor) = range_rect(c.start.min(b), c.start.min(b)) {
                let pos = egui::pos2(anchor.left() - 4.0, anchor.bottom() + 2.0);
                let selected = c.selected;
                let mut clicked = None;
                let area = egui::Area::new(id.with("completion"))
                    .order(egui::Order::Foreground)
                    .fixed_pos(pos)
                    .show(&ctx, |ui| {
                        egui::Frame::popup(ui.style()).inner_margin(egui::Margin::same(4)).show(ui, |ui| {
                            ui.set_min_width(360.0);
                            ui.set_max_width(520.0);
                            let row_h = 18.0;
                            let mut scroll = egui::ScrollArea::vertical()
                                .id_salt(id.with("completion_scroll"))
                                .max_height(row_h * 12.0)
                                .auto_shrink([false, true]);
                            // keep the selected row visible
                            let top = selected as f32 * row_h;
                            let offset: f32 = ctx.data(|d| d.get_temp(id.with("completion_off"))).unwrap_or(0.0);
                            if top < offset {
                                scroll = scroll.vertical_scroll_offset(top);
                            } else if top + row_h > offset + row_h * 12.0 {
                                scroll = scroll.vertical_scroll_offset(top + row_h - row_h * 12.0);
                            }
                            let shown = scroll.show_rows(ui, row_h, c.items.len(), |ui, range| {
                                for i in range {
                                    let item = &c.items[i];
                                    let (rect, resp) = ui.allocate_exact_size(
                                        egui::vec2(ui.available_width(), row_h),
                                        egui::Sense::click(),
                                    );
                                    if i == selected {
                                        ui.painter().rect_filled(rect, 2.0, theme::BG_SELECT);
                                    } else if resp.hovered() {
                                        ui.painter().rect_filled(rect, 2.0, theme::BG_HOVER);
                                    }
                                    let color = item.kind.map(syntax::color).unwrap_or(theme::MONO);
                                    let icon = match item.kind {
                                        Some(Tok::Native) => "N",
                                        Some(Tok::Function | Tok::Definition) => "f",
                                        Some(Tok::Keyword) => "k",
                                        Some(Tok::Builtin) => "b",
                                        Some(Tok::Mnemonic) => "op",
                                        _ => "\u{b7}",
                                    };
                                    ui.painter().text(
                                        egui::pos2(rect.left() + 10.0, rect.center().y),
                                        egui::Align2::CENTER_CENTER,
                                        icon,
                                        egui::FontId::monospace(10.0),
                                        theme::TEXT_FAINT,
                                    );
                                    ui.painter().text(
                                        egui::pos2(rect.left() + 22.0, rect.center().y),
                                        egui::Align2::LEFT_CENTER,
                                        &item.label,
                                        egui::FontId::monospace(12.0),
                                        color,
                                    );
                                    ui.painter().with_clip_rect(rect).text(
                                        egui::pos2(rect.right() - 6.0, rect.center().y),
                                        egui::Align2::RIGHT_CENTER,
                                        crate::utils::elide(&item.detail, 40),
                                        egui::FontId::proportional(10.5),
                                        theme::TEXT_FAINT,
                                    );
                                    if resp.clicked() {
                                        clicked = Some(i);
                                    }
                                }
                            });
                            ctx.data_mut(|d| d.insert_temp(id.with("completion_off"), shown.state.clamped_offset().y));
                            if let Some(item) = c.items.get(selected).filter(|i| !i.doc.is_empty()) {
                                ui.separator();
                                let doc: String = item.doc.chars().take(300).collect();
                                ui.label(egui::RichText::new(doc).size(11.0).color(theme::TEXT_DIM));
                            }
                            ui.label(
                                egui::RichText::new("\u{2191}\u{2193} choose \u{b7} Enter/Tab insert \u{b7} Esc close \u{b7} Ctrl+Space reopen")
                                    .size(9.5)
                                    .color(theme::TEXT_FAINT),
                            );
                        });
                    });
                ctx.data_mut(|d| d.insert_temp(id.with("completion_rect"), area.response.rect));
                if let Some(i) = clicked {
                    state.accept = Some(i);
                    if let Some(c) = state.completion.as_mut() {
                        c.selected = i;
                    }
                    ctx.memory_mut(|m| m.request_focus(te_id));
                    ctx.request_repaint();
                }
            }

        // ---- parameter hint inside a call ----
        if let (Some(b), true, None) = (caret_b, focused_now, state.completion.as_ref())
            && let Some((name_tok, arg)) = enclosing_call(t, &tokens, b) {
                let tok = tokens[name_tok];
                if let Some(h) = self.hover_for(&mut state, t, &tok)
                    && let Some(anchor) = range_rect(tok.start, tok.start) {
                        param_hint(&ctx, id, egui::pos2(anchor.left() - 4.0, anchor.top() - 2.0), &h, arg, lang);
                    }
            }

        // context menu
        if response.secondary_clicked() {
            state.menu_token = hovered_token.map(|ti| (tokens[ti].start, tokens[ti].end));
        }
        let menu_tok = state
            .menu_token
            .and_then(|(s, _)| syntax::token_at(&tokens, s))
            .map(|ti| tokens[ti]);
        let menu_target = menu_tok.and_then(|tok| self.hover_for(&mut state, t, &tok).and_then(|h| h.target));
        let menu_word = menu_tok.map(|tok| t[tok.start..tok.end].to_string());
        response.context_menu(|ui| {
            if ui.add_enabled(menu_target.is_some(), egui::Button::new("Go to definition").shortcut_text("Ctrl+Click / F12")).clicked() {
                out.goto = menu_target.clone();
                ui.close();
            }
            if ui
                .add_enabled(menu_word.is_some(), egui::Button::new(match &menu_word {
                    Some(w) => format!("Find usages of {}", crate::utils::elide(w, 32)),
                    None => "Find usages".to_string(),
                }).shortcut_text("Alt+F7"))
                .clicked()
            {
                out.find_usages = menu_word.clone();
                ui.close();
            }
            if ui.add(egui::Button::new("Find in file").shortcut_text("Ctrl+F")).clicked() {
                state.find_open = true;
                state.focus_find = true;
                if let Some(sel) = out.selection.clone().filter(|s| !s.contains('\n')) {
                    state.find = sel;
                }
                ui.close();
            }
            if ui.add(egui::Button::new("Go to line\u{2026}").shortcut_text("Ctrl+G")).clicked() {
                state.goto_open = true;
                state.focus_goto = true;
                ui.close();
            }
            ui.separator();
            if ui.add_enabled(out.selection.is_some(), egui::Button::new("Copy").shortcut_text("Ctrl+C")).clicked() {
                if let Some(s) = &out.selection {
                    ui.ctx().copy_text(s.clone());
                }
                ui.close();
            }
            if crate::ui::widgets::btn(ui, "Copy all").clicked() {
                ui.ctx().copy_text(t.to_string());
                ui.close();
            }
            if let Some(b) = state.caret {
                let l = line_of(&lines, b);
                let ls = lines[l];
                let le = lines.get(l + 1).map(|n| n.saturating_sub(1)).unwrap_or(t.len());
                if crate::ui::widgets::btn(ui, &format!("Copy line {}", l + 1)).clicked() {
                    ui.ctx().copy_text(t[ls..le].trim_end_matches('\r').to_string());
                    ui.close();
                }
            }
        });

        // ---- gutter ----
        let caret_line = caret_b.map(|b| line_of(&lines, b));
        paint_gutter(ui, full, gutter_w, viewport, gpos.y, row_h, first_vis, last_vis, caret_line, self.markers);

        // ---- VS Code-style code minimap ----
        if minimap_w > 0.0 {
            let minimap_rect = Rect::from_min_max(
                egui::pos2(full.max.x - minimap_w, full.min.y),
                full.max,
            );
            if let Some(target_y) = paint_minimap(
                ui,
                id,
                minimap_rect,
                t,
                &lines,
                &tokens,
                row_h,
                viewport.height(),
                first_vis,
                last_vis,
                self.markers,
                &state.matches,
            ) {
                state.minimap_scroll_y = Some(target_y);
            }
        }

        store(&ctx, id, state);
        out
    }

    /// Virtualised read-only view for big files.
    fn show_large(self, ui: &mut egui::Ui, text: &str) -> CodeViewOutput {
        let ctx = ui.ctx().clone();
        let id = self.id;
        let mut out = CodeViewOutput::default();
        let mut state = load(&ctx, id);
        let info = laid(&ctx, id, text, self.lang, self.symbols, false);
        let (tokens, lines) = (info.tokens.clone(), info.lines.clone());
        let view_rect = ui.available_rect_before_wrap();
        let active = ui.rect_contains_pointer(view_rect)
            || ctx.memory(|m| m.focused().is_some_and(|f| f == id.with("find_field") || f == id.with("goto_field")));
        self.shortcuts(ui, &mut state, active, None, &mut out);
        if ctx.data_mut(|d| d.remove_temp::<bool>(id.with("find_jump"))).is_some() {
            update_matches(&mut state, text);
            step_match(&mut state, true);
        }
        bars(ui, id, &mut state, text, &lines);
        update_matches(&mut state, text);
        if let Some((s, _)) = state.reveal.take() {
            state.scroll_line = Some(line_of(&lines, s));
            state.caret = Some(s);
        }

        let full = ui.available_rect_before_wrap();
        let digits = (lines.len().max(1) as f32).log10().floor() as usize + 1;
        let gutter_w = 18.0 + digits.max(3) as f32 * 7.2;
        ui.painter().rect_filled(full, 0.0, theme::BG_INPUT);
        let body = Rect::from_min_max(egui::pos2(full.min.x + gutter_w, full.min.y), full.max);
        let row_h = ctx.fonts_mut(|f| f.row_height(&mono()));
        let mut scroll = egui::ScrollArea::both().id_salt(id.with("scroll")).auto_shrink([false, false]);
        if let Some(l) = state.scroll_line.take() {
            let spacing = ui.spacing().item_spacing.y;
            scroll = scroll.vertical_scroll_offset(((l as f32) - 8.0).max(0.0) * (row_h + spacing));
        }
        let command = ui.input(|i| i.modifiers.command);
        let mut first_y = None;
        let mut vis = (0usize, 0usize);
        let mut goto = None;
        let mut hover_shown: Option<(Hover, egui::Response)> = None;
        let caret_line = state.caret.map(|b| line_of(&lines, b));
        let res = ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
            scroll.show_rows(ui, row_h, lines.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                vis = (range.start, range.end);
                for l in range {
                    let s = lines[l];
                    let e = lines.get(l + 1).map(|n| n - 1).unwrap_or(text.len());
                    let e = if e > s && text.as_bytes()[e - 1] == b'\r' { e - 1 } else { e };
                    let job = build_job(text, &tokens, s, e);
                    let (pos, galley, resp) = egui::Label::new(job).sense(egui::Sense::click()).extend().layout_in_ui(ui);
                    if first_y.is_none() {
                        first_y = Some((l, pos.y));
                    }
                    let row_rect = Rect::from_min_size(pos, galley.size());
                    let x_at = |byte: usize| -> f32 {
                        let c = text[s..byte.clamp(s, e)].chars().count();
                        galley.rows.first().and_then(|r| r.glyphs.get(c)).map(|g| g.pos.x).unwrap_or(galley.size().x)
                    };
                    if caret_line == Some(l) {
                        ui.painter().rect_filled(
                            Rect::from_min_max(egui::pos2(ui.clip_rect().left(), pos.y), egui::pos2(ui.clip_rect().right(), pos.y + row_h)),
                            0.0,
                            theme::CODE_LINE,
                        );
                    }
                    if state.find_open {
                        let from = state.matches.partition_point(|m| m.1 <= s);
                        for (i, m) in state.matches[from..].iter().enumerate() {
                            if m.0 >= e {
                                break;
                            }
                            let r = Rect::from_min_max(
                                egui::pos2(pos.x + x_at(m.0), pos.y),
                                egui::pos2(pos.x + x_at(m.1).max(x_at(m.0) + 2.0), pos.y + row_rect.height()),
                            );
                            let current = state.current == Some(from + i);
                            ui.painter().rect_filled(r, 2.0, if current { theme::CODE_FIND_CURRENT } else { theme::CODE_FIND });
                        }
                    }
                    ui.painter().galley(pos, galley.clone(), theme::MONO);
                    if resp.clicked() {
                        state.caret = resp.interact_pointer_pos().map(|p| {
                            let lx = p.x - pos.x;
                            let col = galley.rows.first().map(|r| r.glyphs.iter().position(|g| lx < g.pos.x + g.advance_width).unwrap_or(r.glyphs.len())).unwrap_or(0);
                            byte_at_col(text, s, e, col)
                        });
                    }
                    if resp.hovered()
                        && let Some(p) = resp.hover_pos() {
                            let lx = p.x - pos.x;
                            let col = galley.rows.first().map(|r| r.glyphs.iter().position(|g| lx < g.pos.x + g.advance_width).unwrap_or(usize::MAX)).unwrap_or(usize::MAX);
                            if col != usize::MAX {
                                let b = byte_at_col(text, s, e, col);
                                if let Some(ti) = syntax::token_at(&tokens, b).filter(|i| syntax::is_symbol(tokens[*i].kind)) {
                                    let tok = tokens[ti];
                                    if let Some(h) = self.hover_for(&mut state, text, &tok) {
                                        if command && h.target.is_some() {
                                            let y = pos.y + row_rect.height() - 1.0;
                                            ui.painter().line_segment(
                                                [egui::pos2(pos.x + x_at(tok.start), y), egui::pos2(pos.x + x_at(tok.end), y)],
                                                egui::Stroke::new(1.0, theme::COL_FUNC),
                                            );
                                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                            if resp.clicked() {
                                                goto = h.target.clone();
                                            }
                                        } else if !command {
                                            hover_shown = Some((h, resp.clone()));
                                        }
                                    }
                                }
                            }
                        }
                }
            })
        });
        ui.advance_cursor_after_rect(full);
        let viewport = res.inner.inner_rect;
        if let Some((h, resp)) = hover_shown {
            egui::Tooltip::for_enabled(&resp).at_pointer().gap(14.0).show(|ui| hover_ui(ui, &h, self.lang));
        }
        out.goto = goto;
        if ctx.data_mut(|d| d.remove_temp::<bool>(id.with("f12"))).is_some()
            && let Some(ti) = state.caret.and_then(|b| syntax::token_at(&tokens, b)) {
                let tok = tokens[ti];
                out.goto = self.hover_for(&mut state, text, &tok).and_then(|h| h.target);
            }
        if let Some(b) = state.caret {
            let l = line_of(&lines, b);
            out.caret = Some((l + 1, text[lines[l]..b].chars().count() + 1));
        }
        if let Some((l0, y0)) = first_y {
            let top = y0 - l0 as f32 * row_h;
            paint_gutter(ui, full, gutter_w, viewport, top, row_h, vis.0, vis.1, caret_line, self.markers);
        }
        store(&ctx, id, state);
        out
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_gutter(ui: &egui::Ui, full: Rect, gutter_w: f32, viewport: Rect, top: f32, row_h: f32,
                first: usize, last: usize, caret_line: Option<usize>, markers: &[Marker]) {
    let gutter = Rect::from_min_max(full.min, egui::pos2(full.min.x + gutter_w, viewport.max.y.min(full.max.y)));
    let painter = ui.painter_at(gutter);
    painter.rect_filled(gutter, 0.0, theme::BG_PANEL);
    painter.line_segment(
        [egui::pos2(gutter.right() - 0.5, gutter.top()), egui::pos2(gutter.right() - 0.5, gutter.bottom())],
        egui::Stroke::new(1.0, theme::BORDER_LIGHT),
    );
    let font = egui::FontId::monospace(11.0);
    let pointer = ui.input(|i| i.pointer.hover_pos());
    for l in first..last {
        let y = top + l as f32 * row_h;
        if y + row_h < gutter.top() || y > gutter.bottom() {
            continue;
        }
        let color = if caret_line == Some(l) { theme::TEXT } else { theme::TEXT_FAINT };
        painter.text(
            egui::pos2(gutter.right() - 8.0, y + row_h * 0.5),
            egui::Align2::RIGHT_CENTER,
            (l + 1).to_string(),
            font.clone(),
            color,
        );
        for m in markers.iter().filter(|m| m.line == l + 1) {
            let c = egui::pos2(gutter.left() + 7.0, y + row_h * 0.5);
            painter.circle_filled(c, 3.5, m.color);
            if pointer.is_some_and(|p| (p - c).length() < 8.0 || (p.y >= y && p.y < y + row_h && gutter.contains(p))) {
                egui::Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), egui::Id::unique(("code_marker", l)), egui::PopupAnchor::Pointer)
                    .show(|ui| {
                        ui.label(egui::RichText::new(&m.text).color(m.color).monospace().size(11.0));
                    });
            }
        }
    }
}

/// The hover card: kind chip, highlighted signature, doc, location, ctrl+click hint.
pub fn hover_ui(ui: &mut egui::Ui, h: &Hover, lang: Lang) {
    ui.set_max_width(520.0);
    ui.horizontal(|ui| {
        if !h.kind.is_empty() {
            ui.label(egui::RichText::new(&h.kind).size(10.5).color(theme::TEXT_FAINT));
        }
        if !h.location.is_empty() {
            ui.label(egui::RichText::new(&h.location).size(10.5).color(theme::COL_ADDR).monospace());
        }
    });
    if !h.title.is_empty() {
        let title_lang = match lang {
            Lang::Asm | Lang::Plain | Lang::Json | Lang::Python => Lang::C,
            Lang::NutAsm => Lang::Nut,
            other => other,
        };
        let tokens = syntax::tokenize(&h.title, title_lang);
        let mut job = build_job(&h.title, &tokens, 0, h.title.len());
        job.wrap.max_width = 500.0;
        ui.label(job);
    }
    for (i, p) in h.params.iter().enumerate().take(10) {
        ui.label(
            egui::RichText::new(format!("{}  {p}", i + 1))
                .size(10.5)
                .monospace()
                .color(theme::TEXT_FAINT),
        );
    }
    if !h.doc.is_empty() {
        ui.add_space(2.0);
        let doc: String = h.doc.chars().take(1400).collect();
        ui.label(egui::RichText::new(doc).size(11.5).color(theme::TEXT_DIM));
    }
    if !h.others.is_empty() {
        ui.add_space(2.0);
        ui.label(theme::faint_label(format!("also defined in {} other place(s)", h.others.len())));
        for (label, _) in h.others.iter().take(6) {
            ui.label(egui::RichText::new(label).size(10.5).monospace().color(theme::TEXT_FAINT));
        }
    }
    if h.target.is_some() {
        ui.add_space(2.0);
        ui.label(egui::RichText::new("Ctrl+Click or F12 to go to the definition").size(10.0).color(theme::TEXT_FAINT));
    }
}

/// The call whose argument list holds byte `at`: (index of the callee's name token, 0-based
/// argument index). None outside calls and inside a definition's parameter list.
pub fn enclosing_call(text: &str, tokens: &[Token], at: usize) -> Option<(usize, usize)> {
    let end = tokens.partition_point(|t| t.start < at);
    let mut depth = 0i32;
    let mut commas = 0usize;
    for (steps, k) in (0..end).rev().enumerate() {
        if steps > 600 {
            return None;
        }
        let tk = tokens[k];
        if tk.kind != Tok::Punct || tk.end - tk.start != 1 {
            continue;
        }
        match text.as_bytes()[tk.start] {
            b')' | b']' => depth += 1,
            b'}' => {
                if depth == 0 {
                    return None;
                }
                depth += 1;
            }
            b'(' => {
                if depth == 0 {
                    let name = tokens.get(k.checked_sub(1)?)?;
                    let gap = &text[name.end..tk.start];
                    let callable = matches!(name.kind, Tok::Function | Tok::Native | Tok::Ident | Tok::Builtin);
                    return (callable && gap.trim().is_empty()).then_some((k - 1, commas));
                }
                depth -= 1;
            }
            b'[' | b'{' => {
                if depth == 0 {
                    return None;
                }
                depth -= 1;
            }
            b';' if depth == 0 => return None,
            b',' if depth == 0 => commas += 1,
            _ => {}
        }
    }
    None
}

/// Small card above the call showing its parameters, the current one highlighted.
fn param_hint(ctx: &egui::Context, id: Id, pos: egui::Pos2, h: &Hover, arg: usize, lang: Lang) {
    let title = h.title.as_str();
    let open = title.find('(');
    let close = title.rfind(')');
    let mut job = LayoutJob::default();
    let font = egui::FontId::monospace(12.0);
    let fmt = |color: Color32, underline: bool| egui::TextFormat {
        font_id: font.clone(),
        color,
        underline: if underline { egui::Stroke::new(1.0, theme::ACCENT) } else { egui::Stroke::NONE },
        ..Default::default()
    };
    let mut has_params = false;
    match (open, close) {
        (Some(o), Some(c)) if c > o && !title[o + 1..c].contains('\u{2026}') => {
            job.append(&title[..=o], 0.0, fmt(theme::COL_FUNC, false));
            let params: Vec<&str> = title[o + 1..c].split(',').map(str::trim).filter(|p| !p.is_empty()).collect();
            has_params = !params.is_empty();
            for (i, p) in params.iter().enumerate() {
                if i > 0 {
                    job.append(", ", 0.0, fmt(theme::COL_PUNCT, false));
                }
                let current = i == arg || (i + 1 == params.len() && arg >= params.len() && p.contains("..."));
                job.append(p, 0.0, fmt(if current { theme::ACCENT } else { theme::TEXT_DIM }, current));
            }
            if params.is_empty() {
                job.append("no parameters", 0.0, fmt(theme::TEXT_FAINT, false));
            }
            job.append(&title[c..], 0.0, fmt(theme::COL_FUNC, false));
        }
        _ => {
            job.append(title, 0.0, fmt(theme::COL_FUNC, false));
            job.append(&format!("   argument {}", arg + 1), 0.0, fmt(theme::ACCENT, false));
        }
    }
    let _ = lang;
    // an example call says more about an engine native's arguments than its summary
    let first_doc = h
        .doc
        .lines()
        .find(|l| l.starts_with("used here as:"))
        .or_else(|| h.doc.lines().next())
        .unwrap_or("")
        .to_string();
    egui::Area::new(id.with("param_hint"))
        .order(egui::Order::Foreground)
        .interactable(false)
        .fixed_pos(pos)
        .pivot(egui::Align2::LEFT_BOTTOM)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).inner_margin(egui::Margin::symmetric(6, 3)).show(ui, |ui| {
                ui.set_max_width(560.0);
                ui.label(job);
                // what the current argument is, from the game's own call sites
                if let Some(note) = h.params.get(arg) {
                    ui.label(egui::RichText::new(note).size(11.0).color(theme::ACCENT));
                }
                if !first_doc.is_empty() && !has_params {
                    ui.label(egui::RichText::new(crate::utils::elide(&first_doc, 110)).size(10.5).color(theme::TEXT_FAINT));
                }
            });
        });
}

fn set_caret(ctx: &egui::Context, te_id: Id, a: usize, b: usize) {
    let mut st = egui::TextEdit::load_state(ctx, te_id).unwrap_or_default();
    st.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(a), CCursor::new(b))));
    egui::TextEdit::store_state(ctx, te_id, st);
}

/// Lines touched by a selection: (first line start byte, end byte of last line).
fn selected_lines(text: &str, range: CCursorRange) -> (usize, usize) {
    let ascii = text.is_ascii();
    let a = char_to_byte(text, ascii, range.primary.index.0.min(range.secondary.index.0));
    let mut b = char_to_byte(text, ascii, range.primary.index.0.max(range.secondary.index.0));
    if b > a && text.as_bytes()[b - 1] == b'\n' {
        b -= 1;
    }
    let start = text[..a].rfind('\n').map(|n| n + 1).unwrap_or(0);
    let end = text[b..].find('\n').map(|n| b + n).unwrap_or(text.len());
    (start, end)
}

/// Comment or uncomment the selected lines. Returns the new text and caret (char index).
pub fn toggle_comment(text: &str, range: CCursorRange, prefix: &str) -> Option<(String, usize)> {
    let (start, end) = selected_lines(text, range);
    let block = &text[start..end];
    let bare = prefix.trim_end();
    let all_commented = block.lines().filter(|l| !l.trim().is_empty()).all(|l| l.trim_start().starts_with(bare));
    let indent = block
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.len() - l.trim_start().len())
        .min()
        .unwrap_or(0);
    let new_block: Vec<String> = block
        .split('\n')
        .map(|l| {
            if l.trim().is_empty() {
                l.to_string()
            } else if all_commented {
                let at = l.find(bare).unwrap_or(0);
                let mut rest = &l[at + bare.len()..];
                if rest.starts_with(' ') {
                    rest = &rest[1..];
                }
                format!("{}{}", &l[..at], rest)
            } else {
                let cut = indent.min(l.len());
                format!("{}{}{}", &l[..cut], prefix, &l[cut..])
            }
        })
        .collect();
    let new_block = new_block.join("\n");
    let new_text = format!("{}{}{}", &text[..start], new_block, &text[end..]);
    let caret = new_text[..start + new_block.len()].chars().count();
    Some((new_text, caret))
}

/// Duplicate the caret line (or selected lines) below itself.
pub fn duplicate_line(text: &str, range: CCursorRange) -> Option<(String, usize)> {
    let (start, end) = selected_lines(text, range);
    let block = &text[start..end];
    let new_text = format!("{}\n{}{}", &text[..end], block, &text[end..]);
    let caret = new_text[..end + 1 + block.len()].chars().count();
    Some((new_text, caret))
}

/// Tab / Shift+Tab indentation helper:
/// - Single caret + `!outdent`: inserts 4 spaces at the caret.
/// - Selection or `outdent`: indents/unindents every touched line by 4 spaces (or 1 leading tab).
pub fn indent_selection(text: &str, range: CCursorRange, outdent: bool) -> Option<(String, usize, usize)> {
    let ascii = text.is_ascii();
    let a_c = range.primary.index.0.min(range.secondary.index.0);
    let b_c = range.primary.index.0.max(range.secondary.index.0);
    if !outdent && a_c == b_c {
        let b_idx = char_to_byte(text, ascii, a_c);
        let new_text = format!("{}    {}", &text[..b_idx], &text[b_idx..]);
        return Some((new_text, a_c + 4, a_c + 4));
    }
    let (start, end) = selected_lines(text, range);
    let block = &text[start..end];
    let mut changed = false;
    let new_block: Vec<String> = block
        .split('\n')
        .map(|line| {
            if outdent {
                if let Some(rest) = line.strip_prefix("    ") {
                    changed = true;
                    rest.to_string()
                } else if let Some(rest) = line.strip_prefix('\t') {
                    changed = true;
                    rest.to_string()
                } else {
                    let spaces = line.bytes().take(4).take_while(|b| *b == b' ').count();
                    if spaces > 0 {
                        changed = true;
                        line[spaces..].to_string()
                    } else {
                        line.to_string()
                    }
                }
            } else {
                changed = true;
                format!("    {line}")
            }
        })
        .collect();
    if !changed {
        return None;
    }
    let new_block = new_block.join("\n");
    let new_text = format!("{}{}{}", &text[..start], new_block, &text[end..]);
    let new_a = byte_to_char(&new_text, new_text.is_ascii(), start);
    let new_b = byte_to_char(&new_text, new_text.is_ascii(), start + new_block.len());
    Some((new_text, new_a, new_b))
}

/// VS Code-style code minimap on the right edge of the editor: paints syntax-colored
/// line bars, compile error & search match ticks, and a draggable viewport indicator.
#[allow(clippy::too_many_arguments)]
fn paint_minimap(
    ui: &mut egui::Ui,
    id: Id,
    rect: Rect,
    text: &str,
    lines: &[usize],
    tokens: &[Token],
    row_h: f32,
    viewport_h: f32,
    first_vis: usize,
    last_vis: usize,
    markers: &[Marker],
    matches: &[(usize, usize)],
) -> Option<f32> {
    let total_lines = lines.len().max(1);
    let resp = ui.interact(rect, id.with("minimap"), egui::Sense::click_and_drag());
    if resp.hovered() || resp.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let p = ui.painter_at(rect);
    p.rect_filled(rect, 0.0, theme::BG_PANEL);
    p.line_segment([rect.left_top(), rect.left_bottom()], egui::Stroke::new(1.0, theme::BORDER));

    let pad_x = 5.0;
    let usable_w = (rect.width() - pad_x * 2.0).max(8.0);
    let usable_h = rect.height().max(1.0);
    // Fit entire file into the minimap height (or 2px/line when file is short)
    let px_per_line = (usable_h / total_lines as f32).min(2.2);
    let content_h = (total_lines as f32 * px_per_line).min(usable_h);
    let step = ((total_lines as f32) / (usable_h / 1.5).max(1.0)).ceil().max(1.0) as usize;
    let bar_h = (px_per_line * step as f32 * 0.72).clamp(1.0, 2.0);
    let max_cols = 88.0f32;

    // Sampled syntax-colored token bars
    let mut tok_idx = 0usize;
    let mut line_i = 0usize;
    while line_i < total_lines {
        let ls = lines[line_i];
        let le = lines.get(line_i + 1).map(|n| n.saturating_sub(1)).unwrap_or(text.len());
        while tok_idx < tokens.len() && tokens[tok_idx].end <= ls {
            tok_idx += 1;
        }
        let y = rect.top() + line_i as f32 * px_per_line;
        if y > rect.bottom() {
            break;
        }
        let mut ti = tok_idx;
        let mut drawn = 0usize;
        while ti < tokens.len() && tokens[ti].start < le && drawn < 10 {
            let tok = &tokens[ti];
            let c0 = (tok.start.saturating_sub(ls) as f32).min(max_cols);
            let c1 = (tok.end.min(le).saturating_sub(ls) as f32).min(max_cols);
            if c1 > c0 {
                let x0 = rect.left() + pad_x + (c0 / max_cols) * usable_w;
                let x1 = (rect.left() + pad_x + (c1 / max_cols) * usable_w).max(x0 + 1.5);
                let col = syntax::color(tok.kind).gamma_multiply(0.55);
                p.rect_filled(
                    Rect::from_min_max(egui::pos2(x0, y), egui::pos2(x1.min(rect.right() - pad_x), y + bar_h)),
                    0.0,
                    col,
                );
                drawn += 1;
            }
            ti += 1;
        }
        line_i += step;
    }

    // Search match ticks (amber)
    for &(ms, _) in matches.iter().take(400) {
        let l = line_of(lines, ms);
        let y = rect.top() + l as f32 * px_per_line;
        p.rect_filled(
            Rect::from_min_size(egui::pos2(rect.left() + 2.0, y), egui::vec2(rect.width() - 4.0, 2.0)),
            0.0,
            Color32::from_rgba_unmultiplied(0xe8, 0xb8, 0x4b, 175),
        );
    }

    // Error / warning markers (red/warn)
    for m in markers {
        let l = m.line.saturating_sub(1).min(total_lines - 1);
        let y = rect.top() + l as f32 * px_per_line;
        p.rect_filled(
            Rect::from_min_size(egui::pos2(rect.left() + 2.0, y), egui::vec2(rect.width() - 4.0, 2.5)),
            0.0,
            m.color,
        );
    }

    // Viewport slider box
    let vis_y0 = rect.top() + first_vis as f32 * px_per_line;
    let vis_y1 = (rect.top() + last_vis.max(first_vis + 1) as f32 * px_per_line)
        .max(vis_y0 + 14.0)
        .min(rect.bottom());
    let slider = Rect::from_min_max(egui::pos2(rect.left() + 1.0, vis_y0), egui::pos2(rect.right(), vis_y1));
    let slider_alpha = if resp.dragged() { 48 } else if resp.hovered() { 34 } else { 22 };
    p.rect_filled(slider, 2.0, Color32::from_rgba_unmultiplied(230, 235, 248, slider_alpha));
    p.rect_stroke(
        slider,
        2.0,
        egui::Stroke::new(1.0, Color32::from_rgba_unmultiplied(230, 235, 248, 45)),
        egui::StrokeKind::Inside,
    );

    // Click or drag to scrub scroll offset
    if (resp.clicked() || resp.dragged())
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let frac = ((pos.y - rect.top()) / content_h.max(1.0)).clamp(0.0, 1.0);
        let total_doc_h = total_lines as f32 * row_h;
        let max_scroll = (total_doc_h - viewport_h).max(0.0);
        let target_y = (frac * total_doc_h - viewport_h * 0.5).clamp(0.0, max_scroll);
        return Some(target_y);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(a: usize, b: usize) -> CCursorRange {
        CCursorRange::two(CCursor::new(a), CCursor::new(b))
    }

    #[test]
    fn find_respects_case_and_whole_words() {
        let text = "Foo foo food _foo foo";
        assert_eq!(find_matches(text, "foo", false, false).len(), 5);
        assert_eq!(find_matches(text, "foo", true, false).len(), 4);
        assert_eq!(find_matches(text, "foo", false, true), vec![(0, 3), (4, 7), (18, 21)]);
        assert!(find_matches(text, "", false, false).is_empty());
    }

    #[test]
    fn toggle_comment_round_trips() {
        let text = "a\n    b();\n    c();\nd";
        let (commented, _) = toggle_comment(text, range(4, 14), "// ").unwrap();
        assert_eq!(commented, "a\n    // b();\n    // c();\nd");
        let (back, _) = toggle_comment(&commented, range(4, 20), "// ").unwrap();
        assert_eq!(back, text);
    }

    #[test]
    fn completion_matching_and_ranking() {
        assert_eq!(match_score("Get", "GetScenarioFlag"), Some(0));
        assert_eq!(match_score("get", "GetScenarioFlag"), Some(1));
        assert_eq!(match_score("gsf", "GetScenarioFlag"), Some(2));
        assert_eq!(match_score("sf", "g_scenario_flag"), Some(2));
        assert_eq!(match_score("nario", "GetScenarioFlag"), Some(3));
        assert_eq!(match_score("xyz", "GetScenarioFlag"), None);
        let items = vec![
            Completion { label: "GetActorID".into(), group: 5, ..Default::default() },
            Completion { label: "GetActorID".into(), group: 2, detail: "native".into(), ..Default::default() },
            Completion { label: "getroottable".into(), group: 3, ..Default::default() },
            Completion { label: "Get".into(), group: 0, ..Default::default() },
            Completion { label: "TargetGet".into(), group: 0, ..Default::default() },
        ];
        let ranked = rank_completions("Get", items, 10);
        let labels: Vec<_> = ranked.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels, vec!["GetActorID", "getroottable", "TargetGet"], "exact word dropped, case-exact first, deduped");
        assert_eq!(ranked[0].detail, "native", "the better group wins a duplicate label");
    }

    #[test]
    fn enclosing_call_counts_arguments() {
        let text = "f(a, g(b, c), d); h(";
        let toks = syntax::tokenize(text, Lang::Nut);
        let name = |at: usize| enclosing_call(text, &toks, at).map(|(i, arg)| (&text[toks[i].start..toks[i].end], arg));
        assert_eq!(name(2), Some(("f", 0)));
        assert_eq!(name(8), Some(("g", 0)));
        assert_eq!(name(11), Some(("g", 1)));
        assert_eq!(name(14), Some(("f", 2)));
        assert_eq!(name(16), None, "after the statement");
        assert_eq!(name(text.len()), Some(("h", 0)));
        let def = "function Foo(a, b) {";
        let toks = syntax::tokenize(def, Lang::Nut);
        assert_eq!(enclosing_call(def, &toks, 14), None, "a definition is not a call");
    }

    #[test]
    fn duplicate_copies_the_caret_line() {
        let (t, caret) = duplicate_line("one\ntwo\nthree", range(5, 5)).unwrap();
        assert_eq!(t, "one\ntwo\ntwo\nthree");
        assert_eq!(caret, 11);
    }

    #[test]
    fn line_starts_and_lookup() {
        let text = "ab\ncd\n\nef";
        let ls = line_starts(text);
        assert_eq!(ls, vec![0, 3, 6, 7]);
        assert_eq!(line_of(&ls, 4), 1);
        assert_eq!(line_of(&ls, 7), 3);
        assert_eq!(line_start_of(text, 3), 6);
    }

    #[test]
    fn job_covers_the_whole_text() {
        let text = "int x = foo(1); // c\n";
        let toks = syntax::tokenize(text, Lang::C);
        let job = build_job(text, &toks, 0, text.len());
        assert_eq!(job.text, text);
        let covered: usize = job.sections.iter().map(|s| s.byte_range.end.0 - s.byte_range.start.0).sum();
        assert_eq!(covered, text.len());
    }
}
