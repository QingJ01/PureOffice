//! 超链接: the 插入超链接 dialog (⌘K), 取消超链接, ⌘-click to follow, and the
//! address card under a linked cell. Links live in IronCalc's model
//! (`pureoffice_sheet::links`), so undo and XLSX saving follow them.

use super::*;
use pureoffice_sheet::calc::types::Link;
use pureoffice_sheet::links::{address_of, parse_address, tooltip_of};

pub struct LinkDialog {
    pub sheet: u32,
    pub range: (i32, i32, i32, i32),
    pub label: Entity<TextField>,
    pub address: Entity<TextField>,
    pub tooltip: Entity<TextField>,
    /// The text the label field started with: unchanged, the cell keeps
    /// its content (a formula stays a formula).
    pub label_before: String,
    pub existing: bool,
    pub error: Option<SharedString>,
}

/// Schemes ⌘-click hands to the system; other targets (local files,
/// relative paths) are only shown.
fn openable(target: &str) -> bool {
    let t = target.trim().to_ascii_lowercase();
    ["http://", "https://", "mailto:", "ftp://"].iter().any(|p| t.starts_with(p))
}

impl SheetView {
    /// 插入超链接 / 编辑超链接 on the selection (⌘K).
    pub fn open_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.refuse(super::protect_ui::Guard::Links, cx) { return; }
        if self.dlg.is_some() { return }
        self.commit(cx);
        let sheet = self.sheet();
        let range = self.wb.selection();
        let (row, column) = self.cursor();
        let existing = self.wb.link_at(sheet, row, column);
        let label_before = self.wb.model.get_formatted_cell_value(sheet, row, column).unwrap_or_default();
        let tr = crate::settings::tr;
        let mk = |v: &mut Self, ph: &'static str, text: &str, window: &mut Window, cx: &mut Context<Self>| {
            let f = cx.new(|cx| { let mut f = TextField::new(ph, cx); f.set_text(text, cx); f });
            v._subs.push(cx.subscribe_in(&f, window, |v, _, ev: &TextFieldEvent, w, cx| match ev {
                TextFieldEvent::Submit => v.apply_link(w, cx),
                TextFieldEvent::Cancel => v.close_dlg(w, cx),
                TextFieldEvent::Changed => { if let Some(Dlg::Link(d)) = &mut v.dlg { d.error = None; } cx.notify(); }
                _ => {}
            }));
            f
        };
        let label = mk(self, tr("要显示的文字", "Text to display"), &label_before, window, cx);
        let address = mk(self, tr("网址、邮箱或 #工作表!A1", "URL, email or #Sheet!A1"), &existing.as_ref().map(address_of).unwrap_or_default(), window, cx);
        let tooltip = mk(self, tr("可选", "Optional"), existing.as_ref().and_then(tooltip_of).unwrap_or(""), window, cx);
        self.dlg = Some(Dlg::Link(LinkDialog { sheet, range, label, address: address.clone(), tooltip, label_before, existing: existing.is_some(), error: None }));
        window.focus(&address.focus_handle(cx));
        cx.notify();
    }

    pub(super) fn apply_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dlg::Link(d)) = &self.dlg else { return };
        let tr = crate::settings::tr;
        let (sheet, range) = (d.sheet, d.range);
        let address = d.address.read(cx).text.trim().to_string();
        let label = d.label.read(cx).text.clone();
        let tooltip = Some(d.tooltip.read(cx).text.trim().to_string()).filter(|t| !t.is_empty());
        let label_changed = label != d.label_before;
        let fail = |v: &mut Self, msg: &'static str, cx: &mut Context<Self>| { if let Some(Dlg::Link(d)) = &mut v.dlg { d.error = Some(msg.into()); } cx.notify(); };
        let Some(link) = parse_address(&address, tooltip) else { return fail(self, tr("请输入链接地址。", "Enter an address."), cx) };
        if let Link::Internal { location, .. } = &link && self.wb.link_destination(location, sheet).is_none() {
            return fail(self, tr("找不到这个位置：请输入单元格引用（如 Sheet1!A1）或已定义的名称。", "Location not found: enter a cell reference (like Sheet1!A1) or a defined name."), cx);
        }
        // An empty cell shows the address, as in other spreadsheets.
        let label = if label_changed && !label.trim().is_empty() { Some(label) } else if d.label_before.is_empty() { Some(address.trim_start_matches('#').to_string()) } else { None };
        match self.wb.set_link(sheet, range, link, label.as_deref()) {
            Ok(()) => { self.close_dlg(window, cx); self.changed(cx); }
            Err(e) => { if let Some(Dlg::Link(d)) = &mut self.dlg { d.error = Some(errors::tool(&e)); } cx.notify(); }
        }
    }

    /// 取消超链接: every link in the selection; text and formatting stay.
    pub fn remove_links(&mut self, cx: &mut Context<Self>) {
        if self.refuse(super::protect_ui::Guard::Links, cx) { return; }
        let sheet = self.sheet();
        match self.wb.delete_links_in(sheet, self.wb.selection()) {
            Ok(0) => { self.note = Some(crate::settings::tr("所选区域没有超链接", "No hyperlinks in the selection").into()); cx.notify(); }
            Ok(_) => self.changed(cx),
            Err(e) => { self.note = Some(errors::tool(&e)); cx.notify(); }
        }
    }

    /// Follow the link of `cell` (⌘-click or 打开超链接): web and mail
    /// addresses go to the system, places in the workbook are selected.
    pub fn follow_link(&mut self, (row, column): (i32, i32), cx: &mut Context<Self>) {
        let tr = crate::settings::tr;
        let sheet = self.sheet();
        let Some(link) = self.wb.link_at(sheet, row, column) else { self.note = Some(tr("此单元格没有超链接", "This cell has no hyperlink").into()); cx.notify(); return };
        match link {
            Link::External { target, .. } if openable(&target) => cx.open_url(target.trim()),
            Link::External { .. } => { self.note = Some(tr("只能打开网址和邮件地址的链接", "Only web and email links can be opened").into()); cx.notify(); }
            Link::Internal { location, .. } => match self.wb.link_destination(&location, sheet) {
                Some((to, r, c)) if self.wb.sheet_visible(to) => {
                    if to != sheet { let _ = self.wb.model.set_selected_sheet(to); }
                    self.select((r, c), (r, c), cx);
                }
                Some(_) => { self.note = Some(tr("链接指向隐藏的工作表", "The link points to a hidden sheet").into()); cx.notify(); }
                None => { self.note = Some(tr("找不到链接指向的位置", "The link's location no longer exists").into()); cx.notify(); }
            },
        }
    }

    /// 打开超链接 from the ribbon: the active cell's link.
    pub fn open_active_link(&mut self, cx: &mut Context<Self>) {
        let cell = self.cursor();
        self.follow_link(cell, cx);
    }

    pub(super) fn link_dialog(&self, _cx: &mut Context<Self>) -> AnyElement {
        let Some(Dlg::Link(d)) = &self.dlg else { return div().into_any_element() };
        let tr = crate::settings::tr;
        let (r1, c1, r2, c2) = d.range;
        let cells = if (r1, c1) == (r2, c2) { format!("{}{}", column_name(c1), r1) } else { format!("{}{}:{}{}", column_name(c1), r1, column_name(c2), r2) };
        div().w_full().min_w_0().flex().flex_col().gap(px(10.))
            .child(crate::fd::row(tr("单元格", "Cells"), 84., div().text_size(px(13.)).child(cells)))
            .child(crate::fd::row(tr("显示文字", "Text"), 84., crate::fd::input(&d.label)))
            .child(crate::fd::row(tr("地址", "Address"), 84., div().id("sheet-link-address").debug_selector(|| "sheet-link-address".to_string()).flex_1().child(crate::fd::input(&d.address))))
            .child(crate::fd::row(tr("屏幕提示", "ScreenTip"), 84., crate::fd::input(&d.tooltip)))
            .child(crate::fd::hint(tr("链接到本工作簿中的位置：输入 #工作表!A1 或 #名称。按住 ⌘ 单击单元格可打开链接。", "To link to a place in this workbook, type #Sheet!A1 or #Name. ⌘-click a cell to open its link.")))
            .when_some(d.error.clone(), |e, error| e.child(crate::fd::error(error)))
            .into_any_element()
    }

    /// The address card under a hovered linked cell (x0, y1 = its bottom).
    pub(super) fn link_card(&self, link: &Link, (x0, y1): (f32, f32), grid_w: f32) -> AnyElement {
        const W: f32 = 260.;
        let left = x0.min(grid_w - W - 4.).max(0.);
        let tr = crate::settings::tr;
        let what = tooltip_of(link).map(str::to_string).unwrap_or_else(|| match link { Link::External { target, .. } => target.clone(), Link::Internal { location, .. } => location.clone() });
        div().id("link-card").absolute().left(px(left)).top(px(y1 + 4.)).max_w(px(W)).overflow_hidden()
            .px(px(8.)).py(px(5.)).rounded(px(4.)).border_1().border_color(fluent::stroke()).bg(fluent::surface()).shadow_md()
            .text_size(px(12.)).line_height(px(17.)).text_color(fluent::text())
            .child(div().truncate().child(what))
            .child(div().text_color(fluent::text_secondary()).child(tr("⌘+单击以打开链接", "⌘-click to follow")))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_web_and_mail_targets_are_handed_to_the_system() {
        for t in ["https://example.com", "HTTP://a.b", "mailto:x@y.z", "ftp://h/f"] { assert!(super::openable(t), "{t}"); }
        for t in ["report.xlsx", "file:///etc/hosts", "/Applications/Calculator.app", "javascript:alert(1)", "smb://h/s"] { assert!(!super::openable(t), "{t}"); }
        let ribbon = super::super::ribbon::ribbon();
        for id in ["sh-link", "sh-link-remove", "sh-link-open"] { assert!(ribbon.infos().iter().any(|c| c.id == id), "{id}"); }
    }
}
