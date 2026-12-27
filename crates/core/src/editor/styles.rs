//! 样式: named paragraph styles. A style's properties are written onto
//! the paragraphs that use it (their `para`, alignment and runs), so every
//! renderer and exporter sees plain formatting; editing a style rewrites
//! only the properties a paragraph still has from the old definition, so
//! direct formatting on top of a style survives.

use super::core::{Core, EditKind, TrackEditError};
use crate::model::*;

/// Built-in styles the 样式 gallery manages: id, 中文名, English name.
pub const BUILTIN: [(&str, &str, &str); 4] = [("Normal", "正文", "Normal"), ("Heading1", "标题 1", "Heading 1"), ("Heading2", "标题 2", "Heading 2"), ("Heading3", "标题 3", "Heading 3")];

/// A built-in style before any override: no properties of its own (the
/// paragraph kind gives its look, `layout::run_style`).
pub fn builtin_def(id: &str) -> Option<StyleDef> {
    let (_, zh, _) = BUILTIN.iter().find(|(b, ..)| *b == id)?;
    Some(StyleDef { id: id.into(), name: (*zh).into(), ..Default::default() })
}

/// The heading level a built-in id stands for (0 = 正文).
pub fn builtin_level(id: &str) -> Option<u8> {
    match id { "Normal" => Some(0), "Heading1" => Some(1), "Heading2" => Some(2), "Heading3" => Some(3), _ => None }
}

/// `Heading 3` / `标题 3` (a style's id or name) → 3.
pub fn named_level(s: &str) -> Option<u8> {
    let s = s.to_lowercase();
    s.strip_prefix("heading").or_else(|| s.strip_prefix("标题")).and_then(|s| s.trim().parse::<u8>().ok()).map(|l| l.clamp(1, 9))
}

/// The heading level a DOCX reader takes from a custom style: called 标题 n
/// itself, or 基于 one that is; None for a style of body text.
pub fn heading_level(styles: &[StyleDef], id: &str) -> Option<u8> {
    let mut cur = id.to_string();
    for _ in 0..=16 {
        let def = styles.iter().find(|s| s.id == cur);
        if let Some(l) = named_level(&cur).or_else(|| named_level(&def?.name)) { return Some(l); }
        cur = def?.based_on.clone()?;
    }
    None
}

fn align_of(v: &str) -> Align { match v { "center" => Align::Center, "right" => Align::Right, "both" | "justify" => Align::Justify, _ => Align::Left } }

/// Every property of a definition, in one order (what `f` is called with).
macro_rules! each_prop { ($f:ident) => { $f!(font); $f!(size); $f!(color); $f!(bold); $f!(italic); $f!(align); $f!(space_before); $f!(space_after); $f!(line_spacing); $f!(indent_left); $f!(indent_first); } }

/// `def` with the changes another program made to it: what a file says `now`
/// where that isn't what was `written`.
pub(crate) fn changed_since(mut def: StyleDef, written: &StyleDef, now: &StyleDef) -> StyleDef {
    macro_rules! take { ($p:ident) => { if now.$p != written.$p { def.$p = now.$p.clone(); } } }
    each_prop!(take);
    take!(based_on);
    def
}

/// Merge `top` over `base` (Some wins).
pub(crate) fn over(base: StyleDef, top: &StyleDef) -> StyleDef {
    StyleDef {
        id: top.id.clone(), name: top.name.clone(), based_on: top.based_on.clone(),
        font: top.font.clone().or(base.font), size: top.size.or(base.size), color: top.color.or(base.color),
        bold: top.bold.or(base.bold), italic: top.italic.or(base.italic), align: top.align.clone().or(base.align),
        space_before: top.space_before.or(base.space_before), space_after: top.space_after.or(base.space_after),
        line_spacing: top.line_spacing.or(base.line_spacing), indent_left: top.indent_left.or(base.indent_left), indent_first: top.indent_first.or(base.indent_first),
    }
}

/// `def` with its 基于 chain resolved against `styles` (cycle-safe).
pub fn resolve(styles: &[StyleDef], def: &StyleDef) -> StyleDef {
    let mut chain = vec![def.clone()];
    let mut next = def.based_on.clone();
    while let Some(id) = next.take() {
        if chain.len() > 16 || chain.iter().any(|d| d.id == id) { break; }
        let Some(parent) = styles.iter().find(|s| s.id == id).cloned().or_else(|| builtin_def(&id)) else { break };
        next = parent.based_on.clone();
        chain.push(parent);
    }
    chain.into_iter().rev().fold(StyleDef::default(), |acc, d| over(acc, &d))
}

/// The heading level of a paragraph a style can be on (0 = 正文).
fn level_in(b: &Block) -> Option<u8> {
    match b.kind { BlockKind::Text => Some(0), BlockKind::Heading { level, .. } => Some(level), _ => None }
}

/// Make `b` a heading of `level` (0 = 正文). A fold goes with the heading it
/// hid the section of, as in `Core::turn_into`.
fn set_level(b: &mut Block, level: u8, seq_auto: bool) {
    if matches!(b.kind, BlockKind::Heading { .. }) != (level > 0) { b.folded = false; }
    b.kind = if level == 0 { BlockKind::Text } else { BlockKind::Heading { level, seq_auto } };
}

/// Write `new` onto `b`. `old` is what the paragraph had from its previous
/// style; `force` (applying a style) sets every property `new` defines,
/// otherwise (a style edit) only properties still equal to `old` change.
fn materialize(b: &mut Block, new: &StyleDef, old: &StyleDef, force: bool) {
    fn pick<T: PartialEq + Clone>(cur: &mut T, new: Option<&T>, old: Option<&T>, unset: T, force: bool) {
        match new {
            Some(v) => if force || old == Some(&*cur) || (old.is_none() && *cur == unset) { *cur = v.clone(); },
            None => if old == Some(&*cur) { *cur = unset; },
        }
    }
    let p = &mut b.para;
    pick(&mut p.space_before, new.space_before.as_ref(), old.space_before.as_ref(), 0., force);
    pick(&mut p.space_after, new.space_after.as_ref(), old.space_after.as_ref(), 0., force);
    pick(&mut p.indent_left, new.indent_left.as_ref(), old.indent_left.as_ref(), 0., force);
    pick(&mut p.indent_first, new.indent_first.as_ref(), old.indent_first.as_ref(), 0., force);
    let before = p.line_spacing;
    pick(&mut p.line_spacing, new.line_spacing.as_ref(), old.line_spacing.as_ref(), 0., force);
    if p.line_spacing != before { p.absolute_line_spacing = None; }
    pick(&mut b.align, new.align.as_deref().map(align_of).as_ref(), old.align.as_deref().map(align_of).as_ref(), Align::Left, force);
    let len = b.text.text.len();
    if len == 0 { return; }
    let heading = matches!(b.kind, BlockKind::Heading { .. });
    b.text.update_marks(0..len, |m| {
        pick(&mut m.font, new.font.as_ref().map(|f| Some(f.clone())).as_ref(), old.font.as_ref().map(|f| Some(f.clone())).as_ref(), None, force);
        pick(&mut m.size, new.size.map(Some).as_ref(), old.size.map(Some).as_ref(), None, force);
        pick(&mut m.color_hex, new.color.map(Some).as_ref(), old.color.map(Some).as_ref(), None, force);
        // A heading is bold of itself, so its runs say 不加粗 outright; those
        // from before they did have what the old style says.
        let mut bold = if m.bold { Some(true) } else if m.regular() || heading && old.bold == Some(false) { Some(false) } else { None };
        if heading { pick(&mut bold, new.bold.map(Some).as_ref(), old.bold.map(Some).as_ref(), None, force); m.bold = bold == Some(true); }
        else { pick(&mut m.bold, new.bold.as_ref(), old.bold.as_ref(), false, force); }
        m.set_regular(heading && bold == Some(false));
        pick(&mut m.italic, new.italic.as_ref(), old.italic.as_ref(), false, force);
    });
}

impl Core {
    /// A style's definition: the document's, else the built-in default.
    pub fn style_def(&self, id: &str) -> Option<StyleDef> {
        self.doc.styles.iter().find(|s| s.id == id).cloned().or_else(|| builtin_def(id))
    }

    /// Every style the gallery offers: built-ins first, then custom ones.
    pub fn style_list(&self) -> Vec<StyleDef> {
        let mut out: Vec<StyleDef> = BUILTIN.iter().filter_map(|(id, ..)| self.style_def(id)).collect();
        out.extend(self.doc.styles.iter().filter(|s| builtin_level(&s.id).is_none()).cloned());
        out
    }

    /// The style a paragraph uses: its `ext.style`, else the built-in for its kind.
    pub fn style_of(&self, b: &Block) -> Option<String> {
        if let Some(id) = b.ext.as_ref().and_then(|e| e.style.clone()) { return Some(id); }
        match &b.kind { BlockKind::Text => Some("Normal".into()), BlockKind::Heading { level, .. } if *level <= 3 => Some(format!("Heading{level}")), _ => None }
    }

    /// The heading level `def` gives its paragraphs (0 = 正文): a custom style
    /// based on 标题 n makes a heading of that level.
    fn level_of(&self, def: &StyleDef) -> u8 {
        builtin_level(&def.id).or_else(|| {
            let mut cur = def.based_on.clone();
            for _ in 0..16 { let c = cur.take()?; if let Some(l) = builtin_level(&c).or_else(|| named_level(&c)) { return Some(l); } cur = self.style_def(&c)?.based_on; }
            None
        }).unwrap_or(0)
    }

    /// What `users` have from their styles right now: their properties and
    /// heading level, to tell later what was set by hand.
    fn from_styles(&self, users: &[BlockId]) -> Vec<(BlockId, StyleDef, u8)> {
        users.iter().filter_map(|id| {
            let style = self.style_of(self.block(*id)?)?;
            Some((*id, self.resolved(&style), self.style_def(&style).map_or(0, |d| self.level_of(&d))))
        }).collect()
    }

    /// Bring paragraphs up to date with their styles after those changed. A
    /// paragraph still at the level its style gave follows it to the new one
    /// (基于 went from 标题 1 to 标题 2 or 正文); one moved off it stays.
    fn follow_styles(&mut self, before: Vec<(BlockId, StyleDef, u8)>) {
        for (id, old, was) in before {
            let Some(style) = self.block(id).and_then(|b| self.style_of(b)) else { continue };
            let (new, level) = (self.resolved(&style), self.style_def(&style).map_or(0, |d| self.level_of(&d)));
            if new == old && level == was { continue }
            let Some(b) = self.block_mut(id) else { continue };
            if level != was && level_in(b) == Some(was) {
                let seq_auto = matches!(b.kind, BlockKind::Heading { seq_auto: true, .. });
                set_level(b, level, seq_auto);
            }
            materialize(b, &new, &old, false);
        }
    }

    /// For blocks coming from a document with the styles `from`: a style by the same name here is
    /// theirs too, and one that isn't is returned, to add. What was set by hand on top stays.
    pub(super) fn adopt_styles(&self, blocks: &mut [Block], from: &[StyleDef]) -> Vec<StyleDef> {
        fn each(list: &mut [Block], f: &mut dyn FnMut(&mut Block)) {
            for b in list {
                f(b);
                if !b.children.is_empty() { each(&mut b.children, f); }
                if let BlockKind::Table(t) = &mut b.kind { for c in t.rows.iter_mut().flatten() { each(&mut c.blocks, f); } }
            }
        }
        if from == self.doc.styles { return vec![]; }
        let mut used: Vec<String> = vec![];
        each(blocks, &mut |b| if let Some(id) = b.ext.as_ref().and_then(|e| e.style.clone()) && !used.contains(&id) { used.push(id); });
        let mut names: Vec<(String, Option<String>)> = vec![];
        let mut add: Vec<StyleDef> = vec![];
        let mut i = 0;
        while let Some(id) = used.get(i).cloned() {
            i += 1;
            if builtin_level(&id).is_some() { names.push((id.clone(), Some(id))); continue; }
            let Some(def) = from.iter().find(|s| s.id == id) else {
                names.push((id.clone(), self.doc.styles.iter().any(|s| s.id == id).then_some(id)));
                continue;
            };
            let ours = self.doc.styles.iter().find(|s| s.id == id && s.name == def.name).or_else(|| self.doc.styles.iter().find(|s| s.name == def.name));
            let to = ours.map(|s| s.id.clone()).unwrap_or_else(|| {
                let taken = |id: &str| self.doc.styles.iter().chain(&add).any(|s| s.id == id);
                let to = if taken(&id) { (1..).map(|n| format!("{id}{n}")).find(|id| !taken(id)).unwrap() } else { id.clone() };
                add.push(StyleDef { id: to.clone(), ..def.clone() });
                if let Some(base) = &def.based_on && !used.contains(base) { used.push(base.clone()); }
                to
            });
            names.push((id, Some(to)));
        }
        let of = |id: &str| names.iter().find(|(n, _)| n == id).and_then(|(_, to)| to.clone());
        for s in &mut add { s.based_on = s.based_on.take().and_then(|b| of(&b)); }
        let here: Vec<StyleDef> = self.doc.styles.iter().chain(&add).cloned().collect();
        let look = |styles: &[StyleDef], id: &str| styles.iter().find(|s| s.id == id).cloned().or_else(|| builtin_def(id)).map(|d| resolve(styles, &d)).map(|d| StyleDef { id: String::new(), name: String::new(), based_on: None, ..d }).unwrap_or_default();
        each(blocks, &mut |b| {
            let Some(id) = self.style_of(b) else { return };
            let to = of(&id);
            if b.ext.as_ref().is_some_and(|e| e.style.is_some() && e.style != to) { b.ext_mut(|e| e.style = to.clone()); }
            let (old, new) = (look(from, &id), look(&here, to.as_deref().unwrap_or(&id)));
            if old != new { materialize(b, &new, &old, false); }
        });
        add
    }

    /// Whether text in `def` is bold / italic, all told: what it says itself,
    /// what it is based on says, else a heading's own weight.
    pub fn style_look(&self, def: &StyleDef) -> (bool, bool) {
        let all = resolve(&self.doc.styles, def);
        (all.bold.unwrap_or_else(|| self.level_of(def) > 0), all.italic.unwrap_or(false))
    }

    fn resolved(&self, id: &str) -> StyleDef {
        self.style_def(id).map(|d| resolve(&self.doc.styles, &d)).unwrap_or_default()
    }

    /// What typing into an empty paragraph starts with: its style's character
    /// formatting. A paragraph with text carries that in its runs; an empty
    /// one has none to inherit, so a 24 pt red style would type plain.
    pub(super) fn empty_para_marks(&self, id: BlockId) -> Option<Marks> {
        let b = self.block(id)?;
        if !b.text.text.is_empty() || !matches!(b.kind, BlockKind::Text | BlockKind::Heading { .. }) { return None; }
        let def = self.resolved(&self.style_of(b)?);
        if def.font.is_none() && def.size.is_none() && def.color.is_none() && def.bold.is_none() && def.italic.is_none() { return None; }
        let mut m = Marks { font: def.font, size: def.size, color_hex: def.color, bold: def.bold.unwrap_or(false), italic: def.italic.unwrap_or(false), ..Default::default() };
        m.set_regular(def.bold == Some(false) && matches!(b.kind, BlockKind::Heading { .. }));
        Some(m)
    }

    /// Paragraphs (anywhere, cells included) whose style resolves through `id`.
    fn users_of(&self, id: &str) -> Vec<BlockId> {
        let mut out = vec![];
        let styles = self.doc.styles.clone();
        let mut uses = |b: &Block| {
            let Some(own) = self.style_of(b) else { return };
            let mut cur = Some(own);
            for _ in 0..16 {
                let Some(c) = cur.take() else { break };
                if c == id { out.push(b.id); break; }
                cur = styles.iter().find(|s| s.id == c).and_then(|s| s.based_on.clone());
            }
        };
        self.doc.for_each_block(|b| uses(b));
        out
    }

    /// 新建样式 / 修改样式: add or replace `def` (by id) and rewrite the
    /// paragraphs that use it or a style based on it.
    pub fn define_style(&mut self, def: StyleDef) -> bool {
        if def.id.trim().is_empty() || def.name.trim().is_empty() { return false; }
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Formatting); return false; }
        if self.guard_pending_moves() { return false; }
        if self.style_def(&def.id).is_some_and(|d| d == def) && self.doc.styles.iter().any(|s| s.id == def.id) { return false; }
        // 基于 must not loop back to itself.
        let mut probe = def.based_on.clone();
        for _ in 0..16 {
            let Some(p) = probe.take() else { break };
            if p == def.id { return false; }
            probe = self.doc.styles.iter().find(|s| s.id == p).and_then(|s| s.based_on.clone());
        }
        let before = self.from_styles(&self.users_of(&def.id));
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        match self.doc.styles.iter_mut().find(|s| s.id == def.id) { Some(s) => *s = def, None => self.doc.styles.push(def) }
        self.follow_styles(before);
        true
    }

    /// 删除样式: a custom style goes; its paragraphs fall back to 正文 and
    /// styles based on it inherit from its parent. Built-ins drop their
    /// override instead.
    pub fn delete_style(&mut self, id: &str) -> bool {
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Formatting); return false; }
        if self.guard_pending_moves() { return false; }
        let Some(gone) = self.doc.styles.iter().find(|s| s.id == id).cloned() else { return false };
        let before = self.from_styles(&self.users_of(id));
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        self.doc.styles.retain(|s| s.id != id);
        for s in &mut self.doc.styles { if s.based_on.as_deref() == Some(id) { s.based_on = gone.based_on.clone(); } }
        for (bid, ..) in &before {
            if let Some(b) = self.block_mut(*bid) && b.ext.as_ref().is_some_and(|e| e.style.as_deref() == Some(id)) { b.ext_mut(|e| e.style = None); }
        }
        self.follow_styles(before);
        true
    }

    /// 应用样式 to paragraphs: a built-in sets the kind (正文 / 标题 n), a
    /// custom style makes them 正文 paragraphs that carry its id.
    pub fn apply_style(&mut self, ids: &[BlockId], id: &str) -> bool {
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Formatting); return false; }
        if self.guard_pending_moves() || self.guard_move_text(ids) { return false; }
        let Some(def) = self.style_def(id) else { return false };
        let new = resolve(&self.doc.styles, &def);
        let level = self.level_of(&def);
        let targets: Vec<BlockId> = ids.iter().copied().filter(|b| self.block(*b).is_some_and(|b| matches!(b.kind, BlockKind::Text | BlockKind::Heading { .. }))).collect();
        if targets.is_empty() { return false; }
        let olds: Vec<StyleDef> = targets.iter().map(|b| self.block(*b).and_then(|blk| self.style_of(blk)).map(|s| self.resolved(&s)).unwrap_or_default()).collect();
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let custom = builtin_level(id).is_none();
        for (bid, old) in targets.into_iter().zip(olds) {
            let Some(b) = self.block_mut(bid) else { continue };
            set_level(b, level, false);
            b.ext_mut(|e| e.style = custom.then(|| id.to_string()));
            materialize(b, &new, &old, true);
        }
        true
    }
}

impl Core {
    /// 段落扩展 (制表位, 段落边框, 首字下沉…) of the text paragraphs among
    /// `ids`; one undo step, false when nothing changed.
    pub fn update_para_ext(&mut self, ids: &[BlockId], f: impl Fn(&mut ParaExt)) -> bool {
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Formatting); return false; }
        if self.guard_pending_moves() || self.guard_move_text(ids) { return false; }
        let plans: Vec<(BlockId, Option<Box<ParaExt>>)> = ids.iter().filter_map(|id| {
            let b = self.block(*id).filter(|b| b.kind.has_text() && !matches!(b.kind, BlockKind::Code { .. }))?;
            let mut e = b.ext();
            f(&mut e);
            e.tabs.sort_by(|a, b| a.pos.total_cmp(&b.pos));
            e.tabs.dedup_by(|a, b| (a.pos - b.pos).abs() < 0.5);
            let new = (e != ParaExt::default()).then(|| Box::new(e));
            (new != b.ext).then_some((*id, new))
        }).collect();
        if plans.is_empty() { return false; }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        for (id, ext) in plans { if let Some(b) = self.block_mut(id) { b.ext = ext; } }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::core::{Pos, Selection};

    fn core(texts: &[&str]) -> Core {
        let doc = Document { blocks: texts.iter().map(|t| Block::text(t)).collect(), ..Default::default() };
        let mut c = Core::new(doc);
        c.sel = Selection::caret(Pos::new(c.doc.blocks[0].id, 0));
        c
    }

    #[test]
    fn styles_apply_edit_inherit_and_delete_keeping_direct_formatting() {
        let mut c = core(&["甲段", "乙段", "丙段"]);
        let ids: Vec<BlockId> = c.doc.blocks.iter().map(|b| b.id).collect();
        let base = StyleDef { id: "Body2".into(), name: "要点".into(), based_on: Some("Normal".into()), font: Some("黑体".into()), size: Some(14.), color: Some(0x1F4E79), bold: Some(true), align: Some("center".into()), space_before: Some(12.), line_spacing: Some(1.5), indent_first: Some(28.), ..Default::default() };
        assert!(c.define_style(base.clone()));
        let child = StyleDef { id: "Body3".into(), name: "要点二".into(), based_on: Some("Body2".into()), italic: Some(true), ..Default::default() };
        assert!(c.define_style(child));
        assert!(c.apply_style(&ids[..2], "Body2"));
        assert!(c.apply_style(&ids[2..], "Body3"));
        let b = c.block(ids[0]).unwrap();
        assert_eq!((b.align, b.para.space_before, b.para.line_spacing, b.para.indent_first), (Align::Center, 12., 1.5, 28.));
        let (_, m) = b.text.spans().next().unwrap();
        assert_eq!((m.font.as_deref(), m.size, m.color_hex, m.bold, m.italic), (Some("黑体"), Some(14.), Some(0x1F4E79), true, false));
        assert_eq!(c.block(ids[0]).unwrap().ext().style.as_deref(), Some("Body2"));
        let (_, m) = c.block(ids[2]).unwrap().text.spans().next().unwrap();
        assert!(m.italic && m.bold, "based-on chain");
        // Direct formatting: 乙段 is made red by hand, then the style changes color and size.
        c.block_mut(ids[1]).unwrap().text.update_marks(0..3, |m| m.color_hex = Some(0xFF0000));
        let mut edited = base.clone();
        edited.color = Some(0x00B050); edited.size = Some(16.); edited.align = None;
        assert!(c.define_style(edited));
        let colors: Vec<_> = ids.iter().map(|id| c.block(*id).unwrap().text.spans().next().unwrap().1.color_hex).collect();
        assert_eq!(colors, vec![Some(0x00B050), Some(0xFF0000), Some(0x00B050)], "the hand-made red survives; inherited ones follow");
        assert!(ids.iter().all(|id| c.block(*id).unwrap().text.spans().next().unwrap().1.size == Some(16.)));
        assert_eq!(c.block(ids[0]).unwrap().align, Align::Left, "unset property goes back to the default");
        // Built-in: 标题 1 makes a heading; 正文 brings it back.
        assert!(c.apply_style(&ids[..1], "Heading1"));
        assert!(matches!(c.block(ids[0]).unwrap().kind, BlockKind::Heading { level: 1, .. }));
        assert_eq!(c.block(ids[0]).unwrap().ext, None);
        assert!(c.apply_style(&ids[..1], "Normal"));
        assert!(matches!(c.block(ids[0]).unwrap().kind, BlockKind::Text));
        // Deleting Body2: Body3 now inherits from 正文, users fall back.
        assert!(c.delete_style("Body2"));
        assert_eq!(c.style_def("Body3").unwrap().based_on.as_deref(), Some("Normal"));
        assert_eq!(c.block(ids[1]).unwrap().ext, None);
        let (_, m) = c.block(ids[2]).unwrap().text.spans().next().unwrap();
        assert!(m.italic && !m.bold && m.font.is_none(), "{m:?}");
        // A loop in 基于 is refused; undo walks back.
        assert!(!c.define_style(StyleDef { id: "Body3".into(), name: "x".into(), based_on: Some("Body3".into()), ..Default::default() }));
        let names: Vec<_> = c.style_list().iter().map(|s| s.name.clone()).collect();
        assert_eq!(names, vec!["正文", "标题 1", "标题 2", "标题 3", "要点二"]);
        c.undo();
        assert!(c.doc.styles.iter().any(|s| s.id == "Body2"));
        // Tracking refuses.
        c.doc.tracking.enabled = true;
        assert!(!c.apply_style(&ids, "Body3"));
    }

    /// 基于 changed: the style's paragraphs (and those of styles based on it)
    /// become headings of the new level, or 正文; one moved off the level its
    /// style gave keeps its own.
    #[test]
    fn a_new_base_moves_the_styles_paragraphs_to_its_heading_level() {
        let mut c = core(&["章", "节", "手动", "列表", "正文"]);
        let ids: Vec<BlockId> = c.doc.blocks.iter().map(|b| b.id).collect();
        let levels = |c: &Core| ids[..4].iter().map(|id| level_in(c.block(*id).unwrap())).collect::<Vec<_>>();
        let on = |base: &str| StyleDef { id: "Chapter".into(), name: "章".into(), based_on: Some(base.into()), size: Some(20.), ..Default::default() };
        assert!(c.define_style(on("Heading1")));
        assert!(c.define_style(StyleDef { id: "Part".into(), name: "节".into(), based_on: Some("Chapter".into()), ..Default::default() }));
        assert!(c.apply_style(&[ids[0], ids[2], ids[3]], "Chapter") && c.apply_style(&ids[1..2], "Part"));
        c.turn_into(&ids[2..3], BlockKind::Heading { level: 3, seq_auto: false });
        c.turn_into(&ids[3..4], BlockKind::Bullet);
        c.block_mut(ids[0]).unwrap().kind = BlockKind::Heading { level: 1, seq_auto: true };
        c.block_mut(ids[0]).unwrap().folded = true;
        assert_eq!(levels(&c), [Some(1), Some(1), Some(3), None]);
        assert!(c.define_style(on("Heading2")));
        assert_eq!(levels(&c), [Some(2), Some(2), Some(3), None]);
        assert!(matches!(&**c.block(ids[0]).unwrap(), crate::model::BlockData { kind: BlockKind::Heading { seq_auto: true, .. }, folded: true, .. }), "numbering and fold stay");
        // What another paragraph gets from the style now is the same.
        assert!(c.apply_style(&ids[4..], "Chapter"));
        assert_eq!(level_in(c.block(ids[4]).unwrap()), Some(2));
        assert!(c.define_style(StyleDef { bold: Some(false), ..on("Normal") }));
        assert_eq!(levels(&c), [Some(0), Some(0), Some(3), None]);
        assert!(!c.block(ids[0]).unwrap().folded, "正文 hides no section");
        assert!(c.block(ids[0]).unwrap().text.spans().all(|(_, m)| !m.bold && m.ext.is_none() && m.size == Some(20.)));
        // Back to a heading, now one that is not bold.
        assert!(c.define_style(StyleDef { bold: Some(false), ..on("Heading3") }));
        assert_eq!(levels(&c), [Some(3), Some(3), Some(3), None]);
        assert!(c.block(ids[1]).unwrap().text.spans().all(|(_, m)| m.regular()));
        c.undo(); c.undo();
        assert_eq!(levels(&c), [Some(2), Some(2), Some(3), None]);
        // An edit that leaves 基于 alone leaves the levels alone, and so does deleting.
        assert!(c.define_style(StyleDef { size: Some(30.), ..on("Heading2") }) && c.delete_style("Chapter"));
        assert_eq!(levels(&c), [Some(2), Some(2), Some(3), None]);
        assert_eq!(c.block(ids[1]).unwrap().ext().style.as_deref(), Some("Part"));
    }

    /// A heading is bold of itself: a style that is not bold makes its runs
    /// say so, and they stop when the style or the heading goes.
    #[test]
    fn a_heading_style_switched_to_not_bold_reaches_its_paragraphs() {
        let mut c = core(&["章", "手动", "", "正文"]);
        let ids: Vec<BlockId> = c.doc.blocks.iter().map(|b| b.id).collect();
        let look = |c: &Core, i: usize| c.block(ids[i]).unwrap().text.spans().next().map(|(_, m)| (m.bold, m.regular()));
        let base = StyleDef { id: "Chapter".into(), name: "章".into(), based_on: Some("Heading1".into()), ..Default::default() };
        assert!(c.define_style(base.clone()) && c.style_look(&base) == (true, false));
        assert!(c.apply_style(&ids[..3], "Chapter"));
        assert_eq!(look(&c, 0), Some((false, false)));
        assert!(c.define_style(StyleDef { bold: Some(true), ..base.clone() }));
        assert_eq!(look(&c, 0), Some((true, false)));
        let off = StyleDef { bold: Some(false), ..base.clone() };
        assert!(c.define_style(off.clone()) && c.style_look(&off) == (false, false));
        assert_eq!((look(&c, 0), look(&c, 1)), (Some((false, true)), Some((false, true))));
        // The empty paragraph types that way too.
        c.replace_in_block(ids[2], 0..0, "新");
        assert_eq!(look(&c, 2), Some((false, true)));
        c.undo(); c.undo();
        assert_eq!(look(&c, 0), Some((true, false)));
        c.redo();
        assert_eq!(look(&c, 0), Some((false, true)));
        // Bold set by hand survives an edit of the style; the rest follows it.
        c.block_mut(ids[1]).unwrap().text.update_marks(0..3, |m| m.bold = true);
        assert!(c.define_style(StyleDef { size: Some(20.), ..off.clone() }));
        assert_eq!((look(&c, 0), look(&c, 1)), (Some((false, true)), Some((true, false))));
        assert!(c.define_style(base.clone()));
        assert_eq!((look(&c, 0), look(&c, 1)), (Some((false, false)), Some((true, false))));
        // A document from before runs said so: the next edit of the style adds it.
        assert!(c.define_style(off.clone()));
        c.block_mut(ids[0]).unwrap().text.update_marks(0..3, |m| m.set_regular(false));
        assert!(c.define_style(StyleDef { size: Some(30.), ..off }));
        assert_eq!(look(&c, 0), Some((false, true)));
        // No heading, no need to say it.
        c.turn_into(&ids[..1], BlockKind::Text);
        assert_eq!(c.block(ids[0]).unwrap().text.spans().next().unwrap().1.ext, None);
        assert!(c.apply_style(&ids[..1], "Chapter") && look(&c, 0) == Some((false, true)));
        assert!(c.apply_style(&ids[..1], "Normal"));
        assert_eq!(c.block(ids[0]).unwrap().text.spans().next().unwrap().1.ext, None);
    }

    #[test]
    fn an_empty_paragraph_types_in_its_styles_character_format() {
        let mut c = core(&["", "", ""]);
        let ids: Vec<BlockId> = c.doc.blocks.iter().map(|b| b.id).collect();
        assert!(c.define_style(StyleDef { id: "Big".into(), name: "大红".into(), size: Some(24.), color: Some(0xC00000), bold: Some(true), ..Default::default() }));
        assert!(c.apply_style(&ids, "Big"));
        let first = |c: &Core, id| c.block(id).unwrap().text.spans().next().map(|(_, m)| (m.size, m.color_hex, m.bold));
        // Typing (keyboard), the input-method path and a tracked insertion.
        c.sel = Selection::caret(Pos::new(ids[0], 0));
        c.insert_text("甲");
        c.replace_in_block(ids[1], 0..0, "乙");
        c.doc.tracking.enabled = true;
        c.sel = Selection::caret(Pos::new(ids[2], 0));
        c.insert_text("丙");
        for &id in &ids { assert_eq!(first(&c, id), Some((Some(24.), Some(0xC00000), true))); }
        // A paragraph with text keeps typing in its runs' format, not the style's.
        c.doc.tracking.enabled = false;
        c.block_mut(ids[0]).unwrap().text.update_marks(0..3, |m| m.color_hex = Some(0x0000FF));
        c.sel = Selection::caret(Pos::new(ids[0], 3));
        c.insert_text("x");
        assert_eq!(c.block(ids[0]).unwrap().text.spans().map(|(_, m)| m.color_hex).collect::<Vec<_>>(), [Some(0x0000FF)]);
    }
}
