use crate::{LANG, Workbook, UserModel, CellComment, charts::ChartObject, data_validation::DataValidation, pagesetup::PageSetup, pivot::Pivot, autofilter::AutoFilter};
use std::collections::{HashMap, HashSet, VecDeque};

const MAX_ACTIONS: usize = 100;
const MAX_BYTES: usize = 64 * 1024 * 1024;

impl Workbook {
    /// Runs `f`, several changes that only make sense together: when one of
    /// them is refused, the ones before it are taken back.
    pub(crate) fn all_or_nothing<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T, String>) -> Result<T, String> {
        let before = WorkbookSnapshot::capture(self);
        let ((_, r, c), s) = (self.model.get_selected_cell(), self.selection());
        f(self).or_else(|e| {
            before.restore(self).map_err(|undo| format!("{e}; rollback failed: {undo}"))?;
            self.select((r, c), (if r == s.0 { s.2 } else { s.0 }, if c == s.1 { s.3 } else { s.1 }));
            Err(e)
        })
    }
}

#[derive(Clone)]
pub(crate) struct WorkbookSnapshot {
    model: Vec<u8>,
    charts: Vec<ChartObject>,
    pivots: Vec<Pivot>,
    filters: HashMap<String, AutoFilter>,
    print: HashMap<String, PageSetup>,
    print_dirty: HashSet<String>,
    validations: HashMap<String, Vec<DataValidation>>,
    validation_dirty: HashSet<String>,
    comments: HashMap<String, Vec<CellComment>>,
    comments_dirty: HashSet<String>,
    /// Sheets whose notes are read-only; renaming or deleting a sheet changes it.
    comments_locked: HashSet<String>,
    x: crate::ext::Ext,
    selected_sheet: u32,
    selected_cell: (i32, i32),
    cost: usize,
}

impl WorkbookSnapshot {
    pub(crate) fn capture(wb: &Workbook) -> Self {
        let model = wb.model.to_bytes();
        let charts = wb.charts.clone();
        let pivots = wb.pivots.clone();
        let filters = wb.filters.clone();
        let print = wb.print.clone();
        let print_dirty = wb.print_dirty.clone();
        let validations = wb.validations.clone();
        let validation_dirty = wb.validation_dirty.clone();
        let comments = wb.comments.clone();
        let comments_dirty = wb.comments_dirty.clone();
        let comments_locked = wb.comments_locked.clone();
        let x = wb.x.clone();
        let selected_sheet = wb.model.get_selected_sheet();
        let (_, row, column) = wb.model.get_selected_cell();
        let metadata_size = format!("{charts:?}{pivots:?}{filters:?}{print:?}{print_dirty:?}{validations:?}{validation_dirty:?}{comments:?}{comments_locked:?}").len();
        let cost = model.len().saturating_add(metadata_size).saturating_add(x.cost());
        Self { model, charts, pivots, filters, print, print_dirty, validations, validation_dirty, comments, comments_dirty, comments_locked, x, selected_sheet, selected_cell: (row, column), cost }
    }

    fn same_document(&self, other: &Self) -> bool {
        self.model == other.model
            && self.charts == other.charts
            && self.pivots == other.pivots
            && self.filters == other.filters
            && self.print == other.print
            && self.print_dirty == other.print_dirty
            && self.validations == other.validations
            && self.validation_dirty == other.validation_dirty
            && self.comments == other.comments
            && self.comments_dirty == other.comments_dirty
            && self.comments_locked == other.comments_locked
            && self.x == other.x
    }

    fn refresh_model(&mut self, wb: &Workbook) {
        let metadata_cost = self.cost.saturating_sub(self.model.len());
        self.model = wb.model.to_bytes();
        self.cost = self.model.len().saturating_add(metadata_cost);
    }

    fn copy_navigation_from(&mut self, other: &Self) {
        self.selected_sheet = other.selected_sheet;
        self.selected_cell = other.selected_cell;
    }

    pub(crate) fn restore(&self, wb: &mut Workbook) -> Result<(), String> {
        let mut model = UserModel::from_bytes(&self.model, LANG)?;
        let count = model.get_worksheets_properties().len();
        let selected_sheet = self.selected_sheet.min(count.saturating_sub(1) as u32);
        model.set_selected_sheet(selected_sheet)?;
        let (row, column) = self.selected_cell;
        if model.set_selected_cell(row.clamp(1, 1_048_576), column.clamp(1, 16_384)).is_err() {
            model.set_selected_cell(1, 1)?;
        }

        wb.model = model;
        wb.charts = self.charts.clone();
        wb.pivots = self.pivots.clone();
        wb.filters = self.filters.clone();
        wb.print = self.print.clone();
        wb.print_dirty = self.print_dirty.clone();
        wb.validations = self.validations.clone();
        wb.validation_dirty = self.validation_dirty.clone();
        wb.comments = self.comments.clone();
        wb.comments_dirty = self.comments_dirty.clone();
        wb.comments_locked = self.comments_locked.clone();
        wb.x = self.x.clone();
        wb.sync_calc();
        Ok(())
    }
}

pub struct WorkbookHistory {
    undo: VecDeque<WorkbookSnapshot>,
    redo: Vec<WorkbookSnapshot>,
    bytes: usize,
}

impl WorkbookHistory {
    pub fn new(wb: &Workbook) -> Self {
        let initial = WorkbookSnapshot::capture(wb);
        let bytes = initial.cost;
        Self { undo: VecDeque::from([initial]), redo: Vec::new(), bytes }
    }

    /// Record a post-operation state. Navigation-only changes update the
    /// current selection without creating an action or invalidating redo.
    pub fn record(&mut self, wb: &Workbook) -> bool {
        let next = WorkbookSnapshot::capture(wb);
        let Some(current) = self.undo.back_mut() else { return false };
        if current.same_document(&next) {
            current.copy_navigation_from(&next);
            return false;
        }
        self.bytes = self.bytes.saturating_sub(self.redo.iter().map(|s| s.cost).sum::<usize>());
        self.redo.clear();
        self.bytes = self.bytes.saturating_add(next.cost);
        self.undo.push_back(next);
        self.trim();
        true
    }

    /// What was just recorded had this effect as well: still one step.
    pub fn amend(&mut self, wb: &Workbook) {
        let Some(current) = self.undo.back_mut() else { return };
        let next = WorkbookSnapshot::capture(wb);
        self.bytes = self.bytes.saturating_sub(current.cost).saturating_add(next.cost);
        *current = next;
    }

    pub fn note_navigation(&mut self, wb: &Workbook) {
        let Some(current) = self.undo.back_mut() else { return };
        let (_, row, column) = wb.model.get_selected_cell();
        current.selected_sheet = wb.model.get_selected_sheet();
        current.selected_cell = (row, column);
    }

    pub fn can_undo(&self) -> bool {
        self.undo.len() > 1
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self, wb: &mut Workbook) -> Result<bool, String> {
        if !self.can_undo() { return Ok(false) }
        let target = self.undo.get(self.undo.len() - 2).expect("undo target");
        target.restore(wb)?;
        if let Some(current) = self.undo.pop_back() {
            self.redo.push(current);
        }
        if let Some(current) = self.undo.back_mut() {
            let old_cost = current.cost;
            current.refresh_model(wb);
            self.bytes = self.bytes.saturating_sub(old_cost).saturating_add(current.cost);
        }
        Ok(true)
    }

    pub fn redo(&mut self, wb: &mut Workbook) -> Result<bool, String> {
        let Some(target) = self.redo.last() else { return Ok(false) };
        target.restore(wb)?;
        let next = self.redo.pop().expect("redo target");
        self.undo.push_back(next);
        if let Some(current) = self.undo.back_mut() {
            let old_cost = current.cost;
            current.refresh_model(wb);
            self.bytes = self.bytes.saturating_sub(old_cost).saturating_add(current.cost);
        }
        Ok(true)
    }

    fn trim(&mut self) {
        while self.undo.len() + self.redo.len() > MAX_ACTIONS + 1 {
            if let Some(oldest) = self.undo.pop_front() {
                self.bytes = self.bytes.saturating_sub(oldest.cost);
            } else {
                break;
            }
        }
        while self.bytes > MAX_BYTES && self.undo.len() > 2 {
            let oldest = self.undo.pop_front().expect("oldest undo");
            self.bytes = self.bytes.saturating_sub(oldest.cost);
        }
        while self.bytes > MAX_BYTES && self.undo.len() + self.redo.len() > 2 {
            if self.redo.is_empty() {
                break;
            }
            let oldest = self.redo.remove(0);
            self.bytes = self.bytes.saturating_sub(oldest.cost);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Workbook, pivot::{Aggregate, PivotSpec}};
    use pureoffice_opc::{FileKind, Package};
    use pureoffice_opc::chart::ChartKind;

    fn workbook() -> Workbook {
        let mut wb = Workbook::new("History");
        wb.fill(0, &[
            vec!["Region".into(), "Sales".into()],
            vec!["East".into(), "10".into()],
            vec!["West".into(), "20".into()],
        ]).unwrap();
        wb
    }

    fn spec(wb: &Workbook) -> PivotSpec {
        PivotSpec { source: wb.sheet_name(0).unwrap(), range: (1, 1, 3, 2), rows:vec![0],columns:vec![],values:vec![crate::pivot::PivotValue { field:1,aggregate:Aggregate::Sum }],filters:vec![],date_group:None,numeric_group:None, manual_groups:vec![],target: String::new() }
    }

    #[test]
    fn interleaved_cell_chart_and_pivot_actions_undo_and_redo() {
        let mut wb = workbook();
        let mut history = WorkbookHistory::new(&wb);

        wb.model.set_user_input(0, 2, 2, "15").unwrap();
        wb.model.evaluate();
        assert!(history.record(&wb));

        let chart = wb.chart_from_range(0, (1, 1, 3, 2), ChartKind::Column).unwrap();
        wb.add_chart(0, chart, Some((1, 1, 3, 2))).unwrap();
        assert!(history.record(&wb));

        wb.create_pivot(spec(&wb)).unwrap();
        assert!(history.record(&wb));
        assert_eq!(wb.pivots.len(), 1);
        assert_eq!(wb.sheet_names().len(), 2);

        wb.model.set_user_input(0, 3, 2, "25").unwrap();
        wb.model.evaluate();
        assert!(history.record(&wb));
        wb.refresh_pivot(0).unwrap();
        assert!(history.record(&wb));
        let refreshed = wb.pivots[0].snapshot.clone();

        assert!(history.undo(&mut wb).unwrap());
        assert_ne!(wb.pivots[0].snapshot, refreshed);
        assert_eq!(wb.model.get_formatted_cell_value(1, 3, 2).unwrap(), "20");
        assert!(history.undo(&mut wb).unwrap());
        assert_eq!(wb.model.get_formatted_cell_value(0, 3, 2).unwrap(), "20");
        assert!(history.undo(&mut wb).unwrap());
        assert!(wb.pivots.is_empty());
        assert_eq!(wb.sheet_names().len(), 1);
        assert_eq!(wb.model.get_selected_sheet(), 0);
        assert_eq!(wb.charts.len(), 1);
        assert!(history.undo(&mut wb).unwrap());
        assert!(wb.charts.is_empty());
        assert_eq!(wb.model.get_formatted_cell_value(0, 2, 2).unwrap(), "15");

        assert!(history.redo(&mut wb).unwrap());
        assert_eq!(wb.model.get_formatted_cell_value(0, 2, 2).unwrap(), "15");
        assert!(history.redo(&mut wb).unwrap());
        assert_eq!(wb.charts.len(), 1);
        assert!(history.redo(&mut wb).unwrap());
        assert_eq!(wb.pivots.len(), 1);
        assert_eq!(wb.sheet_names().len(), 2);
        assert!(history.redo(&mut wb).unwrap());
        assert_eq!(wb.model.get_formatted_cell_value(0, 3, 2).unwrap(), "25");
        assert_eq!(wb.pivots[0].snapshot, refreshed);
    }

    #[test]
    fn numeric_group_configuration_refresh_failure_and_restore_roundtrip() {
        let mut wb=Workbook::new("Numeric history");wb.fill(0,&[vec!["Amount".into(),"Sales".into()],vec!["0.1".into(),"1".into()],vec!["0.2".into(),"2".into()],vec!["0.3".into(),"3".into()]]).unwrap();
        let mut spec=spec(&wb);spec.range=(1,1,4,2);spec.rows=vec![0];spec.numeric_group=Some(crate::pivot::NumericGrouping {field:0,interval:"0.1".into(),start:Some("0".into()),end:Some("0.3".into())});wb.create_pivot(spec).unwrap();
        let first=wb.save(FileKind::Xlsx).unwrap();let mut restored=Workbook::open(&first,FileKind::Xlsx,"Restored numeric").unwrap();assert_eq!(restored.pivots[0].spec.numeric_group,wb.pivots[0].spec.numeric_group);
        let initial=restored.pivots[0].spec.numeric_group.clone();let mut history=WorkbookHistory::new(&restored);let mut changed=restored.pivots[0].spec.clone();changed.numeric_group.as_mut().unwrap().interval="0.2".into();restored.configure_pivot(0,changed).unwrap();history.record(&restored);assert_eq!(restored.pivots[0].spec.numeric_group.as_ref().unwrap().interval,"0.2");
        history.undo(&mut restored).unwrap();assert_eq!(restored.pivots[0].spec.numeric_group,initial);history.redo(&mut restored).unwrap();assert_eq!(restored.pivots[0].spec.numeric_group.as_ref().unwrap().interval,"0.2");
        let mut invalid=restored.pivots[0].spec.clone();invalid.numeric_group.as_mut().unwrap().start=Some("1".into());invalid.numeric_group.as_mut().unwrap().end=Some("0".into());let before_model=restored.model.get_model().workbook.clone();let before_pivots=restored.pivots.clone();assert!(restored.configure_pivot(0,invalid).is_err());assert_eq!(restored.model.get_model().workbook,before_model);assert_eq!(restored.pivots,before_pivots);
        restored.model.set_user_input(0,2,1,"not numeric").unwrap();let invalid_model=restored.model.get_model().workbook.clone();let before_pivots=restored.pivots.clone();assert!(restored.refresh_pivot(0).is_err());assert_eq!(restored.model.get_model().workbook,invalid_model);assert_eq!(restored.pivots,before_pivots);
        let mut kept=Workbook::open(&first,FileKind::Xlsx,"Keep values").unwrap();let output=kept.model.get_cell_content(1,3,2).unwrap();kept.remove_pivot(0,true).unwrap();assert!(kept.pivots.is_empty());assert_eq!(kept.model.get_cell_content(1,3,2).unwrap(),output);
        let mut deleted=Workbook::open(&first,FileKind::Xlsx,"Delete numeric").unwrap();deleted.remove_pivot(0,false).unwrap();assert!(deleted.pivots.is_empty());assert_eq!(deleted.model.get_cell_content(1,3,2).unwrap(),"");
    }

    #[test]
    fn navigation_and_noop_keep_redo_but_new_edits_clear_it() {
        let mut wb = workbook();
        let mut history = WorkbookHistory::new(&wb);
        wb.model.set_user_input(0, 2, 2, "15").unwrap();
        wb.model.evaluate();
        assert!(history.record(&wb));
        assert!(history.undo(&mut wb).unwrap());

        wb.model.set_selected_cell(3, 2).unwrap();
        history.note_navigation(&wb);
        assert!(!history.record(&wb));
        assert!(history.can_redo());
        assert!(history.redo(&mut wb).unwrap());
        assert_eq!(wb.model.get_selected_cell(), (0, 1, 1));

        assert!(history.undo(&mut wb).unwrap());
        assert_eq!(wb.model.get_selected_cell(), (0, 3, 2));
        wb.model.set_user_input(0, 2, 2, "18").unwrap();
        wb.model.evaluate();
        assert!(history.record(&wb));
        assert!(!history.can_redo());
    }

    #[test]
    fn history_keeps_at_most_one_hundred_actions() {
        let mut wb = workbook();
        let mut history = WorkbookHistory::new(&wb);
        for value in 1..=105 {
            wb.model.set_user_input(0, 2, 2, &value.to_string()).unwrap();
            wb.model.evaluate();
            assert!(history.record(&wb));
        }
        for _ in 0..100 {
            assert!(history.undo(&mut wb).unwrap());
        }
        assert!(!history.can_undo());
        assert_eq!(wb.model.get_formatted_cell_value(0, 2, 2).unwrap(), "5");
    }

    #[test]
    fn rename_and_delete_keep_object_references_inside_history() {
        let mut wb = workbook();
        wb.set_page_setup(0, PageSetup { grid: true, ..PageSetup::default() });
        wb.filters.insert("Sheet1".into(), AutoFilter { range: (1, 1, 3, 2), cols: vec![] });
        let chart = wb.chart_from_range(0, (1, 1, 3, 2), ChartKind::Column).unwrap();
        wb.add_chart(0, chart, None).unwrap();
        wb.create_pivot(spec(&wb)).unwrap();
        let mut history = WorkbookHistory::new(&wb);

        wb.rename_sheet(0, "Data").unwrap();
        assert_eq!(wb.charts[0].sheet, "Data");
        assert_eq!(wb.pivots[0].spec.source, "Data");
        assert!(wb.filters.contains_key("Data"));
        assert!(wb.print.contains_key("Data"));
        assert!(history.record(&wb));
        let reopened=Workbook::open(&wb.save(FileKind::Xlsx).unwrap(),FileKind::Xlsx,"Renamed").unwrap();
        assert_eq!(reopened.charts[0].sheet,"Data");assert_eq!(reopened.pivots[0].spec.source,"Data");assert!(reopened.filters.contains_key("Data"));assert!(reopened.print.contains_key("Data"));

        wb.delete_sheet(0).unwrap();
        assert!(wb.charts.is_empty());
        assert!(wb.pivots.is_empty());
        assert!(!wb.filters.contains_key("Data"));
        assert!(!wb.print.contains_key("Data"));
        assert!(history.record(&wb));
        assert!(history.undo(&mut wb).unwrap());
        assert_eq!(wb.charts[0].sheet, "Data");
        assert_eq!(wb.pivots[0].spec.source, "Data");
        assert!(wb.filters.contains_key("Data"));
        assert!(wb.print.contains_key("Data"));
        assert!(history.undo(&mut wb).unwrap());
        assert_eq!(wb.charts[0].sheet, "Sheet1");
        assert_eq!(wb.pivots[0].spec.source, "Sheet1");
    }

    #[test]
    fn rename_chart_formulas_round_trip_and_undo() {
        let mut wb = workbook();
        let mut chart = wb.chart_from_range(0, (1, 1, 3, 2), ChartKind::Column).unwrap();
        let mut unrelated = chart.series[0].clone();
        unrelated.name = "Other sheet".into();
        unrelated.category_formula = Some("'Sheet10'!$A$2:$A$3".into());
        unrelated.value_formula = Some("'Sheet10'!$B$2:$B$3".into());
        chart.series.push(unrelated);
        wb.add_chart(0, chart, Some((1, 1, 3, 2))).unwrap();
        let original = wb.charts[0].chart.clone();
        let mut history = WorkbookHistory::new(&wb);

        wb.rename_sheet(0, "O'Brien Data").unwrap();
        assert_eq!(wb.charts[0].chart.series[0].category_formula.as_deref(), Some("'O''Brien Data'!$A$2:$A$3"));
        assert_eq!(wb.charts[0].chart.series[0].value_formula.as_deref(), Some("'O''Brien Data'!$B$2:$B$3"));
        assert_eq!(wb.charts[0].chart.series[1].category_formula.as_deref(), Some("'Sheet10'!$A$2:$A$3"));
        assert!(history.record(&wb));

        let saved = wb.save(FileKind::Xlsx).unwrap();
        let reopened = Workbook::open(&saved, FileKind::Xlsx, "History").unwrap();
        let formulas = &reopened.charts[0].chart.series;
        assert!(formulas[0].category_formula.as_deref().unwrap().contains("'O''Brien Data'!"));
        assert!(formulas[0].value_formula.as_deref().unwrap().contains("'O''Brien Data'!"));
        assert!(!formulas[0].category_formula.as_deref().unwrap().contains("Sheet1"));
        assert!(!formulas[0].value_formula.as_deref().unwrap().contains("Sheet1"));
        assert_eq!(formulas[1].category_formula.as_deref(), Some("'Sheet10'!$A$2:$A$3"));
        assert_eq!(formulas[1].value_formula.as_deref(), Some("'Sheet10'!$B$2:$B$3"));

        assert!(history.undo(&mut wb).unwrap());
        assert_eq!(wb.sheet_name(0).as_deref(), Some("Sheet1"));
        assert_eq!(wb.charts[0].chart, original);
        let undone=Workbook::open(&wb.save(FileKind::Xlsx).unwrap(),FileKind::Xlsx,"Undone").unwrap();assert_eq!(undone.sheet_name(0).as_deref(),Some("Sheet1"));
        assert!(history.redo(&mut wb).unwrap());assert_eq!(wb.sheet_name(0).as_deref(),Some("O'Brien Data"));
        let redone=Workbook::open(&wb.save(FileKind::Xlsx).unwrap(),FileKind::Xlsx,"Redone").unwrap();assert_eq!(redone.sheet_name(0).as_deref(),Some("O'Brien Data"));assert_eq!(redone.charts[0].chart.series[0].category_formula.as_deref(),Some("'O''Brien Data'!$A$2:$A$3"));
    }

    #[test]
    fn same_name_and_invalid_renames_do_not_create_history() {
        let mut wb=workbook();wb.model.new_sheet().unwrap();let mut history=WorkbookHistory::new(&wb);let names=wb.sheet_names();let model=wb.model.to_bytes();
        wb.rename_sheet(0,"Sheet1").unwrap();assert!(!history.record(&wb));assert!(!history.can_undo());
        let too_long="X".repeat(32);
        for invalid in ["","Sheet2","Bad/Name",too_long.as_str()] {
            assert!(wb.rename_sheet(0,invalid).is_err(),"{invalid:?}");assert_eq!(wb.sheet_names(),names);assert_eq!(wb.model.to_bytes(),model);assert!(!history.record(&wb));assert!(!history.can_undo());
        }
    }

    #[test]
    fn undo_save_reopen_preserves_original_opaque_package_parts() {
        let mut pkg = Package::read(&workbook().save(FileKind::Xlsx).unwrap()).unwrap();
        pkg.put("customXml/item1.xml", b"<kept/>".to_vec(), None);
        let mut wb = Workbook::open(&pkg.write(), FileKind::Xlsx, "History").unwrap();
        let mut history = WorkbookHistory::new(&wb);
        wb.model.set_user_input(0, 2, 2, "99").unwrap();
        wb.model.evaluate();
        assert!(history.record(&wb));
        assert!(history.undo(&mut wb).unwrap());

        let saved = Package::read(&wb.save(FileKind::Xlsx).unwrap()).unwrap();
        assert_eq!(saved.get("customXml/item1.xml"), Some(&b"<kept/>"[..]));
        let reopened = Workbook::open(&saved.write(), FileKind::Xlsx, "History").unwrap();
        assert_eq!(reopened.model.get_formatted_cell_value(0, 2, 2).unwrap(), "10");
    }
}
