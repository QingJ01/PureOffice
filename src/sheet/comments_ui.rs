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
