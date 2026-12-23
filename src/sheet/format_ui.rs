//! 设置单元格格式 (⌘1): 数字 / 对齐 / 字体 / 边框 / 填充 / 保护 for the selection.
//! The dialog starts from the active cell's style and writes back only what
//! changed, through the same style setters as the Ribbon, in one undo step.

use super::*;
use pureoffice_sheet::Edges;

pub const TABS: [(&str, &str); 6] = [("数字", "Number"), ("对齐", "Alignment"), ("字体", "Font"), ("边框", "Border"), ("填充", "Fill"), ("保护", "Protection")];
pub const CATS: [(&str, &str); 11] = [("常规", "General"), ("数值", "Number"), ("货币", "Currency"), ("会计专用", "Accounting"), ("日期", "Date"), ("时间", "Time"), ("百分比", "Percentage"), ("分数", "Fraction"), ("科学记数", "Scientific"), ("文本", "Text"), ("自定义", "Custom")];
const CUSTOM_CAT: usize = 10;
const SYMBOLS: [(&str, &str, &str); 5] = [("¥", "¥", "¥"), ("$", "$", "$"), ("€", "€", "€"), ("£", "£", "£"), ("无", "None", "")];
const DATES: [&str; 8] = ["yyyy/m/d", "yyyy\"年\"m\"月\"d\"日\"", "yyyy-mm-dd", "yyyy\"年\"m\"月\"", "m\"月\"d\"日\"", "m/d", "yyyy/m/d h:mm", "d-mmm-yy"];
const TIMES: [&str; 6] = ["h:mm:ss", "h:mm", "h:mm AM/PM", "h\"时\"mm\"分\"", "h\"时\"mm\"分\"ss\"秒\"", "[h]:mm:ss"];
const FRACTIONS: [&str; 3] = ["# ?/?", "# ??/??", "# ???/???"];
const CUSTOM: [&str; 12] = ["general", "0", "0.00", "#,##0", "#,##0.00", "0%", "0.00%", "0.00E+00", "@", "#,##0;[Red]-#,##0", "\"¥\"#,##0.00", "yyyy/m/d h:mm"];
const HORIZONTAL: [(&str, &str, &str); 8] = [("常规", "General", "general"), ("靠左", "Left", "left"), ("居中", "Center", "center"), ("靠右", "Right", "right"), ("填充", "Fill", "fill"), ("两端对齐", "Justify", "justify"), ("跨列居中", "Center across", "centerContinuous"), ("分散对齐", "Distributed", "distributed")];
const VERTICAL: [(&str, &str, &str); 5] = [("靠上", "Top", "top"), ("居中", "Center", "center"), ("靠下", "Bottom", "bottom"), ("两端对齐", "Justify", "justify"), ("分散对齐", "Distributed", "distributed")];
const BORDERS: [(&str, &str, Edges); 8] = [("无框线", "None", Edges::None), ("外边框", "Outline", Edges::Outer), ("内部", "Inside", Edges::Inner), ("所有框线", "All", Edges::All), ("上框线", "Top", Edges::Top), ("下框线", "Bottom", Edges::Bottom), ("左框线", "Left", Edges::Left), ("右框线", "Right", Edges::Right)];
const LINES: [(&str, &str, &str); 5] = [("细线", "Thin", "thin"), ("中等", "Medium", "medium"), ("粗线", "Thick", "thick"), ("双线", "Double", "double"), ("点线", "Dotted", "dotted")];

/// The 数字 options a category builds its code from.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct NumberOpts {
    pub cat: usize,
    pub decimals: usize,
    pub thousands: bool,
    pub red: bool,
    pub symbol: usize,
}

fn dec(d: usize) -> String { if d == 0 { String::new() } else { format!(".{}", "0".repeat(d)) } }

/// The format code of a built category; `None` for the ones picked from a
/// list (日期 / 时间 / 分数 / 自定义).
pub fn number_code(o: NumberOpts) -> Option<String> {
    let sym = SYMBOLS.get(o.symbol).map_or("", |s| s.2);
    let quoted = if sym.is_empty() { String::new() } else { format!("\"{sym}\"") };
    let neg = |b: String| if o.red { format!("{b};[Red]-{b}") } else { b };
    Some(match o.cat {
        0 => "general".into(),
        1 => neg(format!("{}{}", if o.thousands { "#,##0" } else { "0" }, dec(o.decimals))),
        2 => neg(format!("{quoted}#,##0{}", dec(o.decimals))),
        3 => { let d = dec(o.decimals); let q = "?".repeat(o.decimals); format!("_ {quoted}* #,##0{d}_ ;_ {quoted}* -#,##0{d}_ ;_ {quoted}* \"-\"{q}_ ;_ @_ ") }
        6 => format!("0{}%", dec(o.decimals)),
        8 => format!("0{}E+00", dec(o.decimals)),
        9 => "@".into(),
        _ => return None,
    })
}

/// The category and options that rebuild `code`, else its list category
/// (or 自定义).
pub fn detect(code: &str) -> NumberOpts {
    if code.is_empty() || code.eq_ignore_ascii_case("general") { return NumberOpts::default() }
    for cat in [1, 2, 3, 6, 8, 9] {
        for decimals in 0..=10 {
            for thousands in [false, true] {
                for red in [false, true] {
                    for symbol in 0..SYMBOLS.len() {
                        let o = NumberOpts { cat, decimals, thousands, red, symbol };
                        if number_code(o).as_deref() == Some(code) { return o }
                    }
                }
            }
        }
    }
    let cat = if DATES.contains(&code) { 4 } else if TIMES.contains(&code) { 5 } else if FRACTIONS.contains(&code) { 7 } else { CUSTOM_CAT };
    NumberOpts { cat, decimals: 2, ..Default::default() }
}

/// What the dialog can change; diffed against the values it opened with.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct FormatValues {
    pub code: String,
    pub horizontal: usize,
    pub vertical: usize,
    pub wrap: bool,
    pub font: String,
    pub size: String,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    /// `#RRGGBB`, or empty for 自动 / 无填充.
    pub font_color: String,
    pub fill: String,
}

/// The (style path, value) writes that turn `from` into `to` (the font name
/// has no path and is applied separately).
pub fn changes(from: &FormatValues, to: &FormatValues) -> Vec<(&'static str, String)> {
    let b = |v: bool| if v { "true" } else { "false" }.to_string();
    let mut out = vec![];
    if to.code != from.code { out.push(("num_fmt", to.code.clone())); }
    if to.horizontal != from.horizontal { out.push(("alignment.horizontal", HORIZONTAL[to.horizontal].2.into())); }
    if to.vertical != from.vertical { out.push(("alignment.vertical", VERTICAL[to.vertical].2.into())); }
    if to.wrap != from.wrap { out.push(("alignment.wrap_text", b(to.wrap))); }
    if to.size != from.size { out.push(("font.size", to.size.clone())); }
    if to.bold != from.bold { out.push(("font.b", b(to.bold))); }
    if to.italic != from.italic { out.push(("font.i", b(to.italic))); }
    if to.underline != from.underline { out.push(("font.u", b(to.underline))); }
    if to.strike != from.strike { out.push(("font.strike", b(to.strike))); }
    if to.font_color != from.font_color { out.push(("font.color", to.font_color.clone())); }
    if to.fill != from.fill { out.push(("fill.color", to.fill.clone())); }
    out
}

fn hex_of(model: &pureoffice_sheet::UserModel<'_>, c: &calc::types::Color) -> String {
    if *c == calc::types::Color::None { return String::new() }
    let s = model.resolve_color(c);
    let t = s.trim_start_matches('#');
    let t = if t.len() == 8 { &t[2..] } else { t };
    crate::fd::parse_hex(t).map(|v| format!("#{v:06X}")).unwrap_or_default()
}

pub struct FormatDialog {
    pub tab: usize,
    pub opts: NumberOpts,
    pub decimals: Entity<TextField>,
    pub code: Entity<TextField>,
    pub horizontal: usize,
    pub vertical: usize,
    pub wrap: bool,
    pub font: String,
    pub size: Entity<TextField>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub font_color: Entity<TextField>,
    pub border: Option<usize>,
    pub line: usize,
    pub border_color: Entity<TextField>,
    pub fill: Entity<TextField>,
    /// 保护: 锁定 / 隐藏, and what the active cell had.
    pub lock: pureoffice_sheet::protection::CellLock,
    pub lock_init: pureoffice_sheet::protection::CellLock,
    pub init: FormatValues,
    pub error: Option<SharedString>,
}

impl FormatDialog {
    fn values(&self, cx: &App) -> FormatValues {
        let color = |f: &Entity<TextField>| crate::fd::parse_hex(&f.read(cx).text).map(|v| format!("#{v:06X}")).unwrap_or_default();
        FormatValues {
            code: self.code.read(cx).text.trim().to_string(),
            horizontal: self.horizontal,
            vertical: self.vertical,
            wrap: self.wrap,
            font: self.font.clone(),
            size: self.size.read(cx).text.trim().to_string(),
            bold: self.bold,
            italic: self.italic,
            underline: self.underline,
            strike: self.strike,
            font_color: color(&self.font_color),
            fill: color(&self.fill),
        }
    }
}

impl SheetView {
    /// 设置单元格格式 (⌘1) at `tab`.
    pub fn open_format_cells(&mut self, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.refuse(super::protect_ui::Guard::Format, cx) { return; }
        if self.dlg.is_some() { return }
        if !self.settle(cx) { return }
        let s = self.active_style();
        let a = s.alignment.clone().unwrap_or_default();
        let init = FormatValues {
            code: if s.num_fmt.is_empty() { "general".into() } else { s.num_fmt.clone() },
            horizontal: HORIZONTAL.iter().position(|h| h.2 == a.horizontal.to_string()).unwrap_or(0),
            vertical: VERTICAL.iter().position(|v| v.2 == a.vertical.to_string()).unwrap_or(2),
            wrap: a.wrap_text,
            font: if s.font.name.is_empty() { self.active_font() } else { s.font.name.clone() },
            size: (if s.font.sz > 0 { s.font.sz } else { 11 }).to_string(),
            bold: s.font.b,
            italic: s.font.i,
            underline: s.font.u,
            strike: s.font.strike,
            font_color: hex_of(&self.wb.model, &s.font.color),
            fill: hex_of(&self.wb.model, &s.fill.color),
        };
        let opts = detect(&init.code);
        let lock = { let (r, c) = self.cursor(); self.wb.cell_lock(self.sheet(), r, c) };
        let mk = |v: &mut Self, text: &str, digits: bool, window: &mut Window, cx: &mut Context<Self>| {
            let f = cx.new(|cx| { let mut f = TextField::new("", cx); f.digits = digits; f.set_text(text, cx); f });
            v._subs.push(cx.subscribe_in(&f, window, |v, field, ev: &TextFieldEvent, w, cx| match ev {
                TextFieldEvent::Submit => v.apply_format(w, cx),
                TextFieldEvent::Cancel => v.close_dlg(w, cx),
                TextFieldEvent::Changed => {
                    if let Some(Dlg::Format(d)) = &mut v.dlg {
                        d.error = None;
                        if *field == d.decimals {
                            d.opts.decimals = d.decimals.read(cx).text.parse::<usize>().unwrap_or(0).min(30);
                            if let Some(code) = number_code(d.opts) { d.code.update(cx, |f, cx| f.set_text(&code, cx)); }
                        } else if *field == d.code {
                            d.opts = detect(d.code.read(cx).text.trim());
                            let n = d.opts.decimals;
                            d.decimals.update(cx, |f, cx| f.set_text(&n.to_string(), cx));
                        }
                    }
                    cx.notify();
                }
                _ => {}
            }));
            f
        };
        let decimals = mk(self, &opts.decimals.to_string(), true, window, cx);
        let code = mk(self, &init.code, false, window, cx);
        let size = mk(self, &init.size, true, window, cx);
        let font_color = mk(self, &init.font_color, false, window, cx);
        let border_color = mk(self, "#000000", false, window, cx);
        let fill = mk(self, &init.fill, false, window, cx);
        window.focus(&code.focus_handle(cx));
        self.dlg = Some(Dlg::Format(FormatDialog {
            tab, opts, decimals, code, horizontal: init.horizontal, vertical: init.vertical, wrap: init.wrap, font: init.font.clone(), size,
            bold: init.bold, italic: init.italic, underline: init.underline, strike: init.strike, font_color, border: None, line: 0, border_color, fill, lock, lock_init: lock, init, error: None,
        }));
        cx.notify();
    }

    /// Show tab `i`, focusing its text field (or the cell's hidden field,
    /// which keeps Esc working and swallows typing).
    fn format_tab(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.format_dlg() else { return };
        d.tab = i;
        let focus = match i { 0 => d.code.focus_handle(cx), 2 => d.size.focus_handle(cx), 4 => d.fill.focus_handle(cx), _ => self.field.focus_handle(cx) };
        window.focus(&focus);
        cx.notify();
    }

    fn format_dlg(&mut self) -> Option<&mut FormatDialog> {
        if let Some(Dlg::Format(d)) = &mut self.dlg { Some(d) } else { None }
    }

    pub(super) fn apply_format(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dlg::Format(d)) = &self.dlg else { return };
        let now = d.values(cx);
        let fail = |v: &mut Self, tab: usize, zh: &'static str, en: &'static str, cx: &mut Context<Self>| {
            if let Some(d) = v.format_dlg() { d.tab = tab; d.error = Some(crate::settings::tr(zh, en).into()); }
            cx.notify();
        };
        let locale = calc::locale::get_locale(&self.wb.model.get_locale()).ok();
        if now.code.is_empty() || locale.is_some_and(|l| calc::formatter::format::format_number(1234.5, &now.code, l).error.is_some()) {
            return fail(self, 0, "格式代码无效。", "Invalid format code.", cx);
        }
        if !now.size.parse::<i32>().is_ok_and(|s| (1..=409).contains(&s)) {
            return fail(self, 2, "字号应为 1 到 409 之间的整数。", "Font size must be a whole number from 1 to 409.", cx);
        }
        let border = d.border.map(|i| (BORDERS[i].2, LINES[d.line].2, crate::fd::parse_hex(&d.border_color.read(cx).text).map_or("#000000".to_string(), |c| format!("#{c:06X}"))));
        let init = d.init.clone();
        let writes = changes(&init, &now);
        // The 保护 tab is read-only on a protected sheet; never unlock through it.
        let lock = (d.lock != d.lock_init && !self.wb.is_sheet_protected(self.sheet())).then_some(d.lock);
        if writes.is_empty() && now.font == init.font && border.is_none() && lock.is_none() { return self.close_dlg(window, cx) }
        let anchor = self.anchor;
        let (r1, c1, r2, c2) = self.wb.selection();
        let far = (if anchor.0 == r1 { r2 } else { r1 }, if anchor.1 == c1 { c2 } else { c1 });
        let area = self.wb.area();
        let mut result = Ok(());
        for (path, value) in &writes {
            if result.is_ok() { result = self.wb.model.update_range_style(&area, path, value); }
        }
        if result.is_ok() && now.font != init.font { result = self.wb.set_font_name(&now.font); }
        if result.is_ok() && let Some((edges, line, color)) = border { self.wb.select(anchor, far); result = self.wb.border(edges, line, &color); }
        if let Some(lock) = lock { let sheet = self.sheet(); self.wb.set_cell_lock(sheet, (r1, c1, r2, c2), lock); }
        self.wb.select(anchor, far);
        self.anchor = anchor;
        self.close_dlg(window, cx);
        if let Err(e) = result { self.note = Some(e.into()); }
        self.changed(cx);
    }

    fn format_preview(&self, code: &str) -> (String, bool) {
        let (r, c) = self.cursor();
        let Ok(locale) = calc::locale::get_locale(&self.wb.model.get_locale()) else { return (String::new(), false) };
        let value = self.wb.model.get_model().get_cell_value_by_index(self.sheet(), r, c).unwrap_or(calc::cell::CellValue::None);
        let number = match value {
            calc::cell::CellValue::Number(x) => x,
            calc::cell::CellValue::String(s) => return (s, false),
            calc::cell::CellValue::Boolean(b) => return ((if b { "TRUE" } else { "FALSE" }).into(), false),
            calc::cell::CellValue::None => 1234.5,
        };
        let f = calc::formatter::format::format_number(number, code, locale);
        (f.text, f.error.is_some())
    }

    pub(super) fn format_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(Dlg::Format(d)) = &self.dlg else { return div().into_any_element() };
        let tr = crate::settings::tr;
        let set = |f: fn(&mut FormatDialog)| cx.listener(move |v: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| { if let Some(d) = v.format_dlg() { f(d); d.error = None; } cx.notify(); });
        let tabs = TABS.iter().enumerate().map(|(i, (zh, en))| crate::fd::segment(("fmt-tab", i), tr(zh, en), i == d.tab, Family::Sheet).on_click(cx.listener(move |v, _, w, cx| v.format_tab(i, w, cx))).into_any_element()).collect::<Vec<_>>();
        let check = |id: &'static str, zh: &'static str, en: &'static str, on: bool, f: fn(&mut FormatDialog)| crate::fd::checkbox(id, tr(zh, en), on, Family::Sheet).on_click(set(f)).into_any_element();
        let body: AnyElement = match d.tab {
            0 => {
                let code = d.code.read(cx).text.clone();
                let (preview, bad) = self.format_preview(code.trim());
                let cats = CATS.iter().enumerate().map(|(i, (zh, en))| {
                    let on = i == d.opts.cat;
                    div().id(("fmt-cat", i)).h(px(26.)).px(px(8.)).flex().items_center().rounded(px(3.)).text_size(px(12.)).cursor_pointer()
                        .when(on, |e| e.bg(fluent::accent_soft(Family::Sheet)).text_color(fluent::accent(Family::Sheet)))
                        .when(!on, |e| e.hover(|e| e.bg(fluent::hover())))
                        .on_click(cx.listener(move |v, _, _, cx| {
                            if let Some(d) = v.format_dlg() {
                                // Coming from a category without decimals, start at two places.
                                let digits = |c: usize| matches!(c, 1 | 2 | 3 | 6 | 8);
                                if digits(i) && !digits(d.opts.cat) { d.opts.decimals = 2; d.decimals.update(cx, |f, cx| f.set_text("2", cx)); }
                                d.opts.cat = i;
                                let list: &[&str] = match i { 4 => &DATES, 5 => &TIMES, 7 => &FRACTIONS, _ => &[] };
                                let current = d.code.read(cx).text.trim().to_string();
                                let next = number_code(d.opts).or_else(|| (!list.is_empty() && !list.contains(&current.as_str())).then(|| list[0].to_string()));
                                if let Some(code) = next { d.code.update(cx, |f, cx| f.set_text(&code, cx)); }
                                d.error = None;
                            }
                            cx.notify();
                        }))
                        .child(tr(zh, en)).into_any_element()
                }).collect::<Vec<_>>();
                let decimals = crate::fd::row(tr("小数位数", "Decimal places"), 84., crate::fd::input(&d.decimals).w(px(64.))).into_any_element();
                let symbols = div().flex().gap(px(4.)).children(SYMBOLS.iter().enumerate().map(|(i, (zh, en, _))| crate::fd::chip(("fmt-sym", i), tr(zh, en), d.opts.symbol == i, Family::Sheet).on_click(cx.listener(move |v, _, _, cx| {
                    if let Some(d) = v.format_dlg() { d.opts.symbol = i; if let Some(code) = number_code(d.opts) { d.code.update(cx, |f, cx| f.set_text(&code, cx)); } }
                    cx.notify();
                })).into_any_element()));
                let presets = |list: &[&'static str]| div().flex().flex_wrap().gap(px(4.)).children(list.iter().enumerate().map(|(i, p)| {
                    let p = *p;
                    crate::fd::chip(("fmt-preset", i), p, code.trim() == p, Family::Sheet).on_click(cx.listener(move |v, _, _, cx| { if let Some(d) = v.format_dlg() { d.code.update(cx, |f, cx| f.set_text(p, cx)); d.error = None; } cx.notify(); })).into_any_element()
                })).into_any_element();
                let rebuild = |v: &mut Self, f: fn(&mut NumberOpts), cx: &mut Context<Self>| { if let Some(d) = v.format_dlg() { f(&mut d.opts); if let Some(code) = number_code(d.opts) { d.code.update(cx, |t, cx| t.set_text(&code, cx)); } } cx.notify(); };
                let thousands = crate::fd::checkbox("fmt-thousands", tr("使用千位分隔符", "Use 1000 separator"), d.opts.thousands, Family::Sheet).on_click(cx.listener(move |v, _, _, cx| rebuild(v, |o| o.thousands = !o.thousands, cx))).into_any_element();
                let red = crate::fd::checkbox("fmt-red", tr("负数显示为红色", "Show negatives in red"), d.opts.red, Family::Sheet).on_click(cx.listener(move |v, _, _, cx| rebuild(v, |o| o.red = !o.red, cx))).into_any_element();
                let options: Vec<AnyElement> = match d.opts.cat {
                    1 => vec![decimals, thousands, red],
                    2 => vec![decimals, crate::fd::field(tr("货币符号", "Symbol"), symbols).into_any_element(), red],
                    3 => vec![decimals, crate::fd::field(tr("货币符号", "Symbol"), symbols).into_any_element()],
                    6 | 8 => vec![decimals],
                    4 => vec![crate::fd::field(tr("类型", "Type"), presets(&DATES)).into_any_element()],
                    5 => vec![crate::fd::field(tr("类型", "Type"), presets(&TIMES)).into_any_element()],
                    7 => vec![crate::fd::field(tr("类型", "Type"), presets(&FRACTIONS)).into_any_element()],
                    CUSTOM_CAT => vec![crate::fd::field(tr("常用代码", "Common codes"), presets(&CUSTOM)).into_any_element()],
                    0 => vec![crate::fd::hint(tr("常规格式不包含任何特定的数字格式。", "General cells have no specific number format.")).into_any_element()],
                    _ => vec![crate::fd::hint(tr("文本格式的单元格按输入内容显示。", "Text cells show exactly what you type.")).into_any_element()],
                };
                div().flex().gap(px(16.))
                    .child(div().w(px(110.)).flex_none().flex().flex_col().gap(px(1.)).children(cats))
                    .child(div().flex_1().min_w_0().flex().flex_col().gap(px(10.))
                        .child(crate::fd::field(tr("示例", "Sample"), div().h(px(30.)).px(px(10.)).flex().items_center().rounded(px(4.)).bg(fluent::window_bg()).text_size(px(13.)).when(bad, |e| e.text_color(crate::theme::Theme::danger())).child(preview)))
                        .children(options)
                        .child(crate::fd::field(tr("格式代码", "Format code"), crate::fd::input(&d.code))))
                    .into_any_element()
            }
            1 => {
                let h = HORIZONTAL.iter().enumerate().map(|(i, (zh, en, _))| crate::fd::chip(("fmt-h", i), tr(zh, en), d.horizontal == i, Family::Sheet).on_click(cx.listener(move |v, _, _, cx| { if let Some(d) = v.format_dlg() { d.horizontal = i; } cx.notify(); })).into_any_element()).collect::<Vec<_>>();
                let vv = VERTICAL.iter().enumerate().map(|(i, (zh, en, _))| crate::fd::chip(("fmt-v", i), tr(zh, en), d.vertical == i, Family::Sheet).on_click(cx.listener(move |v, _, _, cx| { if let Some(d) = v.format_dlg() { d.vertical = i; } cx.notify(); })).into_any_element()).collect::<Vec<_>>();
                div().flex().flex_col().gap(px(12.))
                    .child(crate::fd::field(tr("水平对齐", "Horizontal"), div().flex().flex_wrap().gap(px(4.)).children(h)))
                    .child(crate::fd::field(tr("垂直对齐", "Vertical"), div().flex().flex_wrap().gap(px(4.)).children(vv)))
                    .child(crate::fd::section(tr("文本控制", "Text control")))
                    .child(check("fmt-wrap", "自动换行", "Wrap text", d.wrap, |d| d.wrap = !d.wrap))
                    .into_any_element()
            }
            2 => {
                let fonts = crate::fonts::NAMES.iter().enumerate().map(|(i, n)| {
                    let n = *n;
                    crate::fd::chip(("fmt-font", i), n, d.font == n, Family::Sheet).font_family(crate::fonts::family(n).unwrap_or(n)).on_click(cx.listener(move |v, _, _, cx| { if let Some(d) = v.format_dlg() { d.font = n.to_string(); } cx.notify(); })).into_any_element()
                }).collect::<Vec<_>>();
                let mut sample = div().h(px(40.)).px(px(10.)).flex().items_center().rounded(px(4.)).bg(fluent::window_bg()).text_size(px(15.)).font_family(text::font_family(&d.font)).child(tr("示例 AaBbCc 123", "Sample AaBbCc 123"));
                if d.bold { sample = sample.font_weight(FontWeight::BOLD); }
                if d.italic { sample = sample.italic(); }
                if d.underline { sample = sample.underline(); }
                if d.strike { sample = sample.line_through(); }
                if let Some(c) = crate::fd::parse_hex(&d.font_color.read(cx).text) { sample = sample.text_color(rgb(c)); }
                div().flex().flex_col().gap(px(10.))
                    .child(crate::fd::field(tr("字体", "Font"), div().id("fmt-fonts").max_h(px(110.)).overflow_y_scroll().flex().flex_wrap().gap(px(4.)).children(fonts)))
                    .child(crate::fd::row(tr("字号", "Size"), 64., crate::fd::input_unit(&d.size, "pt").w(px(90.))))
                    .child(div().flex().flex_wrap().gap_x(px(16.)).gap_y(px(6.))
                        .child(check("fmt-b", "加粗", "Bold", d.bold, |d| d.bold = !d.bold))
                        .child(check("fmt-i", "倾斜", "Italic", d.italic, |d| d.italic = !d.italic))
                        .child(check("fmt-u", "下划线", "Underline", d.underline, |d| d.underline = !d.underline))
                        .child(check("fmt-s", "删除线", "Strikethrough", d.strike, |d| d.strike = !d.strike)))
                    .child(crate::fd::field(tr("颜色（无 = 自动）", "Color (None = automatic)"), swatch_row("fmt-font-color", &d.font_color, cx)))
                    .child(sample)
                    .into_any_element()
            }
            3 => {
                let presets = BORDERS.iter().enumerate().map(|(i, (zh, en, _))| crate::fd::chip(("fmt-border", i), tr(zh, en), d.border == Some(i), Family::Sheet).on_click(cx.listener(move |v, _, _, cx| { if let Some(d) = v.format_dlg() { d.border = if d.border == Some(i) { None } else { Some(i) }; } cx.notify(); })).into_any_element()).collect::<Vec<_>>();
                let lines = LINES.iter().enumerate().map(|(i, (zh, en, _))| crate::fd::segment(("fmt-line", i), tr(zh, en), d.line == i, Family::Sheet).on_click(cx.listener(move |v, _, _, cx| { if let Some(d) = v.format_dlg() { d.line = i; } cx.notify(); })).into_any_element()).collect::<Vec<_>>();
                div().flex().flex_col().gap(px(12.))
                    .child(crate::fd::field(tr("预置", "Presets"), div().flex().flex_wrap().gap(px(4.)).children(presets)))
                    .child(crate::fd::field(tr("线条样式", "Line style"), div().flex().child(crate::fd::segments().children(lines))))
                    .child(crate::fd::field(tr("颜色", "Color"), swatch_row("fmt-border-color", &d.border_color, cx)))
                    .child(crate::fd::hint(tr("选中一个预置后，确定时按所选线条和颜色绘制到所选区域；不选则不更改边框。", "Pick a preset to draw it on the selection with this line and color; with none picked, borders are left as they are.")))
                    .into_any_element()
            }
            5 if self.wb.is_sheet_protected(self.sheet()) => div().flex().flex_col().gap(px(12.))
                .child(crate::fd::checkbox("fmt-locked", tr("锁定", "Locked"), d.lock.locked, Family::Sheet).opacity(0.5))
                .child(crate::fd::checkbox("fmt-hidden", tr("隐藏（保护后不在编辑栏显示公式）", "Hidden (formulas don't show in the formula bar once protected)"), d.lock.hidden, Family::Sheet).opacity(0.5))
                .child(crate::fd::hint(tr("工作表受保护时不能更改锁定和隐藏。请先在「审阅」中撤销工作表保护。", "Locked and Hidden can't change while the sheet is protected. Unprotect it on the Review tab first.")))
                .into_any_element(),
            5 => div().flex().flex_col().gap(px(12.))
                .child(check("fmt-locked", "锁定", "Locked", d.lock.locked, |d| d.lock.locked = !d.lock.locked))
                .child(check("fmt-hidden", "隐藏（保护后不在编辑栏显示公式）", "Hidden (formulas don't show in the formula bar once protected)", d.lock.hidden, |d| d.lock.hidden = !d.lock.hidden))
                .child(crate::fd::hint(tr("只有保护工作表后，锁定单元格或隐藏公式才有效（审阅 › 保护工作表）。", "Locking cells or hiding formulas has no effect until you protect the sheet (Review › Protect Sheet).")))
                .into_any_element(),
            _ => {
                let fill = crate::fd::parse_hex(&d.fill.read(cx).text);
                div().flex().flex_col().gap(px(12.))
                    .child(crate::fd::field(tr("背景色（无 = 无填充）", "Background (None = no fill)"), swatch_row("fmt-fill", &d.fill, cx)))
                    .child(crate::fd::row(tr("颜色代码", "Hex"), 64., crate::fd::input(&d.fill).w(px(120.))))
                    .child(crate::fd::field(tr("示例", "Sample"), div().h(px(40.)).rounded(px(4.)).border_1().border_color(fluent::stroke()).when_some(fill, |e, c| e.bg(rgb(c)))))
                    .into_any_element()
            }
        };
        div().w_full().min_w_0().flex().flex_col().gap(px(14.))
            .child(div().flex().child(crate::fd::segments().children(tabs)))
            .child(div().min_h(px(330.)).child(body))
            .when_some(d.error.clone(), |e, error| e.child(crate::fd::error(error)))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{changes,detect,number_code,FormatValues,NumberOpts,CUSTOM,CUSTOM_CAT,DATES,FRACTIONS,LINES,SYMBOLS,TIMES};
    use pureoffice_sheet::{Edges,Workbook,calc,history::WorkbookHistory};

    #[test]
    fn built_codes_round_trip_through_detect_and_match_the_ribbon_formats() {
        for cat in [1, 2, 3, 6, 8] {
            for decimals in [0, 2, 3] {
                for thousands in [false, true] {
                    for red in [false, true] {
                        for symbol in 0..SYMBOLS.len() {
                            let o = NumberOpts { cat, decimals, thousands, red, symbol };
                            let code = number_code(o).unwrap();
                            assert_eq!(number_code(detect(&code)).unwrap(), code, "{o:?}");
                        }
                    }
                }
            }
        }
        assert_eq!(number_code(NumberOpts { cat: 2, decimals: 2, ..Default::default() }).unwrap(), "\"¥\"#,##0.00");
        assert_eq!(number_code(NumberOpts { cat: 3, decimals: 2, ..Default::default() }).unwrap(), "_ \"¥\"* #,##0.00_ ;_ \"¥\"* -#,##0.00_ ;_ \"¥\"* \"-\"??_ ;_ @_ ");
        assert_eq!(number_code(NumberOpts { cat: 1, decimals: 2, thousands: true, ..Default::default() }).unwrap(), "#,##0.00");
        assert_eq!(detect("general").cat, 0);
        assert_eq!(detect("yyyy/m/d").cat, 4);
        assert_eq!(detect("h:mm").cat, 5);
        assert_eq!(detect("# ??/??").cat, 7);
        assert_eq!(detect("0.0\"kg\"").cat, CUSTOM_CAT);
        let locale = calc::locale::get_locale(pureoffice_sheet::LOCALE).unwrap();
        for code in DATES.iter().chain(&TIMES).chain(&FRACTIONS).chain(&CUSTOM) {
            assert!(calc::formatter::format::format_number(45000.25, code, locale).error.is_none(), "{code}");
        }
    }

    #[test]
    fn only_changed_properties_are_written_and_apply_in_one_undo_step() {
        let from = FormatValues { code: "general".into(), vertical: 2, font: "等线".into(), size: "11".into(), ..Default::default() };
        assert!(changes(&from, &from).is_empty());
        let to = FormatValues { code: "0.00%".into(), vertical: 1, wrap: true, bold: true, fill: "#FFFF00".into(), ..from.clone() };
        let writes = changes(&from, &to);
        assert_eq!(writes, vec![("num_fmt", "0.00%".to_string()), ("alignment.vertical", "center".into()), ("alignment.wrap_text", "true".into()), ("font.b", "true".into()), ("fill.color", "#FFFF00".into())]);
        let mut wb = Workbook::new("fmt");
        wb.model.set_user_input(0, 1, 1, "0.5").unwrap();
        wb.model.set_user_input(0, 2, 2, "x").unwrap();
        wb.select((1, 1), (2, 2));
        let mut history = WorkbookHistory::new(&wb);
        let area = wb.area();
        for (path, value) in &writes { wb.model.update_range_style(&area, path, value).unwrap(); }
        for (_, _, line) in LINES { wb.border(Edges::Outer, line, "#FF0000").unwrap(); }
        assert!(history.record(&wb));
        let s = wb.model.get_cell_style(0, 2, 2).unwrap();
        assert!(s.font.b && s.alignment.as_ref().unwrap().wrap_text);
        assert_eq!(s.alignment.unwrap().vertical, calc::types::VerticalAlignment::Center);
        assert_eq!(wb.model.get_formatted_cell_value(0, 1, 1).unwrap(), "50.00%");
        assert!(history.undo(&mut wb).unwrap());
        assert!(!wb.model.get_cell_style(0, 2, 2).unwrap().font.b);
        assert_eq!(wb.model.get_formatted_cell_value(0, 1, 1).unwrap(), "0.5");
    }
}
