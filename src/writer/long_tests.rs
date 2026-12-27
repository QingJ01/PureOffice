//! Long documents: only the sheets in sight are drawn, and a layout reuses the
//! line breaks and the word count of the last one. Neither may show.

use super::*;
use crate::model::{Block, BlockKind, Document};
use std::prelude::v1::test;

fn long(n: usize) -> Document {
    let blocks = (0..n).map(|i| {
        let mut b = Block::text(&format!("{i} {}", "第几段的文字 with some words. ".repeat(1 + i % 7)));
        if i % 40 == 0 { b.kind = BlockKind::Heading { level: 1, seq_auto: false }; }
        b
    });
    Document { blocks: blocks.collect(), ..Default::default() }
}

fn draw(cx: &mut VisualTestContext) { cx.update(|window, app| window.draw(app).clear()) }

fn open(cx: &mut TestAppContext, doc: Document) -> (Entity<WriterView>, &mut VisualTestContext) {
    let (view, cx) = cx.add_window_view(move |window, cx| WriterView::build(doc, None, Default::default(), window, cx));
    cx.simulate_resize(size(px(1000.), px(800.)));
    draw(cx);
    (view, cx)
}

/// The pages with a painted line.
fn drawn(v: &WriterView) -> Vec<usize> {
    let hits = v.line_hits.borrow();
    (0..v.pages.len()).filter(|&i| v.pages.pages[i].bands.iter().flat_map(|b| &b.placements).any(|p| hits.iter().any(|h| h.block == p.id && p.lines.iter().any(|l| (l.start, l.end) == (h.start, h.end))))).collect()
}

/// The pages the scroll area shows.
fn in_sight(v: &WriterView) -> Vec<usize> {
    let (zoom, top) = (v.zoom_used(), -f32::from(v.scroll.offset().y));
    let bottom = top + f32::from(v.scroll.bounds().size.height);
    (0..v.pages.len()).filter(|&i| { let y = v.page_stack_top(i, zoom); y < bottom && y + v.pages.pages[i].setup.size_px().1 * zoom > top }).collect()
}

#[gpui::test]
fn only_pages_in_sight_are_drawn(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, long(600));
    let pages = view.read_with(cx, |v, _| v.pages.len());
    assert!(pages > 12, "{pages}");
    for page in [0, 5, pages / 2, pages - 1, 3, 0] {
        cx.update(|_, app| view.update(app, |v, cx| v.goto_page(page, cx)));
        draw(cx);
        view.read_with(cx, |v, _| {
            let (drawn, seen) = (drawn(v), in_sight(v));
            assert!(!seen.is_empty() && seen.iter().all(|i| drawn.contains(i)), "page {page}: sees {seen:?}, draws {drawn:?}");
            assert!(drawn.contains(&0) && drawn.contains(&1), "the caret's page and the next one stay: {drawn:?}");
            assert!(drawn.len() <= 6, "page {page} draws {drawn:?}");
            // The room left for the pages between them puts each where the scroll bar takes it to be.
            let (zoom, hits) = (v.zoom_used(), v.line_hits.borrow());
            for &i in &drawn {
                let (sheet, p) = (&v.pages.pages[i], &v.pages.pages[i].bands[0].placements[0]);
                let hit = hits.iter().find(|h| h.block == p.id && h.start == p.lines[0].start).unwrap();
                let y = f32::from(v.scroll.bounds().top() + v.scroll.offset().y) + v.page_stack_top(i, zoom) + (sheet.setup.margins.top + p.y) * zoom;
                assert!((f32::from(hit.bounds.top()) - y).abs() < 1., "page {i} is at {:?}, not {y}", hit.bounds.top());
            }
        });
    }
}

/// As if just opened, with a first part of about `amount` bytes. (The window
/// of a test runs all the frames there are to come before it is looked at.)
fn begin(view: &Entity<WriterView>, cx: &mut VisualTestContext, amount: usize) {
    cx.update(|window, app| view.update(app, |v, _| {
        (v.pages, v.pages_stale, v.opening) = (Default::default(), true, Some(amount));
        v.lay_out_part(window);
        assert!(v.pages_stale && v.pages.laid() < v.core.doc.blocks.len());
    }));
}

/// The pages of a view equal those laid out in one go.
fn whole(view: &Entity<WriterView>, cx: &mut VisualTestContext) {
    cx.update(|window, app| view.update(app, |v, _| {
        assert!(!v.pages_stale && v.opening.is_none());
        let (pages, toc) = (std::mem::take(&mut v.pages), std::mem::take(&mut v.toc));
        v.repaginate(window);
        assert!(pages.pages == v.pages.pages && pages.content_h == v.pages.content_h && pages.fingerprint == v.pages.fingerprint);
        assert_eq!(format!("{toc:?}"), format!("{:?}", v.toc));
    }));
}

/// A long document shows its first pages at once; each frame lays out some more, whatever is done meanwhile.
#[gpui::test]
fn a_long_document_opens_in_parts(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, long(5000));
    // Frame after frame until all of it is there, by itself.
    whole(&view, cx);
    begin(&view, cx, FIRST_PART);
    let first = view.read_with(cx, |v, _| v.pages.pages[..3].to_vec());
    let mut laid = view.read_with(cx, |v, _| v.pages.laid());
    for frame in 0.. {
        cx.update(|window, app| view.update(app, |v, _| { v.opening = Some(1 << 15); v.lay_out_part(window); }));
        view.read_with(cx, |v, _| {
            assert!(v.pages.laid() > laid, "{} blocks after {laid}", v.pages.laid());
            assert!(v.pages.pages[..3] == first[..], "the first pages stay");
            laid = v.pages.laid();
        });
        if !view.read_with(cx, |v, _| v.pages_stale) { assert!(frame > 5, "{frame}"); break }
        if frame == 2 {
            view.update(cx, |v, _| {
                for (at, enter) in [(4900, false), (laid - 1, true), (0, false)] {
                    v.core.sel = Selection::caret(Pos::new(v.core.doc.blocks[at].id, 0));
                    if enter { v.core.enter(); } else if at > 0 { v.core.insert_text("typed "); }
                }
            });
        }
    }
    whole(&view, cx);
}

/// What asks for pages that aren't there yet gets them.
#[gpui::test]
fn a_document_that_is_being_opened_has_the_pages_that_are_asked_for(cx: &mut TestAppContext) {
    // The caret in the last paragraph but one.
    let (view, cx) = open(cx, long(3000));
    begin(&view, cx, FIRST_PART);
    cx.update(|_, app| view.update(app, |v, cx| { let id = v.core.doc.blocks[2998].id; v.move_to(Pos::new(id, 3), false, cx); }));
    draw(cx);
    view.read_with(cx, |v, _| {
        let page = comment::anchor_location(&v.core, &v.pages, v.core.sel.head).unwrap().0;
        assert!(in_sight(v).contains(&page) && drawn(v).contains(&page));
    });
    // ↓ and → over the edges of pages while the next ones aren't laid out. (↓ from the start of a wrapped line stays there, so not from one.)
    cx.update(|_, app| view.update(app, |v, cx| { let id = v.core.doc.blocks[0].id; v.move_to(Pos::new(id, 3), false, cx); }));
    let mut pages = std::collections::HashSet::new();
    for k in 0..150 {
        cx.update(|window, app| {
            view.update(app, |v, _| { (v.pages, v.pages_stale, v.opening) = (Default::default(), true, Some(1)); });
            window.draw(app).clear();
            view.update(app, |v, cx| {
                assert!(v.pages_stale && v.pages.laid() < 1000, "{}", v.pages.laid());
                let before = v.core.sel.head;
                if k % 10 == 9 { v.core.sel = Selection::caret(Pos::new(before.block, v.core.len_of(before.block))); v.step(true, false, cx); assert_ne!(v.core.sel.head.block, before.block) } else { v.step_line(true, false, window, cx) }
                assert_ne!(v.core.sel.head, before, "key {k}");
                pages.extend(comment::anchor_location(&v.core, &v.pages, v.core.sel.head).map(|at| at.0));
                if k % 10 == 9 { v.core.sel = Selection::caret(Pos::new(v.core.sel.head.block, 3)); }
            });
        });
    }
    assert!(pages.len() > 5, "{pages:?}");
    // The number of pages and an exported file.
    for ask in [0, 1] {
        begin(&view, cx, FIRST_PART);
        cx.update(|window, app| view.update(app, |v, cx| if ask == 0 { v.open_word_count(window, cx) } else { crate::office::DocView::pdf_bytes(v, window, cx); }));
        whole(&view, cx);
    }
}

/// ↓ works from a caret scrolled out of sight, and over the edge of a page.
#[gpui::test]
fn the_caret_moves_by_lines_from_out_of_sight(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, long(600));
    for zoom in [0., 4.] {
        let flat = view.read_with(cx, |v, _| v.flat_lines());
        let edge = view.read_with(cx, |v, _| {
            let last = v.pages.pages[3].bands.iter().flat_map(|b| &b.placements).next_back().unwrap();
            let line = last.lines.last().unwrap();
            flat.iter().position(|l| *l == (last.id, line.start, line.end)).unwrap()
        });
        cx.update(|_, app| view.update(app, |v, cx| { v.set_zoom(zoom, cx); v.move_to(Pos::new(flat[edge].0, flat[edge].1), false, cx); }));
        draw(cx);
        cx.update(|window, app| view.update(app, |v, cx| v.step_line(true, false, window, cx)));
        draw(cx);
        view.read_with(cx, |v, _| assert_eq!((v.core.sel.head.block, v.caret_line(&flat)), (flat[edge + 1].0, Some(edge + 1)), "down over the edge of a page at zoom {zoom}"));
        cx.update(|_, app| view.update(app, |v, cx| v.goto_page(9, cx)));
        draw(cx);
        cx.update(|window, app| view.update(app, |v, cx| v.step_line(false, false, window, cx)));
        draw(cx);
        view.read_with(cx, |v, _| {
            assert_eq!(v.caret_line(&flat), Some(edge), "and back up from page 10");
            assert!(in_sight(v).contains(&3), "which scrolls to the caret");
        });
    }
}

/// The bars of a selected picture and of a table with selected cells hang on
/// their boxes, on whichever page those are.
#[gpui::test]
fn a_selected_picture_or_table_out_of_sight_keeps_its_box(cx: &mut TestAppContext) {
    use pureoffice_core::editor::table_ops::{CellSel, CellSelKind};
    let mut doc = long(600);
    let picture = Block::new(BlockKind::Image { src_kind: "path".into(), src: "none.png".into(), width: Some(80.), height: Some(60.), caption: None, crop: None, wrap: None }, Default::default());
    let table = pureoffice_core::legacy::table_block(vec![vec!["one".into(), "two".into()]]);
    let (picture_id, table_id) = (picture.id, table.id);
    doc.blocks.insert(400, picture);
    doc.blocks.insert(200, table);
    let (view, cx) = open(cx, doc);
    let boxes = |cx: &mut VisualTestContext| { draw(cx); view.read_with(cx, |v, _| (v.img_hits.borrow().iter().any(|h| h.id == picture_id), v.cell_hits.borrow().iter().any(|h| h.table == table_id))) };
    assert_eq!(boxes(cx), (false, false));
    cx.update(|_, app| view.update(app, |v, cx| { v.core.select_block(picture_id); cx.notify(); }));
    assert_eq!(boxes(cx), (true, false));
    cx.update(|_, app| view.update(app, |v, cx| {
        v.core.sel = Selection::caret(Pos::new(v.core.doc.blocks[0].id, 0));
        v.core.block_sel = None;
        v.core.cell_sel = Some(CellSel { table: table_id, anchor: (0, 0), head: (0, 1), kind: CellSelKind::Range });
        cx.notify();
    }));
    assert_eq!(boxes(cx), (false, true));
}

/// Deleting most of a document leaves the view past its end for a frame.
#[gpui::test]
fn a_document_that_got_shorter_is_drawn_at_once(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, long(600));
    cx.update(|_, app| view.update(app, |v, cx| v.goto_page(usize::MAX, cx)));
    draw(cx);
    cx.update(|_, app| view.update(app, |v, cx| {
        let (from, to) = (v.core.doc.blocks[90].id, v.core.doc.blocks[598].id);
        v.core.sel = Selection { anchor: Pos::new(from, 0), head: Pos::new(to, 1) };
        v.core.delete_selection();
        v.core.sel = Selection::caret(Pos::new(v.core.doc.blocks[0].id, 0));
        v.changed(cx);
        v.autoscroll_pending = false;
    }));
    draw(cx);
    view.read_with(cx, |v, _| {
        let (drawn, seen) = (drawn(v), in_sight(v));
        assert!(v.pages.len() < 8 && !seen.contains(&0), "{} pages, sees {seen:?}", v.pages.len());
        assert!(!seen.is_empty() && seen.iter().all(|i| drawn.contains(i)), "sees {seen:?}, draws {drawn:?}");
    });
}

/// After every edit the pages, headings and word count are the ones a layout
/// from nothing gives.
#[gpui::test]
fn layouts_after_edits_equal_a_fresh_one(cx: &mut TestAppContext) {
    let mut doc = long(60);
    doc.blocks[3].text.push("bold 粗体", crate::model::Marks { bold: true, size: Some(20.), ..Default::default() });
    doc.blocks.insert(5, pureoffice_core::legacy::table_block(vec![vec!["cell one".into(), "cell two".into()], vec!["three".into(), "tab\there".into()]]));
    let (view, cx) = open(cx, doc);
    type Edit = fn(&mut WriterView);
    let edits: [(&str, Edit); 9] = [
        ("type", |v| v.core.insert_text("typed 输入 ")),
        ("bold", |v| { let id = v.core.doc.blocks[7].id; v.core.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, 4) }; v.core.toggle_mark(|m| m.bold, |m, on| m.bold = on); }),
        ("split", |v| { let id = v.core.doc.blocks[8].id; v.core.sel = Selection::caret(Pos::new(id, 2)); v.core.enter(); }),
        ("heading", |v| { let id = v.core.doc.blocks[9].id; v.core.turn_into(&[id], BlockKind::Heading { level: 2, seq_auto: false }); }),
        ("undo", |v| { v.core.undo(); }),
        ("undo", |v| { v.core.undo(); }),
        ("redo", |v| { v.core.redo(); }),
        ("delete", |v| { let ids = [v.core.doc.blocks[12].id, v.core.doc.blocks[30].id]; v.core.sel = Selection { anchor: Pos::new(ids[0], 1), head: Pos::new(ids[1], 1) }; v.core.delete_selection(); }),
        ("undo", |v| { v.core.undo(); }),
    ];
    for (name, edit) in edits {
        cx.update(|window, app| view.update(app, |v, cx| {
            v.core.checkpoint(EditKind::Other);
            edit(v);
            v.changed(cx);
            v.repaginate(window);
            let layout = |v: &WriterView| (format!("{:?}", v.pages.pages), v.pages.inlines.clone(), v.pages.table_rows.clone(), format!("{:?}", v.toc), v.pages.fingerprint);
            let kept = layout(v);
            assert_eq!(v.document_word_count(), crate::docinfo::blocks_word_count(&v.core.doc.blocks), "{name}");
            v.pages = Default::default();
            v.repaginate(window);
            assert!(kept == layout(v), "{name}: the layout differs from a fresh one");
        }));
    }
}

