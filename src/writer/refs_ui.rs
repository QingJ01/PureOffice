//! 书签 (插入 › 书签…), 交叉引用 / 插入题注 / 更新域 (引用). The engine is
//! `editor::fields`: bookmarks are marks, fields are runs carrying their
//! code; this file lists targets and works out page numbers.

use super::WriterView;
use super::dialogs::{FormSpec, FormValues, Row};
use crate::editor::core::Pos;
use crate::model::{BlockId, BlockKind};
use crate::settings::tr;
use gpui::*;
use pureoffice_core::editor::fields::{field_parts, valid_bookmark};

/// What a 交叉引用 can point at.
#[derive(Clone, Debug, PartialEq)]
pub enum RefTarget { Bookmark(String), Heading(BlockId), Caption(BlockId) }

const REF_WHAT: [(&str, &str); 3] = [("引用文字", "Referenced text"), ("页码", "Page number"), ("仅标签和编号", "Label and number only")];
const LABELS: [(&str, &str); 3] = [("图", "Figure"), ("表", "Table"), ("公式", "Equation")];

impl WriterView {
    fn visible_bookmarks(&self) -> Vec<String> {
        self.core.bookmarks().into_iter().map(|(n, ..)| n).filter(|n| !n.starts_with('_')).collect()
    }

    /// 书签…: add one over the selection, delete or go to one.
    pub fn open_bookmark_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let names = self.visible_bookmarks();
        let seed: String = self.core.selected_text().chars().filter(|c| c.is_alphanumeric() || *c == '_').take(20).collect();
        let seed = if valid_bookmark(&seed) { seed } else { String::new() };
        let rows = vec![
            Row::field("name", "书签名", "Bookmark name", seed),
            Row::list("marks", "已有书签", "Bookmarks", names.clone(), (!names.is_empty()).then_some(0)),
            Row::note("书签名以文字开头，只含文字、数字和下划线。没有选中文字时，书签标记光标后的一个字。", "Names start with a letter and use letters, digits and underscores. With no selection the bookmark marks the character after the caret."),
        ];
        let spec = FormSpec::new("dlg-bookmark", "书签", "Bookmark", rows).width(420.)
            .button("add", "添加", "Add").button("delete", "删除", "Delete").button("goto", "定位", "Go to")
            .validate(|v| match v.action {
                Some("delete" | "goto") => v.list("marks").map(|_| ()).ok_or(tr("请先选择一个书签", "Pick a bookmark first")),
                _ => if valid_bookmark(v.text("name").trim()) { Ok(()) } else { Err(tr("书签名须以文字开头，只含文字、数字和下划线", "Names start with a letter and use letters, digits and underscores")) },
            });
        self.dialogs.update(cx, |d, cx| d.open_form(spec, window, cx));
    }

    pub(super) fn apply_bookmark_form(&mut self, v: &FormValues, window: &mut Window, cx: &mut Context<Self>) {
        let picked = v.list("marks").and_then(|i| self.visible_bookmarks().get(i).cloned());
        match (v.action, picked) {
            (Some("delete"), Some(name)) => { if self.core.delete_bookmark(&name) { self.changed(cx); } else { self.show_track_error(cx); } self.open_bookmark_dialog(window, cx); }
            (Some("goto"), Some(name)) => { if self.core.goto_bookmark(&name) { self.autoscroll_pending = true; cx.notify(); } }
            _ => {
                if self.core.add_bookmark(v.text("name").trim()) { self.changed(cx); }
                else if !self.show_track_error(cx) { self.toast(tr("这里不能放书签（标题、代码块或空段落）", "A bookmark can't go here (title, code or an empty paragraph)")); }
            }
        }
    }

    /// Every 交叉引用 target with its list label, in document order per kind.
    pub fn ref_targets(&self) -> Vec<(String, RefTarget)> {
        let mut out: Vec<(String, RefTarget)> = self.visible_bookmarks().into_iter().map(|n| (format!("{}  {n}", tr("书签", "Bookmark")), RefTarget::Bookmark(n))).collect();
        let (mut heads, mut caps) = (vec![], vec![]);
        self.core.doc.for_each_block(|b| match &b.kind {
            BlockKind::Heading { .. } if !b.text.text.trim().is_empty() => heads.push((format!("{}  {}", tr("标题", "Heading"), b.text.plain_text()), RefTarget::Heading(b.id))),
            BlockKind::Text if b.ext.as_ref().and_then(|e| e.style.as_deref()) == Some("Caption") => caps.push((format!("{}  {}", tr("题注", "Caption"), b.text.plain_text()), RefTarget::Caption(b.id))),
            _ => {}
        });
        out.extend(heads);
        out.extend(caps);
        out
    }

    /// 交叉引用…
    pub fn open_crossref_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let targets: Vec<String> = self.ref_targets().into_iter().map(|(l, _)| l).collect();
        if targets.is_empty() { self.toast(tr("文档里还没有书签、标题或题注可引用", "No bookmarks, headings or captions to refer to yet")); cx.notify(); return; }
        let rows = vec![
            Row::list("target", "引用目标", "Refer to", targets, Some(0)),
            Row::choice("what", "引用内容", "Insert", &REF_WHAT, 0),
            Row::note("交叉引用是域：目标改了以后，用「引用 › 更新域」刷新。", "Cross-references are fields: use References › Update fields after the target changes."),
        ];
        let spec = FormSpec::new("dlg-crossref", "交叉引用", "Cross-reference", rows).width(460.)
            .validate(|v| v.list("target").map(|_| ()).ok_or(tr("请选择引用目标", "Pick a target")));
        self.dialogs.update(cx, |d, cx| d.open_form(spec, window, cx));
    }

    pub(super) fn apply_crossref_form(&mut self, v: &FormValues, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, target)) = v.list("target").and_then(|i| self.ref_targets().into_iter().nth(i)) else { return };
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Formatting, cx) { return; }
        let what = v.choice("what");
        self.all_pages(window, cx);
        self.core.begin_edit_batch();
        let name = match &target {
            RefTarget::Bookmark(n) => Some(n.clone()),
            RefTarget::Heading(id) => { let len = self.core.len_of(*id); self.core.ref_bookmark(*id, 0..len) }
            RefTarget::Caption(id) => {
                let t = self.core.text_of(*id).cloned().unwrap_or_default();
                // 仅标签和编号: up to the end of the SEQ number.
                let end = if what == 2 { t.spans().find(|(_, m)| m.ext.as_deref().and_then(|e| e.field.as_deref()).is_some_and(|f| f.starts_with("SEQ"))).map_or(t.len(), |(r, _)| r.end) } else { t.len() };
                self.core.ref_bookmark(*id, 0..end)
            }
        };
        let inserted = name.is_some_and(|name| {
            let (code, result) = if what == 1 { (format!("PAGEREF {name} \\h"), self.bookmark_page(&name).map_or("1".into(), |p| p.to_string())) } else { (format!("REF {name} \\h"), self.core.bookmark_text(&name).unwrap_or_default()) };
            self.core.insert_field(&code, &result)
        });
        self.core.end_edit_batch();
        if inserted { self.changed(cx); } else { self.show_track_error(cx); }
    }

    /// The page a bookmark starts on (1-based), from the current layout.
    pub fn bookmark_page(&self, name: &str) -> Option<usize> {
        let (id, r) = self.core.bookmark(name)?;
        super::comment::anchor_location(&self.core, &self.pages, Pos::new(id, r.start)).map(|(p, _)| p + 1)
    }

    /// 更新域: SEQ numbers, REF texts and PAGEREF pages (merge fields wait
    /// for 邮件合并).
    pub fn update_all_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.repaginate(window);
        let pages = &self.pages;
        let n = self.core.update_fields(|core, code| {
            let (kind, arg) = field_parts(code);
            if kind != "PAGEREF" { return None; }
            let (id, r) = core.bookmark(&arg)?;
            super::comment::anchor_location(core, pages, Pos::new(id, r.start)).map(|(p, _)| (p + 1).to_string())
        });
        if n > 0 { self.changed(cx); } else if !self.show_track_error(cx) { self.toast(tr("域已是最新", "Fields are up to date")); cx.notify(); }
    }

    /// 插入题注…: a numbered caption above or below the item at the caret.
    pub fn open_caption_x_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let in_table = self.core.is_in_table(self.core.sel.head.block);
        let rows = vec![
            Row::choice("label", "标签", "Label", &LABELS, if in_table { 1 } else { 0 }),
            Row::field("custom", "自定义标签", "Custom label", ""),
            Row::choice("pos", "位置", "Position", &[("所选项目下方", "Below selected item"), ("所选项目上方", "Above selected item")], if in_table { 1 } else { 0 }),
            Row::field("text", "题注文字", "Caption text", ""),
            Row::note("编号是域，插入或删除题注后自动重排；交叉引用可以指向题注。", "Numbers are fields and renumber when captions come and go; cross-references can point at captions."),
        ];
        let spec = FormSpec::new("dlg-caption-x", "插入题注", "Insert caption", rows).width(420.)
            .validate(|v| if v.text("custom").trim().contains(char::is_whitespace) { Err(tr("标签不能包含空格", "Labels can't contain spaces")) } else { Ok(()) });
        self.dialogs.update(cx, |d, cx| d.open_form(spec, window, cx));
    }

    pub(super) fn apply_caption_x_form(&mut self, v: &FormValues, cx: &mut Context<Self>) {
        let custom = v.text("custom").trim();
        let label = if custom.is_empty() { tr(LABELS[v.choice("label").min(2)].0, LABELS[v.choice("label").min(2)].1).to_string() } else { custom.to_string() };
        let anchor = self.core.sel.head.block;
        if self.core.insert_caption(anchor, v.choice("pos") == 1, &label, v.text("text")).is_some() { self.changed(cx); }
        else { self.show_track_error(cx); }
    }
}

#[cfg(test)]
mod tests {
    use super::{RefTarget, WriterView};
    use crate::model::{Block, Document};
    use gpui::{Context, TestAppContext, Window};

    #[gpui::test]
    fn bookmarks_cross_references_captions_and_field_updates(cx: &mut TestAppContext) {
        let v = cx.add_window(|window, cx| WriterView::build(Document { blocks: vec![Block::new(crate::model::BlockKind::Heading { level: 1, seq_auto: false }, crate::model::RichText::plain("总则")), Block::text("第一段文字"), Block::text("参见")], ..Default::default() }, None, Default::default(), window, cx));
        v.update(cx, run).unwrap();
    }

    fn pick(v: &mut WriterView, cx: &mut Context<WriterView>, f: impl FnOnce(&mut super::super::dialogs::Dialogs, &mut Context<super::super::dialogs::Dialogs>)) -> super::super::dialogs::FormValues {
        v.dialogs.update(cx, f);
        v.dialogs.read(cx).form_values(cx).unwrap()
    }

    fn run(v: &mut WriterView, window: &mut Window, cx: &mut Context<WriterView>) {
        let ids: Vec<_> = v.core.doc.blocks.iter().map(|b| b.id).collect();
        // 书签 over "第一段".
        v.core.sel = crate::editor::core::Selection { anchor: crate::editor::core::Pos::new(ids[1], 0), head: crate::editor::core::Pos::new(ids[1], "第一段".len()) };
        v.open_bookmark_dialog(window, cx);
        let values = pick(v, cx, |d, cx| d.set_form_text("name", "开头", cx));
        v.apply_form(&values, window, cx);
        assert_eq!(v.core.bookmark_text("开头").as_deref(), Some("第一段"));
        // 定位 from the dialog selects it again.
        v.core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(ids[2], 0));
        v.open_bookmark_dialog(window, cx);
        let mut values = pick(v, cx, |d, cx| d.set_form_pick("marks", 0, cx));
        values.action = Some("goto");
        v.apply_form(&values, window, cx);
        assert_eq!((v.core.sel.anchor.block, v.core.sel.head.offset), (ids[1], "第一段".len()));
        // 插入题注 below the first paragraph, then a 表 caption above it: renumbered.
        v.open_caption_x_dialog(window, cx);
        // A typed label, so the text does not depend on the interface language.
        let values = pick(v, cx, |d, cx| { d.set_form_pick("label", 1, cx); d.set_form_text("custom", "Table", cx); d.set_form_text("text", "数据", cx); });
        v.apply_form(&values, window, cx);
        let cap = v.core.sel.head.block;
        assert_eq!(v.core.text_of(cap).unwrap().text, "Table 1 数据");
        v.core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(ids[0], 0));
        v.open_caption_x_dialog(window, cx);
        let values = pick(v, cx, |d, cx| { d.set_form_pick("pos", 1, cx); d.set_form_text("custom", "清单", cx); });
        v.apply_form(&values, window, cx);
        assert_eq!(v.core.text_of(cap).unwrap().text, "Table 1 数据", "labels number apart");
        // 交叉引用: the heading's text, the bookmark's page and the caption's label + number.
        let targets = v.ref_targets();
        assert!(matches!(targets[0].1, RefTarget::Bookmark(_)) && matches!(targets[1].1, RefTarget::Heading(_)) && targets.iter().any(|t| t.1 == RefTarget::Caption(cap)));
        let cap_ix = targets.iter().position(|t| t.1 == RefTarget::Caption(cap)).unwrap();
        v.core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(ids[2], "参见".len()));
        for (target, what) in [(1, 0), (0, 1), (cap_ix, 2)] {
            v.open_crossref_dialog(window, cx);
            let values = pick(v, cx, |d, cx| { d.set_form_pick("target", target, cx); d.set_form_pick("what", what, cx); });
            v.apply_form(&values, window, cx);
        }
        assert_eq!(v.core.text_of(ids[2]).unwrap().text, "参见总则1Table 1");
        // Edit the heading, update fields: the reference follows.
        v.core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(ids[0], "总".len()));
        v.core.pending_marks = None;
        v.insert_text("体", cx);
        v.update_all_fields(window, cx);
        assert_eq!(v.core.text_of(ids[2]).unwrap().text, "参见总体则1Table 1");
        let ribbon: Vec<_> = super::super::ribbon::ribbon().commands().iter().map(|c| c.id).collect();
        for id in ["rb-bookmark", "rb-crossref", "rb-update-fields", "rb-caption-ins"] { assert!(ribbon.contains(&id), "{id}"); }
    }
}
