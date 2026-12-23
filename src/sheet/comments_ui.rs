//! 批注: the red corner marker, the hover / active-cell note card, and the
//! 新建 / 编辑 / 删除 commands. Notes live on the engine's `Workbook`
//! (`pureoffice_sheet::comments`), so undo and XLSX saving follow them.

use super::*;

pub struct CommentDialog {
    pub sheet: u32,
    pub row: i32,
    pub column: i32,
    pub author: Entity<TextField>,
    pub text: Entity<TextField>,
    pub existing: bool,
    pub error: Option<SharedString>,
}

impl SheetView {
    /// 新建批注 / 编辑批注 (Shift+F2) on the active cell.
    pub fn open_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.refuse(super::protect_ui::Guard::Objects, cx) { return; }
        if self.dlg.is_some() { return }
        if !self.settle(cx) { return }
        let sheet = self.sheet();
        if self.wb.comments_locked(sheet) {
            self.note = Some(crate::settings::tr("此工作表包含线程批注，批注只读", "This sheet has threaded comments; notes are read-only").into());
            cx.notify();
            return;
        }
        let (row, column) = self.cursor();
        let existing = self.wb.comment_at(sheet, row, column).cloned();
        let author_text = existing.as_ref().map(|c| c.author.clone()).unwrap_or_else(|| self.comment_author.clone());
        let author = cx.new(|cx| { let mut f = TextField::new(crate::settings::tr("作者", "Author"), cx); f.set_text(&author_text, cx); f });
        let text = cx.new(|cx| {
            let mut f = TextField::new(crate::settings::tr("批注内容", "Comment text"), cx);
            f.multiline = true;
            f.wrap = true;
            f.set_text(existing.as_ref().map_or("", |c| c.text.as_str()), cx);
            f
        });
        for field in [&author, &text] {
            self._subs.push(cx.subscribe_in(field, window, |v, _, ev: &TextFieldEvent, w, cx| match ev {
                TextFieldEvent::Submit => v.apply_comment(w, cx),
                TextFieldEvent::Cancel => v.close_dlg(w, cx),
                TextFieldEvent::Changed => { if let Some(Dlg::Comment(d)) = &mut v.dlg { d.error = None; } cx.notify(); }
                _ => {}
            }));
        }
        self.dlg = Some(Dlg::Comment(CommentDialog { sheet, row, column, author, text: text.clone(), existing: existing.is_some(), error: None }));
        window.focus(&text.focus_handle(cx));
        cx.notify();
    }

    pub(super) fn apply_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dlg::Comment(d)) = &self.dlg else { return };
        let (sheet, row, column) = (d.sheet, d.row, d.column);
        let (author, text) = (d.author.read(cx).text.trim().to_string(), d.text.read(cx).text.clone());
        let result = if text.trim().is_empty() { self.wb.delete_comment(sheet, row, column).map(|_| ()) } else { self.wb.set_comment(sheet, row, column, &author, &text) };
        match result {
            Ok(()) => {
                self.comment_author = author;
                self.close_dlg(window, cx);
                self.changed(cx);
            }
            Err(e) => { if let Some(Dlg::Comment(d)) = &mut self.dlg { d.error = Some(errors::comment(&e)); } cx.notify(); }
        }
    }

    /// 删除批注: every note in the selection.
    pub fn delete_comments(&mut self, cx: &mut Context<Self>) {
        if self.refuse(super::protect_ui::Guard::Objects, cx) { return; }
        let sheet = self.sheet();
        match self.wb.delete_comments_in(sheet, self.wb.selection()) {
            Ok(0) => { self.note = Some(crate::settings::tr("所选区域没有批注", "No comments in the selection").into()); cx.notify(); }
            Ok(_) => self.changed(cx),
            Err(e) => { self.note = Some(errors::comment(&e)); cx.notify(); }
        }
    }

    /// 上一条 / 下一条批注: the note after (or before) the active cell in
    /// row-major order, wrapping.
    pub fn next_comment(&mut self, back: bool, cx: &mut Context<Self>) {
        if !self.settle(cx) { return }
        let cells = self.wb.comment_cells(self.sheet());
        if cells.is_empty() { self.note = Some(crate::settings::tr("此工作表没有批注", "This sheet has no comments").into()); cx.notify(); return; }
        let here = self.cursor();
        let pick = if back { cells.iter().rev().find(|&&c| c < here).or(cells.last()) } else { cells.iter().find(|&&c| c > here).or(cells.first()) };
        if let Some(&cell) = pick { self.select(cell, cell, cx); }
    }

    pub(super) fn comment_dialog(&self, _cx: &mut Context<Self>) -> AnyElement {
        let Some(Dlg::Comment(d)) = &self.dlg else { return div().into_any_element() };
        let tr = crate::settings::tr;
        let cell = format!("{}{}", column_name(d.column), d.row);
        div().w_full().min_w_0().flex().flex_col().gap(px(10.))
            .child(crate::fd::row(tr("单元格", "Cell"), 64., div().text_size(px(13.)).child(cell)))
            .child(crate::fd::row(tr("作者", "Author"), 64., crate::fd::input(&d.author)))
            .child(crate::fd::field(tr("批注", "Comment"), div().id("sheet-comment-text").debug_selector(|| "sheet-comment-text".to_string()).child(crate::fd::text_area(&d.text, 120.))))
            .child(crate::fd::hint(if d.existing { tr("清空内容后确定即删除此批注。", "Clear the text and confirm to delete this comment.") } else { tr("批注随 XLSX 保存。", "Comments are saved with XLSX.") }))
            .when_some(d.error.clone(), |e, error| e.child(crate::fd::error(error)))
            .into_any_element()
    }

    /// The note card beside a cell's on-screen box (x0, y0, x1).
    pub(super) fn comment_card(&self, id: (&'static str, usize), note: &pureoffice_sheet::CellComment, (x0, y0, x1): (f32, f32, f32), grid_w: f32) -> AnyElement {
        const W: f32 = 220.;
        let left = if x1 + 6. + W > grid_w && x0 - 6. - W >= 0. { x0 - 6. - W } else { x1 + 6. };
        div().id(id).absolute().left(px(left)).top(px(y0)).w(px(W)).max_h(px(180.)).overflow_hidden()
            .px(px(8.)).py(px(6.)).rounded(px(4.)).border_1().border_color(fluent::stroke()).bg(fluent::surface()).shadow_md()
            .text_size(px(12.)).line_height(px(17.)).text_color(fluent::text())
            .when(!note.author.is_empty(), |d| d.child(div().font_weight(FontWeight::SEMIBOLD).child(format!("{}:", note.author))))
            .children(note.text.split('\n').map(|line| div().min_h(px(17.)).child(line.to_string())))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::super::{DEF_COL_W, DEF_ROW_H, Dlg, HEAD_H, Mode, ROW_HEAD_W, SheetView};
    use gpui::{Focusable, Modifiers, TestAppContext, point, px, size};
    use pureoffice_sheet::Workbook;

    /// Going elsewhere from a cell being typed in stores the text where it was typed.
    #[gpui::test]
    fn leaving_a_cell_mid_edit_stores_it_there(cx: &mut TestAppContext) {
        cx.update(crate::input::bind_keys);
        cx.update(super::super::bind_keys);
        let mut wb = Workbook::new("Notes");
        for (r, v) in ["a", "b", "c"].iter().enumerate() { wb.model.set_user_input(0, r as i32 + 1, 1, v).unwrap(); }
        wb.set_comment(0, 2, 1, "me", "note").unwrap();
        let rule = pureoffice_sheet::DataValidation { kind: pureoffice_sheet::DvKind::Whole, formula1: Some("1".into()), formula2: Some("9".into()), sqref: "B1".into(), show_error: true, error_style: pureoffice_sheet::DvErrorStyle::Warning, ..Default::default() };
        wb.dv_add(0, rule).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(wb, None, "Notes".into(), window, cx));
        cx.simulate_resize(size(px(1000.), px(700.)));
        let cell = |v: &SheetView, s: u32, r: i32, c: i32| v.wb.model.get_cell_content(s, r, c).unwrap();
        for way in ["next", "previous", "column", "row", "new sheet"] {
            cx.update(|window, app| {
                view.update(app, |v, cx| { v.show_sheet(0); v.select((1, 1), (1, 1), cx); v.begin_edit(window, cx); v.field.update(cx, |f, cx| f.set_text(way, cx)); });
                window.draw(app).clear();
            });
            match way {
                "next" => view.update(cx, |v, cx| v.next_comment(false, cx)),
                "previous" => view.update(cx, |v, cx| v.next_comment(true, cx)),
                "column" | "row" => {
                    let grid = cx.debug_bounds("sheet-grid").unwrap().origin;
                    let at = if way == "column" { point(px(DEF_COL_W as f32 * 2.5), px(-HEAD_H / 2.)) } else { point(px(-ROW_HEAD_W / 2.), px(DEF_ROW_H as f32 * 2.5)) };
                    cx.simulate_click(grid + at, Modifiers::default());
                    view.update(cx, |v, _| assert_eq!(v.wb.selection(), if way == "column" { (1, 3, 1_048_576, 3) } else { (3, 1, 3, 16384) }, "{way}"));
                }
                _ => view.update(cx, |v, cx| v.add_sheet(cx)),
            }
            cx.update(|window, app| { let f = view.read(app).field.focus_handle(app); window.focus(&f); window.draw(app).clear(); });
            cx.simulate_keystrokes("enter");
            view.update(cx, |v, _| {
                assert!(v.mode == Mode::Ready, "{way}");
                assert_eq!((cell(v, 0, 1, 1), cell(v, 0, 2, 1), cell(v, 0, 3, 1), cell(v, 0, 1, 3)), (way.into(), "b".into(), "c".into(), "".into()), "{way}");
                if way == "new sheet" { assert_eq!((v.sheet(), cell(v, 1, 1, 1)), (1, "".into())); }
            });
        }
        // 数据验证 asks first: nothing moves until it is answered.
        cx.update(|window, app| view.update(app, |v, cx| {
            v.show_sheet(0); v.select((1, 2), (1, 2), cx); v.begin_edit(window, cx); v.field.update(cx, |f, cx| f.set_text("50", cx));
            v.next_comment(false, cx);
            assert!(matches!(v.dlg, Some(Dlg::ValidationAlert(_))));
            assert_eq!((v.cursor(), cell(v, 0, 1, 2)), ((1, 2), "".into()));
        }));
    }

    #[test]
    fn comment_commands_are_in_review_and_insert_tabs() {
        let ribbon = super::super::ribbon::ribbon();
        let review = ribbon.tabs.iter().find(|t| t.zh == "审阅").unwrap();
        assert!(review.groups.iter().any(|g| g.zh == "批注"));
        for id in ["sh-comment", "sh-comment-delete", "sh-comment-next", "sh-comment-prev", "sh-comment-show", "sh-comment-insert"] {
            assert!(ribbon.infos().iter().any(|c| c.id == id), "{id}");
        }
    }
}
