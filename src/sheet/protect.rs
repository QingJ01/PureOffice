use super::*;
use pureoffice_sheet::SheetProtectionOptions;

/// Worksheet protection dialog state. `bits` uses OPTION_BITS positions;
/// checked means the operation is allowed while the sheet is protected.
pub struct ProtectSheetDialog {
    pub sheet: u32,
    pub password: Entity<TextField>,
    pub confirm: Entity<TextField>,
    pub unprotect: bool,
    pub bits: u32,
    pub error: Option<SharedString>,
}

const OPTION_BITS: [(&str, &str, u32); 15] = [
    ("设置单元格格式", "Format cells", 1 << 0),
    ("设置列格式", "Format columns", 1 << 1),
    ("设置行格式", "Format rows", 1 << 2),
    ("插入列", "Insert columns", 1 << 3),
    ("插入行", "Insert rows", 1 << 4),
    ("插入超链接", "Insert hyperlinks", 1 << 5),
    ("删除列", "Delete columns", 1 << 6),
    ("删除行", "Delete rows", 1 << 7),
    ("排序", "Sort", 1 << 8),
    ("使用自动筛选", "Use AutoFilter", 1 << 9),
    ("使用数据透视表", "Use PivotTables", 1 << 10),
    ("编辑对象", "Edit objects", 1 << 11),
    ("编辑方案", "Edit scenarios", 1 << 12),
    ("选定锁定单元格", "Select locked cells", 1 << 13),
    ("选定未锁定单元格", "Select unlocked cells", 1 << 14),
];
const DEFAULT_BITS: u32 = (1 << 13) | (1 << 14);

fn options_from_bits(bits: u32) -> SheetProtectionOptions {
    let has = |bit: u32| bits & bit != 0;
    SheetProtectionOptions {
        format_cells: has(1 << 0),
        format_columns: has(1 << 1),
        format_rows: has(1 << 2),
        insert_columns: has(1 << 3),
        insert_rows: has(1 << 4),
        insert_hyperlinks: has(1 << 5),
        delete_columns: has(1 << 6),
        delete_rows: has(1 << 7),
        sort: has(1 << 8),
        auto_filter: has(1 << 9),
        pivot_tables: has(1 << 10),
        objects: has(1 << 11),
        scenarios: has(1 << 12),
        select_locked: has(1 << 13),
        select_unlocked: has(1 << 14),
        ..Default::default()
    }
}

fn bits_from_options(o: &SheetProtectionOptions) -> u32 {
    let mut bits = 0;
    for (bit, on) in [
        (1 << 0, o.format_cells), (1 << 1, o.format_columns), (1 << 2, o.format_rows), (1 << 3, o.insert_columns), (1 << 4, o.insert_rows),
        (1 << 5, o.insert_hyperlinks), (1 << 6, o.delete_columns), (1 << 7, o.delete_rows), (1 << 8, o.sort), (1 << 9, o.auto_filter),
        (1 << 10, o.pivot_tables), (1 << 11, o.objects), (1 << 12, o.scenarios), (1 << 13, o.select_locked), (1 << 14, o.select_unlocked),
    ] {
        if on { bits |= bit; }
    }
    bits
}

impl SheetView {
    /// Ribbon 保护工作表: protect an unprotected sheet, or start the
    /// unprotect flow for a protected one.
    pub fn open_sheet_protection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dlg.is_some() { return; }
        self.commit(cx);
        let sheet = self.sheet();
        let current = self.wb.sheet_protection(sheet);
        if current.active() && current.legacy_password.is_none() && current.modern_password.is_none() {
            let _ = self.wb.unprotect_sheet(sheet, "");
            self.note = Some(crate::settings::tr("已取消工作表保护", "Sheet protection removed").into());
            self.changed(cx);
            return;
        }
        let password = cx.new(|cx| {
            let mut field = TextField::new(crate::settings::tr("密码（可留空）", "Password (optional)"), cx);
            field.mask = true;
            field
        });
        let confirm = cx.new(|cx| {
            let mut field = TextField::new(crate::settings::tr("确认密码", "Confirm password"), cx);
            field.mask = true;
            field
        });
        for field in [&password, &confirm] {
            let sub = cx.subscribe_in(field, window, |v, _, ev: &TextFieldEvent, window, cx| match ev {
                TextFieldEvent::Submit => v.apply_sheet_protection(window, cx),
                TextFieldEvent::Cancel => v.close_dlg(window, cx),
                TextFieldEvent::Changed => {
                    if let Some(Dlg::ProtectSheet(d)) = &mut v.dlg { d.error = None; }
                    cx.notify();
                }
                _ => {}
            });
            self._subs.push(sub);
        }
        let bits = if current.active() { bits_from_options(&current.options) } else { DEFAULT_BITS };
        self.dlg = Some(Dlg::ProtectSheet(ProtectSheetDialog { sheet, password: password.clone(), confirm, unprotect: current.active(), bits, error: None }));
        window.focus(&password.focus_handle(cx));
        cx.notify();
    }

    pub(super) fn apply_sheet_protection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dlg::ProtectSheet(d)) = &self.dlg else { return };
        let (sheet, password, confirm, unprotect, bits) = (d.sheet, d.password.read(cx).text.clone(), d.confirm.read(cx).text.clone(), d.unprotect, d.bits);
        if unprotect {
            match self.wb.unprotect_sheet(sheet, &password) {
                Ok(true) => {
                    self.close_dlg(window, cx);
                    self.note = Some(crate::settings::tr("已取消工作表保护", "Sheet protection removed").into());
                    self.changed(cx);
                }
                Ok(false) => {
                    if let Some(Dlg::ProtectSheet(d)) = &mut self.dlg { d.error = Some(crate::settings::tr("密码不正确。", "The password is incorrect.").into()); }
                    cx.notify();
                }
                Err(e) => {
                    if let Some(Dlg::ProtectSheet(d)) = &mut self.dlg { d.error = Some(e.into()); }
                    cx.notify();
                }
            }
        } else {
            if password != confirm {
                if let Some(Dlg::ProtectSheet(d)) = &mut self.dlg { d.error = Some(crate::settings::tr("两次输入的密码不一致。", "The passwords do not match.").into()); }
                cx.notify();
                return;
            }
            match self.wb.protect_sheet(sheet, &password, options_from_bits(bits)) {
                Ok(()) => {
                    self.close_dlg(window, cx);
                    self.note = Some(crate::settings::tr("工作表已保护", "Sheet protected").into());
                    self.changed(cx);
                }
                Err(e) => {
                    if let Some(Dlg::ProtectSheet(d)) = &mut self.dlg { d.error = Some(e.into()); }
                    cx.notify();
                }
            }
        }
    }

    pub(super) fn protect_sheet_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(Dlg::ProtectSheet(d)) = &self.dlg else { return div().into_any_element() };
        let mut body = div().w_full().min_w_0().flex().flex_col().gap(px(12.))
            .child(crate::fd::row(crate::settings::tr("密码", "Password"), 70., crate::fd::input(&d.password)));
        if !d.unprotect {
            body = body.child(crate::fd::row(crate::settings::tr("确认密码", "Confirm password"), 70., crate::fd::input(&d.confirm)));
            let boxes = OPTION_BITS.iter().enumerate().map(|(i, (zh, en, bit))| {
                let bit = *bit;
                crate::fd::checkbox(("sheet-protect-opt", i), crate::settings::tr(zh, en), d.bits & bit != 0, Family::Sheet)
                    .on_click(cx.listener(move |v, _, _, cx| {
                        if let Some(Dlg::ProtectSheet(d)) = &mut v.dlg { d.bits ^= bit; }
                        cx.notify();
                    }))
                    .into_any_element()
            }).collect::<Vec<_>>();
            body = body.child(crate::fd::section(crate::settings::tr("允许此工作表的所有用户进行", "Allow all users of this worksheet to")))
                .child(div().flex().flex_col().gap(px(4.)).children(boxes));
        } else {
            body = body.child(crate::fd::hint(crate::settings::tr("输入保护工作表时使用的密码；未设置密码可直接确定。", "Enter the password used to protect the sheet; leave empty when none was set.")));
        }
        body.when_some(d.error.clone(), |e, error| e.child(crate::fd::error(error))).into_any_element()
    }

    /// Format Cells › Protection in Excel: toggle the active cell's locked
    /// bit. It only takes effect once the sheet is protected.
    pub fn toggle_cell_locked(&mut self, cx: &mut Context<Self>) {
        let on = self.active_style().locked;
        self.set_style("protection.locked", if on { "false" } else { "true" }, cx);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn default_options_match_excel() {
        let options = super::options_from_bits(super::DEFAULT_BITS);
        assert!(options.select_locked);
        assert!(options.select_unlocked);
        assert!(!options.format_cells);
        assert!(!options.insert_rows);
        assert!(!options.objects);
    }
}
