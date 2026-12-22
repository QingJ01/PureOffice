//! 开始 › 中文版式: 拼音指南 (`w:ruby`), 带圈字符 (`EQ \o\ac`), 双行合一
//! (`w:eastAsianLayout w:combine`) on the selected text.

use super::WriterView;
use super::dialogs::{FormSpec, FormValues, Row};
use crate::editor::core::{Pos, Selection};
use crate::model::Enclose;
use crate::settings::tr;
use gpui::*;

const RINGS: [Enclose; 4] = [Enclose::Circle, Enclose::Square, Enclose::Triangle, Enclose::Diamond];

impl WriterView {
    /// 拼音指南: readings separated by spaces, one per selected character,
    /// go on each character; otherwise the whole selection gets the text.
    pub fn set_ruby(&mut self, reading: &str, cx: &mut Context<Self>) {
        let reading = reading.trim().to_string();
        let (s, e) = self.core.ordered();
        let parts: Vec<&str> = reading.split_whitespace().collect();
        let chars: Vec<(usize, char)> = if s.block == e.block { self.core.text_of(s.block).map(|t| t.text[s.offset..e.offset].char_indices().collect()).unwrap_or_default() } else { vec![] };
        if !reading.is_empty() && parts.len() > 1 && parts.len() == chars.len() {
            let (sel, id) = (self.core.sel, self.core.next_ruby_id());
            self.core.begin_edit_batch();
            for (((i, ch), r), id) in chars.iter().zip(&parts).zip(id..) {
                let at = s.offset + i;
                self.core.sel = Selection { anchor: Pos::new(s.block, at), head: Pos::new(s.block, at + ch.len_utf8()) };
                let r = r.to_string();
                self.core.apply_marks(move |m| m.ext_mut(|x| { x.ruby = Some(r.clone()); x.ruby_id = Some(id); }));
            }
            self.core.end_edit_batch();
            self.core.sel = sel;
            self.changed(cx);
            return;
        }
        let r = (!reading.is_empty()).then(|| (reading, self.core.next_ruby_id()));
        self.style_runs(move |m| m.ext_mut(|x| (x.ruby, x.ruby_id) = r.clone().unzip()), cx);
    }

    pub fn open_ruby_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (s, e) = self.core.ordered();
        let base = if s.block == e.block { self.core.text_of(s.block).and_then(|t| t.text.get(s.offset..e.offset)).unwrap_or("").to_string() } else { String::new() };
        // The readings already there, each once.
        let mut have: Vec<&str> = vec![];
        if let Some(t) = self.core.text_of(s.block) && s.block == e.block {
            let mut open = None;
            for (r, m) in t.spans().filter(|(r, _)| r.start < e.offset && r.end > s.offset) {
                let Some(x) = m.ruby() else { continue };
                if open != Some((r.start, x)) { have.push(x.0); }
                open = Some((r.end, x));
            }
        }
        let current = have.join(" ");
        let spec = FormSpec::new("dlg-ruby", "拼音指南", "Phonetic guide", vec![
            Row::field("base", "基准文字", "Base text", base),
            Row::field("ruby", "拼音文字", "Ruby text", current),
            Row::note("每个字一个读音时用空格隔开（如“pīn yīn”）；留空清除拼音。", "Separate one reading per character with spaces (e.g. “pīn yīn”); leave empty to remove."),
        ]);
        self.dialogs.update(cx, |d, cx| d.open_form(spec, window, cx));
    }

    pub(super) fn apply_ruby_form(&mut self, v: &FormValues, cx: &mut Context<Self>) { self.set_ruby(v.text("ruby"), cx); }

    /// 带圈字符 (`None` removes the ring).
    pub fn set_enclose(&mut self, ring: Option<Enclose>, cx: &mut Context<Self>) {
        self.style_runs(move |m| m.ext_mut(|x| x.enclose = ring), cx);
    }

    pub fn open_enclose_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cur = self.caret_marks().ext().enclose.and_then(|e| RINGS.iter().position(|r| *r == e)).map_or(1, |i| i + 1);
        let spec = FormSpec::new("dlg-enclose", "带圈字符", "Enclose characters", vec![
            Row::choice("ring", "圈号", "Enclosure", &[("无", "None"), ("圆圈 ○", "Circle ○"), ("方框 □", "Square □"), ("三角 △", "Triangle △"), ("菱形 ◇", "Diamond ◇")], cur),
        ]);
        self.dialogs.update(cx, |d, cx| d.open_form(spec, window, cx));
    }

    pub(super) fn apply_enclose_form(&mut self, v: &FormValues, cx: &mut Context<Self>) {
        let ring = v.choice("ring").checked_sub(1).and_then(|i| RINGS.get(i).copied());
        self.set_enclose(ring, cx);
    }

    /// 双行合一 on / off for the selection.
    pub fn toggle_combine(&mut self, cx: &mut Context<Self>) {
        let on = !self.caret_marks().ext().combine;
        if on && self.core.sel.anchor == self.core.sel.head { self.toast(tr("请先选中要合并成两行的文字", "Select the text to put in two lines first")); cx.notify(); return; }
        self.style_runs(move |m| m.ext_mut(|x| x.combine = on), cx);
    }

    pub fn clear_east_asian(&mut self, cx: &mut Context<Self>) {
        self.style_runs(|m| m.ext_mut(|x| { x.ruby = None; x.ruby_id = None; x.enclose = None; x.combine = false; }), cx);
    }
}

#[cfg(test)]
mod tests {
    use super::WriterView;
    use crate::editor::core::{Pos, Selection};
    use crate::model::{Block, Document, Enclose};
    use gpui::{Context, TestAppContext, Window};

    #[gpui::test]
    fn ruby_rings_and_two_lines_reach_layout_and_pdf(cx: &mut TestAppContext) {
        let doc = Document { blocks: vec![Block::text("拼音甲乙双行合一文字"), Block::text("对照段落双行合一文字")], ..Default::default() };
        let v = cx.add_window(|window, cx| WriterView::build(doc, None, Default::default(), window, cx));
        v.update(cx, run).unwrap();
    }

    fn sel(v: &mut WriterView, a: usize, b: usize) {
        let id = v.core.doc.blocks[0].id;
        v.core.sel = Selection { anchor: Pos::new(id, a), head: Pos::new(id, b) };
    }

    fn run(v: &mut WriterView, window: &mut Window, cx: &mut Context<WriterView>) {
        let c = "拼".len();
        v.repaginate(window);
        let height = |v: &WriterView, i: usize| { let id = v.core.doc.blocks[i].id; v.pages.pages[0].bands.iter().flat_map(|b| &b.placements).find(|p| p.id == id).unwrap().h };
        let plain_h = height(v, 0);
        // 拼音指南 per character from the dialog.
        sel(v, 0, 2 * c);
        v.open_ruby_dialog(window, cx);
        v.dialogs.update(cx, |d, cx| d.set_form_text("ruby", "pīn yīn", cx));
        let vals = v.dialogs.read(cx).form_values(cx).unwrap();
        assert_eq!(vals.text("base"), "拼音");
        v.apply_form(&vals, window, cx);
        let rubies: Vec<_> = v.core.doc.blocks[0].text.spans().filter_map(|(_, m)| m.ext().ruby).collect();
        assert_eq!(rubies, ["pīn", "yīn"]);
        // 带圈字符 from the dialog (方框).
        sel(v, 2 * c, 4 * c);
        v.open_enclose_dialog(window, cx);
        v.dialogs.update(cx, |d, cx| d.set_form_pick("ring", 2, cx));
        let vals = v.dialogs.read(cx).form_values(cx).unwrap();
        v.apply_form(&vals, window, cx);
        assert_eq!(v.core.doc.blocks[0].text.marks_at(3 * c).ext().enclose, Some(Enclose::Square));
        // 双行合一.
        sel(v, 4 * c, 8 * c);
        v.toggle_combine(cx);
        assert!(v.core.doc.blocks[0].text.marks_at(5 * c).ext().combine);
        v.repaginate(window);
        assert!(height(v, 0) > plain_h, "the reading keeps room above: {} vs {plain_h}", height(v, 0));
        // The canvas paints; the PDF carries the readings, the rings and both rows.
        cx.notify();
        let pdf = super::super::pdf::to_pdf_doc_with_warnings(v, window).unwrap().0;
        let texts: Vec<String> = pdf.pages[0].items.iter().filter_map(|i| match i { pureoffice_core::pdf::Item::Text { spans, .. } => Some(spans.iter().map(|s| s.text.as_str()).collect::<String>()), _ => None }).collect();
        // The same reading twice in a row stays two, on the page and copied beside itself.
        let id = v.core.doc.blocks[1].id;
        let pick = |v: &mut WriterView, a: usize, b: usize| v.core.sel = Selection { anchor: Pos::new(id, a * c), head: Pos::new(id, b * c) };
        let rubies = |v: &WriterView| v.core.doc.blocks[1].text.spans().filter(|(_, m)| m.ruby().is_some()).map(|(r, m)| (r.len() / c, m.ruby().unwrap().0.to_string())).collect::<Vec<_>>();
        pick(v, 0, 2);
        v.set_ruby("rén rén", cx);
        assert_eq!(rubies(v), [(1, "rén".to_string()), (1, "rén".into())]);
        v.open_ruby_dialog(window, cx);
        assert_eq!(v.dialogs.read(cx).form_values(cx).unwrap().text("ruby"), "rén rén");
        let copied = { let b = &v.core.doc.blocks[1]; let mut one = Block::text(""); one.text = b.text.slice(c..2 * c); one };
        pick(v, 2, 2);
        v.core.paste_blocks(vec![copied]);
        assert_eq!(rubies(v).len(), 3);
        v.repaginate(window);
        let again = super::super::pdf::to_pdf_doc_with_warnings(v, window).unwrap().0;
        let shown = again.pages[0].items.iter().filter(|i| matches!(i, pureoffice_core::pdf::Item::Text { spans, .. } if spans.len() == 1 && spans[0].text == "rén")).count();
        assert_eq!(shown, 3);
        // One reading over the whole selection is one.
        pick(v, 0, 3);
        v.set_ruby("rén", cx);
        assert_eq!(rubies(v), [(3, "rén".to_string())]);
        v.set_ruby("", cx);
        assert!(v.core.doc.blocks[1].text.spans().all(|(_, m)| m.ext.is_none()));
        for want in ["pīn", "yīn", "□", "甲", "乙", "双行", "合一"] { assert!(texts.iter().any(|t| t == want), "{want} in {texts:?}"); }
        let rows: Vec<f32> = pdf.pages[0].items.iter().filter_map(|i| match i { pureoffice_core::pdf::Item::Text { spans, y, .. } if spans.first().is_some_and(|s| s.text == "双行" || s.text == "合一") => Some(*y), _ => None }).collect();
        assert!(rows.len() == 2 && rows[1] > rows[0], "two rows: {rows:?}");
        // 清除中文版式.
        sel(v, 0, 8 * c);
        v.clear_east_asian(cx);
        assert!(v.core.doc.blocks[0].text.spans().all(|(_, m)| { let e = m.ext(); e.ruby.is_none() && e.enclose.is_none() && !e.combine }));
        let ribbon: Vec<_> = super::super::ribbon::ribbon().commands().iter().map(|c| c.id).collect();
        assert!(ribbon.contains(&"rb-cjk"));
    }
}
