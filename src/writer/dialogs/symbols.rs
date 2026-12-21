//! 插入 › 符号: common symbols by category. A click picks one, 确定 /
//! Enter / a double click inserts it at the caret.

use super::{widgets::*, Dialog, DialogResult, Dialogs};
use crate::settings::tr;
use gpui::{prelude::FluentBuilder, *};

/// (中文名, English name, symbols).
pub const SYMBOLS: [(&str, &str, &str); 7] = [
    ("标点", "Punctuation", "，。、；：？！…—～·“”‘’（）《》〈〉【】〔〕「」『』〖〗｛｝［］＂＇｜＼／＿￣"),
    ("数学", "Math", "±×÷=≠≈≡≤≥≮≯∞∝√∛∑∏∫∮∂∇∆∈∉∋⊂⊃⊆⊇∩∪∧∨¬∀∃∅∠⊥∥∽≌∵∴°′″‰‱¹²³ⁿ½⅓¼¾"),
    ("箭头", "Arrows", "←↑→↓↔↕↖↗↘↙⇐⇑⇒⇓⇔⇕➔➜▶◀▲▼△▽►◄"),
    ("希腊字母", "Greek", "αβγδεζηθικλμνξοπρστυφχψωΑΒΓΔΕΖΗΘΙΚΛΜΝΞΟΠΡΣΤΥΦΧΨΩ"),
    ("序号", "Numbering", "①②③④⑤⑥⑦⑧⑨⑩⑪⑫⑬⑭⑮⑯⑰⑱⑲⑳⑴⑵⑶⑷⑸⑹⑺⑻⑼⑽⒈⒉⒊⒋⒌⒍⒎⒏⒐⒑ⅠⅡⅢⅣⅤⅥⅦⅧⅨⅩⅪⅫⅰⅱⅲⅳⅴⅵⅶⅷⅸⅹ㈠㈡㈢㈣㈤㈥㈦㈧㈨㈩"),
    ("特殊符号", "Special", "©®™§¶†‡•※★☆○●◎◇◆□■▪▫☐☑☒✓✔✗✘♀♂♠♣♥♦♪♫☀☁☂☎✉✈⚠"),
    ("货币与单位", "Currency & units", "￥¥$€£¢₩₹₽฿℃℉Å㎎㎏㎜㎝㎞㎡㏄№℡"),
];

#[derive(Clone, Default)]
pub struct SymbolDialog {
    pub cat: usize,
    pub picked: Option<char>,
    pub error: Option<&'static str>,
}

impl SymbolDialog {
    pub fn result(&self) -> Result<DialogResult, &'static str> {
        self.picked.map(|c| DialogResult::InsertSymbol(c.to_string())).ok_or(tr("请选择一个符号", "Pick a symbol"))
    }
}

pub(super) fn render_symbols(_d: &Dialogs, s: &SymbolDialog, cx: &mut Context<Dialogs>) -> AnyElement {
    let weak = cx.weak_entity();
    let tabs = div().flex().flex_wrap().gap(px(6.)).children(SYMBOLS.iter().enumerate().map(|(i, (zh, en, _))| {
        chip(("dlg-sym-cat", i), tr(zh, en), i == s.cat).on_click(listen(&weak, move |d, _, _, cx| {
            if let Some(Dialog::Symbol(s)) = d.active.as_mut() {
                s.cat = i;
            }
            cx.notify();
        }))
    }));
    let accent = crate::fluent::accent(pureoffice_opc::Family::Writer);
    let grid = div().grid().grid_cols(12).gap(px(4.)).children(SYMBOLS[s.cat.min(SYMBOLS.len() - 1)].2.chars().enumerate().map(|(i, c)| {
        let on = s.picked == Some(c);
        div()
            .id(("dlg-sym", i))
            .debug_selector(move || format!("dlg-sym-{i}"))
            .h(px(34.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .border_1()
            .border_color(if on { accent } else { crate::fluent::divider() })
            .when(on, |d| d.bg(crate::fluent::accent_soft(pureoffice_opc::Family::Writer)))
            .text_size(px(18.))
            .text_color(crate::fluent::text())
            .cursor_pointer()
            .hover(|d| d.bg(crate::fluent::hover()))
            .child(c.to_string())
            .on_click(listen(&weak, move |d, ev: &ClickEvent, window, cx| {
                if let Some(Dialog::Symbol(s)) = d.active.as_mut() {
                    s.picked = Some(c);
                    s.error = None;
                }
                if ev.click_count() >= 2 {
                    d.finish(DialogResult::InsertSymbol(c.to_string()), window, cx);
                }
                cx.notify();
            }))
    }));
    modal(tr("符号", "Symbol"), px(560.), cx)
        .child(tabs)
        .child(grid)
        .child(
            div()
                .h(px(20.))
                .text_size(px(12.))
                .text_color(crate::fluent::text_secondary())
                .child(match s.picked {
                    Some(c) => format!("U+{:04X}", c as u32),
                    None => tr("单击选择，双击插入", "Click to pick, double-click to insert").to_string(),
                }),
        )
        .child(error_line(_d))
        .child(ok_cancel(cx))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::SYMBOLS;

    #[test]
    fn symbol_sets_have_no_duplicates_or_controls() {
        for (_, _, set) in SYMBOLS {
            let chars: Vec<char> = set.chars().collect();
            let mut sorted = chars.clone();
            sorted.sort();
            sorted.dedup();
            assert_eq!(sorted.len(), chars.len(), "{set}");
            assert!(chars.iter().all(|c| !c.is_control() && !c.is_whitespace() && *c != '\u{FFFC}'));
        }
    }
}
