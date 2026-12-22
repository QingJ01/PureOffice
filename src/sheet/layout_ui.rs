//! 页面布局 tab: orientation, paper, 打印区域, 分隔符, 打印标题 and 页眉页脚
//! (one dialog), 调整为合适大小 and the sheet's print options. Everything
//! lands in the engine (`pureoffice_sheet::printing`) as one undo step.

use super::*;
use super::ext::XDialog;
use pureoffice_sheet::printing::{parse_areas, parse_ref, split_sections, join_sections};

pub struct PrintSetupDialog {
    area: Entity<TextField>,
    rows: Entity<TextField>,
    cols: Entity<TextField>,
    /// 页眉 left/centre/right, then 页脚.
    sections: Vec<Entity<TextField>>,
    /// The section a code chip goes into.
    last: usize,
    error: Option<SharedString>,
}

/// `$1:$2`-style text for a title band.
fn band_text(rows: bool, b: Option<(i32, i32)>) -> String {
    match b { None => String::new(), Some((a, z)) if rows => format!("${a}:${z}"), Some((a, z)) => format!("${}:${}", column_name(a), column_name(z)) }
}

impl SheetView {
    fn edit_setup(&mut self, f: impl FnOnce(&mut pureoffice_sheet::PageSetup), cx: &mut Context<Self>) {
        let sheet = self.sheet();
        let mut ps = self.wb.page_setup(sheet);
        f(&mut ps);
        self.wb.set_page_setup(sheet, ps);
        self.changed(cx);
    }

    pub fn set_landscape(&mut self, on: bool, cx: &mut Context<Self>) { self.edit_setup(|p| p.landscape = on, cx) }
    pub fn set_paper(&mut self, paper: i32, cx: &mut Context<Self>) { self.edit_setup(|p| p.paper = paper, cx) }
    pub fn print_landscape(&self) -> bool { self.wb.page_setup(self.sheet()).landscape }

    /// 调整为合适大小: `None` pages is 自动; both automatic falls back to
    /// the zoom percentage.
    pub fn set_fit(&mut self, wide: bool, pages: Option<i32>, cx: &mut Context<Self>) {
        self.edit_setup(|p| {
            let (w, h) = if p.fit { (p.fit_w, p.fit_h) } else { (0, 0) };
            let (w, h) = if wide { (pages.unwrap_or(0), h) } else { (w, pages.unwrap_or(0)) };
            p.fit = w > 0 || h > 0;
            p.fit_w = w;
            p.fit_h = h;
        }, cx)
    }
    pub fn fit_pages(&self, wide: bool) -> Option<i32> { let p = self.wb.page_setup(self.sheet()); if !p.fit { return None } Some(if wide { p.fit_w } else { p.fit_h }).filter(|n| *n > 0) }
    pub fn set_print_scale(&mut self, pct: i32, cx: &mut Context<Self>) { self.edit_setup(|p| { p.fit = false; p.scale = pct; }, cx) }
    pub fn toggle_print_option(&mut self, headings: bool, cx: &mut Context<Self>) { self.edit_setup(|p| if headings { p.headings = !p.headings } else { p.grid = !p.grid }, cx) }

    /// 设置打印区域 from the selection / 取消打印区域.
    pub fn set_print_area_here(&mut self, clear: bool, cx: &mut Context<Self>) {
        let sheet = self.sheet();
        let area = (!clear).then(|| self.wb.selection());
        match self.wb.set_print_area(sheet, area) { Ok(()) => self.changed(cx), Err(e) => { self.note = Some(e.into()); cx.notify(); } }
    }

    /// 插入分页符 / 删除分页符 at the active cell, 重设所有分页符.
    pub fn page_break(&mut self, op: u8, cx: &mut Context<Self>) {
        let (sheet, (r, c)) = (self.sheet(), self.cursor());
        match op { 0 => self.wb.insert_page_break(sheet, r, c), 1 => { self.wb.remove_page_break(sheet, r, c); } _ => self.wb.reset_page_breaks(sheet) }
        self.changed(cx);
    }

    /// 打印标题 / 页眉页脚: one dialog for the sheet's print layout.
    pub fn open_print_setup(&mut self, header: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.dlg.is_some() { return }
        if !self.settle(cx) { return }
        let sheet = self.sheet();
        let name = self.wb.sheet_name(sheet).unwrap_or_default();
        let area = self.wb.print_area(sheet).iter().map(|a| pureoffice_sheet::printing::abs_ref(&name, *a)).map(|s| s.rsplit('!').next().unwrap_or_default().to_string()).collect::<Vec<_>>().join(",");
        let (tr, tc) = self.wb.print_titles(sheet);
        let hf = self.wb.header_footer(sheet);
        let area = self.x_field("例如 $A$1:$F$40", &area, window, cx);
        let rows = self.x_field("$1:$1", &band_text(true, tr), window, cx);
        let cols = self.x_field("$A:$A", &band_text(false, tc), window, cx);
        let sections: Vec<_> = hf.header.iter().chain(&hf.footer).cloned().collect::<Vec<_>>().into_iter().map(|t| self.x_field("", &t, window, cx)).collect();
        window.focus(&if header { &sections[1] } else { &rows }.focus_handle(cx));
        self.dlg = Some(Dlg::X(XDialog::PrintSetup(PrintSetupDialog { area, rows, cols, sections, last: 1, error: None })));
        cx.notify();
    }

    pub(super) fn print_setup_dialog(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(Dlg::X(XDialog::PrintSetup(d))) = &self.dlg else { return div().into_any_element() };
        let tr = crate::settings::tr;
        let row = |zh, en, f: &Entity<TextField>| crate::fd::row(tr(zh, en), 96., crate::fd::input(f).flex_1()).into_any_element();
        let sections = |base: usize| div().flex().gap(px(8.)).children(["左", "中", "右"].iter().zip(["Left", "Center", "Right"]).enumerate().map(|(i, (zh, en))| div().flex_1().min_w_0().child(crate::fd::field(tr(zh, en), crate::fd::input(&d.sections[base + i]))).into_any_element()));
        let codes = div().flex().flex_wrap().gap(px(6.)).children([("页码", "Page", "&P"), ("总页数", "Pages", "&N"), ("日期", "Date", "&D"), ("时间", "Time", "&T"), ("文件名", "File", "&F"), ("工作表名", "Sheet", "&A")].into_iter().enumerate().map(|(i, (zh, en, code))| {
            crate::fd::chip(("hf-code", i), tr(zh, en), false, Family::Sheet).debug_selector(move || format!("hf-code-{i}")).on_click(cx.listener(move |v, _, window, cx| {
                if let Some(Dlg::X(XDialog::PrintSetup(d))) = &mut v.dlg {
                    if let Some(i) = d.sections.iter().position(|f| f.focus_handle(cx).is_focused(window)) { d.last = i; }
                    let f = d.sections[d.last].clone();
                    f.update(cx, |f, cx| { let t = format!("{}{code}", f.text); f.set_text(&t, cx) });
                }
                cx.notify();
            })).into_any_element()
        }));
        // The file's own first / even pages print theirs, not what is typed here.
        let hf = self.wb.header_footer(self.sheet());
        let apart = match (hf.first.is_some(), hf.even.is_some()) {
            (true, true) => Some(tr("首页和偶数页使用文件里另设的页眉页脚，这里的内容只用于其余奇数页。", "The first page and even pages use their own header and footer from the file; these apply to the other odd pages.")),
            (true, false) => Some(tr("首页使用文件里另设的页眉页脚，这里的内容用于其余各页。", "The first page uses its own header and footer from the file; these apply to the other pages.")),
            (false, true) => Some(tr("偶数页使用文件里另设的页眉页脚，这里的内容只用于奇数页。", "Even pages use their own header and footer from the file; these apply to odd pages.")),
            _ => None,
        };
        div().flex().flex_col().gap(px(10.))
            .child(crate::fd::section(tr("打印区域", "Print area")))
            .child(row("打印区域", "Print area", &d.area))
            .child(crate::fd::section(tr("打印标题", "Print titles")))
            .child(row("顶端标题行", "Rows to repeat at top", &d.rows))
            .child(row("左端标题列", "Columns to repeat at left", &d.cols))
            .child(crate::fd::hint(tr("留空表示不设置。标题行列会在每一页重复打印。", "Leave blank for none. Title rows and columns repeat on every page.")))
            .child(crate::fd::section(tr("页眉", "Header"))).child(sections(0))
            .child(crate::fd::section(tr("页脚", "Footer"))).child(sections(3))
            .child(crate::fd::field(tr("插入到当前位置", "Insert into the focused box"), codes))
            .children(apart.map(crate::fd::hint))
            .children(d.error.clone().map(crate::fd::error))
            .into_any_element()
    }

    pub(super) fn apply_print_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dlg::X(XDialog::PrintSetup(d))) = &self.dlg else { return };
        let text = |f: &Entity<TextField>| f.read(cx).text.trim().to_string();
        let (area, rows, cols) = (text(&d.area), text(&d.rows), text(&d.cols));
        let sections: Vec<String> = d.sections.iter().map(|f| f.read(cx).text.clone()).collect();
        let bad = |zh: &'static str, en: &'static str| -> SharedString { crate::settings::tr(zh, en).into() };
        let parsed = (|| -> Result<_, SharedString> {
            let area = if area.is_empty() { vec![] } else { parse_areas(&area).ok_or_else(|| bad("打印区域不是有效的区域", "The print area is not a valid range"))? };
            let rows = if rows.is_empty() { None } else { let r = parse_ref(&rows).filter(|r| r.1 == 1 && r.3 == 16_384).ok_or_else(|| bad("顶端标题行应写成 $1:$2 这样的整行引用", "Rows to repeat must be whole rows like $1:$2"))?; Some((r.0, r.2)) };
            let cols = if cols.is_empty() { None } else { let c = parse_ref(&cols).filter(|c| c.0 == 1 && c.2 == 1_048_576).ok_or_else(|| bad("左端标题列应写成 $A:$B 这样的整列引用", "Columns to repeat must be whole columns like $A:$B"))?; Some((c.1, c.3)) };
            Ok((area, rows, cols))
        })();
        let (area, rows, cols) = match parsed { Ok(p) => p, Err(e) => { if let Some(Dlg::X(XDialog::PrintSetup(d))) = &mut self.dlg { d.error = Some(e); } cx.notify(); return } };
        let sheet = self.sheet();
        // Round-trip each section through the codec so stray `&L` text stays put.
        let section = |i: usize| split_sections(&join_sections(&[String::new(), sections[i].clone(), String::new()]))[1].clone();
        let (header, footer) = ([section(0), section(1), section(2)], [section(3), section(4), section(5)]);
        // Names that didn't change stay as they are.
        let result = if area == self.wb.print_area(sheet) { Ok(()) } else { self.wb.set_print_area(sheet, area) }
            .and_then(|_| if (rows, cols) == self.wb.print_titles(sheet) { Ok(()) } else { self.wb.set_print_titles(sheet, rows, cols) });
        if let Err(e) = result { if let Some(Dlg::X(XDialog::PrintSetup(d))) = &mut self.dlg { d.error = Some(e.into()); } cx.notify(); return }
        self.wb.set_header_footer(sheet, header, footer);
        self.close_dlg(window, cx);
        self.changed(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::SheetView;
    use gpui::{Focusable as _, Modifiers, TestAppContext, px, size};
    use pureoffice_sheet::Workbook;

    #[gpui::test]
    fn print_setup_dialog_sets_area_titles_and_header(cx: &mut TestAppContext) {
        cx.update(crate::input::bind_keys); cx.update(super::super::bind_keys);
        let mut wb = Workbook::new("layout");
        wb.fill(0, &[vec!["a".into()]]).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(wb, None, "layout".into(), window, cx));
        cx.simulate_resize(size(px(1000.), px(900.)));
        cx.update(|window, app| view.update(app, |v, cx| { window.focus(&v.field.focus_handle(cx)); v.open_print_setup(false, window, cx); }));
        cx.update(|window, app| window.draw(app).clear());
        cx.simulate_input("$1:$2");
        cx.update(|window, app| view.update(app, |v, cx| { let Some(super::Dlg::X(super::XDialog::PrintSetup(d))) = &v.dlg else { panic!() }; d.area.update(cx, |f, cx| f.set_text("A1:C30", cx)); window.focus(&d.sections[4].focus_handle(cx)); }));
        cx.update(|window, app| window.draw(app).clear());
        cx.simulate_input("第 ");
        let chip = cx.debug_bounds("hf-code-0").unwrap();
        cx.simulate_click(chip.center(), Modifiers::default());
        let ok = cx.debug_bounds("sheet-dialog-confirm").unwrap();
        cx.simulate_click(ok.center(), Modifiers::default());
        view.update(cx, |v, cx| {
            assert!(v.dlg.is_none());
            assert_eq!(v.wb.print_area(0), vec![(1, 1, 30, 3)]);
            assert_eq!(v.wb.print_titles(0), (Some((1, 2)), None));
            assert_eq!(v.wb.header_footer(0).footer[1], "第 &P", "{:?}", v.wb.header_footer(0));
            v.undo(cx);
            assert!(v.wb.print_area(0).is_empty() && v.wb.header_footer(0).is_empty());
            v.set_fit(true, Some(1), cx);
            assert!(v.wb.page_setup(0).fit && v.fit_pages(true) == Some(1) && v.fit_pages(false).is_none());
            v.set_print_scale(75, cx);
            assert!(!v.wb.page_setup(0).fit && v.wb.page_setup(0).scale == 75);
            v.page_break(0, cx);
        });
    }

    #[gpui::test]
    fn several_print_areas_survive_the_dialog(cx: &mut TestAppContext) {
        let mut wb = Workbook::new("areas");
        wb.set_print_area(0, [(1, 1, 2, 2), (1, 4, 2, 5)]).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(wb, None, "areas".into(), window, cx));
        let field = |v: &SheetView, footer: bool| { let Some(super::Dlg::X(super::XDialog::PrintSetup(d))) = &v.dlg else { panic!() }; if footer { d.sections[4].clone() } else { d.area.clone() } };
        // Only the footer changes.
        cx.update(|window, app| view.update(app, |v, cx| {
            v.open_print_setup(true, window, cx);
            assert_eq!(field(v, false).read(cx).text, "$A$1:$B$2,$D$1:$E$2");
            field(v, true).update(cx, |f, cx| f.set_text("&P", cx));
            v.apply_print_setup(window, cx);
            assert!(v.dlg.is_none());
            assert_eq!((v.wb.print_area(0), v.wb.header_footer(0).footer[1].as_str()), (vec![(1, 1, 2, 2), (1, 4, 2, 5)], "&P"));
        }));
        // Areas can be typed too; a part that isn't one is refused.
        cx.update(|window, app| view.update(app, |v, cx| {
            v.open_print_setup(true, window, cx);
            field(v, false).update(cx, |f, cx| f.set_text("A1:B2, nope", cx));
            v.apply_print_setup(window, cx);
            assert!(v.dlg.is_some());
            field(v, false).update(cx, |f, cx| f.set_text("A1:B2, D5:E9", cx));
            v.apply_print_setup(window, cx);
            assert_eq!((v.dlg.is_none(), v.wb.print_area(0)), (true, vec![(1, 1, 2, 2), (5, 4, 9, 5)]));
        }));
    }

    #[gpui::test]
    fn bad_titles_keep_the_dialog_open(cx: &mut TestAppContext) {
        cx.update(crate::input::bind_keys); cx.update(super::super::bind_keys);
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(Workbook::new("bad"), None, "bad".into(), window, cx));
        cx.simulate_resize(size(px(1000.), px(900.)));
        cx.update(|window, app| view.update(app, |v, cx| v.open_print_setup(false, window, cx)));
        cx.update(|window, app| window.draw(app).clear());
        cx.simulate_input("A1:B2");
        cx.simulate_keystrokes("enter");
        view.update(cx, |v, _| { let Some(super::Dlg::X(super::XDialog::PrintSetup(d))) = &v.dlg else { panic!("closed") }; assert!(d.error.is_some()); assert!(!v.history.can_undo()); });
    }
}
