//! Random-edit fuzzer: drives [`Core`] the way the view does (a selection,
//! then one editing command) from a rich seed document and checks the model
//! invariants after every step, plus a save round trip and full undo/redo.
//! Deterministic: a failure prints its seed and step for replay.

use super::core::*;
use super::table_ops::{CellSel, CellSelKind};
use crate::docxml::{parse, serialize};
use crate::model::*;
use std::collections::{HashMap, HashSet};

const SEED_DOC: &str = r#"<title>随机 <b>编辑</b></title>
<h1>标题一</h1>
<p>普通 <b>加粗</b> <em>斜体</em> <code>code</code> 😀👍🏽 中文<br/>第二行</p>
<h2 folded="true">可折叠</h2>
<p>折叠内容</p>
<ul><li>一<ul><li>一.一</li><li>一.二</li></ul></li><li>二</li></ul>
<ol><li seq="3">三</li><li>四</li></ol>
<checkbox done="true">完成</checkbox>
<blockquote><p>引用一</p><p>引用二</p></blockquote>
<pre lang="rust"><code>fn main() {
    let s = "é";
}</code></pre>
<hr/>
<callout emoji="💡"><p>提示</p><ul><li>提示列表</li></ul></callout>
<grid><column width-ratio="0.5"><p>左</p></column><column width-ratio="0.5"><p>右</p><p>右二</p></column></grid>
<table><colgroup><col width="120"/><col width="80"/><col width="80"/></colgroup><thead><tr><th><p>A</p></th><th><p>B</p></th><th><p>C</p></th></tr></thead><tbody><tr><td colspan="2" rowspan="2"><p>合并</p><ul><li>格内列表</li></ul></td><td><p>3</p></td></tr><tr><td><p>6</p></td></tr><tr><td><p>7</p></td><td><p>8</p></td><td><pre lang="text"><code>a
b</code></pre></td></tr></tbody></table>
<table><colgroup><col width="120" align="left"/><col width="80" align="center"/><col width="80" align="right"/></colgroup><thead><tr><th><p align="left">Left</p></th><th><p align="center">Center</p></th><th><p align="right">Right</p></th></tr></thead><tbody><tr><td><p align="left">1</p></td><td><p align="center">2</p></td><td><p align="right">3</p></td></tr></tbody></table>
<p>公式 <latex>E=mc^2</latex> 结束</p>
<p></p>
<markdown-source>&lt;div&gt;保留&lt;/div&gt;</markdown-source>
"#;

const TEXTS: &[&str] = &["a", "中文", "😀", " ", "ab cd", "é", "👍🏽", "x"];
const PASTES: &[&str] = &["一\n二", "a\n\nb\nc", "\n", "😀\n中", "line"];

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[self.below(xs.len())]
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }
}

/// A char-boundary offset in the unit's text (0 for atomic units).
fn offset_in(c: &Core, id: BlockId, rng: &mut Rng) -> usize {
    let Some(t) = c.text_of(id) else { return 0 };
    let mut o = rng.below(t.len() + 1);
    while !t.text.is_char_boundary(o) {
        o -= 1;
    }
    o
}

/// A caret or a range inside one scope, as mouse and keyboard produce.
fn random_selection(c: &mut Core, rng: &mut Rng) {
    let us = c.units();
    let a = *rng.pick(&us);
    let same: Vec<Unit> = us.iter().copied().filter(|u| u.scope == a.scope).collect();
    let b = if rng.chance(60) { a } else { *rng.pick(&same) };
    c.block_sel = None;
    c.cell_sel = None;
    let anchor = Pos::new(a.id, offset_in(c, a.id, rng));
    let head = Pos::new(b.id, offset_in(c, b.id, rng));
    c.sel = Selection { anchor, head };
    c.fix_selection();
}

fn random_kind(rng: &mut Rng) -> BlockKind {
    match rng.below(7) {
        0 => BlockKind::Text,
        1 => BlockKind::Heading { level: 1 + rng.below(9) as u8, seq_auto: false },
        2 => BlockKind::Bullet,
        3 => BlockKind::Ordered { seq: None },
        4 => BlockKind::Todo { done: false },
        5 => BlockKind::Quote,
        _ => BlockKind::Code { lang: "plaintext".into(), caption: None, wrap: false },
    }
}

fn tables(doc: &Document) -> Vec<BlockId> {
    let mut out = vec![];
    doc.for_each_block(|b| {
        if matches!(b.kind, BlockKind::Table(_)) {
            out.push(b.id)
        }
    });
    out
}

/// One editing command; returns its name for the failure report.
fn step(c: &mut Core, rng: &mut Rng) -> String {
    if rng.chance(70) {
        random_selection(c, rng);
    }
    if std::env::var("FDL_FUZZ_TRACE").is_ok() {
        eprintln!("  before: sel {:?} block_sel {:?}", c.sel, c.block_sel);
    }
    if c.block_sel.is_some() {
        return block_mode_step(c, rng);
    }
    let us = c.units();
    let any = |rng: &mut Rng| rng.pick(&us).id;
    match rng.below(52) {
        48..=50 => {
            // 复制 / 剪切, then 粘贴 somewhere: as the clipboard has it, a document's XML.
            if rng.chance(30) { over_tables(c, &us, rng); }
            let Some(d) = clipboard(c) else { return "copy: nothing".into() };
            let cut = rng.chance(40);
            if cut { c.delete_selection(); c.cell_sel = None; }
            if rng.chance(80) { random_selection(c, rng); }
            if rng.chance(20) { over_tables(c, &c.units(), rng); }
            let same = rng.chance(50);
            let name = format!("{} and paste_doc({:?}, {same}) at {:?}", if cut { "cut" } else { "copy" }, serialize(&d), c.sel);
            c.paste_doc(d, same);
            // One that was refused leaves the selection, over the edge of a table or not.
            assert!(c.sel.is_collapsed() || c.take_track_error().is_some(), "{name}: {:?}", c.sel);
            if !c.sel.is_collapsed() { c.sel = Selection::caret(c.sel.head); }
            name
        }
        51 => {
            let s = *rng.pick(PASTES);
            c.paste_lines(s);
            format!("paste_lines({s:?})")
        }
        47 => {
            // 自动更正 right after typing.
            let b = any(rng);
            c.sel = Selection::caret(Pos::new(b, c.len_of(b)));
            c.insert_text(rng.pick(&["teh ", "(c)", "a--b", "再接再励", "end. it "]));
            let (head, tail) = (c.sel.head, c.len_of(c.sel.head.block) - c.sel.head.offset);
            if let Some(f) = c.autocorrect_fix(&crate::autocorrect::AutoCorrect::default()) && c.autocorrect(head.block, &f) {
                assert_eq!(c.len_of(head.block) - c.sel.head.offset, tail, "the caret stays after what was typed");
            }
            "autocorrect".into()
        }
        46 => {
            // 索引: mark / clear entries, insert an index.
            let b = any(rng);
            match rng.below(3) {
                0 => { c.sel = Selection::caret(Pos::new(b, 0)); c.mark_index_entry(rng.pick(&["北京", "北京:海淀", "apple"])); "mark_index_entry".into() }
                1 => { c.clear_index_entries(None); "clear_index_entries".into() }
                _ => { c.insert_index(1 + rng.below(3) as u8); "insert_index".into() }
            }
        }
        45 => {
            // 大纲视图: move a section, promote / demote a heading.
            let heads: Vec<_> = c.doc.blocks.iter().filter(|b| matches!(b.kind, BlockKind::Heading { .. })).map(|b| b.id).collect();
            if heads.is_empty() { return "outline_skipped".into(); }
            let h = *rng.pick(&heads);
            if rng.chance(50) { c.move_section(h, rng.chance(50)); "move_section".into() } else { c.shift_heading(h, if rng.chance(50) { 1 } else { -1 }); "shift_heading".into() }
        }
        44 => {
            // 表格样式.
            let ts = tables(&c.doc);
            if ts.is_empty() { return "table_look_skipped".into(); }
            let t = *rng.pick(&ts);
            let style = rng.pick(&crate::table_style::TABLE_STYLES).id;
            let (rows, last) = (rng.chance(50), rng.chance(30));
            let head = rng.below(2);
            if rng.chance(25) {
                let nr = c.table(t).map_or(0, |t| t.rows.len());
                if nr > 0 { let r = rng.below(nr); c.select_cells(CellSel { table: t, anchor: (r, 0), head: (r, 0), kind: CellSelKind::Range }); c.table_set_vertical(rng.chance(50)); }
                return "table_set_vertical".into();
            }
            if rng.chance(20) { c.set_table_look(t, |l, _, _| *l = None); } else { c.set_table_look(t, |l, h, col| { *l = Some(crate::model::TableLook { style: style.into(), banded_rows: rows, banded_cols: false, last_row: last }); *h = head; *col = last; }); }
            "set_table_look".into()
        }
        43 => {
            // 书签 / 域 / 题注.
            let b = any(rng);
            match rng.below(5) {
                0 => { c.sel = Selection::caret(Pos::new(b, 0)); c.add_bookmark(rng.pick(&["b1", "b2", "书签"])); "add_bookmark".into() }
                1 => { c.delete_bookmark(rng.pick(&["b1", "b2", "书签"])); "delete_bookmark".into() }
                2 => { c.insert_field(rng.pick(&["REF b1 \\h", "PAGEREF b2 \\h", "MERGEFIELD 姓名", "SEQ 图 \\r 10", "SEQ 图 \\c \\* roman", "SEQ 表 \\s 1", "SEQ 表 b1", "SEQ 公式 \\h", "SEQ 图 \\x"]), "域"); "insert_field".into() }
                3 => { c.update_fields(|_, code| code.starts_with("PAGEREF").then_some("7".to_string())); "update_fields".into() }
                _ => { c.insert_caption(b, rng.chance(50), rng.pick(&["表", "图", "公式"]), "说明"); "insert_caption".into() }
            }
        }
        42 => {
            // 段落扩展: 制表位 / 段落边框 / 首字下沉.
            let b = any(rng);
            let pos = 10. + rng.below(500) as f32;
            match rng.below(4) {
                0 => c.update_para_ext(&[b], |e| e.tabs.push(crate::model::TabStop { pos, align: crate::model::TabAlign::ALL[(pos as usize) % 4].0, leader: crate::model::TabLeader::Dot })),
                1 => c.update_para_ext(&[b], |e| e.tabs.clear()),
                2 => c.update_para_ext(&[b], |e| e.borders = (pos > 200.).then(|| crate::model::ParaBorders { line: Default::default(), sides: [true; 4] })),
                _ => c.update_para_ext(&[b], |e| e.drop_cap = (pos > 200.).then_some(crate::model::DropCap { lines: 3, margin: false, font: None, distance: 0. })),
            };
            "update_para_ext".into()
        }
        41 => {
            // 样式: define / apply / delete.
            let id = *rng.pick(&["S1", "S2", "Normal", "Heading1"]);
            match rng.below(3) {
                0 => { c.define_style(crate::model::StyleDef { id: id.into(), name: id.into(), based_on: rng.chance(50).then(|| (*rng.pick(&["Normal", "Heading1", "Heading2", "S1", "S2"])).to_string()), size: rng.chance(50).then(|| 8. + rng.below(20) as f32), bold: rng.chance(50).then(|| rng.chance(50)), space_before: rng.chance(50).then(|| rng.below(30) as f32), ..Default::default() }); "define_style".into() }
                1 => { let b = any(rng); c.apply_style(&[b], id); "apply_style".into() }
                _ => { c.delete_style(id); "delete_style".into() }
            }
        }
        40 => {
            use pureoffice_opc::chart::ChartKind;
            let charts: Vec<_> = c.doc.blocks.iter().filter(|b| matches!(b.kind, BlockKind::Chart(_))).map(|b| b.id).collect();
            let kind = *rng.pick(&ChartKind::ALL);
            if charts.is_empty() || rng.chance(30) { c.insert_chart(crate::model::ChartBlock::sample(kind)); return "insert_chart".into(); }
            let id = *rng.pick(&charts);
            let mut chart = c.chart(id).unwrap();
            if rng.chance(50) { let _ = chart.chart.set_kind(kind); } else if let Some(v) = chart.chart.series.first_mut().and_then(|s| s.values.first_mut()) { *v = Some(rng.below(100) as f64); }
            chart.w = 100. + rng.below(500) as f32;
            c.set_chart(id, chart);
            "set_chart".into()
        }
        39 => {
            let boxes: Vec<_> = c.doc.blocks.iter().filter(|b| matches!(b.kind, BlockKind::TextBox(_))).map(|b| b.id).collect();
            if boxes.is_empty() { return "set_textbox_skipped".into(); }
            let id = *rng.pick(&boxes);
            let mut t = c.textbox(id).unwrap();
            t.shape = rng.pick(&crate::model::BoxShape::GALLERY).0;
            t.wrap = *rng.pick(&[None, Some(crate::model::ImageWrap::InFront), Some(crate::model::ImageWrap::Square)]);
            t.pos = (rng.below(300) as f32 - 100., rng.below(200) as f32);
            t.w = Some(20. + rng.below(400) as f32);
            t.fill = rng.chance(50).then(|| crate::model::ColorName("#4472C4".into()));
            c.set_textbox(id, t);
            "set_textbox".into()
        }
        38 => {
            use crate::editor::case::CaseChange::*;
            let mode = *rng.pick(&[Upper, Lower, Sentence, Title, Toggle, HalfWidth, FullWidth]);
            c.change_case(mode);
            format!("change_case({mode:?})")
        }
        37 => {
            let tables: Vec<_> = c.doc.blocks.iter().filter_map(|block| matches!(block.kind, BlockKind::Table(_)).then_some(block.id)).collect();
            if tables.is_empty() { return "tracked_table_column_skipped".into(); }
            let table = *rng.pick(&tables);
            let count = c.table(table).unwrap().ncols();
            c.set_tracking(true, "Fuzz Author");
            if rng.chance(50) { c.table_insert(table, true, rng.below(count + 1)); }
            else if count > 0 {
                let col = rng.below(count);
                c.select_cells(CellSel { table, anchor: (0, col), head: (0, col), kind: CellSelKind::Cols });
                c.table_delete_selected();
            }
            if rng.chance(30) && let Some(group) = c.table(table).and_then(|table| table.column_grid.as_ref()).map(|grid| grid.id.clone()) {
                c.review_by_id(ReviewKind::TableColumn, &group, rng.chance(50));
            }
            "tracked_table_column".into()
        }
        36 => {
            let ids: Vec<_> = c.doc.blocks.iter().filter(|block| crate::move_revision::plain(block) && block.move_revision.is_none()).map(|block| block.id).collect();
            if ids.len() < 2 { return "move_skipped".into(); }
            c.set_tracking(true, "Fuzz Author");
            c.move_block(*rng.pick(&ids), *rng.pick(&ids), rng.below(2) == 0);
            "tracked_move".into()
        }
        35 => {
            let sections: Vec<_> = c.doc.blocks.iter().filter(|block| matches!(block.kind, BlockKind::Section { .. })).map(|block| block.id).collect();
            if sections.is_empty() { return "tracked_section_skipped".into(); }
            let section = *rng.pick(&sections);
            let mut setup = c.section_setup(section).unwrap();
            setup.portrait = !setup.portrait;
            c.set_tracking(true, "Fuzz Author");
            c.set_section_page(section, setup);
            "tracked_section_page".into()
        }
        34 => {
            let mut tables = Vec::new();
            c.doc.for_each_block(|block| if matches!(block.kind, BlockKind::Table(_)) { tables.push(block.id); });
            if tables.is_empty() { return "tracked_table_row_skipped".into(); }
            let table = *rng.pick(&tables);
            let nr = c.table(table).map_or(0, |table| table.rows.len());
            c.set_tracking(true, "Fuzz Author");
            if rng.chance(50) {
                c.table_insert(table, false, rng.below(nr + 1));
                "tracked_table_row_insert".into()
            } else if nr > 0 {
                let row = rng.below(nr);
                c.select_cells(CellSel { table, anchor: (row, 0), head: (row, 0), kind: CellSelKind::Rows });
                c.table_delete_selected();
                "tracked_table_row_delete".into()
            } else { "tracked_table_row_skipped".into() }
        }
        33 => {
            let candidates: Vec<_> = us.windows(2).filter_map(|pair| {
                let (left, right) = (pair[0], pair[1]);
                (left.scope == right.scope
                    && left.text && right.text
                    && c.block(left.id).is_some_and(|b| matches!(b.kind, BlockKind::Text) && b.children.is_empty())
                    && c.block(right.id).is_some_and(|b| matches!(b.kind, BlockKind::Text) && b.children.is_empty()))
                    .then_some((left.id, right.id))
            }).collect();
            if !candidates.is_empty() {
                let (left, right) = *rng.pick(&candidates);
                c.set_tracking(true, "Fuzz Author");
                c.sel = Selection::caret(Pos::new(right, 0));
                c.backspace();
                format!("tracked_boundary_delete({left:?}, {right:?})")
            } else { "tracked_boundary_delete_skipped".into() }
        }
        32 => {
            let candidates: Vec<_> = us.iter().filter(|unit| unit.text
                && c.block(unit.id).is_some_and(|b| matches!(b.kind, BlockKind::Text) && b.children.is_empty())).map(|unit| unit.id).collect();
            if !candidates.is_empty() {
                let id = *rng.pick(&candidates);
                let offset = offset_in(c, id, rng);
                c.set_tracking(true, "Fuzz Author");
                c.sel = Selection::caret(Pos::new(id, offset));
                c.enter();
                format!("tracked_paragraph_split({id:?}, {offset})")
            } else { "tracked_paragraph_split_skipped".into() }
        }
        31 => {
            let slot = match rng.below(6) {
                0 => HeaderFooterSlot::Header,
                1 => HeaderFooterSlot::HeaderEven,
                2 => HeaderFooterSlot::Footer,
                3 => HeaderFooterSlot::FooterEven,
                4 => HeaderFooterSlot::HeaderFirst,
                _ => HeaderFooterSlot::FooterFirst,
            };
            if rng.chance(50) {
                let text = if rng.chance(10) { "" } else { *rng.pick(TEXTS) };
                c.insert_header_footer_text(slot, text);
                "header_footer_insert".into()
            } else {
                c.delete_header_footer_text(slot);
                "header_footer_delete".into()
            }
        }
        30 => {
            let state = c.page_state().clone();
            let mut setup = state.setup().clone();
            let mut custom = state.custom_paper_mm();
            match rng.below(4) {
                0 => setup.portrait = !setup.portrait,
                1 => custom = if custom.is_some() { None } else { Some((211.234, 298.765)) },
                _ => {}
            }
            setup.custom_paper_mm = custom;
            c.set_page_state(setup);
            "page_state".into()
        }
        29 => { c.review_all(rng.chance(50)); "review_all".into() }
        28 => { c.review_at(c.sel.head, rng.chance(50)); "review_at".into() }
        27 => { if rng.chance(50) { c.undo(); "undo".into() } else { c.redo(); "redo".into() } }
        26 => {
            c.set_tracking(!c.doc.tracking.enabled, "Fuzz Author");
            "tracking_toggle".into()
        }
        25 => {
            let p = c.sel.head;
            if p.block != TITLE && c.kind_of(p.block).is_some_and(|k| k.has_text()) {
                let at = p.offset.min(c.len_of(p.block));
                c.replace_in_block(p.block, at..at, rng.pick(TEXTS));
            }
            "tracked_replace_in_block".into()
        }
        24=>{if let Some(u)=us.iter().find(|u|u.text&&u.id!=TITLE) {let id=u.id;let end=c.len_of(id);c.sel=Selection {anchor:Pos::new(id,0),head:Pos::new(id,end)};c.apply_marks(|m| {m.size=Some(40.);m.color_hex=Some(0xFF0000);});c.sel=Selection::caret(Pos::new(id,end));c.enter();c.insert_text("Serif Style X2");}"styled_enter".into()},
        23=>{
            let raw=us.iter().find_map(|u|c.block(u.id).filter(|b|crate::markdown::raw_source(b).is_some()).map(|b|b.id));
            let id=raw.unwrap_or_else(||{
                let id=c.insert_block(crate::markdown::source_block("<div>初始</div>"));
                c.sel=Selection::caret(Pos::new(id,0));id
            });
            c.checkpoint(EditKind::Other);
            c.replace_markdown_source(id,rng.pick(&["<div>编辑 & 保留</div>","[^a]: **注释**",""]));
            "replace_markdown_source".into()
        }
        0..=2 => {
            let s = *rng.pick(TEXTS);
            c.insert_text(s);
            format!("insert_text({s:?})")
        }
        3 => {
            c.enter();
            "enter".into()
        }
        4 | 5 => {
            c.backspace();
            "backspace".into()
        }
        6 => {
            c.delete_forward();
            "delete_forward".into()
        }
        7 => {
            c.delete_word_back();
            "delete_word_back".into()
        }
        8 => {
            c.indent();
            "indent".into()
        }
        9 => {
            c.outdent();
            "outdent".into()
        }
        10 => {
            let ids = c.selected_blocks();
            let kind = random_kind(rng);
            let name = format!("turn_into({ids:?}, {kind:?})");
            c.turn_into(&ids, kind);
            name
        }
        11 => {
            match rng.below(3) {
                0 => c.toggle_mark(|m| m.bold, |m, v| m.bold = v),
                1 => c.toggle_mark(|m| m.italic, |m, v| m.italic = v),
                _ => c.toggle_mark(|m| m.code, |m, v| m.code = v),
            }
            "toggle_mark".into()
        }
        12 => {
            c.select_all();
            if rng.chance(50) {
                c.select_all();
            }
            if rng.chance(50) {
                c.delete_selected_blocks();
                return "select_all+delete_selected_blocks".into();
            }
            "select_all".into()
        }
        13 => {
            let id = any(rng);
            c.select_block(id);
            c.delete_selected_blocks();
            format!("delete_selected_blocks({id:?})")
        }
        14 => {
            let fwd = rng.chance(50);
            c.cell_step(fwd);
            format!("cell_step({fwd})")
        }
        15 => {
            let s = *rng.pick(PASTES);
            c.paste_text(s);
            format!("paste_text({s:?})")
        }
        16 => {
            c.undo();
            "undo".into()
        }
        17 => {
            c.redo();
            "redo".into()
        }
        18 => {
            let id = any(rng);
            if c.can_fold(id) {
                c.toggle_fold(id);
            }
            format!("toggle_fold({id:?})")
        }
        19 => {
            let (a, b) = (any(rng), any(rng));
            let place = *rng.pick(&[DropPlace::Before, DropPlace::After, DropPlace::FirstChild]);
            c.move_blocks(&[a], b, place);
            format!("move_blocks({a:?}, {b:?}, {place:?})")
        }
        20 => table_step(c, rng),
        21 => object_step(c, rng),
        22 => {
            // task-30: note / section / tracked-change ops.
            match rng.below(7) {
                0 => {
                    c.insert_note(rng.chance(30), "注文");
                    "insert_note".into()
                }
                // task-35: text box insert + body edit.
                1 => {
                    let t = crate::model::TextBox { shape: crate::model::BoxShape::of(rng.pick(&["rect", "ellipse", "line", "rightArrow"])), ..Default::default() };
                    match c.insert_textbox(t) {
                        Some(id) => {
                            if rng.chance(50) { c.set_textbox_body(id, "框内文字"); }
                            if rng.chance(30) {
                                c.set_word_art(id, WordArt {
                                    fill: ColorName("red".into()),
                                    outline: rng.chance(50).then(|| ColorName("blue".into())),
                                    outline_width: 2.,
                                    shadow: rng.chance(50),
                                    font_size: 36.,
                                    gradient:rng.chance(50).then(||ColorName("purple".into())),
                                    glow:rng.chance(50).then(||ColorName("blue".into())),
                                    reflection:rng.chance(50),warp:if rng.chance(50) {WordArtWarp::Wave} else {WordArtWarp::Inflate},..Default::default()
                                });
                            }
                            format!("insert_textbox + style ({id:?})")
                        }
                        _ => "insert_textbox".into(),
                    }
                }
                2 => {
                    c.insert_section_break(crate::page::PageSetup::default());
                    "insert_section_break".into()
                }
                3 => {
                    let a = rng.chance(50);
                    c.review_all(a);
                    format!("review_all({a})")
                }
                4 => {
                    let id = any(rng);
                    c.set_image_wrap(id, if rng.chance(50) { Some(crate::model::ImageWrap::Square) } else { None });
                    format!("set_image_wrap({id:?})")
                }
                // task-34: range accept/reject + tracked navigation.
                5 => {
                    let (a, b) = (c.sel.anchor, c.sel.head);
                    c.review_range(a, b, rng.chance(50));
                    "review_range".into()
                }
                _ => {
                    let forward = rng.chance(50);
                    let _ = c.next_tracked(c.sel.head, forward);
                    format!("next_tracked({forward})")
                }
            }
        }
        _ => {
            c.trailing_line();
            "trailing_line".into()
        }
    }
}

/// A selection from one unit to another, in or out of tables (⌘A, a drag).
fn over_tables(c: &mut Core, us: &[Unit], rng: &mut Rng) {
    let (a, b) = if rng.chance(30) { (us[1.min(us.len() - 1)].id, us[us.len() - 1].id) } else { (rng.pick(us).id, rng.pick(us).id) };
    let (anchor, head) = if rng.chance(40) { (Pos::new(a, 0), Pos::new(b, c.len_of(b))) } else { (Pos::new(a, offset_in(c, a, rng)), Pos::new(b, offset_in(c, b, rng))) };
    (c.sel, c.block_sel, c.cell_sel) = (Selection { anchor, head }, None, None);
}

fn clipboard(c: &Core) -> Option<Document> {
    let mut d = c.copied()?;
    trim_before_nested(&mut d.blocks, false);
    let x = serialize(&d);
    let back = parse(&x).expect("the clipboard's XML parses");
    assert_eq!(serialize(&back), x, "the clipboard's XML reads back");
    Some(back)
}

/// Block mode takes only block commands (the view ignores text ones).
fn block_mode_step(c: &mut Core, rng: &mut Rng) -> String {
    let ids = c.block_sel_ids();
    match rng.below(9) {
        8 => {
            let Some(d) = clipboard(c) else { return "block mode: copy nothing".into() };
            c.paste_doc(d, true);
            format!("block mode: copy and paste after {ids:?}")
        }
        0 | 1 => {
            c.delete_selected_blocks();
            format!("block mode: delete {ids:?}")
        }
        2 => {
            let down = rng.chance(50);
            c.block_sel_move(down, rng.chance(50));
            format!("block mode: move selection (down {down})")
        }
        3 => {
            let kind = random_kind(rng);
            let name = format!("block mode: turn_into({ids:?}, {kind:?})");
            c.turn_into(&ids, kind);
            name
        }
        4 => {
            c.select_all();
            "block mode: select_all".into()
        }
        5 => {
            c.undo();
            "block mode: undo".into()
        }
        _ => {
            // Paste and Enter leave block mode at the end of the selection.
            if !c.doc.tracking.enabled
                && let Some(&last) = ids.last()
            {
                c.clear_block_sel();
                c.caret_to_end_of(last);
            }
            let s = *rng.pick(PASTES);
            c.paste_text(s);
            format!("block mode: paste_text({s:?}) after {ids:?}")
        }
    }
}

fn table_step(c: &mut Core, rng: &mut Rng) -> String {
    // Only tables on screen (not hidden under a folded heading).
    let vis: HashSet<BlockId> = c.block_order(true).into_iter().collect();
    let ts: Vec<BlockId> = tables(&c.doc).into_iter().filter(|t| vis.contains(t)).collect();
    if ts.is_empty() {
        return "table: none".into();
    }
    let table = *rng.pick(&ts);
    let t = c.table(table).unwrap();
    let (nr, nc) = (t.rows.len(), t.ncols());
    let slot = |rng: &mut Rng| (rng.below(nr), rng.below(nc));
    let kind = *rng.pick(&[CellSelKind::Range, CellSelKind::Rows, CellSelKind::Cols]);
    let s = CellSel { table, anchor: slot(rng), head: slot(rng), kind };
    c.select_cells(s);
    let what = match rng.below(10) {
        0 => {
            c.table_merge();
            "merge"
        }
        1 => {
            c.table_unmerge();
            "unmerge"
        }
        2 => {
            c.table_delete_selected();
            "delete_selected"
        }
        3 => {
            let cols = rng.chance(50);
            c.table_insert(table, cols, rng.below(if cols { nc } else { nr } + 1));
            "insert"
        }
        4 => {
            c.table_move_selected(rng.below(nr.max(nc) + 1));
            "move_selected"
        }
        5 => {
            c.table_clear_cells();
            "clear_cells"
        }
        6 => {
            c.table_set_bg(rng.chance(30).then(|| ColorName("light-blue".into())));
            "set_bg"
        }
        7 => {
            c.change_case(crate::editor::case::CaseChange::Toggle);
            "change_case"
        }
        8 => {
            let on = rng.chance(60);
            let ids = c.cell_text_blocks();
            c.apply_marks_to_blocks(&ids, |m| m.bold = on);
            "bold"
        }
        _ => {
            c.table_set_border(rng.chance(30).then(|| ColorName("blue".into())));
            "set_border"
        }
    };
    format!("table_{what}({s:?})")
}

/// Inline objects: insert one at the caret, or edit the one under it.
fn object_step(c: &mut Core, rng: &mut Rng) -> String {
    let p = c.sel.head;
    match rng.below(7) {
        0 => {
            c.insert_equation(rng.pick(&["x^2", "a<b", ""]));
            "insert_equation".into()
        }
        1 => {
            c.insert_button(&InlineButton::new(*rng.pick(&[ButtonAction::DuplicatePage, ButtonAction::FollowPage])));
            "insert_button".into()
        }
        2 => {
            c.insert_reminder(&InlineReminder { expire: 1_700_000_000_000, notify: 1_700_000_000_000, should_notify: rng.chance(50), whole_day: rng.chance(50) });
            "insert_reminder".into()
        }
        3 => {
            c.insert_doc_link(&InlineDocLink { id: "doc1".into(), title: "文档 & <一>".into() });
            "insert_doc_link".into()
        }
        4 => {
            c.insert_display_equation(rng.pick(&["x^2", "a<b"]));
            "insert_display_equation".into()
        }
        5 => {
            let display = rng.chance(60);
            c.set_equation_display(p, display);
            format!("set_equation_display({p:?}, {display})")
        }
        _ => {
            c.set_equation_source(p, rng.pick(&["y", "\\frac{1}{2}", "x^2"]));
            format!("set_equation_source({p:?})")
        }
    }
}

// ------------------------------------------------------------------ invariants

fn check_text(t: &RichText, at: &str) -> Result<(), String> {
    let mut o = 0;
    for (i, r) in t.runs.iter().enumerate() {
        if r.len == 0 {
            return Err(format!("{at}: zero-length run {i} in {t:?}"));
        }
        o += r.len;
        if o > t.text.len() || !t.text.is_char_boundary(o) {
            return Err(format!("{at}: run {i} ends off a char boundary in {t:?}"));
        }
        if r.marks.inline.is_some() && t.text[o - r.len..o].chars().any(|ch| ch != '\u{FFFC}') {
            return Err(format!("{at}: object run {i} holds text in {t:?}"));
        }
        if i > 0 && t.runs[i - 1].marks == r.marks {
            return Err(format!("{at}: runs {} and {i} have the same marks in {t:?}", i - 1));
        }
    }
    if o != t.text.len() {
        return Err(format!("{at}: runs cover {o} of {} bytes in {t:?}", t.text.len()));
    }
    Ok(())
}

fn check_table(t: &Table, at: &str) -> Result<(), String> {
    let (nr, nc) = (t.rows.len(), t.ncols());
    if !t.column_revisions_aligned() { return Err(format!("{at}: column revision metadata is not aligned")); }
    if nr == 0 || nc == 0 {
        return Err(format!("{at}: empty table {nr}×{nc}"));
    }
    if !t.col_aligns.is_empty() && t.col_aligns.len() != nc {
        return Err(format!("{at}: {} column alignments for {nc} columns", t.col_aligns.len()));
    }
    let mut count = vec![vec![0; nc]; nr];
    for (r, row) in t.rows.iter().enumerate() {
        if row.len() != nc {
            return Err(format!("{at}: row {r} has {} of {nc} cells", row.len()));
        }
        for (c, cell) in row.iter().enumerate() {
            if cell.is_covered() {
                if cell.rowspan != 0 || !cell.blocks.is_empty() {
                    return Err(format!("{at}: covered slot ({r},{c}) has content or a span"));
                }
                continue;
            }
            let (rs, cs) = (cell.rowspan as usize, cell.colspan as usize);
            if rs == 0 || r + rs > nr || c + cs > nc {
                return Err(format!("{at}: cell ({r},{c}) spans {rs}×{cs} outside {nr}×{nc}"));
            }
            if cell.blocks.is_empty() {
                return Err(format!("{at}: cell ({r},{c}) has no blocks"));
            }
            for row in count.iter_mut().skip(r).take(rs) {
                for n in row.iter_mut().skip(c).take(cs) {
                    *n += 1;
                }
            }
        }
    }
    for (r, row) in count.iter().enumerate() {
        for (c, n) in row.iter().enumerate() {
            if *n != 1 {
                return Err(format!("{at}: slot ({r},{c}) covered by {n} cells"));
            }
        }
    }
    Ok(())
}

fn check_blocks(blocks: &[Block], parent: Option<&BlockKind>, ids: &mut HashSet<BlockId>) -> Result<(), String> {
    for b in blocks {
        let at = format!("block {:?} ({:?})", b.id, std::mem::discriminant(&b.kind));
        if !ids.insert(b.id) {
            return Err(format!("{at}: duplicate id"));
        }
        check_text(&b.text, &at)?;
        let in_grid = matches!(parent, Some(BlockKind::Grid));
        if matches!(b.kind, BlockKind::Column { .. }) != in_grid {
            return Err(format!("{at}: column outside a grid, or a grid holding a non-column"));
        }
        if matches!(b.kind, BlockKind::Grid | BlockKind::Column { .. }) && b.children.is_empty() {
            return Err(format!("{at}: empty grid or column"));
        }
        if matches!(b.kind, BlockKind::Code { .. }) && b.text.runs.iter().any(|r| r.marks != Marks::default()) {
            return Err(format!("{at}: marks or inline objects in code"));
        }
        if !b.children.is_empty() && !b.kind.nests() && !b.kind.is_container() {
            return Err(format!("{at}: children under a block that can't hold (or save) them"));
        }
        if let BlockKind::Table(t) = &b.kind {
            check_table(t, &at)?;
            for (_, _, cell) in t.cells() {
                check_blocks(&cell.blocks, None, ids)?;
            }
        }
        check_blocks(&b.children, Some(&b.kind), ids)?;
    }
    Ok(())
}

fn check(c: &Core) -> Result<(), String> {
    if c.doc.blocks.is_empty() {
        return Err("document has no blocks".into());
    }
    check_text(&c.doc.title, "title")?;
    crate::column_revision::validate(&c.doc).map_err(str::to_string)?;
    check_blocks(&c.doc.blocks, None, &mut HashSet::new())?;
    let us = c.units();
    if let Some(bs) = c.block_sel {
        // Block mode: the text selection is not shown; its ends are.
        for id in [bs.anchor, bs.head] {
            if c.block(id).is_none() || c.is_hidden(id) {
                return Err(format!("block selection end {id:?} is gone or hidden"));
            }
        }
        return Ok(());
    }
    let (a, h) = (c.sel.anchor, c.sel.head);
    for p in [a, h] {
        let Some(u) = us.iter().find(|u| u.id == p.block) else {
            return Err(format!("selection end {p:?} is not a unit (selection {:?})", c.sel));
        };
        match c.text_of(p.block) {
            Some(t) if p.offset > t.len() || !t.text.is_char_boundary(p.offset) => {
                return Err(format!("selection end {p:?} is off the text {:?}", t.text));
            }
            None if u.text => return Err(format!("text unit {p:?} has no text")),
            _ => {}
        }
    }
    let vis: HashSet<BlockId> = c.block_order(true).into_iter().collect();
    let (mut hidden_mismatch, mut unit_mismatch) = (None, None);
    c.doc.for_each_block(|b| {
        if !matches!(b.kind, BlockKind::Column { .. }) && c.is_hidden(b.id) == vis.contains(&b.id) {
            hidden_mismatch.get_or_insert(b.id);
        }
        if c.is_unit(b.id) != us.iter().any(|u| u.id == b.id) { unit_mismatch.get_or_insert(b.id); }
    });
    if let Some(id) = unit_mismatch { return Err(format!("is_unit({id:?}) disagrees with units")); }
    if let Some(id) = hidden_mismatch {
        return Err(format!("is_hidden({id:?}) disagrees with block_order"));
    }
    let scope = |id| us.iter().find(|u| u.id == id).map(|u| u.scope);
    if c.cell_sel.is_none() && scope(a.block) != scope(h.block) {
        return Err(format!("selection {a:?}..{h:?} crosses a table boundary"));
    }
    Ok(())
}

/// Known loss: in a table cell, spaces between a block's text and its nested blocks read back as the
/// indentation older versions wrote there (docs/FORMAT.md).
fn trim_before_nested(blocks: &mut [Block], in_cell: bool) {
    for b in blocks {
        let keep = b.text.text.trim_end_matches([' ', '\t']).len();
        if in_cell && !b.children.is_empty() && keep < b.text.len() {
            let len = b.text.len();
            b.text.replace(keep..len, &RichText::default());
        }
        trim_before_nested(&mut b.children, in_cell);
        if let BlockKind::Table(t) = &mut b.kind {
            t.rows.iter_mut().flatten().for_each(|cell| trim_before_nested(&mut cell.blocks, true));
        }
    }
}

fn round_trip(c: &Core) -> Result<(), String> {
    let mut doc = c.doc.clone();
    trim_before_nested(&mut doc.blocks, false);
    let x = serialize(&doc);
    let back = parse(&x).map_err(|e| format!("saved document no longer parses: {e}\n{x}"))?;
    let y = serialize(&back);
    if x != y {
        return Err(format!("save → load → save differs:\n--- first\n{x}\n--- second\n{y}"));
    }
    Ok(())
}

/// The saved form with folds cleared: folding is outside the edit history.
fn unfolded(doc: &Document) -> String {
    fn walk(blocks: &mut [Block]) {
        for b in blocks {
            b.folded = false;
            walk(&mut b.children);
        }
    }
    let mut doc = doc.clone();
    walk(&mut doc.blocks);
    serialize(&doc)
}

/// A copy that shares nothing with the document, not even a cell's paragraph.
fn deep(doc: &Document) -> Document {
    fn block(b: &Block) -> Block {
        let mut b = crate::model::BlockData::clone(b);
        b.children = b.children.iter().map(block).collect();
        if let BlockKind::Table(t) = &mut b.kind { for c in t.rows.iter_mut().flatten() { c.blocks = c.blocks.iter().map(block).collect(); } }
        b.into()
    }
    Document { blocks: doc.blocks.iter().map(block).collect(), ..doc.clone() }
}

/// The first differing line of two documents, with a little context.
fn diff(a: &str, b: &str) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (a.lines().collect(), b.lines().collect());
    let i = a.iter().zip(&b).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
    let near = |v: &[&str]| v[i.saturating_sub(2)..(i + 3).min(v.len())].join("\n");
    format!("from line {}:\n--- expected\n{}\n--- actual\n{}", i + 1, near(&a), near(&b))
}

fn run(seed: u64, steps: usize) {
    let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let mut c = Core::new(parse(SEED_DOC).unwrap());
    let start = unfolded(&c.doc);
    let start_page_state = c.page_state().clone();
    let mut log: Vec<String> = vec![];
    // Undo steps share blocks with the document, so nothing may write to one in
    // place: a whole copy of each is taken when it is new.
    let mut copies: HashMap<*const Block, (Vec<Block>, Document)> = HashMap::default();
    let fail = |log: &[String], c: &Core, e: String| -> ! {
        let tail = log.iter().rev().take(12).rev().cloned().collect::<Vec<_>>().join("\n  ");
        panic!("seed {seed}, step {}: {e}\nlast steps:\n  {tail}\ndocument:\n{}", log.len(), serialize(&c.doc));
    };
    for i in 0..steps {
        let (before, before_page_state, generation) = (deep(&c.doc), c.page_state().clone(), c.generation);
        let undo_steps = c.history().0.len();
        let (shared, selected) = (c.doc.blocks.clone(), c.selected_blocks().len());
        log.push(step(&mut c, &mut rng));
        // Undo brings back the selection `over_tables` made.
        if log[i].ends_with("undo") || log[i].ends_with("redo") {
            let us = c.units();
            let scope = |id| us.iter().find(|u| u.id == id).map(|u| u.scope);
            if c.block_sel.is_none() && c.cell_sel.is_none() && scope(c.sel.anchor.block) != scope(c.sel.head.block) { c.sel = Selection::caret(c.sel.head); }
        }
        // The editor caches per-frame work against `generation`.
        if c.generation == generation && (c.doc != before || c.page_state() != &before_page_state) {
            fail(&log, &c, "the document or page state changed without bumping `generation`".into());
        }
        // Editor::changed, after every command.
        c.reveal_caret();
        if std::env::var("FDL_FUZZ_TRACE").is_ok() {
            eprintln!("step {i}: {}\n  after: sel {:?}\n{}", log[i], c.sel, serialize(&c.doc));
        }
        if let Err(e) = check(&c) {
            fail(&log, &c, e);
        }
        // A command writes to the blocks it is about: one written to is no longer shared, and
        // is laid out again. (A style goes through its paragraphs, `turn_into` through its own; undo
        // brings back what those wrote.)
        let old: HashMap<BlockId, &Block> = shared.iter().map(|b| (b.id, b)).collect();
        let needless = c.doc.blocks.iter().filter(|b| old.get(&b.id).is_some_and(|o| !o.same(b) && o == b)).count();
        if needless > selected + 3 && !["define_style", "delete_style", "turn_into", "undo", "redo"].iter().any(|op| log[i].starts_with(op)) { fail(&log, &c, format!("{needless} blocks were written to and stayed as they were")); }
        let (undo, redo) = c.history();
        // (Autocorrection has its own step, after the typing; so has a paste, after the cut.)
        if undo.len() == undo_steps + 1 && redo.is_empty() && log[i] != "autocorrect" && !log[i].starts_with("cut") && undo[undo_steps] != &before {
            fail(&log, &c, format!("the undo step is not the document before the edit, {}", diff(&serialize(&before), &serialize(undo[undo_steps]))));
        }
        let steps = undo.len() + redo.len();
        copies = undo.into_iter().chain(redo).enumerate().map(|(k, doc)| {
            let known = copies.remove(&doc.blocks.as_ptr()).filter(|(own, _)| own.len() == doc.blocks.len() && own.iter().zip(&doc.blocks).all(|(a, b)| a.same(b)));
            let (own, copy) = known.unwrap_or_else(|| (doc.blocks.clone(), deep(doc)));
            if (i % 25 == 0 || k + 5 > steps) && copy.blocks != doc.blocks { fail(&log, &c, format!("an undo step changed, {}", diff(&serialize(&copy), &serialize(doc)))); }
            (doc.blocks.as_ptr(), (own, copy))
        }).collect();
        if i % 25 == 0
            && let Err(e) = round_trip(&c)
        {
            fail(&log, &c, e);
        }
    }
    if let Err(e) = round_trip(&c) {
        fail(&log, &c, e);
    }
    // Whatever it is, the docx of it opens.
    if let Err(e) = crate::docx::import(&crate::docx::export(&c.doc, &Default::default()).bytes, &Default::default()) {
        fail(&log, &c, format!("the docx can't be opened: {e}"));
    }
    // Every change is undoable (steps < UNDO_STEPS), and redo replays it.
    while c.redo() {}
    let end = unfolded(&c.doc);
    let end_page_state = c.page_state().clone();
    while c.undo() {}
    if unfolded(&c.doc) != start || c.page_state() != &start_page_state {
        fail(&log, &c, format!("undoing everything does not restore the seed document and page state, {}", diff(&start, &unfolded(&c.doc))));
    }
    while c.redo() {}
    if unfolded(&c.doc) != end || c.page_state() != &end_page_state {
        fail(&log, &c, format!("redoing everything does not restore the final document and page state, {}", diff(&end, &unfolded(&c.doc))));
    }
}

#[test]
fn random_edits_keep_the_model_valid() {
    // FDL_FUZZ_SEEDS=n runs seeds 0..n, FDL_FUZZ_STEPS=m steps each (under UNDO_STEPS for the undo check);
    // FDL_FUZZ_SEED=k replays one seed (with FDL_FUZZ_TRACE set, step by step).
    let env = |k: &str| std::env::var(k).ok().and_then(|s| s.parse::<u64>().ok());
    let seeds = match env("FDL_FUZZ_SEED") { Some(k) => k..k + 1, None => 0..env("FDL_FUZZ_SEEDS").unwrap_or(40) };
    let steps = env("FDL_FUZZ_STEPS").unwrap_or(300) as usize;
    for seed in seeds {
        run(seed, steps);
    }
}

/// `xml` without the numbers its lists begin with.
fn uncounted(xml: &str) -> String {
    let mut parts = xml.split(" seq=\"");
    parts.next().unwrap_or_default().to_string() + &parts.map(|s| s.split_once('"').map_or(s, |(_, rest)| rest)).collect::<String>()
}

/// The text that is there once all is accepted.
fn kept(blocks: &[Block]) -> String {
    let gone = |t: Option<&Tracked>| t.is_some_and(|t| t.kind == TrackKind::Del);
    blocks.iter().map(|b| {
        let mut s: String = b.text.spans().filter(|(_, m)| !gone(m.tracked.as_ref())).map(|(r, _)| &b.text.text[r]).collect();
        if let BlockKind::Table(t) = &b.kind {
            let col = |c: usize| t.column_revisions.get(c).and_then(Option::as_ref).is_some_and(|r| r.deleted);
            for (row, _) in t.rows.iter().zip(&t.row_revisions).filter(|(_, mark)| !gone(mark.as_ref())) { s.extend(row.iter().enumerate().filter(|(c, _)| !col(*c)).map(|(_, cell)| kept(&cell.blocks))); }
        }
        s + &kept(&b.children)
    }).collect()
}

/// With 修订 on all the time: what is typed, pasted, divided and joined is saved to docx whatever it is,
/// and rejected, all at once or one by one, here or in the file opened again, leaves the document it began with.
fn tracked_run(seed: u64, steps: usize) {
    // (No pasted list gets as far as 40: an item that is one more than another goes on from that.)
    const START: &str = "<title>t</title><p>one two</p><p align=\"center\">three <b>four</b></p><h1>head</h1><ol><li seq=\"40\">first</li><li seq=\"auto\">second<ul><li>inner</li><li>last</li></ul></li><li seq=\"auto\">third</li></ol>\
<checkbox done=\"true\">done</checkbox><blockquote><p>quoted</p><p>more</p></blockquote><hr/><callout emoji=\"💡\"><p>called</p><ul><li>out</li></ul></callout><p></p>\
<table><tr><td><p>a</p><p>b</p></td><td><ul><li>c</li></ul></td></tr><tr><td><table><tr><td><p>in</p></td><td><p>ner</p></td></tr></table><p>d</p></td><td><p>e</p></td></tr></table>\
<page-break/><grid><column width-ratio=\"0.5\"><p>left</p></column><column width-ratio=\"0.5\"><p>right</p></column></grid><p>end</p>";
    const BLOCKS: &[&str] = &["<p>X</p><p>Y</p>", "<h2>X</h2><p>Y</p>", "<p>X</p><ul><li>Y<ul><li>Z</li></ul></li></ul>", "<ol><li seq=\"1\">X</li><li seq=\"auto\">Y</li></ol>", "<hr/>", "<p>X</p><blockquote><p>Y</p></blockquote>",
        "<table><tr><td><p>X</p></td><td><p>Y</p></td></tr></table><p>Z</p>", "<p>X</p><table><tr><td colspan=\"2\"><p>X</p></td></tr><tr><td><p>Y</p></td><td><p>Z</p></td></tr></table>", "<p><b>X</b></p>", "<checkbox done=\"false\">X</checkbox><p></p>"];
    let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let mut c = Core::new(Document { tracking: TrackSettings { enabled: true, author: "Fuzz Author".into() }, ..parse(START).unwrap() });
    let body = |doc: &Document| serialize(&Document { blocks: doc.blocks.clone(), ..Default::default() });
    let start = body(&c.doc);
    let mut log: Vec<String> = vec![];
    let fail = |log: &[String], c: &Core, e: String| -> ! { panic!("seed {seed}, step {}: {e}\nsteps:\n  {}\ndocument:\n{}", log.len(), log.iter().rev().take(14).rev().cloned().collect::<Vec<_>>().join("\n  "), body(&c.doc)) };
    let reopened = |log: &[String], c: &Core| {
        let bytes = crate::docx::export(&c.doc, &Default::default()).bytes;
        let opened = crate::docx::import(&bytes, &crate::docx::ImportOptions { columns: true, ..Default::default() }).unwrap_or_else(|e| fail(log, c, e.to_string()));
        Core::new(opened.doc)
    };
    let saved_start = body(&reopened(&log, &c).doc);
    for i in 0..steps {
        let us: Vec<_> = c.units().into_iter().filter(|u| u.text && u.id != TITLE).collect();
        if rng.chance(60) {
            let id = rng.pick(&us).id;
            let (a, b) = (offset_in(&c, id, &mut rng), offset_in(&c, id, &mut rng));
            c.sel = Selection { anchor: Pos::new(id, if rng.chance(75) { b } else { a }), head: Pos::new(id, b) };
        }
        // Over what is between it and another one, a line or a page break too.
        if rng.chance(20) {
            let all = c.units();
            let scope = all.iter().find(|u| u.id == c.sel.head.block).and_then(|u| u.scope);
            let all: Vec<_> = all.into_iter().filter(|u| u.id != TITLE && u.scope == scope).collect();
            let i = all.iter().position(|u| u.id == c.sel.head.block).unwrap_or(0);
            let to = all[if rng.chance(80) { (i + rng.below(5)).saturating_sub(2).min(all.len() - 1) } else { rng.below(all.len()) }];
            c.sel.anchor = Pos::new(to.id, if to.text { offset_in(&c, to.id, &mut rng) } else { 0 });
            c.fix_selection();
        }
        let at = c.sel;
        log.push(match rng.below(14) {
            0..=2 => { let t = *rng.pick(&["k", "word", "字"]); c.insert_text(t); format!("type {t}") }
            3 | 4 => { c.enter(); "enter".into() }
            5 | 6 => { for _ in 0..1 + rng.below(3) { c.backspace(); } "backspace".into() }
            7 => { c.delete_forward(); "delete".into() }
            8 | 9 => { let x = *rng.pick(BLOCKS); c.paste_doc(parse(&format!("<title></title>{x}")).unwrap(), rng.chance(30)); format!("paste {x}") }
            10 => { let s = *rng.pick(PASTES); c.paste_lines(s); format!("paste lines {s:?}") }
            12 => {
                let mut all = vec![];
                c.doc.for_each_block(|b| all.push(b.id));
                let id = *rng.pick(&all);
                c.select_block(id); c.delete_selected_blocks(); c.clear_block_sel();
                format!("delete block {id:?}")
            }
            13 => {
                let Some((table, r, col)) = c.cell_of(c.sel.head.block) else { log.push("no cell".into()); continue };
                let t = c.table(table).unwrap();
                let (head, kind) = ((rng.below(t.rows.len()), rng.below(t.ncols())), *rng.pick(&[CellSelKind::Range, CellSelKind::Range, CellSelKind::Rows, CellSelKind::Cols]));
                c.select_cells(CellSel { table, anchor: (r, col), head, kind });
                if kind == CellSelKind::Range { c.table_clear_cells(); } else { c.table_delete_selected(); }
                c.cell_sel = None;
                format!("{kind:?} from {:?} to {head:?} of {table:?}", (r, col))
            }
            // (An item in a paragraph that is none is beside it in a docx.)
            _ => if rng.chance(50) || !c.sibling_before(c.sel.head.block).is_some_and(|b| b.kind.is_list()) { c.undo(); "undo".into() } else { c.indent(); "indent".into() },
        } + &format!(" at {at:?}: {:?}", c.take_track_error()));
        c.reveal_caret();
        if std::env::var("FDL_FUZZ_TRACE").is_ok() { eprintln!("{}\n{}", log[i], body(&c.doc)); }
        if let Err(e) = check(&c).and_then(|_| round_trip(&c)) { fail(&log, &c, e); }
        if i % 10 == 9 || i + 1 == steps {
            let saved = reopened(&log, &c);
            for (mut c, want, what) in [(Core::new(c.doc.clone()), &start, "here"), (Core::new(saved.doc.clone()), &saved_start, "in the file")] {
                let mut one = Core::new(c.doc.clone());
                let pending = body(&c.doc);
                c.review_all(false);
                // (A list whose first item is something else for a while can have other numbers after that.)
                // (Nor are the widths of a table the same, which a file has as they are while a column in it waits.)
                let columns = pending.contains("column-revisions");
                let plain = |xml: &str| uncounted(xml).lines().filter(|l| !columns || !l.contains("<colgroup>")).collect::<Vec<_>>().join("\n");
                let (want, got) = (plain(want), plain(&body(&c.doc)));
                if got != want { fail(&log, &c, format!("rejected {what}: {}\npending:\n{pending}", diff(&want, &got))); }
                let mut last = None;
                for _ in 0..400 {
                    let Some(t) = one.next_review(one.sel.head, last.as_ref(), rng.chance(70)) else { break };
                    if !one.review_target(&t, false) && one.take_track_error() != Some(TrackEditError::ReviewLater) { fail(&log, &one, format!("{t:?} can't be rejected {what}")); }
                    if std::env::var("FDL_FUZZ_TRACE").is_ok() { eprintln!("rejected {what} {t:?}:\n{}", body(&one.doc)); }
                    last = Some(t);
                }
                let got = plain(&body(&one.doc));
                if got != want { fail(&log, &one, format!("rejected one by one {what}: {}\npending:\n{pending}", diff(&want, &got))); }
            }
            let mut all = Core::new(c.doc.clone());
            all.review_all(true);
            let (want, got) = (kept(&c.doc.blocks), kept(&all.doc.blocks));
            if got != want { fail(&log, &all, format!("accepted: {got:?} is not {want:?}\npending:\n{}", body(&c.doc))); }
            if all.has_tracked() || body(&all.doc).contains("Fuzz Author") { fail(&log, &all, "something is left once all is accepted".into()); }
        }
    }
}

#[test]
fn random_tracked_edits_can_be_taken_back() {
    let env = |k: &str| std::env::var(k).ok().and_then(|s| s.parse::<u64>().ok());
    let seeds = match env("FDL_FUZZ_SEED") { Some(k) => k..k + 1, None => 0..env("FDL_FUZZ_SEEDS").unwrap_or(40) };
    for seed in seeds { tracked_run(seed, 40); }
}
