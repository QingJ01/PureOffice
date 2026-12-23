//! 插入 › 图表 and the 图表工具 contextual tab: the chart model shared with
//! 表格 and 演示 (`pureoffice_opc::chart`), edited as a small data sheet.

use super::WriterView;
use super::dialogs::{FormSpec, FormValues, Row};
use super::shapes::{cm, px_of_cm};
use crate::model::{BlockId, ChartBlock};
use gpui::*;
use pureoffice_opc::chart::{Chart, ChartKind, Series, SeriesPlot};

/// The chart types offered, with their names: the shared list.
pub fn kinds() -> impl Iterator<Item = (ChartKind, &'static str, &'static str)> { ChartKind::ALL.into_iter().map(|k| { let (zh, en) = k.label(); (k, zh, en) }) }

/// The data sheet as text: a header row (`类别`, series names) then one row
/// per category; cells split by tabs (pasted from a sheet) or commas, a
/// cell holding either (or a quote, a line break) written in quotes as CSV does.
pub fn data_text(c: &Chart) -> String {
    let (zh, en) = pureoffice_opc::chart::X_HEAD;
    c.data_rows(crate::settings::tr("类别", "Category"), crate::settings::tr(zh, en)).iter().map(|row| row.iter().map(|s| quote_cell(s)).collect::<Vec<_>>().join(",")).collect::<Vec<_>>().join("\n")
}

fn quote_cell(s: &str) -> String {
    if s.contains([',', '"', '\t', '\n', '\r']) || s.trim() != s { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() }
}

/// The rows of the data sheet: its lines, but for the breaks inside quoted
/// cells. A quote that doesn't open and close a whole cell is just text.
fn split_rows(text: &str) -> Vec<&str> {
    let b = text.as_bytes();
    // Past the closing quote of the cell opening at `i`.
    let close = |i: usize| {
        let mut j = i + 1;
        while *b.get(j)? != b'"' || b.get(j + 1) == Some(&b'"') { j += if b[j] == b'"' { 2 } else { 1 }; }
        let rest = text[j + 1..].trim_start_matches([' ', '\u{3000}']);
        (rest.is_empty() || rest.starts_with([',', '\t', '\n', '\r'])).then_some(j + 1)
    };
    let (mut rows, mut from, mut i, mut opens) = (vec![], 0, 0, true);
    while i < b.len() {
        if b[i] == b'"' && opens && let Some(end) = close(i) { (i, opens) = (end, false); continue; }
        if b[i] == b'\n' { rows.push(&text[from..i]); from = i + 1; }
        opens = matches!(b[i], b',' | b'\t' | b'\n') || opens && b[i] == b' ';
        i += 1;
    }
    rows.push(&text[from..]);
    rows.into_iter().map(|r| r.strip_suffix('\r').unwrap_or(r)).filter(|r| !r.trim().is_empty()).collect()
}

/// One row's cells: split by tabs when one stands outside quotes, else by
/// commas; a quoted cell keeps its separators and `""` is a quote.
fn split_cells(row: &str) -> Vec<String> {
    let mut quoted = false;
    let tabs = row.chars().any(|c| { if c == '"' { quoted = !quoted; } c == '\t' && !quoted });
    let sep = if tabs { '\t' } else { ',' };
    let (mut cells, mut cell, mut quoted, mut was_quoted) = (vec![], String::new(), false, false);
    let mut chars = row.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => { chars.next(); cell.push('"'); }
            '"' if quoted => quoted = false,
            '"' if cell.trim().is_empty() && !was_quoted => { cell.clear(); quoted = true; was_quoted = true; }
            c if c == sep && !quoted => { cells.push(if was_quoted { std::mem::take(&mut cell) } else { cell.trim().to_string() }); cell.clear(); was_quoted = false; }
            c if was_quoted && !quoted && c.is_whitespace() => {}
            c => cell.push(c),
        }
    }
    cells.push(if was_quoted { cell } else { cell.trim().to_string() });
    cells
}

/// Parse [`data_text`] back onto `base` (keeps its kind, colors, formulas
/// and combo plots by series position). `line_series` (1-based) picks the
/// combo series drawn as lines.
pub fn parse_data(base: &Chart, text: &str, line_series: &str) -> Result<Chart, &'static str> {
    let mut rows: Vec<Vec<String>> = split_rows(text).into_iter().map(split_cells).collect();
    let own_x = Chart::take_x_columns(&mut rows);
    let Some((head, body)) = rows.split_first() else { return Err(crate::settings::tr("请填写图表数据", "Enter the chart data")) };
    if head.len() < 2 { return Err(crate::settings::tr("至少需要一个系列", "At least one series is needed")); }
    let mut chart = base.clone();
    chart.categories = body.iter().map(|r| r[0].clone()).collect();
    let lines: Vec<usize> = line_series.split([',', '，', ' ']).filter_map(|s| s.trim().parse::<usize>().ok()).collect();
    chart.series = head[1..].iter().enumerate().map(|(i, name)| {
        let old = base.series.get(i);
        Ok(Series {
            name: name.clone(),
            values: body.iter().map(|r| { let cell = r.get(i + 1).map(String::as_str).unwrap_or(""); if cell.is_empty() { Ok(None) } else { cell.parse::<f64>().ok().filter(|v| v.is_finite()).map(Some).ok_or(crate::settings::tr("数据中有无效数字", "The data contains an invalid number")) } }).collect::<Result<_, _>>()?,
            category_formula: old.and_then(|s| s.category_formula.clone()),
            value_formula: old.and_then(|s| s.value_formula.clone()),
            plot: (base.kind == ChartKind::Combo).then(|| if lines.contains(&(i + 1)) { SeriesPlot::Line } else { SeriesPlot::Column }),
            x: None,
        })
    }).collect::<Result<_, &'static str>>()?;
    chart.set_own_x(own_x);
    if !chart.kind.point_colors() { chart.colors.truncate(chart.series.len()); }
    chart.validate().map_err(|_| crate::settings::tr("数据不适合该图表类型（饼图只能一个非负系列，组合图需柱形和折线系列各至少一个）", "The data does not fit this chart type (pie: one nonnegative series; combo: at least one column and one line series)"))?;
    Ok(chart)
}

impl WriterView {
    pub fn selected_chart(&self) -> Option<BlockId> {
        let id = self.core.sel.head.block;
        self.core.chart(id).map(|_| id)
    }

    pub fn insert_chart(&mut self, kind: ChartKind, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Object, cx) { return; }
        match self.core.insert_chart(ChartBlock::sample(kind)) {
            Some(id) => { self.core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(id, 0)); self.changed(cx); }
            None => { if !self.show_track_error(cx) { self.toast(crate::settings::tr("图表只能插入在正文段落处", "Charts can be inserted only at a body paragraph")); } }
        }
    }

    pub fn change_chart_type(&mut self, kind: ChartKind, cx: &mut Context<Self>) {
        let Some(id) = self.selected_chart() else { self.toast(crate::settings::tr("请先选择一个图表", "Select a chart first")); return };
        let Some(mut c) = self.core.chart(id) else { return };
        if kind == ChartKind::Pie && c.chart.series.len() > 1 { c.chart.series.truncate(1); c.chart.colors.clear(); }
        if let Err(e) = c.chart.set_kind(kind) { self.toast(e); return; }
        if self.core.set_chart(id, c) { self.changed(cx); } else { self.show_track_error(cx); }
    }

    /// 图表工具 › 编辑数据… (also a double-click on the chart).
    pub fn open_chart_data(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected_chart() else { self.toast(crate::settings::tr("请先选择一个图表", "Select a chart first")); return };
        let Some(c) = self.core.chart(id) else { return };
        let kinds: Vec<(&str, &str)> = kinds().map(|(_, zh, en)| (zh, en)).collect();
        let lines = c.chart.series.iter().enumerate().filter(|(_, s)| s.plot == Some(SeriesPlot::Line)).map(|(i, _)| (i + 1).to_string()).collect::<Vec<_>>().join(",");
        let spec = FormSpec::new("dlg-chart", "编辑图表数据", "Edit chart data", vec![
            Row::choice("kind", "图表类型", "Chart type", &kinds, ChartKind::ALL.iter().position(|k| *k == c.chart.kind).unwrap_or(0)),
            Row::field("title", "图表标题", "Chart title", c.chart.title.replace('\n', " ")),
            Row::area("data", "数据（首行为系列名，首列为类别）", "Data (first row series, first column categories)", data_text(&c.chart)),
            Row::field("lines", "组合图中显示为折线的系列", "Combo series drawn as lines", lines),
            Row::field("w", "宽度（厘米）", "Width (cm)", cm(c.w)),
            Row::field("h", "高度（厘米）", "Height (cm)", cm(c.h)),
            Row::note("单元格用逗号或制表符分隔，可直接粘贴表格区域。", "Separate cells with commas or tabs; a pasted sheet range works."),
        ]).target(id).width(560.).validate(|v| {
            for k in ["w", "h"] { if v.num(k).is_none_or(|n| !(1. ..=40.).contains(&n)) { return Err(crate::settings::tr("宽度和高度须在 1–40 厘米之间", "Width and height must be 1–40 cm")); } }
            let kind = ChartKind::ALL[v.choice("kind").min(ChartKind::ALL.len() - 1)];
            let mut base = Chart { title: String::new(), kind, categories: vec![], series: vec![], colors: vec![] };
            if kind == ChartKind::Combo && v.text("lines").is_empty() { base.kind = ChartKind::Column; }
            parse_data(&base, v.text("data"), v.text("lines")).map(|_| ())
        });
        self.dialogs.update(cx, |d, cx| d.open_form(spec, window, cx));
    }

    pub(super) fn apply_chart_form(&mut self, v: &FormValues, cx: &mut Context<Self>) {
        let Some(id) = v.target else { return };
        let Some(mut c) = self.core.chart(id) else { return };
        let kind = ChartKind::ALL[v.choice("kind").min(ChartKind::ALL.len() - 1)];
        let mut lines = v.text("lines").to_string();
        if kind == ChartKind::Combo && lines.is_empty() { lines = c.chart.series.len().to_string(); }
        let mut base = c.chart.clone();
        if base.kind != kind { for s in &mut base.series { s.plot = None; } base.kind = kind; }
        match parse_data(&base, v.text("data"), &lines) {
            // The one-line field shows a title's line breaks as spaces: untouched, they stay.
            Ok(mut chart) => { if v.text("title") != c.chart.title.replace('\n', " ") { chart.title = v.text("title").to_string(); } c.chart = chart; }
            Err(e) => { self.toast(e); return; }
        }
        c.w = v.num("w").map_or(c.w, px_of_cm); c.h = v.num("h").map_or(c.h, px_of_cm);
        if self.core.set_chart(id, c) { self.changed(cx); } else { self.show_track_error(cx); }
    }
}

#[cfg(test)]
mod tests {
    use super::{data_text, parse_data, ChartKind, FormValues, WriterView};
    use crate::model::{Block, BlockKind, ChartBlock, Document};
    use gpui::{Context, TestAppContext, Window};

    #[test]
    fn data_sheet_text_round_trips_and_rejects_bad_numbers() {
        let c = ChartBlock::sample(ChartKind::Column).chart;
        assert_eq!(parse_data(&c, &data_text(&c), "").unwrap(), c);
        let pasted = parse_data(&c, "类别\tA\tB\n一月\t1\t\n二月\t2\t5", "").unwrap();
        assert_eq!((pasted.categories.len(), pasted.series[1].values.clone()), (2, vec![None, Some(5.)]));
        assert!(parse_data(&c, "类别,A\nx,abc", "").is_err());
        let pie = ChartBlock::sample(ChartKind::Pie).chart;
        assert!(parse_data(&pie, "类别,A,B\nx,1,2", "").is_err(), "a pie keeps one series");
        // A scatter series with X values of its own has them beside its values.
        let mut scatter = c.clone();
        scatter.set_kind(ChartKind::Scatter).unwrap();
        scatter.series[1].x = Some(vec!["100".into(), "200".into()]);
        scatter.series[1].values.truncate(2);
        let text = data_text(&scatter);
        assert_eq!(parse_data(&scatter, &text, "").unwrap(), scatter, "{text}");
        let moved = parse_data(&scatter, &text.replacen(",100,", ",150,", 1), "").unwrap();
        assert_eq!((moved.series[1].x.as_ref().unwrap()[0].as_str(), &moved.series[0], &moved.categories), ("150", &scatter.series[0], &scatter.categories));
        let mut column = scatter.clone();
        column.kind = ChartKind::Column;
        assert_eq!(parse_data(&column, &text, "").unwrap().series.len(), c.series.len(), "the X column is no series");
        // Labels holding commas, tabs or quotes come back as they were.
        let mut odd = c.clone();
        odd.categories[0] = "2024,2025".into();
        odd.categories[1] = "a\tb".into();
        odd.series[0].name = "Sales \"Q1\"".into();
        let text = data_text(&odd);
        assert_eq!(parse_data(&odd, &text, "").unwrap(), odd, "{text}");
        let pasted = parse_data(&c, "类别\tA\tB\n\"x,y\"\t1\t2", "").unwrap();
        assert_eq!(pasted.categories[0], "x,y");
    }

    #[test]
    fn labels_with_line_breaks_stay_one_label() {
        let c = ChartBlock::sample(ChartKind::Column).chart;
        let mut odd = c.clone();
        odd.categories[0] = "North\nSouth".into();
        odd.categories[1] = "\n\"a\",\r\nb\n".into();
        odd.series[0].name = "2024\n收入".into();
        let text = data_text(&odd);
        assert_eq!(parse_data(&odd, &text, "").unwrap(), odd, "{text}");
        // As a sheet copies it, with a blank line and Windows line ends.
        let pasted = parse_data(&c, "类别\tA\r\n\r\n \"x\n\ny\" \t1\r\nz\t2\r\n", "").unwrap();
        assert_eq!((pasted.categories, pasted.series[0].values.clone()), (vec!["x\n\ny".to_string(), "z".into()], vec![Some(1.), Some(2.)]));
        // A stray quote doesn't swallow the rows after it.
        let stray = parse_data(&c, "类别,A\n5\" 管,1\n6\" 管,2\n甲\",3", "").unwrap();
        assert_eq!((stray.categories, stray.series[0].values.clone()), (vec!["5\" 管".to_string(), "6\" 管".into(), "甲\"".into()], vec![Some(1.), Some(2.), Some(3.)]));
        assert_eq!(super::split_rows("a,\"b\nc,\"d\ne"), ["a,\"b", "c,\"d", "e"]);
    }

    #[gpui::test]
    fn chart_inserts_edits_data_changes_type_and_exports(cx: &mut TestAppContext) {
        let v = cx.add_window(|window, cx| WriterView::build(Document { blocks: vec![Block::text("正文")], ..Default::default() }, None, Default::default(), window, cx));
        v.update(cx, run).unwrap();
    }

    fn run(v: &mut WriterView, window: &mut Window, cx: &mut Context<WriterView>) {
        v.core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(v.core.doc.blocks[0].id, 0));
        v.insert_chart(ChartKind::Column, cx);
        let id = v.selected_chart().expect("the new chart is selected");
        v.open_chart_data(window, cx);
        v.dialogs.update(cx, |d, cx| { d.set_form_text("data", "类别,收入,增长\n一月,10,1\n二月,12,3", cx); d.set_form_text("title", "季度对比", cx); d.set_form_pick("kind", ChartKind::ALL.iter().position(|k| *k == ChartKind::Combo).unwrap(), cx); d.set_form_text("lines", "2", cx); });
        let values: FormValues = v.dialogs.read(cx).form_values(cx).unwrap();
        v.apply_dialog_result(&crate::writer::dialogs::DialogResult::Form(values), window, cx);
        let c = v.core.chart(id).unwrap();
        assert_eq!((c.chart.kind, c.chart.title.as_str(), c.chart.categories.len()), (ChartKind::Combo, "季度对比", 2));
        assert_eq!(c.chart.series[1].plot, Some(pureoffice_opc::chart::SeriesPlot::Line));
        v.change_chart_type(ChartKind::Bar, cx);
        assert_eq!(v.core.chart(id).unwrap().chart.kind, ChartKind::Bar);
        assert!(v.core.undo());
        assert_eq!(v.core.chart(id).unwrap().chart.kind, ChartKind::Combo);
        let doc = v.core.doc.clone();
        let setup = v.page_setup().clone();
        let pages = crate::writer::layout::paginate(&doc, &setup, &mut |b, s, w| crate::writer::layout::para_lines(&b.text.text, s, w));
        let placed = pages.pages[0].bands.iter().flat_map(|b| &b.placements).find(|p| p.id == id).unwrap();
        assert!((placed.h - c.h).abs() < 0.01 && placed.atomic);
        let pdf = crate::writer::pdf::build(&doc, &setup, &pages, &[]).unwrap();
        assert!(format!("{:?}", pdf.pages[0].items).contains("季度对比"), "the chart title is drawn into the PDF");
        assert!(doc.blocks.iter().any(|b| matches!(&b.kind, BlockKind::Chart(_))));
        // Opening 编辑数据 and confirming changes nothing, line breaks included.
        let mut c = c;
        c.chart.title = "季度\n对比".into();
        c.chart.categories[0] = "一月\n上旬".into();
        assert!(v.core.set_chart(id, c));
        let before = v.core.chart(id).unwrap().chart;
        v.open_chart_data(window, cx);
        let values: FormValues = v.dialogs.read(cx).form_values(cx).unwrap();
        v.apply_dialog_result(&crate::writer::dialogs::DialogResult::Form(values), window, cx);
        assert_eq!(v.core.chart(id).unwrap().chart, before);
    }
}
