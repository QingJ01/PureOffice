//! 保护工作表 / 保护工作簿 / 锁定单元格 (审阅 tab) and the guard every edit
//! path asks first. A protected sheet refuses edits to locked cells and the
//! actions its options don't allow; a protected structure refuses sheet
//! add / delete / rename / move / hide.

use super::*;
use super::ext::XDialog;
use crate::ribbon::{Cmd, Ctl, Ribbon};
use pureoffice_sheet::protection::{CellLock, OPTIONS, SheetProtection};
use std::rc::Rc;

/// What an action touches, for the protection check.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Guard {
    /// The active cell's content.
    Cell,
    /// The selection's content.
    Cells,
    Format,
    FormatRows,
    FormatCols,
    InsertRows,
    InsertCols,
    DeleteRows,
    DeleteCols,
    Sort,
    Filter,
    Objects,
    Links,
    Pivot,
    /// Refused on any protected sheet (合并, 条件格式, 数据验证, 全部替换).
    Locked,
    /// Sheets of a workbook whose structure is protected.
    Structure,
}

pub struct ProtectDialog {
    /// 保护工作簿 rather than the sheet.
    book: bool,
    password: Entity<TextField>,
    confirm: Entity<TextField>,
    /// Per [`OPTIONS`]: true = refused.
    protected: [bool; 15],
    structure: bool,
    error: Option<SharedString>,
}

pub struct UnprotectDialog { book: bool, password: Entity<TextField>, error: Option<SharedString> }
impl ProtectDialog { pub fn book(&self) -> bool { self.book } }
impl UnprotectDialog { pub fn book(&self) -> bool { self.book } }

impl SheetView {
    pub fn allowed(&self, g: Guard) -> bool {
        let sheet = self.sheet();
        let wb = &self.wb;
        match g {
            Guard::Structure => !wb.structure_locked(),
            _ if !wb.is_sheet_protected(sheet) => true,
            Guard::Cell => { let (r, c) = self.cursor(); wb.range_editable(sheet, (r, c, r, c)) }
            Guard::Cells => wb.range_editable(sheet, wb.selection()),
            Guard::Format => wb.sheet_allows(sheet, "formatCells"),
            Guard::FormatRows => wb.sheet_allows(sheet, "formatRows"),
            Guard::FormatCols => wb.sheet_allows(sheet, "formatColumns"),
            Guard::InsertRows => wb.sheet_allows(sheet, "insertRows"),
            Guard::InsertCols => wb.sheet_allows(sheet, "insertColumns"),
            Guard::DeleteRows => { let (r1, _, r2, _) = wb.selection(); wb.can_delete(sheet, true, r1, r2) }
            Guard::DeleteCols => { let (_, c1, _, c2) = wb.selection(); wb.can_delete(sheet, false, c1, c2) }
            Guard::Sort => wb.sheet_allows(sheet, "sort") && wb.range_editable(sheet, wb.selection()),
            Guard::Filter => wb.sheet_allows(sheet, "autoFilter"),
            Guard::Objects => wb.sheet_allows(sheet, "objects"),
            Guard::Links => wb.sheet_allows(sheet, "insertHyperlinks"),
            Guard::Pivot => wb.sheet_allows(sheet, "pivotTables"),
            Guard::Locked => false,
        }
    }

    /// What the status note says when something is refused: `book` for the workbook's structure.
    fn refusal(book: bool) -> &'static str {
        if book {
            crate::settings::tr("工作簿结构受保护，不能添加、删除、重命名、移动或隐藏工作表。请先在「审阅」中撤销工作簿保护。", "The workbook structure is protected: sheets can't be added, deleted, renamed, moved or hidden. Unprotect the workbook on the Review tab first.")
        } else {
            crate::settings::tr("您试图更改的单元格或对象受保护，因而是只读的。若要修改，请先在「审阅」中撤销工作表保护（可能需要密码）。", "The cell or object you're trying to change is protected and therefore read-only. To change it, unprotect the sheet on the Review tab (you might need a password).")
        }
    }

    /// The status note is a refusal: whether by the workbook's structure.
    pub(super) fn refused(&self) -> Option<bool> { let n = self.note.as_ref()?; [true, false].into_iter().find(|&book| n.as_ref() == Self::refusal(book)) }

    /// The status note, unless it refuses for a protection there isn't any more (or not on this sheet).
    pub(super) fn current_note(&self) -> Option<&SharedString> {
        self.note.as_ref().filter(|_| match self.refused() { Some(true) => self.wb.structure_locked(), Some(false) => self.wb.is_sheet_protected(self.sheet()), None => true })
    }

    /// Whether `g` is refused; says why in the status note.
    pub fn refuse(&mut self, g: Guard, cx: &mut Context<Self>) -> bool {
        if self.allowed(g) { return false }
        self.note = Some(Self::refusal(g == Guard::Structure).into());
        cx.notify();
        true
    }

    /// Whether changing `rect` is refused (fill handle, drop targets).
    pub fn refuse_area(&mut self, rect: (i32, i32, i32, i32), cx: &mut Context<Self>) -> bool {
        if self.wb.range_editable(self.sheet(), rect) { return false }
        self.refuse(Guard::Locked, cx)
    }

    /// 锁定单元格: lock or unlock the selection (hidden-formula flag kept).
    /// Not while the sheet is protected, even one that allows formatting:
    /// unlocking would open the cells it protects.
    pub fn toggle_cell_lock(&mut self, cx: &mut Context<Self>) {
        if self.refuse(Guard::Locked, cx) { return }
        let (sheet, (r, c)) = (self.sheet(), self.cursor());
        let now = self.wb.cell_lock(sheet, r, c);
        self.wb.set_cell_lock(sheet, self.wb.selection(), CellLock { locked: !now.locked, hidden: now.hidden });
        self.changed(cx);
    }
    pub fn cursor_locked(&self) -> bool { let (r, c) = self.cursor(); self.wb.cell_lock(self.sheet(), r, c).locked }

    /// 保护工作表 / 撤销工作表保护 (and the same for the workbook).
    pub fn toggle_protection(&mut self, book: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.dlg.is_some() { return }
        if !self.settle(cx) { return }
        let sheet = self.sheet();
        let (on, has_password) = if book { let p = self.wb.book_protection(); (p.is_some(), p.is_some_and(|p| p.password.is_set())) } else { let p = self.wb.sheet_protection(sheet); (p.is_some(), p.is_some_and(|p| p.password.is_set())) };
        if on && !has_password {
            if book { self.wb.unprotect_workbook(""); } else { self.wb.unprotect_sheet(sheet, ""); }
            return self.changed(cx);
        }
        let password = self.x_field(crate::settings::tr("密码（可选）", "Password (optional)"), "", window, cx);
        password.update(cx, |f, _| f.mask = true);
        window.focus(&password.focus_handle(cx));
        self.dlg = Some(Dlg::X(if on { XDialog::Unprotect(UnprotectDialog { book, password, error: None }) } else {
            let confirm = self.x_field(crate::settings::tr("再次输入密码", "Reenter password"), "", window, cx);
            confirm.update(cx, |f, _| f.mask = true);
            XDialog::Protect(ProtectDialog { book, password, confirm, protected: SheetProtection::new("").protected, structure: true, error: None })
        }));
        cx.notify();
    }

    pub(super) fn protect_dialog(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let tr = crate::settings::tr;
        match &self.dlg {
            Some(Dlg::X(XDialog::Protect(d))) => {
                let mut body = div().flex().flex_col().gap(px(10.))
                    .child(crate::fd::row(tr("密码", "Password"), 96., crate::fd::input(&d.password).flex_1()))
                    .child(crate::fd::row(tr("确认密码", "Confirm"), 96., crate::fd::input(&d.confirm).flex_1()));
                if d.book {
                    body = body.child(crate::fd::checkbox("protect-structure", tr("结构（不能添加、删除、重命名、移动或隐藏工作表）", "Structure (sheets can't be added, deleted, renamed, moved or hidden)"), d.structure, Family::Sheet).on_click(cx.listener(|v, _, _, cx| { if let Some(Dlg::X(XDialog::Protect(d))) = &mut v.dlg { d.structure = !d.structure; } cx.notify(); })));
                } else {
                    let items = OPTIONS.iter().enumerate().map(|(i, (_, zh, en, _))| {
                        crate::fd::checkbox(("protect-opt", i), tr(zh, en), !d.protected[i], Family::Sheet).on_click(cx.listener(move |v, _, _, cx| { if let Some(Dlg::X(XDialog::Protect(d))) = &mut v.dlg { d.protected[i] = !d.protected[i]; } cx.notify(); })).into_any_element()
                    });
                    body = body.child(crate::fd::section(tr("允许此工作表的所有用户进行", "Allow all users of this worksheet to")))
                        .child(div().grid().grid_cols(2).gap_x(px(12.)).gap_y(px(4.)).children(items))
                        .child(crate::fd::hint(tr("只有取消了「锁定」的单元格可以编辑（设置单元格格式 › 保护）。这不是文件加密：要防止别人打开文件，请在「文件 › 信息」中设置打开密码。", "Only cells whose Locked box is cleared (Format Cells › Protection) stay editable. This is not encryption: to stop others opening the file, set an open password in File › Info.")));
                }
                body.children(d.error.clone().map(crate::fd::error)).into_any_element()
            }
            Some(Dlg::X(XDialog::Unprotect(d))) => div().flex().flex_col().gap(px(10.))
                .child(crate::fd::row(tr("密码", "Password"), 64., crate::fd::input(&d.password).flex_1()))
                .children(d.error.clone().map(crate::fd::error))
                .into_any_element(),
            _ => div().into_any_element(),
        }
    }

    pub(super) fn apply_protect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sheet = self.sheet();
        let wrong: SharedString = crate::settings::tr("密码不正确。请确认没有误按 Caps Lock，并注意大小写。", "The password is incorrect. Check Caps Lock and the letter case.").into();
        match &mut self.dlg {
            Some(Dlg::X(XDialog::Protect(d))) => {
                let (pw, again) = (d.password.read(cx).text.clone(), d.confirm.read(cx).text.clone());
                if pw != again { d.error = Some(crate::settings::tr("两次输入的密码不一致。", "The passwords don't match.").into()); return cx.notify() }
                let (book, protected, structure) = (d.book, d.protected, d.structure);
                if book { self.wb.protect_workbook(&pw, structure, false) } else { self.wb.protect_sheet(sheet, &pw, protected) }
            }
            Some(Dlg::X(XDialog::Unprotect(d))) => {
                let pw = d.password.read(cx).text.clone();
                let ok = if d.book { self.wb.unprotect_workbook(&pw) } else { self.wb.unprotect_sheet(sheet, &pw) };
                if !ok { d.error = Some(wrong); return cx.notify() }
            }
            _ => return,
        }
        self.close_dlg(window, cx);
        self.changed(cx);
    }
}

/// Which protection check a Ribbon command needs (menus whose entries mix
/// kinds check in the methods they call).
fn guard_of(id: &str) -> Option<Guard> {
    Some(match id {
        "sh-paste" | "sh-cut" | "sh-split" | "sh-dedupe" => Guard::Cells,
        "sh-insert-function" | "sh-sum" | "sh-f-sum" | "sh-f-avg" | "sh-f-count" | "sh-f-max" | "sh-f-min" => Guard::Cell,
        "sh-b" | "sh-i" | "sh-u" | "sh-s" | "sh-grow" | "sh-shrink" | "sh-border" | "sh-fill" | "sh-color" | "sh-wrap" | "sh-align-more" | "sh-format-cells" | "sh-brush" | "sh-clear"
        | "sh-al" | "sh-ac" | "sh-ar" | "sh-vt" | "sh-vm" | "sh-vb" | "sh-cny" | "sh-pct" | "sh-thou" | "sh-cell-styles" => Guard::Format,
        "sh-merge" | "sh-cf" | "sh-cf-manager" | "sh-cf-clear" | "sh-data-validation" | "sh-data-validation-clear"
        | "sh-group" | "sh-ungroup" | "sh-subtotal" | "sh-show-detail" | "sh-hide-detail" | "sh-clear-outline"
        | "sh-table" | "sh-table-format" | "sh-table-resize" | "sh-table-convert" | "sh-table-style" | "sh-table-header-filter" | "sh-table-totals"
        | "sh-table-row-bands" | "sh-table-col-bands" | "sh-table-first-col" | "sh-table-last-col"
        | "sh-spark-line" | "sh-spark-column" | "sh-spark-winloss" | "sh-spark-to-line" | "sh-spark-to-column" | "sh-spark-to-winloss" | "sh-spark-high" | "sh-spark-low"
        | "sh-spark-negative" | "sh-spark-first" | "sh-spark-last" | "sh-spark-markers" | "sh-spark-color" | "sh-spark-marker-color" | "sh-spark-clear" | "sh-lock-cells" => Guard::Locked,
        "sh-ins-row" | "sh-ins-row2" => Guard::InsertRows,
        "sh-ins-col" | "sh-ins-col2" => Guard::InsertCols,
        "sh-del-row" => Guard::DeleteRows,
        "sh-del-col" => Guard::DeleteCols,
        "sh-row-height" | "sh-fit-rows" => Guard::FormatRows,
        "sh-col-width" | "sh-fit-cols" => Guard::FormatCols,
        "sh-sort-asc" | "sh-asc" | "sh-desc" | "sh-sort-custom" => Guard::Sort,
        "sh-autofilter" | "sh-filter" | "sh-filter-clear" | "sh-adv-filter" => Guard::Filter,
        "sh-what-if" => Guard::Cells,
        "sh-slicer" | "sh-slicer-delete" | "sh-picture" | "sh-shapes" | "sh-textbox" | "sh-chart" | "sh-chart-edit" | "sh-shape-fill" | "sh-shape-line" | "sh-shape-text" | "sh-shape-delete" | "sh-comment-insert" | "sh-comment" | "sh-comment-delete" => Guard::Objects,
        "sh-link" | "sh-link-remove" => Guard::Links,
        "sh-pivot" | "sh-pivot-edit" | "sh-pivot-refresh" => Guard::Pivot,
        "sh-new-sheet" | "sh-rename-sheet" | "sh-del-sheet" | "sh-move-sheet" | "sh-hide-sheet" | "sh-unhide-sheet" | "sh-tab-color" => Guard::Structure,
        _ => return None,
    })
}

fn guard_cmd(cmd: &mut Cmd<SheetView>) {
    let Some(g) = guard_of(cmd.id) else { return };
    let run = cmd.run.clone();
    cmd.run = Rc::new(move |v, n, w, cx| if !v.refuse(g, cx) { run(v, n, w, cx) });
    let enabled = cmd.enabled.clone();
    cmd.enabled = Some(Rc::new(move |v| v.allowed(g) && enabled.as_ref().is_none_or(|e| e(v))));
}

fn guard_ctl(c: &mut Ctl<SheetView>) {
    match c {
        Ctl::Big(cmd) | Ctl::Small(cmd) | Ctl::Icon(cmd) | Ctl::Menu { cmd, .. } => guard_cmd(cmd),
        Ctl::Col(v) | Ctl::Row(v) => v.iter_mut().for_each(guard_ctl),
        Ctl::Custom { .. } | Ctl::Combo { .. } => {}
    }
}

/// Grey out and refuse what protection forbids, Ribbon-wide.
pub(super) fn guard_ribbon(r: &mut Ribbon<SheetView>) {
    for t in &mut r.tabs { for g in &mut t.groups { g.ctls.iter_mut().for_each(guard_ctl) } }
}

#[cfg(test)]
mod tests {
    use super::SheetView;
    use gpui::{Focusable as _, Modifiers, TestAppContext, px, size};
    use pureoffice_sheet::Workbook;
    use pureoffice_sheet::protection::CellLock;

    fn cell(v: &SheetView, r: i32, c: i32) -> String { v.wb.model.get_cell_content(0, r, c).unwrap_or_default() }

    #[gpui::test]
    fn protected_sheet_refuses_locked_cells_until_unprotected(cx: &mut TestAppContext) {
        cx.update(crate::input::bind_keys); cx.update(super::super::bind_keys);
        let mut wb = Workbook::new("prot");
        wb.fill(0, &[vec!["keep".into(), "=1+1".into()]]).unwrap();
        wb.set_cell_lock(0, (2, 1, 2, 1), CellLock { locked: false, hidden: false });
        wb.set_cell_lock(0, (1, 2, 1, 2), CellLock { locked: true, hidden: true });
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(wb, None, "prot".into(), window, cx));
        cx.simulate_resize(size(px(1200.), px(800.)));
        cx.update(|window, app| view.update(app, |v, cx| { window.focus(&v.field.focus_handle(cx)); v.toggle_protection(false, window, cx); }));
        cx.update(|window, app| window.draw(app).clear());
        cx.simulate_input("pw");
        cx.update(|window, app| view.update(app, |v, cx| { let Some(super::Dlg::X(super::XDialog::Protect(d))) = &v.dlg else { panic!() }; window.focus(&d.confirm.focus_handle(cx)); }));
        cx.simulate_input("pw");
        let ok = cx.debug_bounds("sheet-dialog-confirm").unwrap();
        cx.simulate_click(ok.center(), Modifiers::default());
        view.update(cx, |v, _| { assert!(v.dlg.is_none() && v.wb.is_sheet_protected(0)); assert!(v.wb.formula_hidden(0, 1, 2)); });
        cx.update(|window, app| view.update(app, |v, cx| window.focus(&v.field.focus_handle(cx))));
        // A1 is locked: typing is refused and the note says why.
        cx.simulate_input("x");
        cx.simulate_keystrokes("enter");
        view.update(cx, |v, cx| { assert_eq!(cell(v, 1, 1), "keep"); assert!(v.note.is_some()); v.note = None; v.clear_contents(cx); assert_eq!(cell(v, 1, 1), "keep"); v.toggle_style("font.b", |s| s.font.b, cx); assert!(!v.active_style().font.b); v.insert_rows(cx); assert_eq!(cell(v, 1, 1), "keep"); });
        // Enter moved on to A2, which is unlocked.
        cx.simulate_input("new");
        cx.simulate_keystrokes("enter");
        view.update(cx, |v, _| assert_eq!(cell(v, 2, 1), "new"));
        // The Ribbon greys formatting out.
        view.update(cx, |v, _| { let r = super::super::ribbon::ribbon(); let bold = r.commands().into_iter().find(|c| c.id == "sh-b").unwrap(); assert!(!(bold.enabled.unwrap())(v)); });
        // So are 格式 › 行高 / 列宽 / 最适合的…, which are menu items, not guarded commands.
        cx.update(|window, app| view.update(app, |v, cx| {
            let width = v.wb.model.get_column_width(0, 1).unwrap();
            v.open_size(true, window, cx);
            assert!(v.dlg.is_none() && v.note.is_some());
            v.open_size(false, window, cx);
            assert!(v.dlg.is_none());
            v.autofit(false, window, cx);
            assert_eq!(v.wb.model.get_column_width(0, 1).unwrap(), width);
            v.note = None;
        }));
        // Wrong password keeps it protected; the right one lifts it.
        cx.update(|window, app| view.update(app, |v, cx| v.toggle_protection(false, window, cx)));
        cx.update(|window, app| window.draw(app).clear());
        cx.simulate_input("bad");
        cx.simulate_keystrokes("enter");
        view.update(cx, |v, _| { assert!(v.dlg.is_some() && v.wb.is_sheet_protected(0)); });
        cx.update(|_, app| view.update(app, |v, cx| { let Some(super::Dlg::X(super::XDialog::Unprotect(d))) = &v.dlg else { panic!() }; d.password.update(cx, |f, cx| f.set_text("pw", cx)); }));
        // The refusal in the status bar goes with the protection.
        view.update(cx, |v, cx| { assert!(v.refuse(super::Guard::Cells, cx)); let note = v.note.clone().unwrap(); assert!(crate::office::DocView::status_items(v, cx).contains(&note)); });
        cx.simulate_keystrokes("enter");
        view.update(cx, |v, cx| { assert!(v.dlg.is_none() && !v.wb.is_sheet_protected(0)); assert!(v.note.is_none()); v.undo(cx); assert!(v.wb.is_sheet_protected(0)); });
        // Nor is it shown on a sheet that isn't protected.
        view.update(cx, |v, cx| {
            assert!(v.refuse(super::Guard::Cells, cx));
            v.add_sheet(cx);
            assert_eq!(v.sheet(), 1);
            v.note = Some(SheetView::refusal(false).into());
            assert!(v.current_note().is_none() && !crate::office::DocView::status_items(v, cx).contains(v.note.as_ref().unwrap()));
        });
    }

    #[gpui::test]
    fn workbook_structure_blocks_sheet_changes_and_format_tab_unlocks(cx: &mut TestAppContext) {
        cx.update(crate::input::bind_keys); cx.update(super::super::bind_keys);
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(Workbook::new("book"), None, "book".into(), window, cx));
        cx.simulate_resize(size(px(1200.), px(800.)));
        cx.update(|window, app| view.update(app, |v, cx| v.toggle_protection(true, window, cx)));
        cx.update(|window, app| window.draw(app).clear());
        let ok = cx.debug_bounds("sheet-dialog-confirm").unwrap();
        cx.simulate_click(ok.center(), Modifiers::default());
        view.update(cx, |v, cx| {
            assert!(v.wb.structure_locked());
            v.add_sheet(cx);
            assert_eq!(v.wb.sheet_names().len(), 1);
            assert!(v.note.is_some());
        });
        // 设置单元格格式 › 保护 clears 锁定 for the selection.
        cx.update(|window, app| view.update(app, |v, cx| { v.select((2, 2), (3, 3), cx); v.open_format_cells(5, window, cx); }));
        cx.update(|window, app| window.draw(app).clear());
        cx.update(|_, app| view.update(app, |v, _| { let Some(super::Dlg::Format(d)) = &mut v.dlg else { panic!() }; assert_eq!(d.tab, 5); d.lock.locked = false; }));
        let ok = cx.debug_bounds("sheet-dialog-confirm").unwrap();
        cx.simulate_click(ok.center(), Modifiers::default());
        view.update(cx, |v, cx| {
            assert!(!v.wb.cell_lock(0, 3, 3).locked && v.wb.cell_lock(0, 1, 1).locked);
            v.undo(cx);
            assert!(v.wb.cell_lock(0, 3, 3).locked);
            // Toggle from the Review tab.
            v.toggle_cell_lock(cx);
            assert!(!v.wb.cell_lock(0, 2, 2).locked);
        });
    }

    #[gpui::test]
    fn deleting_a_row_or_column_spares_the_locked_cells_in_it(cx: &mut TestAppContext) {
        let mut wb = Workbook::new("del");
        wb.fill(0, &[vec!["open".into(), "locked".into()], vec!["locked".into(), "locked".into()], vec!["open".into(), "open".into()]]).unwrap();
        let open = CellLock { locked: false, hidden: false };
        wb.set_cell_lock(0, (1, 1, 1, 1), open);
        wb.set_cell_lock(0, (3, 1, 3, 16_384), open);
        // Protected, but deleting rows and columns allowed.
        let mut protected = pureoffice_sheet::protection::SheetProtection::new("").protected;
        for (i, o) in pureoffice_sheet::protection::OPTIONS.iter().enumerate() { if o.0.starts_with("delete") { protected[i] = false; } }
        wb.protect_sheet(0, "", protected);
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(wb, None, "del".into(), window, cx));
        view.update(cx, |v, cx| {
            v.select((1, 1), (1, 1), cx);
            v.delete_rows(cx); v.delete_cols(cx);
            assert_eq!((cell(v, 1, 1), cell(v, 1, 2), cell(v, 2, 1)), ("open".into(), "locked".into(), "locked".into()));
            assert!(v.note.take().is_some());
            v.select((3, 1), (3, 1), cx);
            v.delete_rows(cx);
            assert_eq!((cell(v, 3, 1), cell(v, 2, 2)), (String::new(), "locked".into()));
        });
    }

    #[gpui::test]
    fn pasting_past_the_unlocked_cells_says_why_not(cx: &mut TestAppContext) {
        cx.update(crate::input::bind_keys); cx.update(super::super::bind_keys);
        let mut wb = Workbook::new("paste");
        wb.fill(0, &[vec!["free".into(), "keep".into()], vec!["1".into(), "2".into()]]).unwrap();
        wb.set_cell_lock(0, (1, 1, 1, 1), CellLock { locked: false, hidden: false });
        wb.protect_sheet(0, "", pureoffice_sheet::protection::SheetProtection::new("").protected);
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(wb, None, "paste".into(), window, cx));
        view.update(cx, |v, cx| {
            v.wb.select((2, 1), (2, 2));
            v.clip = v.wb.copy().map(|c| (c, false));
            v.select((1, 1), (1, 1), cx);
            v.paste_part(true, false, false, cx);
            assert!(v.note.as_ref().is_some_and(|n| *n != pureoffice_sheet::protection::LOCKED));
            assert_eq!([1, 2].map(|c| v.wb.model.get_cell_content(0, 1, c).unwrap()), ["free", "keep"]);
        });
    }

    #[gpui::test]
    fn a_sheet_that_allows_formatting_still_keeps_its_locks(cx: &mut TestAppContext) {
        cx.update(crate::input::bind_keys); cx.update(super::super::bind_keys);
        let mut wb = Workbook::new("fmt");
        wb.fill(0, &[vec!["keep".into()]]).unwrap();
        // Protected, but 设置单元格格式 allowed.
        let mut protected = pureoffice_sheet::protection::SheetProtection::new("").protected;
        protected[2] = false;
        wb.protect_sheet(0, "", protected);
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(wb, None, "fmt".into(), window, cx));
        cx.simulate_resize(size(px(1200.), px(800.)));
        view.update(cx, |v, cx| {
            assert!(v.allowed(super::Guard::Format) && v.wb.cell_lock(0, 1, 1).locked);
            v.toggle_cell_lock(cx);
            assert!(v.wb.cell_lock(0, 1, 1).locked && v.note.is_some());
            let r = super::super::ribbon::ribbon();
            let lock = r.commands().into_iter().find(|c| c.id == "sh-lock-cells").unwrap();
            assert!(!(lock.enabled.unwrap())(v), "锁定单元格 greys out");
            v.note = None;
        });
        // 设置单元格格式 still opens, but its 保护 tab can't unlock.
        cx.update(|window, app| view.update(app, |v, cx| v.open_format_cells(5, window, cx)));
        cx.update(|window, app| window.draw(app).clear());
        cx.update(|_, app| view.update(app, |v, _| { let Some(super::Dlg::Format(d)) = &mut v.dlg else { panic!() }; d.lock.locked = false; }));
        let ok = cx.debug_bounds("sheet-dialog-confirm").unwrap();
        cx.simulate_click(ok.center(), Modifiers::default());
        view.update(cx, |v, cx| {
            assert!(v.dlg.is_none() && v.wb.cell_lock(0, 1, 1).locked);
            assert!(!v.wb.range_editable(0, (1, 1, 1, 1)));
            let _ = cx;
        });
    }
}
