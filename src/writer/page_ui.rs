//! 页面布局 › 水印 / 页面边框 / 分栏. They live on `PageSetup`: the 水印 is
//! document-wide (like 页面颜色); 边框 and 分栏 belong to the caret's section
//! or, on request, to every section.

use super::WriterView;
use super::dialogs::{FormSpec, FormValues, Row};
use super::shapes::{cm, px_of_cm};
use crate::model::{BlockId, BlockKind};
use crate::page::{BorderApply, BorderLine, Columns, LineStyle, PageBorders, PageSetup, Watermark};
use crate::settings::tr;
use gpui::*;

/// 水印 presets (the text follows the interface language).
pub const WATERMARKS: [(&str, &str); 6] = [("机密", "CONFIDENTIAL"), ("严禁复制", "DO NOT COPY"), ("草稿", "DRAFT"), ("样本", "SAMPLE"), ("紧急", "URGENT"), ("内部资料", "INTERNAL")];

/// 分栏 presets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ColumnPreset { One, Two, Three, Left, Right }
pub const COLUMN_PRESETS: [(ColumnPreset, &str, &str); 5] = [(ColumnPreset::One, "一栏", "One"), (ColumnPreset::Two, "两栏", "Two"), (ColumnPreset::Three, "三栏", "Three"), (ColumnPreset::Left, "偏左", "Left"), (ColumnPreset::Right, "偏右", "Right")];
/// Default gap between columns: 425 twips (2 字符), as WPS writes it.
pub const COLUMN_GAP: f32 = 425. / 15.;

impl ColumnPreset {
    pub fn columns(self, separator: bool) -> Option<Columns> {
        let (count, widths) = match self { Self::One => return None, Self::Two => (2, vec![]), Self::Three => (3, vec![]), Self::Left => (2, vec![1., 2.]), Self::Right => (2, vec![2., 1.]) };
        Some(Columns { count, space: COLUMN_GAP, widths, separator })
    }
}

const SCOPES: [(&str, &str); 2] = [("本节", "This section"), ("整篇文档", "Whole document")];

impl WriterView {
    /// The Section block whose settings cover the caret; `None` is the last
    /// section (the document setup).
    pub fn caret_section(&self) -> Option<BlockId> {
        let top = match self.core.path(self.core.sel.head.block)?.first()? { crate::editor::core::Seg::Child(i) | crate::editor::core::Seg::Cell(i, ..) => *i };
        self.core.doc.blocks.get(top..)?.iter().find(|b| matches!(b.kind, BlockKind::Section { .. })).map(|b| b.id)
    }

    /// The setup the caret's section uses.
    pub fn caret_page(&self) -> PageSetup {
        self.caret_section().and_then(|id| self.core.section_setup(id)).unwrap_or_else(|| self.page_setup().clone())
    }

    /// Edit the caret's section, or every section (`whole`).
    pub(super) fn edit_pages(&mut self, whole: bool, f: impl Fn(&mut PageSetup), cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Structure, cx) { return; }
        let sections: Vec<BlockId> = if whole { self.core.doc.blocks.iter().filter(|b| matches!(b.kind, BlockKind::Section { .. })).map(|b| b.id).collect() } else { self.caret_section().into_iter().collect() };
        let mut changed = false;
        // One undo step for the command: after the first change, the rest join it.
        for id in sections {
            let Some(mut setup) = self.core.section_setup(id) else { continue };
            f(&mut setup);
            if self.core.set_section_page(id, setup) { if !changed { self.core.join_edit_batch(); } changed = true; }
        }
        let mut page = false;
        if whole || self.caret_section().is_none() {
            let mut setup = self.page_setup().clone();
            f(&mut setup);
            page = self.core.set_page_state(setup);
        }
        self.core.end_edit_batch();
        if changed || page {
            self.changed(cx);
            if changed { self.persist_library_document(cx); }
            if page { self.persist_library_page(cx); }
        } else { self.show_track_error(cx); }
    }

    /// 水印 (document-wide); `None` removes it.
    pub fn set_watermark(&mut self, mark: Option<Watermark>, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Structure, cx) { return; }
        let mut setup = self.page_setup().clone();
        if setup.watermark == mark { return; }
        setup.watermark = mark;
        if self.core.set_page_state(setup) { self.changed(cx); self.persist_library_page(cx); } else { self.show_track_error(cx); }
    }

    pub fn set_watermark_preset(&mut self, i: usize, cx: &mut Context<Self>) {
        let (zh, en) = WATERMARKS[i.min(WATERMARKS.len() - 1)];
        let mut mark = Watermark::text(tr(zh, en));
        // Keep the current look (font, color, layout) when only the words change.
        if let Some(Watermark::Text { font, size, color, semi, diagonal, .. }) = self.page_setup().watermark.clone()
            && let Watermark::Text { font: f, size: s, color: c, semi: m, diagonal: d, .. } = &mut mark
        { (*f, *s, *c, *m, *d) = (font, size, color, semi, diagonal); }
        self.set_watermark(Some(mark), cx);
    }

    /// 水印 › 图片水印…: pick a picture (stored like an inserted image),
    /// washed out and fitted to the page.
    pub fn pick_watermark_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Structure, cx) { return; }
        if let Some(p) = crate::devtools::take_pick().and_then(|paths| paths.into_iter().next()) { self.watermark_image_path(&p, cx); return; }
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some(tr("选择水印图片", "Choose watermark picture").into()), extensions: None });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await && let Some(p) = paths.into_iter().next() {
                let _ = this.update_in(cx, |v, _, cx| v.watermark_image_path(&p, cx));
            }
        }).detach();
    }

    fn watermark_image_path(&mut self, p: &std::path::Path, cx: &mut Context<Self>) {
        match self.image_src_of(p) {
            Some(src) => self.set_watermark(Some(Watermark::Image { src, scale: 0., washout: true }), cx),
            None => self.toast(crate::settings::text("识别图片宽高失败")),
        }
    }

    /// Store a picked picture under the app's assets; its `src`.
    fn image_src_of(&self, p: &std::path::Path) -> Option<String> {
        let ext = p.extension().and_then(|s| s.to_str()).unwrap_or("png").to_string();
        let block = std::fs::read(p).ok().and_then(|b| crate::editor::image::image_block_in(&super::docview::media_root().join("assets"), &b, &ext).ok())?;
        match block.into_data().kind { BlockKind::Image { src, .. } => Some(src), _ => None }
    }

    /// 水印 › 自定义水印…
    pub fn open_watermark_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.page_setup().watermark.clone();
        let (kind, text, font, size, color, semi, diagonal, src, scale, washout) = match &current {
            None => (0, tr("机密", "CONFIDENTIAL").to_string(), "宋体".to_string(), String::new(), "#C0C0C0".to_string(), true, true, String::new(), String::new(), true),
            Some(Watermark::Text { text, font, size, color, semi, diagonal }) => (1, text.clone(), font.clone(), if *size > 0. { format!("{size}") } else { String::new() }, format!("#{color:06X}"), *semi, *diagonal, String::new(), String::new(), true),
            Some(Watermark::Image { src, scale, washout }) => (2, String::new(), "宋体".into(), String::new(), "#C0C0C0".into(), true, true, src.clone(), if *scale > 0. { format!("{}", (scale * 100.).round()) } else { String::new() }, *washout),
        };
        let spec = FormSpec::new("dlg-watermark", "水印", "Watermark", vec![
            Row::choice("kind", "类型", "Type", &[("无水印", "None"), ("文字水印", "Text"), ("图片水印", "Picture")], kind),
            Row::field("text", "文字", "Text", text),
            Row::field("font", "字体", "Font", font),
            Row::field("size", "字号（磅，空为自动）", "Size (pt, empty = auto)", size),
            Row::field("color", "颜色", "Color", color),
            Row::check("semi", "半透明", "Semitransparent", semi),
            Row::choice("layout", "版式", "Layout", &[("斜式", "Diagonal"), ("水平", "Horizontal")], usize::from(!diagonal)),
            Row::field("src", "图片文件", "Picture file", src),
            Row::field("scale", "缩放（%，空为自动）", "Scale (%, empty = auto)", scale),
            Row::check("washout", "冲蚀", "Washout", washout),
            Row::note("图片可填文件路径，或用「水印 › 图片水印…」选择。", "Type a picture path, or use Watermark › Picture watermark…"),
        ]).width(480.).validate(|v| {
            if v.choice("kind") == 1 && v.text("text").trim().is_empty() { return Err(tr("请输入水印文字", "Enter the watermark text")); }
            if v.choice("kind") == 2 && v.text("src").trim().is_empty() { return Err(tr("请填写图片文件", "Enter a picture file")); }
            if !v.text("size").trim().is_empty() && v.num("size").is_none_or(|n| !(6. ..=400.).contains(&n)) { return Err(tr("字号须在 6–400 磅之间", "Size must be 6–400 pt")); }
            if !v.text("scale").trim().is_empty() && v.num("scale").is_none_or(|n| !(1. ..=1000.).contains(&n)) { return Err(tr("缩放须在 1–1000% 之间", "Scale must be 1–1000%")); }
            if parse_color(v.text("color")).is_none() { return Err(tr("颜色请用 #RRGGBB", "Use #RRGGBB colors")); }
            Ok(())
        });
        self.dialogs.update(cx, |d, cx| d.open_form(spec, window, cx));
    }

    pub(super) fn apply_watermark_form(&mut self, v: &FormValues, cx: &mut Context<Self>) {
        let mark = match v.choice("kind") {
            1 => Some(Watermark::Text { text: v.text("text").trim().to_string(), font: v.text("font").trim().to_string(), size: v.num("size").unwrap_or(0.), color: parse_color(v.text("color")).unwrap_or(0xC0C0C0), semi: v.check("semi"), diagonal: v.choice("layout") == 0 }),
            2 => {
                let raw = v.text("src").trim();
                let path = std::path::Path::new(raw);
                let src = if path.is_absolute() && path.is_file() { self.image_src_of(path) } else { Some(raw.to_string()) };
                let Some(src) = src else { self.toast(crate::settings::text("识别图片宽高失败")); return };
                Some(Watermark::Image { src, scale: v.num("scale").map_or(0., |s| s / 100.), washout: v.check("washout") })
            }
            _ => None,
        };
        self.set_watermark(mark, cx);
    }

    /// 页面布局 › 页面边框…
    pub fn open_page_borders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let b = self.caret_page().borders.unwrap_or(PageBorders { line: BorderLine { style: LineStyle::Single, color: 0, width: 0.5, space: 24. }, sides: [false; 4], from_page: true, apply: BorderApply::All });
        let styles: Vec<(&str, &str)> = LineStyle::ALL.iter().map(|(_, zh, en)| (*zh, *en)).collect();
        let spec = FormSpec::new("dlg-page-borders", "页面边框", "Page borders", vec![
            Row::check("top", "上边框", "Top", b.sides[0]),
            Row::check("bottom", "下边框", "Bottom", b.sides[2]),
            Row::check("left", "左边框", "Left", b.sides[1]),
            Row::check("right", "右边框", "Right", b.sides[3]),
            Row::choice("style", "线型", "Style", &styles, LineStyle::ALL.iter().position(|(s, ..)| *s == b.line.style).unwrap_or(0)),
            Row::field("color", "颜色", "Color", format!("#{:06X}", b.line.color)),
            Row::field("width", "宽度（磅）", "Width (pt)", format!("{}", b.line.width)),
            Row::field("space", "距离（磅）", "Margin (pt)", format!("{}", b.line.space)),
            Row::choice("from", "度量依据", "Measure from", &[("页边", "Page edge"), ("文字", "Text")], usize::from(!b.from_page)),
            Row::choice("apply", "应用于", "Apply to", &[("所有页", "All pages"), ("仅首页", "First page only"), ("除首页外所有页", "All except first page")], match b.apply { BorderApply::All => 0, BorderApply::FirstOnly => 1, BorderApply::NotFirst => 2 }),
            Row::choice("scope", "范围", "Scope", &SCOPES, 0),
            Row::note("四边都不选即删除页面边框。", "Clear every side to remove the border."),
        ]).button("box", "方框", "Box").validate(|v| {
            if v.num("width").is_none_or(|n| !(0.25..=12.).contains(&n)) { return Err(tr("宽度须在 0.25–12 磅之间", "Width must be 0.25–12 pt")); }
            if v.num("space").is_none_or(|n| !(0. ..=31.).contains(&n)) { return Err(tr("距离须在 0–31 磅之间", "Margin must be 0–31 pt")); }
            if parse_color(v.text("color")).is_none() { return Err(tr("颜色请用 #RRGGBB", "Use #RRGGBB colors")); }
            Ok(())
        });
        self.dialogs.update(cx, |d, cx| d.open_form(spec, window, cx));
    }

    pub(super) fn apply_borders_form(&mut self, v: &FormValues, cx: &mut Context<Self>) {
        let boxed = v.action == Some("box");
        let sides = if boxed { [true; 4] } else { [v.check("top"), v.check("left"), v.check("bottom"), v.check("right")] };
        let borders = sides.iter().any(|s| *s).then(|| PageBorders {
            line: BorderLine { style: LineStyle::ALL[v.choice("style").min(LineStyle::ALL.len() - 1)].0, color: parse_color(v.text("color")).unwrap_or(0), width: v.num("width").unwrap_or(0.5), space: v.num("space").unwrap_or(24.) },
            sides, from_page: v.choice("from") == 0,
            apply: [BorderApply::All, BorderApply::FirstOnly, BorderApply::NotFirst][v.choice("apply").min(2)],
        });
        self.set_page_borders(borders, v.choice("scope") == 1, cx);
    }

    pub fn set_page_borders(&mut self, borders: Option<PageBorders>, whole: bool, cx: &mut Context<Self>) {
        self.edit_pages(whole, |s| s.borders = borders.clone(), cx);
    }

    /// 分栏 › preset (the caret's section).
    pub fn set_column_preset(&mut self, preset: ColumnPreset, cx: &mut Context<Self>) {
        let sep = self.caret_page().columns.is_some_and(|c| c.separator);
        self.set_columns(preset.columns(sep), false, cx);
    }

    pub fn set_columns(&mut self, columns: Option<Columns>, whole: bool, cx: &mut Context<Self>) {
        self.edit_pages(whole, |s| s.columns = columns.clone(), cx);
    }

    /// 分栏 › 更多分栏…
    pub fn open_columns_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let c = self.caret_page().columns.unwrap_or(Columns { count: 1, space: COLUMN_GAP, widths: vec![], separator: false });
        let ratio = c.widths.iter().map(|w| format!("{}", (w * 100.).round() / 100.)).collect::<Vec<_>>().join(",");
        let spec = FormSpec::new("dlg-columns", "分栏", "Columns", vec![
            Row::field("count", "栏数", "Number of columns", format!("{}", c.count)),
            Row::field("space", "间距（厘米）", "Spacing (cm)", cm(c.space)),
            Row::field("widths", "栏宽比例（如 1,2；空为等宽）", "Width ratio (e.g. 1,2; empty = equal)", ratio),
            Row::check("sep", "分隔线", "Line between", c.separator),
            Row::choice("scope", "应用于", "Apply to", &SCOPES, 0),
        ]).validate(|v| {
            if v.num("count").is_none_or(|n| !(1. ..=12.).contains(&n) || n.fract() != 0.) { return Err(tr("栏数须为 1–12", "Columns must be 1–12")); }
            if v.num("space").is_none_or(|n| !(0. ..=10.).contains(&n)) { return Err(tr("间距须在 0–10 厘米之间", "Spacing must be 0–10 cm")); }
            let widths = parse_widths(v.text("widths"));
            if widths.as_ref().is_none_or(|w| !w.is_empty() && w.len() != v.num("count").unwrap_or(1.) as usize) { return Err(tr("栏宽比例的个数须等于栏数", "Give one width per column")); }
            Ok(())
        });
        self.dialogs.update(cx, |d, cx| d.open_form(spec, window, cx));
    }

    pub(super) fn apply_columns_form(&mut self, v: &FormValues, cx: &mut Context<Self>) {
        let count = v.num("count").unwrap_or(1.) as u8;
        let cols = (count > 1).then(|| Columns { count, space: px_of_cm(v.num("space").unwrap_or(0.75)), widths: parse_widths(v.text("widths")).unwrap_or_default(), separator: v.check("sep") });
        self.set_columns(cols, v.choice("scope") == 1, cx);
    }
}

/// `#RRGGBB` (or bare hex) → 0xRRGGBB.
pub(super) fn parse_color(s: &str) -> Option<u32> {
    let h = s.trim().trim_start_matches('#');
    (h.len() == 6).then(|| u32::from_str_radix(h, 16).ok()).flatten()
}

/// "1,2" → [1, 2]; empty → []; anything else → None.
fn parse_widths(s: &str) -> Option<Vec<f32>> {
    if s.trim().is_empty() { return Some(vec![]); }
    s.split([',', '，', ' ']).filter(|p| !p.is_empty()).map(|p| p.trim().parse::<f32>().ok().filter(|w| *w > 0. && w.is_finite())).collect()
}

#[cfg(test)]
mod tests {
    use super::{ColumnPreset, WriterView};
    use crate::model::{Block, BlockKind, Document};
    use crate::page::{LineStyle, Watermark};
    use gpui::{Context, TestAppContext, Window};

    #[gpui::test]
    fn watermark_borders_and_columns_from_the_ribbon_and_dialogs(cx: &mut TestAppContext) {
        let mut blocks: Vec<Block> = (0..3).map(|i| Block::text(&format!("第一节 {i}"))).collect();
        blocks.push(Block::new(BlockKind::Section { setup: Box::default(), raw: String::new(), source_hf_refs: None }, Default::default()));
        blocks.extend((0..3).map(|i| Block::text(&format!("第二节 {i}"))));
        let v = cx.add_window(|window, cx| WriterView::build(Document { blocks, ..Default::default() }, None, Default::default(), window, cx));
        v.update(cx, run).unwrap();
    }

    fn run(v: &mut WriterView, window: &mut Window, cx: &mut Context<WriterView>) {
        let first = v.core.doc.blocks[0].id;
        let section = v.core.doc.blocks[3].id;
        let last = v.core.doc.blocks[4].id;
        let caret = |v: &mut WriterView, id| v.core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(id, 0));
        // 水印: preset, custom dialog, removal; undo restores.
        v.set_watermark_preset(0, cx);
        assert!(matches!(&v.page_setup().watermark, Some(Watermark::Text { text, diagonal: true, .. }) if !text.is_empty()));
        v.open_watermark_dialog(window, cx);
        v.dialogs.update(cx, |d, cx| { d.set_form_text("text", "仅供审阅", cx); d.set_form_text("size", "40", cx); d.set_form_text("color", "#FF0000", cx); d.set_form_pick("layout", 1, cx); d.set_form_pick("semi", 0, cx); });
        let values = v.dialogs.read(cx).form_values(cx).unwrap();
        v.apply_form(&values, window, cx);
        assert_eq!(v.page_setup().watermark, Some(Watermark::Text { text: "仅供审阅".into(), font: "宋体".into(), size: 40., color: 0xFF0000, semi: false, diagonal: false }));
        v.core.undo();
        v.changed(cx);
        assert!(matches!(&v.page_setup().watermark, Some(Watermark::Text { diagonal: true, .. })));
        v.set_watermark(None, cx);
        assert!(v.page_setup().watermark.is_none());
        // 分栏 on the first section only; the last section keeps one column.
        caret(v, first);
        assert_eq!(v.caret_section(), Some(section));
        v.set_column_preset(ColumnPreset::Left, cx);
        assert_eq!(v.core.section_setup(section).unwrap().columns.unwrap().widths, vec![1., 2.]);
        assert!(v.page_setup().columns.is_none());
        caret(v, last);
        assert_eq!(v.caret_section(), None);
        v.open_columns_dialog(window, cx);
        v.dialogs.update(cx, |d, cx| { d.set_form_text("count", "3", cx); d.set_form_pick("sep", 1, cx); d.set_form_pick("scope", 1, cx); });
        let values = v.dialogs.read(cx).form_values(cx).unwrap();
        v.apply_form(&values, window, cx);
        for s in [v.page_setup().clone(), v.core.section_setup(section).unwrap()] {
            let c = s.columns.unwrap();
            assert_eq!((c.count, c.separator, c.widths.len()), (3, true, 0));
        }
        v.repaginate(window);
        let full = v.page_setup().content_w();
        assert!(v.pages.pages.iter().flat_map(|p| p.bands.iter().flat_map(|b| &b.placements)).all(|pl| full - pl.x - pl.indent_right < full / 3.), "layout reflows into columns");
        v.set_column_preset(ColumnPreset::One, cx);
        assert!(v.page_setup().columns.is_none());
        // 页面边框 via the dialog's 方框 button, whole document.
        v.open_page_borders(window, cx);
        v.dialogs.update(cx, |d, cx| { d.set_form_pick("style", 1, cx); d.set_form_text("color", "#0070C0", cx); d.set_form_text("width", "1.5", cx); d.set_form_pick("apply", 2, cx); d.set_form_pick("scope", 1, cx); });
        let mut values = v.dialogs.read(cx).form_values(cx).unwrap();
        values.action = Some("box");
        v.apply_form(&values, window, cx);
        let b = v.page_setup().borders.clone().unwrap();
        assert_eq!((b.sides, b.line.style, b.line.color, b.line.width, b.apply), ([true; 4], LineStyle::Double, 0x0070C0, 1.5, crate::page::BorderApply::NotFirst));
        assert_eq!(v.core.section_setup(section).unwrap().borders, Some(b));
        // One undo takes the whole-document change back from every section.
        v.core.undo();
        v.changed(cx);
        assert!(v.page_setup().borders.is_none() && v.core.section_setup(section).unwrap().borders.is_none());
        v.core.redo();
        v.changed(cx);
        assert_eq!(v.core.section_setup(section).unwrap().borders, v.page_setup().borders);
        assert!(v.page_setup().borders.is_some());
        // The DOCX carries all three back.
        v.set_watermark_preset(2, cx);
        let bytes = pureoffice_core::docx::export(&v.core.doc, &pureoffice_core::docx::Options { page: Some(v.page_setup()), ..Default::default() }).bytes;
        let back = pureoffice_core::docx::import(&bytes, &Default::default()).unwrap();
        assert_eq!(back.page.watermark, v.page_setup().watermark);
        assert_eq!(back.page.borders, v.page_setup().borders);
        // Every 分栏 / 边框 / 水印 command is in the ribbon (and so in search).
        let ids: Vec<_> = super::super::ribbon::ribbon().commands().iter().map(|c| c.id).collect();
        for id in ["rb-watermark", "rb-page-borders", "rb-columns"] { assert!(ids.contains(&id), "{id}"); }
    }
}
