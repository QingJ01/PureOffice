use crate::model::*;
use std::collections::{BTreeMap, HashSet};

fn xml_text(text: &str) -> bool {
    !text.chars().any(|character| matches!(character, '\u{fffe}' | '\u{ffff}') || (character.is_control() && !matches!(character, '\t' | '\n' | '\r')))
}

fn date_supported(date: &str) -> bool {
    let number = |range| date.get(range).and_then(|value: &str| if value.bytes().all(|byte| byte.is_ascii_digit()) { value.parse::<u32>().ok() } else { None });
    let (Some(year), Some(month), Some(day), Some(hour), Some(minute), Some(second)) = (number(0..4), number(5..7), number(8..10), number(11..13), number(14..16), number(17..19)) else { return false };
    if date.get(4..5) != Some("-") || date.get(7..8) != Some("-") || date.get(10..11) != Some("T") || date.get(13..14) != Some(":") || date.get(16..17) != Some(":")
        || year == 0 || !(1..=12).contains(&month) || day == 0 || day > crate::time::days_in_month(year as i64, month) || hour > 23 || minute > 59 || second > 59 { return false; }
    let mut suffix = &date[19..];
    if let Some(fraction) = suffix.strip_prefix('.') {
        let digits = fraction.bytes().take_while(u8::is_ascii_digit).count(); if digits == 0 { return false; } suffix = &fraction[digits..];
    }
    if suffix.is_empty() || suffix == "Z" { return true; }
    if suffix.len() != 6 || !matches!(suffix.as_bytes()[0], b'+' | b'-') || suffix.as_bytes()[3] != b':' { return false; }
    let Some(hours) = suffix.get(1..3).and_then(|value| value.parse::<u32>().ok()) else { return false };
    let Some(minutes) = suffix.get(4..6).and_then(|value| value.parse::<u32>().ok()) else { return false };
    hours <= 14 && minutes < 60 && (hours != 14 || minutes == 0) && suffix.as_bytes()[1..3].iter().chain(&suffix.as_bytes()[4..6]).all(u8::is_ascii_digit)
}

pub(crate) fn plain(block: &Block) -> bool {
    matches!(block.kind, BlockKind::Text) && block.children.is_empty() && !block.folded
        && block.align == Align::Left && block.bg.is_none() && block.para == Paragraph::default()
        && block.paragraph_mark.is_none() && block.paragraph_format_revision.is_none() && block.section_revision.is_none()
        && xml_text(&block.text.text) && !block.text.text.contains('\u{fffc}') && !block.text.text.trim_start().starts_with(['☑', '☐'])
        && block.text.text.chars().all(|character| character >= ' ' || matches!(character, '\n' | '\t'))
        && block.text.spans().all(|(_, marks)| *marks == Marks { bold: marks.bold, italic: marks.italic, underline: marks.underline, strike: marks.strike, ..Default::default() })
}

pub(crate) fn present(doc: &Document) -> bool {
    blocks_present(&doc.blocks)
}

pub(crate) fn blocks_present(blocks: &[Block]) -> bool {
    blocks.iter().any(|block| block.move_revision.is_some() || blocks_present(&block.children)
        || matches!(&block.kind, BlockKind::Table(table) if table.rows.iter().flatten().any(|cell| blocks_present(&cell.blocks))))
}

pub(crate) fn validate(doc: &Document) -> Result<(), &'static str> {
    if !present(doc) { return Ok(()); }
    let mut total = 0;
    doc.for_each_block(|block| total += usize::from(block.move_revision.is_some()));
    let mut groups: BTreeMap<&str, Vec<(usize, &Block, &MoveRevision)>> = BTreeMap::new();
    for (position, block) in doc.blocks.iter().enumerate() {
        if let Some(revision) = &block.move_revision {
            if !plain(block) || position.checked_sub(1).is_some_and(|previous| doc.blocks[previous].paragraph_mark.is_some()) { return Err("move halves require independent plain top-level text paragraphs"); }
            groups.entry(&revision.name).or_default().push((position, block, revision));
        }
    }
    if groups.values().map(Vec::len).sum::<usize>() != total { return Err("nested moves are unsupported"); }
    let mut ids = HashSet::new();
    for (name, halves) in groups {
        if name.is_empty() || !xml_text(name) || name.chars().any(char::is_control) { return Err("move name is empty or invalid"); }
        let first = halves[0].2;
        if !xml_text(&first.metadata.author) || first.metadata.author.chars().any(char::is_control) || !date_supported(&first.metadata.date) { return Err("unsupported move author or date metadata"); }
        if first.count == 0 || first.count.checked_mul(2) != Some(halves.len()) { return Err("unpaired move paragraphs"); }
        for id in [&first.from_range, &first.to_range] {
            if id.parse::<u64>().ok().is_none_or(|number| number.to_string() != *id) || !ids.insert(id) { return Err("move identifiers must be distinct canonical decimal numbers"); }
        }
        let mut source = vec![];
        let mut destination = vec![];
        for (position, block, revision) in halves {
            if revision.metadata != first.metadata || revision.from_range != first.from_range || revision.to_range != first.to_range || revision.count != first.count {
                return Err("move pair metadata disagree");
            }
            for id in [&revision.run_id, &revision.paragraph_id] {
                if id.parse::<u64>().ok().is_none_or(|number| number.to_string() != *id) || !ids.insert(id) { return Err("move annotation identifiers must be distinct canonical decimal numbers"); }
            }
            if revision.source { source.push((position, block, revision)); } else { destination.push((position, block, revision)); }
        }
        if source.len() != first.count || destination.len() != first.count { return Err("move is missing its source or destination"); }
        if source[0].2.run_id != first.metadata.id { return Err("move metadata must identify the first source annotation"); }
        for half in [&source, &destination] {
            for (index, (position, _, revision)) in half.iter().enumerate() {
                if revision.index != index || *position != half[0].0 + index { return Err("move halves must be contiguous and ordered"); }
            }
        }
        for ((_, source, _), (_, destination, _)) in source.iter().zip(&destination) {
            if source.text != destination.text { return Err("move source and destination content differ"); }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::core::{Core, DropPlace, Pos, ReviewKind, Selection};

    fn core() -> Core {
        Core::new(Document { blocks: ["one", "two", "middle", "last", "tail"].into_iter().map(Block::text).collect(), tracking: TrackSettings { enabled: true, author: "Ada".into() }, ..Default::default() })
    }

    fn pending() -> Core {
        let mut core = core();
        let ids: Vec<_> = core.doc.blocks.iter().map(|block| block.id).collect();
        assert!(core.move_blocks(&ids[..2], ids[3], DropPlace::After));
        core
    }

    #[test]
    fn tracked_move_revision_pair_review_undo_redo_and_docxml_two_cycles() {
        for accept in [false, true] { for range in [false, true] {
            let mut core = pending();
            let before = core.doc.clone();
            let xml = crate::docxml::serialize(&core.doc);
            let mut reopened = xml.clone();
            for _ in 0..2 { reopened = crate::docxml::serialize(&crate::docxml::parse(&reopened).unwrap()); assert_eq!(reopened, xml); }
            let destination = core.doc.blocks.iter().find(|block| block.move_revision.as_ref().is_some_and(|revision| !revision.source)).unwrap().id;
            let target = core.review_target_at(Pos::new(destination, 0), Some(ReviewKind::Move)).unwrap();
            assert!(core.next_review(Pos::new(destination, 0), None, false).is_some());
            if range { assert_eq!(core.review_range(Pos::new(destination, 0), Pos::new(destination, 1), accept), 1); }
            else { assert!(core.review_target(&target, accept)); }
            assert!(!core.has_tracked());
            let text: Vec<_> = core.doc.blocks.iter().map(|block| block.text.text.as_str()).collect();
            assert_eq!(text, if accept { vec!["middle", "last", "one", "two", "tail"] } else { vec!["one", "two", "middle", "last", "tail"] });
            let after = core.doc.clone();
            assert!(core.undo()); assert_eq!(core.doc, before);
            assert!(core.redo()); assert_eq!(core.doc, after);
            assert!(core.units().iter().any(|unit| unit.id == core.sel.head.block));
        } }
    }

    #[test]
    fn tracked_move_revision_multiple_pairs_review_all_one_undo_and_reserved_ids() {
        let mut core = pending();
        let middle = core.doc.blocks[2].id; let tail = core.doc.blocks.last().unwrap().id;
        core.move_block(tail, middle, false);
        assert_eq!(core.doc.blocks.iter().filter(|block| block.move_revision.is_some()).count(), 6);
        let before = core.doc.clone();
        assert_eq!(core.review_all(true), 2); assert!(!core.has_tracked());
        assert!(core.undo()); assert_eq!(core.doc, before);
        let mut core = Core::new(core.doc.clone());
        let old: HashSet<_> = core.doc.blocks.iter().filter_map(|block| block.move_revision.as_ref()).flat_map(|revision| [&revision.run_id, &revision.paragraph_id, &revision.from_range, &revision.to_range]).cloned().collect();
        let first = core.doc.blocks[0].move_revision.clone().unwrap();
        assert!(core.review_by_id(ReviewKind::Move, &first.name, false));
        let source = core.doc.blocks.iter().find(|block| block.move_revision.is_none() && block.text.text == "one").unwrap().id;
        let target = core.doc.blocks.last().unwrap().id;
        core.move_block(source, target, true);
        let created = core.block(source).unwrap().move_revision.as_ref().unwrap();
        assert!(!old.contains(&created.metadata.id));
        for marker in core.doc.blocks.iter().filter_map(|block| block.move_revision.as_ref()).filter(|revision| revision.name == created.name) {
            for id in [&marker.run_id, &marker.paragraph_id, &marker.from_range, &marker.to_range] { assert!(!old.contains(id)); }
        }
    }

    #[test]
    fn tracked_move_revision_unsupported_and_pending_edits_refuse_atomically() {
        let mut core = core(); let ids: Vec<_> = core.doc.blocks.iter().map(|block| block.id).collect(); let original = core.doc.clone();
        for (source, target, place) in [(vec![ids[0], ids[2]], ids[3], DropPlace::After), (vec![ids[0]], ids[3], DropPlace::FirstChild)] {
            assert!(!core.move_blocks(&source, target, place)); assert_eq!(core.doc, original); assert!(core.take_track_error().is_some());
        }
        core.doc.blocks[0].children.push(Block::text("child"));
        let before = core.doc.clone(); core.move_block(ids[0], ids[3], true); assert_eq!(core.doc, before);
        let mut core = pending();
        for tracking in [true, false] {
            core.doc.tracking.enabled = tracking; let before = core.doc.clone(); let id = core.doc.blocks[0].id;
            core.sel = Selection::caret(Pos::new(id, 0)); core.insert_text("bad"); core.replace_in_block(id, 0..1, "bad"); core.enter(); core.backspace(); core.delete_forward(); core.delete_block(id); core.indent(); core.turn_into(&[id], BlockKind::Quote);
            core.update_paragraph(&[id], |paragraph| paragraph.space_after = 3.); core.apply_marks_to_blocks(&[id], |marks| marks.bold = true);
            assert_eq!(core.doc, before); assert!(core.take_track_error().is_some());
        }
        let table = Block::new(BlockKind::Table(Table { column_grid: None, column_revisions: vec![None; 1], col_widths: vec![100.], col_aligns: vec![], header_rows: 0, header_col: false, rows: vec![vec![TableCell::empty()]], row_revisions: vec![None] }), RichText::default()); let table_id = table.id; core.doc.blocks.push(table);
        core.cell_sel = Some(crate::editor::table_ops::CellSel { table: table_id, anchor: (0, 0), head: (0, 0), kind: crate::editor::table_ops::CellSelKind::Range });
        core.sel = Selection::caret(Pos::new(core.doc.blocks[0].id, 0));
        let before = core.doc.clone(); core.insert_text("Serif Style X2"); assert_eq!(core.doc, before);
    }

    #[test]
    fn move_revision_docxml_rejects_unpaired_mismatched_and_orphan_metadata() {
        let core = pending(); let mut doc = core.doc.clone(); doc.blocks.remove(0); assert!(crate::docxml::parse(&crate::docxml::serialize(&doc)).is_err());
        let mut doc = core.doc.clone(); doc.blocks[0].text = RichText::plain("changed"); assert!(crate::docxml::parse(&crate::docxml::serialize(&doc)).is_err());
        let xml = crate::docxml::serialize(&core.doc);
        assert!(crate::docxml::parse(&xml.replace("<p move-revision", "<h1 move-revision").replace("</p>", "</h1>")).is_err());
        assert!(crate::docxml::parse(&format!("<blockquote>{xml}</blockquote>")).is_err());
        for date in ["", "not-date", "2026-02-29T00:00:00Z", "2026-01-01T24:00:00Z", "2026-01-01T00:00:00+14:01"] {
            let mut doc = core.doc.clone();
            for block in &mut doc.blocks { if let Some(revision) = &mut block.move_revision { revision.metadata.date = date.into(); } }
            assert!(crate::docxml::parse(&crate::docxml::serialize(&doc)).is_err(), "{date}");
        }
        for date in ["2024-02-29T01:02:03Z", "2026-01-02T03:04:05.123+08:00", "2026-01-02T03:04:05-14:00", "2026-01-02T03:04:05"] { assert!(date_supported(date), "{date}"); }
    }

    #[test]
    fn move_revision_legacy_compatibility_warns_until_reviewed() {
        let mut core = pending();
        for kind in [pureoffice_opc::FileKind::Doc, pureoffice_opc::FileKind::Rtf] { assert!(crate::compatibility::report(&core.doc, kind).has("writer.move-revisions")); }
        assert!(crate::compatibility::report(&core.doc, pureoffice_opc::FileKind::Docx).is_empty());
        core.review_all(true);
        assert!(!crate::compatibility::report(&core.doc, pureoffice_opc::FileKind::Rtf).has("writer.move-revisions"));
    }
}
