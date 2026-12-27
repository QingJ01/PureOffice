//! A copy of the workbook to save away from the one being edited. Taking it
//! packs the cells and clones the rest, which is quick; building the file,
//! which is slow for a large workbook, can then run on another thread.

use crate::{Error, LANG, UserModel, Workbook};
use pureoffice_opc::FileKind;

pub struct Detached {
    model: Vec<u8>,
    /// First visible row and column by sheet: split panes are saved where
    /// they are scrolled, and the packed cells do not say.
    starts: Vec<(i32, i32)>,
    /// Puts the unpacked model back together with everything else.
    rest: Box<dyn FnOnce(UserModel<'static>) -> Workbook + Send>,
}

impl Workbook {
    pub fn detach(&self) -> Detached {
        // Every field is named, so that a new one cannot be left out.
        let Workbook { model, kind, source, filters, print, print_dirty, validations, validation_dirty, charts, pivots, comments, comments_dirty, comments_locked, date1904_converted, x, x_orig, filter_table } = self;
        let (kind, source, filters, print, print_dirty) = (*kind, source.clone(), filters.clone(), print.clone(), print_dirty.clone());
        let (validations, validation_dirty, charts, pivots) = (validations.clone(), validation_dirty.clone(), charts.clone(), pivots.clone());
        let (comments, comments_dirty, comments_locked) = (comments.clone(), comments_dirty.clone(), comments_locked.clone());
        let (date1904_converted, x, x_orig, filter_table) = (*date1904_converted, x.clone(), x_orig.clone(), filter_table.clone());
        Detached {
            model: model.to_bytes(),
            starts: (0..self.sheet_names().len()).map(|i| model.get_top_left_visible_cell(i as u32).unwrap_or((1, 1))).collect(),
            rest: Box::new(move |model| Workbook { model, kind, source, filters, print, print_dirty, validations, validation_dirty, charts, pivots, comments, comments_dirty, comments_locked, date1904_converted, x, x_orig, filter_table }),
        }
    }
}

impl Detached {
    /// What [`Workbook::save`] would have given when the copy was taken.
    pub fn save(self, kind: FileKind) -> Result<Vec<u8>, Error> {
        let mut model = UserModel::from_bytes(&self.model, LANG).map_err(Error::Corrupt)?;
        for (i, (row, col)) in self.starts.into_iter().enumerate() {
            model.set_selected_sheet(i as u32).and_then(|_| model.set_top_left_visible_cell(row, col)).map_err(Error::Corrupt)?;
        }
        (self.rest)(model).save(kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{calcmode::CalcMode, panes::Split};
    use pureoffice_opc::Package;

    /// The parts of a saved file, less the time it was saved at. The JSON
    /// parts are compared as values: the order of their keys is not fixed.
    fn parts(bytes: &[u8]) -> Vec<(String, Result<serde_json::Value, Vec<u8>>)> {
        let pkg = Package::read(bytes).unwrap();
        pkg.parts.into_iter().filter(|(n, _)| n != "docProps/core.xml").map(|(n, b)| { let v = serde_json::from_slice(&b).map_err(|_| b.to_vec()); (n, v) }).collect()
    }

    #[test]
    fn a_detached_copy_saves_what_the_workbook_held_when_it_was_taken() {
        let fixture = include_bytes!("../tests/fixtures/libreoffice-four-series-combo.xlsx");
        for start in [Workbook::new("copy"), Workbook::open(fixture, FileKind::Xlsx, "copy").unwrap()] {
            let mut wb = start;
            for r in 1..=40 { wb.model.set_user_input(0, r, 6, &r.to_string()).unwrap(); wb.model.set_user_input(0, r, 7, &format!("=SUM(F$1:F{r})*2")).unwrap(); }
            wb.model.new_sheet().unwrap();
            wb.set_comment(0, 2, 6, "作者", "批注").unwrap();
            wb.set_split(1, Some(Split { top: 1, left: 1, rows: 4, cols: 2 })).unwrap();
            wb.model.set_selected_sheet(1).unwrap();
            wb.model.set_top_left_visible_cell(50, 3).unwrap();
            wb.model.set_selected_sheet(0).unwrap();
            // Under manual calculation a formula can have no result yet; the file gets one.
            wb.set_calc_mode(CalcMode::Manual);
            wb.model.set_user_input(0, 1, 6, "100").unwrap();
            wb.model.set_user_input(0, 1, 8, "=F1+G40").unwrap();
            let want = parts(&wb.save(FileKind::Xlsx).unwrap());
            let copy = wb.detach();
            // What happens to the workbook after that is not in the copy.
            wb.model.set_user_input(0, 1, 6, "later").unwrap();
            wb.set_comment(0, 3, 6, "作者", "later").unwrap();
            wb.set_split(1, None).unwrap();
            let got = std::thread::spawn(move || copy.save(FileKind::Xlsx).unwrap()).join().unwrap();
            for (want, got) in want.iter().zip(&parts(&got)) { assert!(want == got, "{} differs", want.0); }
            assert_eq!(parts(&got).len(), want.len());
            assert_ne!(parts(&wb.save(FileKind::Xlsx).unwrap()), want);
        }
    }
}
