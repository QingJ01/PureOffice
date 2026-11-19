use super::*;

fn attrs(element: &El, names: &[&str]) -> bool {
    element.namespace_uri == WORD_NS && element.attrs.iter().all(|(name, _)| name == "xmlns" || name.starts_with("xmlns:") || names.contains(&name.as_str()))
}

fn children(element: &El, names: &[&str]) -> bool {
    element.children.iter().all(|node| match node { Node::Text(text) => text.trim().is_empty(), Node::El(child) => names.contains(&child.name.as_str()) })
}

fn widths(grid: &El, history: bool) -> Option<Vec<i32>> {
    if !attrs(grid, &[]) { return None; }
    let mut widths = Vec::new();
    for child in &grid.children {
        match child {
            Node::Text(text) if text.trim().is_empty() => {}
            Node::El(child) if child.name == "w:gridCol" && attrs(child, &["w:w"]) && child.children.is_empty() => {
                let width: i32 = child.attr("w:w")?.parse().ok()?;
                if width <= 0 { return None; }
                widths.push(width);
            }
            Node::El(child) if history && child.name == "w:tblGridChange" => {}
            _ => return None,
        }
    }
    (!widths.is_empty()).then_some(widths)
}

pub(super) fn read(table: &El) -> Result<Option<(ColumnGrid, Vec<Option<ColumnRevision>>)>, ImportError> {
    let fail = || revision_unsupported("word/document.xml", "column revisions require complete uniform cell coverage and exactly reconcilable current/previous grids");
    let rows: Vec<_> = table.els("w:tr").collect();
    let marked = rows.iter().flat_map(|row| row.els("w:tc")).flat_map(|cell| cell.els("w:tcPr")).any(|props| props.el("w:cellIns").is_some() || props.el("w:cellDel").is_some());
    let history = table.els("w:tblGrid").any(|grid| grid.el("w:tblGridChange").is_some());
    if !marked && !history { return Ok(None); }
    fn canonical(element: &El) -> bool {
        (!(is_wordprocessing_namespace(&element.namespace_uri) || element.name.starts_with("w:")) || (element.namespace_uri == WORD_NS && element.name.starts_with("w:")))
            && element.children.iter().filter_map(Node::el).all(canonical)
    }
    if !canonical(table) || !children(table, &["w:tblPr", "w:tblGrid", "w:tr"]) || rows.iter().any(|row| !children(row, &["w:trPr", "w:tc"])) { return Err(fail()); }
    if !marked || !history || rows.is_empty() || table.els("w:tblGrid").count() != 1 || table.els("w:tblPr").count() > 1 { return Err(fail()); }
    let grid = table.el("w:tblGrid").unwrap();
    let current = widths(grid, true).ok_or_else(fail)?;
    if grid.els("w:tblGridChange").count() != 1 { return Err(fail()); }
    let change = grid.el("w:tblGridChange").unwrap();
    if !attrs(change, &["w:id"]) || change.children.iter().filter_map(Node::el).count() != 1 || change.els("w:tblGrid").count() != 1
        || change.children.iter().any(|node| matches!(node, Node::Text(text) if !text.trim().is_empty()))
    { return Err(fail()); }
    let id = change.attr("w:id").ok_or_else(fail)?.to_string();
    let previous = widths(change.el("w:tblGrid").unwrap(), false).ok_or_else(fail)?;
    let count = rows[0].els("w:tc").count();
    if count == 0 || rows.iter().any(|row| row.els("w:tc").count() != count || table_row_revision(row).is_some() || row.els("w:trPr").count() > 1
        || row.el("w:trPr").is_some_and(|props| props.children.iter().filter_map(Node::el).any(|child| child.name != "w:tblHeader"))) { return Err(fail()); }
    let mut columns: Vec<Option<ColumnRevision>> = vec![None; count];
    for (row_index, row) in rows.iter().enumerate() {
        for (col, cell) in row.els("w:tc").enumerate() {
            if cell.els("w:tcPr").count() > 1 { return Err(fail()); }
            let props = cell.el("w:tcPr");
            if props.is_some_and(|props| ["w:gridSpan", "w:vMerge", "w:hMerge"].iter().any(|name| props.el(name).is_some())) { return Err(fail()); }
            let markers: Vec<_> = props.into_iter().flat_map(|props| props.children.iter().filter_map(Node::el)).filter(|child| matches!(child.name.as_str(), "w:cellIns" | "w:cellDel")).collect();
            if markers.len() > 1 { return Err(fail()); }
            let Some(marker) = markers.first() else { if columns[col].is_some() { return Err(fail()); } continue };
            if !attrs(marker, &["w:id", "w:author", "w:date"]) || !marker.children.is_empty() { return Err(fail()); }
            let cell_id = marker.attr("w:id").ok_or_else(fail)?.to_string();
            let metadata = RevisionMetadata { id: id.clone(), author: marker.attr("w:author").unwrap_or_default().into(), date: marker.attr("w:date").unwrap_or_default().into() };
            let deleted = marker.name == "w:cellDel";
            if row_index == 0 { columns[col] = Some(ColumnRevision { metadata, deleted, cell_ids: vec![cell_id] }); }
            else {
                let revision = columns[col].as_mut().ok_or_else(fail)?;
                if revision.metadata != metadata || revision.deleted != deleted { return Err(fail()); }
                revision.cell_ids.push(cell_id);
            }
        }
    }
    let Some(first) = columns.iter().flatten().next() else { return Err(fail()) };
    let physical = if first.deleted { &previous } else { &current };
    let kept: Vec<_> = physical.iter().enumerate().filter_map(|(col, width)| columns.get(col).is_some_and(Option::is_none).then_some(*width)).collect();
    if physical.len() != count || kept.is_empty() || (first.deleted && kept != current && previous != current) || (!first.deleted && kept != previous)
        || columns.iter().flatten().any(|revision| revision.metadata != first.metadata || revision.deleted != first.deleted || revision.cell_ids.len() != rows.len())
    { return Err(fail()); }
    let mut ids = HashSet::new();
    for id in std::iter::once(&id).chain(columns.iter().flatten().flat_map(|revision| &revision.cell_ids)) {
        if !crate::column_revision::id_key(id).is_some_and(|id| ids.insert(id)) { return Err(fail()); }
    }
    for row in &rows {
        for (col, cell) in row.els("w:tc").enumerate() {
            if let Some(width) = cell.el("w:tcPr").and_then(|props| props.el("w:tcW"))
                && (width.attr("w:type") != Some("dxa") || width.attr("w:w").and_then(|value| value.parse::<i32>().ok()) != Some(physical[col]))
            { return Err(fail()); }
        }
    }
    Ok(Some((ColumnGrid { id, previous, current }, columns)))
}

pub(super) fn validate_document(xml: &str) -> Result<(), ImportError> {
    if !["cellIns", "cellDel", "tblGridChange"].iter().any(|name| xml.contains(name)) { return Ok(()); }
    fn walk<'a>(nodes: &'a [Node], path: &mut Vec<&'a str>) -> Result<(), ImportError> {
        for element in nodes.iter().filter_map(Node::el) {
            let placed = match element.name.as_str() {
                "w:cellIns" | "w:cellDel" => path.ends_with(&["w:body", "w:tbl", "w:tr", "w:tc", "w:tcPr"]),
                "w:tblGridChange" => path.ends_with(&["w:body", "w:tbl", "w:tblGrid"]),
                _ => true,
            };
            if !placed { return Err(revision_unsupported("word/document.xml", "column markers require direct main-body table/row/cell property contexts")); }
            if element.name == "w:tbl" { read(element)?; }
            path.push(&element.name); walk(&element.children, path)?; path.pop();
        }
        Ok(())
    }
    walk(&parse_dom(xml).map_err(|error| ImportError::Malformed(error.to_string()))?, &mut Vec::new())
}
