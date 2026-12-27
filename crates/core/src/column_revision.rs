use crate::model::*;

pub(crate) fn id_key(id: &str) -> Option<String> {
    let digits = id.strip_prefix(['+', '-']).unwrap_or(id);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) { return None; }
    let digits = digits.trim_start_matches('0');
    Some(if digits.is_empty() { "0".into() } else if id.starts_with('-') { format!("-{digits}") } else { digits.into() })
}

pub(crate) fn validate(doc: &Document) -> Result<(), &'static str> {
    fn walk(blocks: &[Block], top: bool, ids: &mut std::collections::HashSet<String>) -> Result<(), &'static str> {
        for block in blocks {
            if let BlockKind::Table(table) = &block.kind {
                if table.has_column_revisions() || table.column_grid.is_some() {
                    if !top || !table.column_revision_shape_valid() { return Err("invalid or nested table column revision"); }
                    if !ids.insert(id_key(&table.column_grid.as_ref().unwrap().id).unwrap()) { return Err("duplicate column revision ID"); }
                    for revision in table.column_revisions.iter().flatten() {
                        for id in &revision.cell_ids { if !ids.insert(id_key(id).unwrap()) { return Err("duplicate cell revision ID"); } }
                    }
                }
                for cell in table.rows.iter().flatten() { walk(&cell.blocks, false, ids)?; }
            }
            walk(&block.children, false, ids)?;
        }
        Ok(())
    }
    walk(&doc.blocks, true, &mut Default::default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{core::{Core, Pos, ReviewKind, TrackEditError}, table_ops::{CellSel, CellSelKind}};
    use pureoffice_opc::{FileKind, Package};

    fn seed() -> (Core, BlockId) {
        let table = Table { col_widths: vec![100., 120., 140., 160.], col_aligns: vec![], header_rows: 0, header_col: false,
            row_revisions: vec![None; 2], column_revisions: vec![None; 4], column_grid: None,
            rows: (0..2).map(|row| (0..4).map(|col| TableCell { blocks: vec![Block::text(&format!("{row}{col}"))], ..TableCell::empty() }).collect()).collect() };
        let block = Block::new(BlockKind::Table(table), RichText::default()); let id = block.id;
        (Core::new(Document { blocks: vec![block], tracking: TrackSettings { enabled: true, author: "Ada".into() }, ..Default::default() }), id)
    }

    fn table_mut(core: &mut Core, id: BlockId) -> &mut Table {
        let BlockKind::Table(table) = &mut core.block_mut(id).unwrap().kind else { panic!() };
        table
    }

    fn edit(core: &mut Core, table: BlockId, insert: bool) {
        if insert { core.table_insert(table, true, 2); }
        else { core.select_cells(CellSel { table, anchor: (0, 1), head: (1, 2), kind: CellSelKind::Cols }); core.table_delete_selected(); }
        assert!(core.table(table).unwrap().column_revision_shape_valid());
        validate(&core.doc).unwrap();
    }

    fn values(table: &Table) -> Vec<Vec<String>> { table.rows.iter().map(|row| row.iter().map(|cell| cell.blocks.iter().map(|block| block.text.text.as_str()).collect::<String>()).collect()).collect() }

    fn same(left: &Table, right: &Table) {
        assert_eq!(left.col_widths, right.col_widths); assert_eq!(left.column_grid, right.column_grid);
        assert_eq!(left.column_revisions, right.column_revisions); assert_eq!(values(left), values(right)); assert_eq!(left.header_rows, right.header_rows);
    }

    #[test]
    fn pr27_a3d8f944_0001_range_reviews_later_cell_blocks() {
        for accept in [true, false] {
            let (mut core, table) = seed();
            let paragraph = Block::text("second paragraph"); let position = Pos::new(paragraph.id, 3);
            table_mut(&mut core, table).rows[1][1].blocks.push(paragraph);
            edit(&mut core, table, false);
            let pending = core.doc.clone();
            assert!(core.review_range(position, Pos::new(position.block, 8), accept) > 0, "later cell paragraph did not target its column group");
            assert!(!core.has_tracked()); assert!(core.undo()); assert_eq!(core.doc, pending);
            assert!(core.redo()); assert!(!core.has_tracked());
        }
    }

    #[test]
    fn pr27_a3d8f944_0002_nested_caret_targets_outer_column() {
        for col in [0, 1] {
            let (mut core, table) = seed(); let (mut nested, _) = seed();
            let inner = nested.doc.blocks.remove(0);
            let BlockKind::Table(inner_table) = &inner.kind else { panic!() };
            let position = Pos::new(inner_table.rows[1][1].blocks[0].id, 1);
            table_mut(&mut core, table).rows[1][col].blocks.push(inner);
            edit(&mut core, table, false);
            let group = core.table(table).unwrap().column_grid.as_ref().unwrap().id.clone();
            for kind in [None, Some(ReviewKind::TableColumn)] {
                let target = core.review_target_at(position, kind);
                if col == 0 { assert!(target.is_none()); }
                else { assert_eq!(target.as_ref().map(|target| target.id.as_str()), Some(group.as_str()), "nested caret missed its enclosing column revision"); }
            }
            if col == 1 { assert!(core.review_at_kind(position, ReviewKind::TableColumn, false)); assert!(!core.has_tracked()); }
        }
    }

    #[test]
    fn pr27_a3d8f944_0003_removed_nested_selection_is_repaired() {
        for accept in [true, false] {
            let (mut core, table) = seed(); let (mut nested, inner_id) = seed();
            table_mut(&mut core, table).rows[1][1].blocks.push(nested.doc.blocks.remove(0));
            edit(&mut core, table, false);
            let group = core.table(table).unwrap().column_grid.as_ref().unwrap().id.clone();
            let selection = CellSel { table: inner_id, anchor: (0, 0), head: (0, 0), kind: CellSelKind::Range };
            core.select_cells(selection); let pending = core.doc.clone();
            assert!(core.review_by_id(ReviewKind::TableColumn, &group, accept));
            if accept { assert!(core.cell_sel.is_none(), "column review kept a selection into a removed nested table"); assert!(core.table(inner_id).is_none()); }
            else { assert_eq!(core.cell_sel, Some(selection)); assert!(core.table(inner_id).is_some()); }
            assert!(core.undo()); assert_eq!(core.doc, pending); assert_eq!(core.cell_sel, Some(selection));
            assert!(core.redo());
            core.set_tracking(false, "Ada"); core.dirty = false; core.insert_text("typed");
            assert!(core.dirty, "typing after column review was rejected"); assert_eq!(core.take_track_error(), None);
        }
    }

    #[test]
    fn column_revision_review_modes_are_atomic_with_single_undo_redo() {
        for insert in [false, true] { for accept in [false, true] { for mode in 0..6 {
            let (mut core, table) = seed(); let before = core.doc.clone(); let original = core.table(table).unwrap().clone();
            edit(&mut core, table, insert); let pending = core.doc.clone();
            assert!(core.undo()); assert_eq!(core.doc, before); assert!(core.redo()); assert_eq!(core.doc, pending);
            let group = core.table(table).unwrap().column_grid.as_ref().unwrap().id.clone();
            let position = Pos::new(core.table(table).unwrap().rows[1][2].blocks[0].id, 0);
            let pending_selection = (core.sel, core.cell_sel);
            match mode {
                0 => assert!(core.review_by_id(ReviewKind::TableColumn, &group, accept)),
                1 => { let target = core.review_target_at(position, Some(ReviewKind::TableColumn)).unwrap(); assert!(core.review_target(&target, accept)); }
                2 => assert!(core.review_all(accept) > 0),
                3 => assert!(core.review_range(position, Pos::new(position.block, core.len_of(position.block)), accept) > 0),
                4 => { let target = core.next_review(position, None, true).unwrap(); assert_eq!(target.kind, ReviewKind::TableColumn); assert_eq!(core.next_review(position, Some(&target), true), Some(target.clone())); assert!(core.review_target(&target, accept)); }
                _ => assert!(core.review_at_kind(position, ReviewKind::TableColumn, accept)),
            }
            assert!(!core.has_tracked()); let result = core.doc.clone(); let reviewed = core.table(table).unwrap();
            assert_eq!(reviewed.col_widths, if insert && accept { vec![100., 120., 100., 140., 160.] } else if !insert && accept { vec![100., 160.] } else { original.col_widths.clone() });
            let mut expected = values(&original);
            if insert && accept { for row in &mut expected { row.insert(2, String::new()); } }
            if !insert && accept { for row in &mut expected { row.drain(1..3); } }
            assert_eq!(values(reviewed), expected);
            assert!(core.undo()); assert_eq!(core.doc, pending); assert_eq!((core.sel, core.cell_sel), pending_selection);
            assert!(core.redo()); assert_eq!(core.doc, result);
        } } }
    }

    #[test]
    fn column_revision_refusals_do_not_mutate_or_checkpoint() {
        for case in 0..5 {
            let (mut core, table) = seed();
            match case {
                0 => table_mut(&mut core, table).header_col = true,
                1 => table_mut(&mut core, table).rows[0][0].colspan = 2,
                2 => { let block = core.doc.blocks.remove(0); let mut quote = Block::new(BlockKind::Quote, RichText::default()); quote.children.push(block); core.doc.blocks.push(quote); }
                3 => table_mut(&mut core, table).row_revisions[1] = Some(Tracked { kind: TrackKind::Ins, id: "99".into(), author: "Ada".into(), date: String::new() }),
                4 => table_mut(&mut core, table).col_widths[0] = 100.01,
                _ => {}
            }
            core.select_cells(CellSel { table, anchor: (0, 0), head: (1, 3), kind: CellSelKind::Cols });
            let before = (core.doc.clone(), core.sel, core.cell_sel); core.dirty = false;
            core.table_insert(table, true, 1);
            assert_eq!((core.doc.clone(), core.sel, core.cell_sel), before); assert!(!core.dirty); assert!(!core.undo());
            assert!(core.take_track_error().is_some());
        }
        // All of its columns are the table.
        let (mut core, table) = seed();
        core.select_cells(CellSel { table, anchor: (0, 0), head: (1, 3), kind: CellSelKind::Cols });
        core.table_delete_selected();
        assert!(core.table(table).unwrap().whole_revision().is_some_and(|t| t.kind == TrackKind::Del));
        for tracking in [true, false] { for operation in 0..8 {
            let (mut core, table) = seed(); edit(&mut core, table, false); core.set_tracking(tracking, "Ada");
            core.select_cells(CellSel { table, anchor: (0, 1), head: (1, 2), kind: CellSelKind::Cols });
            let before = (core.doc.clone(), core.sel, core.cell_sel); core.dirty = false;
            match operation {
                0 => core.table_insert(table, true, 0), 1 => core.table_insert(table, false, 0), 2 => core.table_delete_selected(),
                3 => core.table_merge(), 4 => core.table_unmerge(), 5 => { core.table_move_selected(0); },
                6 => { core.table_set_width(table, 0, 200.); }, _ => core.table_toggle_header_col(table),
            }
            assert_eq!((core.doc.clone(), core.sel, core.cell_sel), before); assert!(!core.dirty);
            assert_eq!(core.take_track_error(), Some(TrackEditError::PendingRowRevisions));
        } }
    }

    #[test]
    fn column_revision_alignment_repair_and_invalid_history_save_refusal() {
        let (mut core, table) = seed(); edit(&mut core, table, false);
        let pending = core.table(table).unwrap().clone();
        for case in 0..11 {
            let mut invalid = pending.clone();
            match case {
                0 => { invalid.column_revisions.pop(); }, 1 => invalid.column_grid.as_mut().unwrap().previous[0] += 1,
                2 => invalid.column_revisions[1].as_mut().unwrap().deleted = false,
                3 => { invalid.column_revisions[1].as_mut().unwrap().cell_ids.pop(); },
                4 => invalid.header_col = true, 5 => invalid.rows[0][0].rowspan = 2,
                6 => invalid.column_grid = None, 7 => { invalid.column_revisions.fill(None); },
                8 => invalid.header_rows = 3, 9 => invalid.col_aligns = vec![None; 5], _ => invalid.rows[0][0].blocks.clear(),
            }
            let before = invalid.clone(); invalid.repair(); assert_eq!(invalid, before); assert!(!invalid.column_revision_shape_valid());
            core.block_mut(table).unwrap().kind = BlockKind::Table(invalid);
            assert!(validate(&core.doc).is_err());
            assert!(crate::docx::export_preserving(&core.doc, &Default::default(), None, FileKind::Docx).is_err());
        }
        let mut aligned = pending;
        let markers = aligned.column_revisions.clone(); aligned.insert_col(0); assert_eq!(&aligned.column_revisions[1..], markers.as_slice());
        aligned.delete_cols(0..1); assert_eq!(aligned.column_revisions, markers);
        aligned.move_cols(1..3, 4); assert_eq!(aligned.column_revisions, vec![None, None, markers[1].clone(), markers[2].clone()]);
        let (core, table) = seed(); let mut ordinary = core.table(table).unwrap().clone(); ordinary.repair(); assert_eq!(ordinary.column_revisions.len(), ordinary.ncols());
    }

    #[test]
    fn column_revisions_docx_and_docxml_preserve_every_id_and_both_grids_twice() {
        for insert in [false, true] { for header in [0, 1] {
            let (mut core, table) = seed(); table_mut(&mut core, table).header_rows = header; edit(&mut core, table, insert);
            let expected = core.table(table).unwrap().clone(); let mut doc = core.doc.clone();
            for _ in 0..2 { doc = crate::docxml::parse(&crate::docxml::serialize(&doc)).unwrap(); let BlockKind::Table(actual) = &doc.blocks[0].kind else { panic!() }; same(actual, &expected); }
            let mut bytes = crate::docx::export_preserving(&doc, &Default::default(), None, FileKind::Docx).unwrap().bytes;
            for _ in 0..2 {
                let package = Package::read(&bytes).unwrap();
                let xml = package.text("word/document.xml").unwrap();
                for props in xml.split("<w:tcPr>").skip(1) {
                    let props = props.split("</w:tcPr>").next().unwrap();
                    if let Some((before, after)) = props.split_once(if insert { "<w:cellIns" } else { "<w:cellDel" }) {
                        assert!(before.contains("<w:tcW")); assert!(after[after.find("/>").unwrap() + 2..].is_empty());
                    }
                }
                doc = crate::docx::import(&bytes, &Default::default()).unwrap().doc;
                let BlockKind::Table(actual) = &doc.blocks[0].kind else { panic!() }; same(actual, &expected);
                bytes = crate::docx::export_preserving(&doc, &Default::default(), Some(&package), FileKind::Docx).unwrap().bytes;
            }
            for accept in [true, false] { let mut core = Core::new(doc.clone()); assert!(core.review_all(accept) > 0); assert!(!core.has_tracked()); assert!(core.undo()); assert!(core.has_tracked()); }
        } }
    }

    #[test]
    fn column_revision_import_rejects_partial_mixed_merged_nested_and_bad_grid_witnesses() {
        for insert in [false, true] {
            let (mut core, table) = seed(); edit(&mut core, table, insert);
            let bytes = crate::docx::export(&core.doc, &Default::default()).bytes;
            let package = Package::read(&bytes).unwrap(); let xml = package.text("word/document.xml").unwrap();
            let tag = if insert { "cellIns" } else { "cellDel" }; let other = if insert { "cellDel" } else { "cellIns" };
            let marker_start = xml.find(&format!("<w:{tag} ")).unwrap(); let marker_end = marker_start + xml[marker_start..].find("/>").unwrap() + 2;
            let marker = &xml[marker_start..marker_end]; let grid = core.table(table).unwrap().column_grid.as_ref().unwrap();
            let grid_start = xml.find("<w:tblGridChange").unwrap(); let grid_end = grid_start + xml[grid_start..].find("</w:tblGridChange>").unwrap() + "</w:tblGridChange>".len();
            let table_start = xml.find("<w:tbl>").unwrap(); let table_end = table_start + xml[table_start..].find("</w:tbl>").unwrap() + "</w:tbl>".len();
            let mut bad = vec![
                xml.replacen(marker, "", 1), xml.replacen(tag, other, 1), xml.replace(tag, "cellMerge"), xml.replacen("<w:tcPr>", "<w:tcPr><w:gridSpan w:val=\"2\"/>", 1),
                xml.replacen("<w:tcPr>", "<w:tcPr><w:vMerge w:val=\"restart\"/>", 1), xml.replacen(&xml[grid_start..grid_end], "", 1),
                xml.replace("<w:tr>", "<w:tr><w:trPr><w:ins w:id=\"999\"/></w:trPr>"),
                xml.replacen(&format!("<w:tblGridChange w:id=\"{}\"><w:tblGrid><w:gridCol w:w=\"1500\"/>", grid.id), &format!("<w:tblGridChange w:id=\"{}\"><w:tblGrid><w:gridCol w:w=\"1501\"/>", grid.id), 1),
                xml.replacen(&xml[table_start..table_end], &format!("<w:tbl><w:tr><w:tc>{}</w:tc></w:tr></w:tbl>", &xml[table_start..table_end]), 1),
                xml.replace(&format!("w:{tag}"), &format!("q:{tag}")).replace("<w:document ", "<w:document xmlns:q=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" "),
            ];
            let ids = &core.table(table).unwrap().column_revisions.iter().flatten().next().unwrap().cell_ids;
            bad.push(xml.replace(&format!("w:id=\"{}\"", ids[1]), &format!("w:id=\"{}\"", ids[0])));
            let row_start = xml.find("<w:tr>").unwrap(); let row_end = row_start + xml[row_start..].find("</w:tr>").unwrap() + "</w:tr>".len();
            let mut row = xml[row_start..row_end].to_string();
            while let Some(start) = row.find(&format!("<w:{tag} ")) { let end = start + row[start..].find("/>").unwrap() + 2; row.replace_range(start..end, ""); }
            bad.push(xml.replacen("</w:tbl>", &format!("<w:sdt><w:sdtContent>{row}</w:sdtContent></w:sdt></w:tbl>"), 1));
            bad.push(xml.replace("</w:body>", &format!("<w:tcPr><w:{tag} w:id=\"900\"/></w:tcPr></w:body>")));
            bad.push(xml.replace("</w:body>", "<w:tblGrid><w:tblGridChange w:id=\"900\"><w:tblGrid><w:gridCol w:w=\"1500\"/></w:tblGrid></w:tblGridChange></w:tblGrid></w:body>"));
            for invalid in bad { let mut package = package.clone(); package.put("word/document.xml", invalid.clone(), Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml")); assert!(crate::docx::import(&package.write(), &Default::default()).is_err(), "{invalid}"); }
            let xml = crate::docxml::serialize(&core.doc);
            for invalid in [xml.replace("column-grid=", "unknown-grid="), xml.replace("column-revisions=", "unknown-revisions="), xml.replace("&quot;author&quot;:", "&quot;unknown&quot;:0,&quot;author&quot;:"), xml.replace("<table ", "<quote><table ").replace("</table>", "</table></quote>"), xml.replace("<table ", "<table xmlns:x=\"urn:columns\" ").replace("column-grid=", "x:column-grid=").replace("column-revisions=", "x:column-revisions="), xml.replacen("{&quot;id&quot;:", "{&quot;id&quot;:&quot;999&quot;,&quot;id&quot;:", 1)] { assert!(crate::docxml::parse(&invalid).is_err(), "{invalid}"); }
        }
    }

    #[test]
    fn column_revisions_reserve_all_ids_and_coexist_with_move_history() {
        let (mut core, table) = seed(); edit(&mut core, table, true);
        let reserved: Vec<_> = core.table(table).unwrap().column_revisions.iter().flatten().flat_map(|revision| std::iter::once(revision.metadata.id.clone()).chain(revision.cell_ids.clone())).collect();
        core.doc.blocks.extend([Block::text("source"), Block::text("last")]);
        let mut core = Core::new(core.doc); let source = core.doc.blocks[1].id; let last = core.doc.blocks[2].id;
        core.move_block(source, last, true);
        let revision = core.doc.blocks[1].move_revision.as_ref().unwrap();
        for id in [&revision.from_range, &revision.to_range, &revision.run_id, &revision.paragraph_id] { assert!(!reserved.contains(id)); }
        let bytes = crate::docx::export(&core.doc, &Default::default()).bytes;
        let doc = crate::docx::import(&bytes, &Default::default()).unwrap().doc;
        let doc = crate::docxml::parse(&crate::docxml::serialize(&doc)).unwrap(); let mut core = Core::new(doc);
        assert!(core.doc.blocks.iter().any(|block| block.move_revision.is_some())); assert!(core.table(core.doc.blocks[0].id).unwrap().has_column_revisions());
        assert!(core.review_all(true) >= 2); assert!(!core.has_tracked());
    }

    #[test]
    fn column_revisions_preserve_lexical_ids_and_exact_full_or_reduced_delete_grids() {
        for reduced in [false, true] {
            let (mut core, table) = seed(); edit(&mut core, table, false);
            let table = table_mut(&mut core, table);
            let grid = table.column_grid.as_mut().unwrap(); grid.id = "+00041".into();
            if reduced { grid.current = vec![1500, 2400]; }
            for (col, revision) in table.column_revisions.iter_mut().flatten().enumerate() {
                revision.metadata.id = "+00041".into(); revision.cell_ids = if col == 0 { vec!["-1".into(), "000002".into()] } else { vec!["000003".into(), "000004".into()] };
            }
            let expected = table.clone();
            let mut doc = core.doc;
            for _ in 0..2 {
                doc = crate::docxml::parse(&crate::docxml::serialize(&doc)).unwrap();
                let bytes = crate::docx::export(&doc, &Default::default()).bytes;
                doc = crate::docx::import(&bytes, &Default::default()).unwrap().doc;
                let BlockKind::Table(table) = &doc.blocks[0].kind else { panic!() }; same(table, &expected);
            }
            let table = doc.blocks[0].id; doc.blocks.push(Block::text("free")); let id = doc.blocks[1].id;
            let mut core = Core::new(doc); core.sel = crate::editor::core::Selection::caret(Pos::new(id, 0)); core.insert_text("new");
            let allocated = &core.text_of(id).unwrap().runs[0].marks.tracked.as_ref().unwrap().id;
            assert!(!["2", "3", "4", "41"].contains(&allocated.as_str()));
            assert!(core.review_by_id(ReviewKind::TableColumn, "+00041", false)); assert_eq!(core.table(table).unwrap().col_widths, vec![100., 120., 140., 160.]);
        }
    }

    #[test]
    fn column_revision_copy_keeps_history_and_partial_or_nested_pastes_fail_closed() {
        let (mut core, table) = seed(); edit(&mut core, table, false);
        core.select_cells(CellSel { table, anchor: (0, 0), head: (1, 3), kind: CellSelKind::Range });
        let copied = core.selected_cells_content(); let doc = Document { blocks: copied.clone(), ..Default::default() };
        validate(&doc).unwrap(); let BlockKind::Table(actual) = &doc.blocks[0].kind else { panic!() }; same(actual, core.table(table).unwrap());
        let xml = crate::docxml::serialize(&doc); assert!(crate::docxml::parse(&xml).is_ok());
        let mut target = Core::new(Document::default()); let before = target.doc.clone(); target.paste_blocks(copied);
        assert_eq!(target.doc, before); assert_eq!(target.take_track_error(), Some(TrackEditError::PendingRowRevisions));
        core.select_cells(CellSel { table, anchor: (0, 1), head: (0, 2), kind: CellSelKind::Range });
        let partial = Document { blocks: core.selected_cells_content(), ..Default::default() };
        assert!(crate::docxml::parse(&crate::docxml::serialize(&partial)).is_err());
    }

    #[test]
    fn column_revision_single_row_tables_do_not_become_callouts_or_column_grids() {
        for case in 0..3 {
            let (mut core, table) = seed(); let native = table_mut(&mut core, table);
            native.rows.truncate(1); native.row_revisions.truncate(1);
            if case == 2 { native.col_widths.truncate(2); native.column_revisions.truncate(2); native.rows[0].truncate(2); }
            if case == 0 { edit(&mut core, table, true); }
            else { core.select_cells(CellSel { table, anchor: (0, 1), head: (0, 1), kind: CellSelKind::Cols }); core.table_delete_selected(); }
            if case == 2 { table_mut(&mut core, table).column_grid.as_mut().unwrap().current = vec![1500]; }
            let expected = core.table(table).unwrap().clone();
            let bytes = crate::docx::export(&core.doc, &Default::default()).bytes; let mut package = Package::read(&bytes).unwrap();
            let mut xml = package.text("word/document.xml").unwrap();
            if case < 2 { xml = xml.replace("w:val=\"single\"", "w:val=\"nil\""); }
            else { xml = xml.replacen("</w:tcPr>", "<w:shd w:fill=\"FFFF00\"/></w:tcPr>", 1); }
            package.put("word/document.xml", xml, Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"));
            let doc = crate::docx::import(&package.write(), &Default::default()).unwrap().doc;
            let BlockKind::Table(actual) = &doc.blocks[0].kind else { panic!("column history became another block kind") }; same(actual, &expected);
        }
        let (mut core, table) = seed(); core.doc.tracking.author = "unsafe\u{1}author".into(); let before = core.doc.clone(); core.dirty = false;
        core.table_insert(table, true, 1); assert_eq!(core.doc, before); assert!(!core.dirty); assert_eq!(core.take_track_error(), Some(TrackEditError::Structure));
    }

    #[test]
    fn column_revision_store_saves_and_reopens_twice_and_refuses_invalid_history() {
        let directory = std::env::temp_dir().join(format!("pureoffice-column-store-{}", uuid::Uuid::new_v4())); let mut store = crate::store::Store::open_at(directory.clone()).unwrap();
        let ordinary = store.create_from(&seed().0.doc).unwrap(); let ordinary_path = directory.join("docs").join(format!("{ordinary}.xml")); let ordinary_xml = std::fs::read_to_string(&ordinary_path).unwrap();
        drop(store); std::fs::write(directory.join("format.json"), b"{\"format\":2}").unwrap();
        let mut store = crate::store::Store::open_at(directory.clone()).unwrap();
        let marker: serde_json::Value = serde_json::from_slice(&std::fs::read(directory.join("format.json")).unwrap()).unwrap();
        assert_eq!(marker["format"], crate::store::FORMAT); assert_eq!(std::fs::read_to_string(ordinary_path).unwrap(), ordinary_xml);
        for insert in [true, false] {
            let (mut core, table) = seed(); edit(&mut core, table, insert); let expected = core.table(table).unwrap().clone();
            let id = store.create_from(&core.doc).unwrap(); let mut doc = core.doc;
            for _ in 0..2 { store.save(&id, &doc).unwrap(); doc = store.load(&id).unwrap(); let BlockKind::Table(table) = &doc.blocks[0].kind else { panic!() }; same(table, &expected); }
            let path = directory.join("docs").join(format!("{id}.xml")); let before = std::fs::read_to_string(&path).unwrap();
            let BlockKind::Table(table) = &mut doc.blocks[0].kind else { panic!() }; table.column_grid = None;
            assert!(store.save(&id, &doc).is_err()); assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        }
        drop(store); std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn column_revision_table_turn_into_container_is_refused() {
        for kind in [BlockKind::Callout { emoji: "💡".into(), bg: None, border: None, text_color: None }, BlockKind::Quote] {
            let (mut core, table) = seed();
            edit(&mut core, table, false);
            core.set_tracking(false, "Ada");
            core.select_block(table);
            let pending = core.doc.clone();
            core.turn_into(&[table], kind);
            assert_eq!(core.doc, pending);
            assert_eq!(core.take_track_error(), Some(TrackEditError::PendingRowRevisions));
            validate(&core.doc).unwrap();
        }
    }

    #[test]
    fn column_revision_table_indent_is_refused_and_review_survives_store_reopen() {
        let directory = std::env::temp_dir().join(format!("pureoffice-column-indent-{}", uuid::Uuid::new_v4()));
        let mut store = crate::store::Store::open_at(directory.clone()).unwrap();
        for insert in [true, false] { for accept in [true, false] {
            let (mut core, table) = seed();
            core.doc.blocks.insert(0, Block::text("parent"));
            edit(&mut core, table, insert);
            core.set_tracking(false, "Ada");
            core.select_block(table);
            let pending = core.doc.clone();
            core.indent();
            assert_eq!(core.doc, pending);
            assert_eq!(core.take_track_error(), Some(TrackEditError::PendingRowRevisions));
            validate(&core.doc).unwrap();
            let expected = core.table(table).unwrap().clone();
            let id = store.create_from(&core.doc).unwrap();
            let reopened = store.load(&id).unwrap();
            let reopened_table = reopened.blocks[1].id;
            let BlockKind::Table(actual) = &reopened.blocks[1].kind else { panic!() };
            same(actual, &expected);
            let group = actual.column_grid.as_ref().unwrap().id.clone();
            let mut core = Core::new(reopened);
            assert!(core.review_by_id(ReviewKind::TableColumn, &group, accept));
            assert!(!core.table(reopened_table).unwrap().has_column_revisions());
            assert!(!core.has_tracked());
            let expected = core.table(reopened_table).unwrap().clone();
            store.save(&id, &core.doc).unwrap();
            let reopened = store.load(&id).unwrap();
            let BlockKind::Table(actual) = &reopened.blocks[1].kind else { panic!() };
            same(actual, &expected);
        } }
        drop(store); std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn column_revision_tab_navigation_refuses_appending_rows_without_a_checkpoint() {
        for insert in [false, true] { for tracking in [false, true] {
            let (mut core, table) = seed(); edit(&mut core, table, insert); core.set_tracking(tracking, "Ada");
            let last = core.table(table).unwrap().ncols() - 1; core.caret_in_cell(table, 1, last); core.dirty = false;
            let before = core.doc.clone(); assert!(core.cell_step(true)); assert_eq!(core.doc, before); assert!(!core.dirty);
            assert_eq!(core.take_track_error(), Some(TrackEditError::PendingRowRevisions));
            core.caret_in_cell(table, 0, 0); assert!(core.cell_step(true)); assert_eq!(core.doc, before); assert_eq!(core.take_track_error(), None);
            assert!(core.undo()); if !tracking { assert!(core.undo()); } assert!(!core.table(table).unwrap().has_column_revisions());
        } }
    }
}
