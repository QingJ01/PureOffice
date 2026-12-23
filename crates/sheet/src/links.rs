//! 超链接. IronCalc models cell links (external targets and locations in the
//! workbook) and reads and writes them in xlsx; this adds what typing an
//! address in the 插入超链接 dialog means, and range removal.

use crate::calc::types::Link;
use crate::Workbook;

/// What an address typed by the user links to: `#Sheet1!A1`, `Sheet1!A1` or
/// a defined name is a place in this workbook; `name@host` becomes a mailto:
/// link and `www.…` gets a scheme; anything else is kept as typed.
pub fn parse_address(address: &str, tooltip: Option<String>) -> Option<Link> {
    let a = address.trim();
    if a.is_empty() { return None }
    // `get`, not slicing: the address may start with 数据 or another wide character.
    let starts = |p: &str| a.get(..p.len()).is_some_and(|h| h.eq_ignore_ascii_case(p));
    let scheme = a.find("://").is_some_and(|i| a[..i].chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c)))
        || ["mailto:", "file:", "tel:"].iter().any(|p| starts(p));
    if let Some(location) = a.strip_prefix('#') { return Some(Link::Internal { location: location.trim().into(), tooltip }) }
    if !scheme && a.contains('!') { return Some(Link::Internal { location: a.into(), tooltip }) }
    let target = if scheme { a.into() }
        else if a.contains('@') && !a.contains(char::is_whitespace) { format!("mailto:{a}") }
        else if a.len() > 4 && starts("www.") { format!("https://{a}") }
        else { a.into() };
    Some(Link::External { target, tooltip })
}

/// The address as the dialog shows it (internal locations get their `#`).
pub fn address_of(link: &Link) -> String {
    match link { Link::External { target, .. } => target.clone(), Link::Internal { location, .. } => format!("#{location}") }
}

pub fn tooltip_of(link: &Link) -> Option<&str> {
    match link { Link::External { tooltip, .. } | Link::Internal { tooltip, .. } => tooltip.as_deref() }
}

impl Workbook {
    pub fn link_at(&self, sheet: u32, row: i32, column: i32) -> Option<Link> {
        self.model.get_cell_link(sheet, row, column).ok().flatten()
    }

    pub fn has_links(&self) -> bool {
        (0..self.sheet_names().len() as u32).any(|s| self.model.get_links(s).is_ok_and(|l| !l.is_empty()))
    }

    /// Link every cell of `range` to `link`; `label` (when given) becomes the
    /// text of the first cell, like Excel does for a selection. A locked cell
    /// takes a link where the sheet allows it, but no other text.
    pub fn set_link(&mut self, sheet: u32, (r1, c1, r2, c2): (i32, i32, i32, i32), link: Link, label: Option<&str>) -> Result<(), String> {
        if let Some(label) = label && label != self.model.get_formatted_cell_value(sheet, r1, c1)? && !self.range_editable(sheet, (r1, c1, r1, c1)) { return Err(crate::protection::LOCKED.into()) }
        for r in r1..=r2 {
            for c in c1..=c2 { self.model.set_cell_link(sheet, r, c, link.clone(), label.filter(|_| (r, c) == (r1, c1)))?; }
        }
        Ok(())
    }

    /// Remove the links in `range`; returns how many there were. Text and
    /// formatting stay, as in 取消超链接.
    pub fn delete_links_in(&mut self, sheet: u32, (r1, c1, r2, c2): (i32, i32, i32, i32)) -> Result<usize, String> {
        let cells: Vec<(i32, i32)> = self.model.get_links(sheet)?.keys().copied().filter(|&(r, c)| (r1..=r2).contains(&r) && (c1..=c2).contains(&c)).collect();
        for &(r, c) in &cells { self.model.delete_cell_link(sheet, r, c)?; }
        Ok(cells.len())
    }

    /// The (sheet, row, column) an internal location points at: a cell, a
    /// range or a defined name of this workbook.
    pub fn link_destination(&self, location: &str, from: u32) -> Option<(u32, i32, i32)> {
        let r = self.name_range(location, from).ok().or_else(|| {
            let names = self.defined_names();
            let scoped = names.iter().find(|(n, s, _)| n.eq_ignore_ascii_case(location.trim()) && *s == Some(from));
            let (_, _, formula) = scoped.or_else(|| names.iter().find(|(n, s, _)| n.eq_ignore_ascii_case(location.trim()) && s.is_none()))?;
            self.name_range(formula, from).ok()
        })?;
        Some((r.sheet, r.first.0, r.first.1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::WorkbookHistory;
    use pureoffice_opc::FileKind;

    #[test]
    fn typed_addresses_become_external_or_internal_links() {
        let ext = |t: &str| Some(Link::External { target: t.into(), tooltip: None });
        assert_eq!(parse_address(" https://example.com/a?b=1 ", None), ext("https://example.com/a?b=1"));
        assert_eq!(parse_address("www.example.com", None), ext("https://www.example.com"));
        assert_eq!(parse_address("someone@example.com", None), ext("mailto:someone@example.com"));
        assert_eq!(parse_address("MAILTO:x@y.z", None), ext("MAILTO:x@y.z"));
        assert_eq!(parse_address("report.xlsx", None), ext("report.xlsx"));
        assert_eq!(parse_address("#Sheet2!B3", Some("tip".into())), Some(Link::Internal { location: "Sheet2!B3".into(), tooltip: Some("tip".into()) }));
        assert_eq!(parse_address("'My Sheet'!A1", None), Some(Link::Internal { location: "'My Sheet'!A1".into(), tooltip: None }));
        assert_eq!(parse_address("   ", None), None);
        // Wide characters where a scheme prefix would end must not panic.
        assert_eq!(parse_address("#数据!A1", None), Some(Link::Internal { location: "数据!A1".into(), tooltip: None }));
        assert_eq!(parse_address("数据!A1", None), Some(Link::Internal { location: "数据!A1".into(), tooltip: None }));
        assert_eq!(parse_address("报告文件.xlsx", None), ext("报告文件.xlsx"));
        assert_eq!(parse_address("w数据表", None), ext("w数据表"));
        let l = parse_address("#Total", None).unwrap();
        assert_eq!(address_of(&l), "#Total");
        assert_eq!(address_of(&parse_address("www.a.b", None).unwrap()), "https://www.a.b");
    }

    #[test]
    fn a_locked_cells_text_stays_when_it_is_linked() {
        let mut w = Workbook::new("locked");
        w.model.set_user_input(0, 1, 1, "=2*3").unwrap();
        w.model.evaluate();
        w.set_cell_lock(0, (2, 1, 2, 1), crate::protection::CellLock { locked: false, hidden: false });
        w.protect_sheet(0, "", crate::protection::SheetProtection::new("").protected);
        let link = parse_address("https://example.com", None).unwrap();
        // Refused whole: not even the other cells of the range are linked.
        assert_eq!(w.set_link(0, (1, 1, 2, 1), link.clone(), Some("six")), Err(crate::protection::LOCKED.into()));
        assert!(w.model.get_cell_content(0, 1, 1).unwrap() == "=2*3" && !w.has_links());
        w.set_link(0, (1, 1, 1, 1), link.clone(), Some("6")).unwrap();
        w.set_link(0, (2, 1, 2, 1), link, Some("open")).unwrap();
        assert_eq!([1, 2].map(|r| w.model.get_cell_content(0, r, 1).unwrap()), ["=2*3", "open"]);
        assert!([1, 2].iter().all(|&r| w.link_at(0, r, 1).is_some()));
    }

    #[test]
    fn links_round_trip_through_xlsx_and_undo_in_one_step() {
        let mut w = Workbook::new("links");
        w.model.new_sheet().unwrap();
        w.model.set_user_input(0, 1, 1, "site").unwrap();
        let mut h = WorkbookHistory::new(&w);
        w.set_link(0, (1, 1, 1, 1), parse_address("https://example.com", Some("Open".into())).unwrap(), Some("Example")).unwrap();
        w.set_link(0, (2, 1, 2, 2), parse_address("#Sheet2!C4", None).unwrap(), Some("Go")).unwrap();
        assert!(h.record(&w));
        assert_eq!(w.model.get_formatted_cell_value(0, 1, 1).unwrap(), "Example");
        assert_eq!(w.model.get_formatted_cell_value(0, 2, 1).unwrap(), "Go");
        assert!(w.link_at(0, 2, 2).is_some(), "every cell of the range is linked");
        assert!(w.model.get_cell_style(0, 1, 1).unwrap().font.u, "a new link is underlined");
        assert_eq!(w.link_destination("Sheet2!C4", 0), Some((1, 4, 3)));
        w.model.new_defined_name("Target", None, "Sheet2!$D$9").unwrap();
        assert_eq!(w.link_destination("target", 0), Some((1, 9, 4)));
        assert_eq!(w.link_destination("Nowhere", 0), None);
        assert!(w.compatibility_report(FileKind::Xls).has("sheet.links"));
        assert!(!w.compatibility_report(FileKind::Xlsx).has("sheet.links"));

        let bytes = w.save(FileKind::Xlsx).unwrap();
        let back = Workbook::open(&bytes, FileKind::Xlsx, "links").unwrap();
        assert_eq!(back.link_at(0, 1, 1), Some(Link::External { target: "https://example.com".into(), tooltip: Some("Open".into()) }));
        assert_eq!(back.link_at(0, 2, 1), Some(Link::Internal { location: "Sheet2!C4".into(), tooltip: None }));
        assert_eq!(back.model.get_formatted_cell_value(0, 1, 1).unwrap(), "Example");

        let mut back = back;
        assert_eq!(back.delete_links_in(0, (1, 1, 2, 1)).unwrap(), 2);
        assert!(back.link_at(0, 1, 1).is_none() && back.link_at(0, 2, 2).is_some());
        assert_eq!(back.model.get_formatted_cell_value(0, 1, 1).unwrap(), "Example", "removing a link keeps the text");

        assert!(h.record(&w));
        assert!(h.undo(&mut w).unwrap());
        assert!(h.undo(&mut w).unwrap());
        assert!(w.link_at(0, 1, 1).is_none() && w.link_at(0, 2, 1).is_none());
        assert_eq!(w.model.get_formatted_cell_value(0, 1, 1).unwrap(), "site");
    }
}
