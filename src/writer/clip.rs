//! 复制、剪切、粘贴 in the document's text. What is copied keeps its formats, here and in other
//! programs (`crate::clipboard::of`); what is pasted comes from a copy of ours, else from the HTML
//! or RTF of another program, a picture, or its text.

use super::{WriterView, end_ime};
use crate::clipboard::{self, Clip};
use crate::editor::core::TrackEditError;
use crate::model::{Block, BlockKind, Document};
use gpui::*;
use std::hash::{Hash, Hasher};

fn hash(s: &str) -> u64 {
    let mut h = rustc_hash::FxHasher::default();
    s.hash(&mut h);
    h.finish()
}

/// Nothing but space and the places of pictures.
fn no_text(s: &str) -> bool { s.chars().all(|c| c.is_whitespace() || c == '\u{fffc}') }

/// Nothing but empty paragraphs.
fn blank(blocks: &[Block]) -> bool { blocks.iter().all(|b| b.kind.has_text() && no_text(&b.text.text) && b.text.runs.iter().all(|r| r.marks.inline.is_none()) && blank(&b.children)) }

impl WriterView {
    fn write_clip(&mut self, cx: &mut Context<Self>) -> bool {
        // (Nothing can be selected in 页眉 and 页脚, and the text's selection is not meant.)
        if self.hf_edit.is_some() { return false }
        let Some(d) = self.core.copied() else { return false };
        let clip = clipboard::of(&d);
        self.copied = clip.doc.as_deref().map(hash);
        clipboard::write(clip, cx);
        true
    }

    pub fn copy(&mut self, cx: &mut Context<Self>) {
        self.write_clip(cx);
        cx.notify();
    }

    pub fn cut(&mut self, cx: &mut Context<Self>) {
        if self.hf_edit.is_some() && self.core.doc.tracking.enabled {
            self.core.reject_track_edit(TrackEditError::HeaderFooter);
            self.changed(cx);
            return;
        }
        end_ime(&mut self.core, &mut self.ime);
        if !self.write_clip(cx) || self.clear_cells(cx) { return }
        if self.core.block_sel.is_some() { self.core.delete_selected_blocks(); } else { self.core.delete_selection(); }
        self.core.dirty = false;
        self.changed(cx);
    }

    /// ⌘V.
    pub fn paste(&mut self, cx: &mut Context<Self>) {
        let clip = clipboard::read(cx);
        // 页眉 and 页脚 hold text.
        if self.hf_edit.is_some() { return self.paste_text(clip.text, cx) }
        let text = clip.text.clone().filter(|t| !t.is_empty());
        let Some((mut d, same)) = self.clip_document(clip) else { return self.paste_text(text, cx) };
        end_ime(&mut self.core, &mut self.ime);
        let root = super::docview::media_root();
        let lost = crate::editor::image::localize_images_in(&root.join("assets"), Some(&root), &mut d.blocks);
        if d.blocks.is_empty() && text.is_some() { return self.paste_text(text, cx) }
        let mut urls: Vec<String> = vec![];
        d.for_each_block(|b| if let BlockKind::Image { src, .. } = &b.kind && src.starts_with("http") && !urls.contains(src) { urls.push(src.clone()); });
        self.core.paste_doc(d, same);
        if lost > 0 { self.toast(crate::settings::text("有图片无法读取，没有粘贴")); }
        self.pasted(cx);
        self.fetch_images(urls, cx);
    }

    /// ⇧⌘V / 只粘贴文本.
    pub fn paste_plain(&mut self, cx: &mut Context<Self>) {
        let text = clipboard::read_text(cx);
        self.paste_text(text, cx);
    }

    /// The formatted form of what is on the clipboard, and whether it is from this very document.
    fn clip_document(&self, clip: Clip) -> Option<(Document, bool)> {
        let of = |blocks: Vec<Block>| (!blocks.is_empty()).then(|| (Document { blocks, ..Default::default() }, false));
        if let Some(d) = clip.doc.as_deref().and_then(|x| crate::docxml::parse(x).ok()).filter(|d| !d.blocks.is_empty()) {
            return Some((d, self.copied == clip.doc.as_deref().map(hash)));
        }
        let html = clip.html.as_deref().map(crate::paste::html_to_rich).unwrap_or_default();
        // A picture copied on a web page: the picture itself, not where it is.
        let only_pictures = html.iter().all(|b| matches!(b.kind, BlockKind::Image { .. }));
        if !blank(&html) && !(only_pictures && !clip.images.is_empty()) { return of(html) }
        // (Pictures in RTF are not read: with nothing else in it, the one beside it is meant.)
        if let Some(blocks) = clip.rtf.map(|r| pureoffice_core::rtf::import(&r).blocks).filter(|b| !blank(b)) { return of(blocks) }
        // A picture is U+FFFC in the text.
        if clip.text.is_some_and(|t| if clip.images.is_empty() { !t.is_empty() } else { !no_text(&t) }) { return None }
        let dir = super::docview::media_root().join("assets");
        of(clip.images.iter().filter_map(|i| {
            let (bytes, ext) = clipboard::image_file(i);
            crate::editor::image::image_block_in(&dir, &bytes, ext).ok()
        }).collect())
    }

    fn paste_text(&mut self, text: Option<String>, cx: &mut Context<Self>) {
        let Some(text) = text.filter(|t| !t.is_empty()) else { return };
        // Says no under 修订, and types it otherwise.
        if self.hf_edit.is_some() { return self.insert_text(&text, cx) }
        end_ime(&mut self.core, &mut self.ime);
        self.leave_cells();
        self.core.paste_lines(&text);
        self.pasted(cx);
    }

    pub(super) fn pasted(&mut self, cx: &mut Context<Self>) {
        if let Some(n) = self.core.notice.take() { self.toast(crate::settings::text(n)); }
        self.core.dirty = false;
        self.changed(cx);
    }

    /// Pictures of a web page come along as files, if the settings let them; one that cannot be had
    /// stays a link to it.
    fn fetch_images(&mut self, mut urls: Vec<String>, cx: &mut Context<Self>) {
        if urls.is_empty() || !crate::settings::prefs().remote_images { return }
        let mut there = std::collections::HashSet::new();
        self.core.doc.for_each_block(|b| if let BlockKind::Image { src, .. } = &b.kind { there.insert(src.clone()); });
        urls.retain(|u| there.contains(u) && self.fetched.insert(u.clone()));
        if urls.is_empty() { return }
        let dir = super::docview::media_root().join("assets");
        let asked = urls.clone();
        let task = cx.background_executor().spawn(async move {
            urls.into_iter().filter_map(|u| crate::editor::image::fetch_image(&u, &dir).map(|p| (u, p.to_string_lossy().into_owned()))).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let got = task.await;
            let _ = this.update(cx, |v, cx| {
                for url in &asked { v.fetched.remove(url); }
                v.images_fetched(got, cx);
            });
        }).detach();
    }

    fn images_fetched(&mut self, got: Vec<(String, String)>, cx: &mut Context<Self>) {
        if got.is_empty() { return }
        self.core.move_images(&got);
        self.changed(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{Clip, WriterView, clipboard};
    use crate::editor::core::{BlockSel, Pos, Selection};
    use crate::editor::table_ops::{CellSel, CellSelKind};
    use crate::model::{Block, BlockId, BlockKind, Document, Marks, RichText};
    use gpui::{Entity, Image, ImageFormat, TestAppContext, VisualTestContext, px, size};

    fn open<'a>(xml: &str, cx: &'a mut TestAppContext) -> (Entity<WriterView>, &'a mut VisualTestContext) {
        cx.update(super::super::bind_keys);
        let doc = crate::docxml::parse(&format!("<title>t</title>{xml}")).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| WriterView::build(doc, None, Default::default(), window, cx));
        cx.simulate_resize(size(px(1200.), px(900.)));
        cx.update(|window, app| { let focus = view.read(app).focus.clone(); window.focus(&focus) });
        draw(cx);
        draw(cx);
        (view, cx)
    }

    fn draw(cx: &mut VisualTestContext) { cx.run_until_parked(); cx.update(|window, app| window.draw(app).clear()) }

    fn keys(k: &str, cx: &mut VisualTestContext) { cx.simulate_keystrokes(k); draw(cx); }

    fn body(view: &Entity<WriterView>, cx: &mut VisualTestContext) -> String {
        view.read_with(cx, |v, _| crate::docxml::serialize(&Document { title: Default::default(), ..v.core.doc.clone() })).split_once("</title>").unwrap().1.lines().map(str::trim_start).collect()
    }

    /// The text unit with this text.
    fn unit(v: &WriterView, text: &str) -> BlockId { v.core.units().iter().find(|u| u.text && v.core.text_of(u.id).unwrap().text == text).unwrap_or_else(|| panic!("no {text}")).id }

    fn select(view: &Entity<WriterView>, from: (&str, usize), to: (&str, usize), cx: &mut VisualTestContext) {
        view.update(cx, |v, _| {
            v.core.sel = Selection { anchor: Pos::new(unit(v, from.0), from.1), head: Pos::new(unit(v, to.0), to.1) };
            (v.core.block_sel, v.core.cell_sel) = (None, None);
        });
    }

    fn png() -> Vec<u8> {
        let mut out = std::io::Cursor::new(vec![]);
        image::DynamicImage::new_rgb8(40, 20).write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    const TABLE: &str = "<table><colgroup><col width=\"100\"/></colgroup><tbody><tr><td><p>x</p></td></tr></tbody></table>";

    #[gpui::test]
    fn formats_come_along(cx: &mut TestAppContext) {
        let (view, cx) = open("<h2>head</h2><p align=\"center\">a<b>bold</b>c</p><ul><li>item</li></ul><p>end</p><p></p>", cx);
        // Part of a paragraph joins the text; what others get is its text and HTML.
        select(&view, ("aboldc", 1), ("aboldc", 5), cx);
        keys("cmd-c", cx);
        select(&view, ("end", 1), ("end", 1), cx);
        keys("cmd-v", cx);
        assert!(body(&view, cx).contains("<p>e<b>bold</b>nd</p>"), "{}", body(&view, cx));
        cx.update(|_, app| {
            let clip = clipboard::read(app);
            assert_eq!(clip.text.as_deref(), Some("bold"));
            assert!(clip.html.unwrap().contains("<b>bold</b>"));
        });
        keys("cmd-z", cx);
        // Paragraphs are paragraphs, and undo is one step.
        select(&view, ("head", 0), ("item", 4), cx);
        keys("cmd-x", cx);
        assert_eq!(body(&view, cx), "<h2></h2><p>end</p><p></p>");
        keys("cmd-z", cx);
        assert!(body(&view, cx).starts_with("<h2>head</h2>"));
        keys("cmd-shift-z", cx);
        select(&view, ("", 0), ("", 0), cx);
        view.update(cx, |v, _| { let last = v.core.units().last().unwrap().id; v.core.sel = Selection::caret(Pos::new(last, 0)); });
        keys("cmd-v", cx);
        assert_eq!(body(&view, cx), "<h2></h2><p>end</p><h2>head</h2><p align=\"center\">a<b>bold</b>c</p><ul><li>item</li></ul>");
        keys("cmd-z", cx);
        assert_eq!(body(&view, cx), "<h2></h2><p>end</p><p></p>");
        // Its text alone, lines as paragraphs.
        keys("cmd-shift-v", cx);
        assert_eq!(body(&view, cx), "<h2></h2><p>end</p><p>head</p><p>aboldc</p><p>item</p>");
        // The other shortcuts the app's list of them names.
        keys("cmd-shift-e", cx);
        assert!(body(&view, cx).ends_with("<p align=\"center\">item</p>"));
        keys("cmd-shift-l", cx);
        assert!(body(&view, cx).ends_with("<p>item</p>"), "{}", body(&view, cx));
        keys("cmd-k", cx);
        assert!(view.read_with(cx, |v, app| v.dialogs.read(app).active.is_some()));
    }

    #[gpui::test]
    fn tables_and_cells(cx: &mut TestAppContext) {
        let (view, cx) = open(&format!("<p>one</p>{TABLE}<p>two</p><p></p>"), cx);
        select(&view, ("one", 1), ("two", 2), cx);
        keys("cmd-c", cx);
        view.update(cx, |v, _| { let last = v.core.units().last().unwrap().id; v.core.sel = Selection::caret(Pos::new(last, 0)); });
        keys("cmd-v", cx);
        assert_eq!(body(&view, cx), format!("<p>one</p>{TABLE}<p>two</p><p>ne</p>{TABLE}<p>tw</p>"));
        // Everything, out and back.
        let all = body(&view, cx);
        select(&view, ("one", 0), ("one", 0), cx);
        keys("cmd-a cmd-x", cx);
        assert_eq!(body(&view, cx), "<p></p>");
        keys("cmd-v", cx);
        assert_eq!(body(&view, cx), all);
        // Selected cells are a table; into others they fill those.
        let table = view.read_with(cx, |v, _| v.core.cell_of(unit(v, "x")).unwrap().0);
        view.update(cx, |v, _| v.core.cell_sel = Some(CellSel { table, anchor: (0, 0), head: (0, 0), kind: CellSelKind::Range }));
        keys("cmd-c", cx);
        view.read_with(cx, |v, _| assert!(v.core.cell_sel.is_some()));
        cx.update(|_, app| assert_eq!(clipboard::read(app).text.as_deref(), Some("x")));
    }

    #[gpui::test]
    fn pictures(cx: &mut TestAppContext) {
        let (view, cx) = open("<p>one</p><p></p>", cx);
        // A screenshot, and one another program's HTML has inside.
        let image = Image::from_bytes(ImageFormat::Png, png());
        cx.update(|_, app| clipboard::write(Clip { images: vec![image], ..Clip::default() }, app));
        view.update(cx, |v, _| { let last = v.core.units().last().unwrap().id; v.core.sel = Selection::caret(Pos::new(last, 0)); });
        keys("cmd-v", cx);
        use base64::Engine;
        let data = base64::engine::general_purpose::STANDARD.encode(png());
        cx.update(|_, app| clipboard::write(Clip { text: Some("a b".into()), html: Some(format!("<p>a</p><img width=20 src=\"data:image/png;base64,{data}\"><p>b</p>")), ..Clip::default() }, app));
        keys("cmd-v", cx);
        let pictures = |v: &WriterView| v.core.doc.blocks.iter().filter_map(|b| match &b.kind { BlockKind::Image { src, width, .. } => Some((b.id, src.clone(), *width)), _ => None }).collect::<Vec<_>>();
        let got = view.read_with(cx, |v, _| pictures(v));
        assert_eq!(got.iter().map(|p| p.2).collect::<Vec<_>>(), [None, Some(20.)]);
        // One in RTF, which is not read from there, or in HTML that has nothing else: the bitmap beside it.
        let rtf = || Some(b"{\\rtf1\\ansi{\\pict\\pngblip\\picw40\\pich20 89504e47}\\par}".to_vec());
        for (text, html, rtf) in [(None, None, rtf()), (Some("\u{fffc}"), None, rtf()), (Some("\n"), Some("<p> </p>"), rtf()), (None, Some("<p></p>"), None)] {
            let clip = Clip { text: text.map(Into::into), html: html.map(Into::into), rtf, images: vec![Image::from_bytes(ImageFormat::Png, png())], ..Clip::default() };
            cx.update(|_, app| clipboard::write(clip, app));
            keys("cmd-v", cx);
            assert_eq!(view.read_with(cx, |v, _| pictures(v)).len(), got.len() + 1, "{text:?} {html:?}");
            keys("cmd-z", cx);
        }
        // Not when there is text.
        cx.update(|_, app| clipboard::write(Clip { text: Some("t".into()), rtf: Some(b"{\\rtf1\\ansi t}".to_vec()), images: vec![Image::from_bytes(ImageFormat::Png, png())], ..Clip::default() }, app));
        keys("cmd-v", cx);
        assert_eq!(view.read_with(cx, |v, _| pictures(v)).len(), got.len());
        keys("cmd-z", cx);
        // They are the app's own files, and are in what is saved.
        let root = super::super::docview::media_root();
        assert!(got.iter().all(|(_, src, _)| crate::store::export_path_in(&root, src).is_some()), "{got:?}");
        assert_eq!(view.read_with(cx, |v, _| crate::docx::export(&v.core.doc, &crate::docx::Options { library_root: Some(&root), ..Default::default() }).missing), 0);
        // One that is selected is copied as the picture and as the block it is, and goes after itself.
        view.update(cx, |v, _| v.core.block_sel = Some(BlockSel { anchor: got[1].0, head: got[1].0 }));
        keys("cmd-c", cx);
        cx.update(|_, app| { let clip = clipboard::read(app); assert!(clip.images.len() == 1 && clip.html.unwrap().contains("width=\"20\"") && clip.doc.is_some()); });
        keys("cmd-v", cx);
        let now = view.read_with(cx, |v, _| pictures(v));
        assert_eq!((now.len(), now[2].1 == got[1].1, now[2].2), (3, true, Some(20.)));
        view.update(cx, |v, _| v.core.block_sel = Some(BlockSel { anchor: got[0].0, head: got[0].0 }));
        keys("cmd-x", cx);
        assert_eq!(view.read_with(cx, |v, _| pictures(v)).len(), 2);
        for (_, src, _) in got { std::fs::remove_file(src).unwrap(); }
    }

    #[gpui::test]
    fn all_of_a_document_with_pictures_at_its_ends(cx: &mut TestAppContext) {
        let img = "<img src=\"https://a.b/c.png\" width=\"40\" height=\"20\"/>";
        let (view, cx) = open(&format!("{img}<p>one</p><p>two</p>{img}"), cx);
        let all = body(&view, cx);
        assert_eq!(all.matches("<img").count(), 2);
        let head = |cx: &mut VisualTestContext| view.read_with(cx, |v, _| { let s = v.core.sel; assert!(s.is_collapsed()); (v.core.text_of(s.head.block).map(|t| t.text.clone()), s.head.offset) });
        for (key, at) in [("right", ("two", 3)), ("left", ("one", 0)), ("up", ("one", 3)), ("end", ("two", 3))] {
            select(&view, ("two", 3), ("two", 3), cx);
            keys("cmd-a", cx);
            keys(key, cx);
            if key != "end" { assert_eq!(head(cx), (Some(at.0.to_string()), at.1), "{key}"); }
        }
        keys("cmd-a cmd-b", cx);
        assert_eq!(body(&view, cx), all.replace("one", "<b>one</b>").replace("two", "<b>two</b>"));
        keys("cmd-z cmd-a cmd-x", cx);
        assert_eq!(body(&view, cx), "<p></p>");
        keys("cmd-v", cx);
        // (A picture has a paragraph after it for the caret.)
        assert_eq!(body(&view, cx).trim_end_matches("<p></p>"), all);
        keys("cmd-a", cx);
        cx.simulate_input("x");
        assert_eq!(body(&view, cx), "<p>x</p>");
        keys("cmd-z cmd-a backspace", cx);
        assert_eq!(body(&view, cx), "<p></p>");
        // Pasted over all of it.
        keys("cmd-z cmd-a cmd-v", cx);
        assert_eq!(body(&view, cx).trim_end_matches("<p></p>"), all);
    }

    #[gpui::test]
    fn from_other_programs(cx: &mut TestAppContext) {
        let (view, cx) = open("<p>one</p><p></p>", cx);
        let paste = |clip: Clip, cx: &mut VisualTestContext| {
            view.update(cx, |v, _| { let last = v.core.units().last().unwrap().id; v.core.sel = Selection::caret(Pos::new(last, 0)); });
            cx.update(|_, app| clipboard::write(clip, app));
            keys("cmd-v", cx);
            let x = body(&view, cx);
            keys("cmd-z", cx);
            x
        };
        let html = "<p style='text-align:center;font-size:14pt;color:#ff0000'>x</p><p>y</p>";
        assert_eq!(paste(Clip { text: Some("x\ny".into()), html: Some(html.into()), ..Clip::default() }, cx), "<p>one</p><p align=\"center\"><span size=\"14\" color=\"#FF0000\">x</span></p><p>y</p>");
        assert_eq!(paste(Clip { text: Some("x".into()), rtf: Some(b"{\\rtf1\\ansi{\\fonttbl\\f0 Menlo;}\\f0\\fs21 x}".to_vec()), ..Clip::default() }, cx), "<p>one</p><p><span font=\"Menlo\">x</span></p>");
        // From 表格.
        let cells = cx.update(|_, _| {
            let mut w = pureoffice_sheet::Workbook::open(b"a\tb\n1\t2", pureoffice_opc::FileKind::Tsv, "d").unwrap();
            w.select((1, 1), (2, 2));
            let c = w.copy().unwrap();
            Clip { html: w.copied_html(&c), text: Some(c.csv), ..Clip::default() }
        });
        let x = paste(cells, cx);
        assert!(x.contains(">2</p>") && x.contains("right") && x.matches("<td").count() == 4 && x.contains("TableNormal"), "{}", &x[x.find("<colgroup").unwrap()..]);
        // Text is text: nothing in it is Markdown.
        assert_eq!(paste(Clip { text: Some("# x\n- y".into()), ..Clip::default() }, cx), "<p>one</p><p># x</p><p>- y</p>");
    }

    #[gpui::test]
    fn web_pictures_become_files(cx: &mut TestAppContext) {
        let (view, cx) = open("<p>one</p><img src=\"https://a.b/c.png\" width=\"40\" height=\"20\"/>", cx);
        view.update(cx, |v, cx| {
            v.core.sel = Selection::caret(Pos::new(unit(v, "one"), 3));
            v.insert_text("!", cx);
            v.images_fetched(vec![("https://a.b/c.png".into(), "/tmp/c.png".into())], cx);
        });
        assert!(body(&view, cx).contains("/tmp/c.png"));
        keys("cmd-z", cx);
        let x = body(&view, cx);
        assert!(x.starts_with("<p>one</p>") && x.contains("/tmp/c.png") && x.contains("width=\"40\""), "{x}");
    }

    #[gpui::test]
    fn under_revisions_and_in_headers(cx: &mut TestAppContext) {
        let (view, cx) = open("<p>one</p><p>two</p>", cx);
        let mut text = RichText::plain("a");
        text.push("b", Marks { bold: true, ..Default::default() });
        let one = clipboard::of(&Document { blocks: vec![Block::new(BlockKind::Text, text)], ..Default::default() });
        let two = clipboard::of(&Document { blocks: vec![Block::text("a"), Block::text("b")], ..Default::default() });
        view.update(cx, |v, _| v.core.doc.tracking.enabled = true);
        select(&view, ("one", 3), ("one", 3), cx);
        cx.update(|_, app| clipboard::write(one, app));
        keys("cmd-v", cx);
        view.read_with(cx, |v, _| { let t = v.core.text_of(unit(v, "oneab")).unwrap(); assert!(t.runs.iter().skip(1).all(|r| r.marks.tracked.is_some()) && t.runs[2].marks.bold, "{t:?}"); });
        cx.update(|_, app| clipboard::write(two.clone(), app));
        // Paragraphs are one insertion: one entry of the list, and gone with it.
        let before = body(&view, cx);
        keys("cmd-v", cx);
        view.update(cx, |v, cx| {
            assert!(v.notice.is_none() && v.core.doc.blocks.iter().map(|b| b.text.text.as_str()).eq(["oneaba", "b", "two"]) && v.core.doc.blocks[0].paragraph_mark.is_some());
            assert_eq!(v.facts.borrow_mut().revisions(&v.core.doc.blocks).len(), 2);
            v.core.sel = Selection::caret(Pos::new(v.core.doc.blocks[1].id, 0));
            v.review_at_caret(false, cx);
        });
        assert_eq!(body(&view, cx), before);
        // 页眉 takes the text, and ⌘X there leaves the selected body alone.
        select(&view, ("two", 0), ("two", 3), cx);
        view.update(cx, |v, cx| { v.core.doc.tracking.enabled = false; v.start_hf_edit(0, false, cx); });
        let before = body(&view, cx);
        keys("cmd-x cmd-v", cx);
        assert_eq!(body(&view, cx), before);
        let header = view.read_with(cx, |v, _| v.page_setup().effective_header_footer_for_page(1, true).header.text.clone());
        assert!(header.starts_with('a') && header.contains('b'), "{header}");
    }
}
