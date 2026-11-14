use crate::{Workbook, Error, calc, column_name};
use pureoffice_opc::chart::{Chart,ChartKind,Series};

impl Workbook {
    pub fn chart_from_range(&self, sheet: u32, range: (i32,i32,i32,i32), kind: ChartKind) -> Result<Chart,Error> {
        let (r1,c1,r2,c2)=range;
        if r1<1 || c1<1 || r2<=r1 || c2<=c1 || r2>1_048_576 || c2>16384 || i64::from(r2-r1+1)*i64::from(c2-c1+1)>10000 { return Err(Error::Corrupt("Select headers, categories and numeric series (maximum 10000 cells)".into())); }
        if kind==ChartKind::Pie && c2-c1!=1 { return Err(Error::Corrupt("A pie chart needs exactly one numeric series".into())); }
        let source=self.sheet_name(sheet).ok_or_else(|| Error::Corrupt("Sheet not found".into()))?;
        let source=format!("'{}'",source.replace('\'',"''"));
        let cats=(r1+1..=r2).map(|r| self.model.get_formatted_cell_value(sheet,r,c1).unwrap_or_default()).collect();
        let mut series=vec![];
        for col in c1+1..=c2 {
            let mut values=vec![];
            for r in r1+1..=r2 {
                let v=match self.model.get_model().get_cell_value_by_index(sheet,r,col).map_err(Error::Corrupt)? { calc::cell::CellValue::Number(n) if n.is_finite() => Some(n), _ => None };
                if kind==ChartKind::Pie && v.is_some_and(|v| v<0.) { return Err(Error::Corrupt("Pie values cannot be negative".into())); } values.push(v);
            }
            series.push(Series { name:self.model.get_formatted_cell_value(sheet,r1,col).unwrap_or_default(),values,category_formula:Some(format!("{source}!${}${}:${}${}",column_name(c1),r1+1,column_name(c1),r2)),value_formula:Some(format!("{source}!${}${}:${}${}",column_name(col),r1+1,column_name(col),r2)) });
        }
        if !series.iter().flat_map(|s| &s.values).any(Option::is_some) { return Err(Error::Corrupt("The selected data contains no numeric values".into())); }
        Ok(Chart { title:self.model.get_formatted_cell_value(sheet,r1,c1).unwrap_or_default(),kind,categories:cats,series,colors:vec![] })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chart_source_uses_calculated_numbers_not_formatted_text() {
        let mut w=Workbook::new("Chart"); w.fill(0,&[vec!["Month".into(),"Sales".into()],vec!["Jan".into(),"10".into()],vec!["Feb".into(),"=B2*2".into()],vec!["Mar".into(),"missing".into()]]).unwrap();
        w.model.set_user_input(0,3,2,"=B2*2").unwrap();
        let c=w.chart_from_range(0,(1,1,4,2),ChartKind::Column).unwrap(); assert_eq!(c.series[0].values,vec![Some(10.),Some(20.),None]); assert_eq!(c.categories,vec!["Jan","Feb","Mar"]);
        w.model.set_user_input(0,2,2,"-10").unwrap(); assert!(w.chart_from_range(0,(1,1,4,2),ChartKind::Pie).is_err());
        w.add_chart(0,c,Some((1,1,4,2))).unwrap();
        for kind in [pureoffice_opc::FileKind::Csv,pureoffice_opc::FileKind::Tsv,pureoffice_opc::FileKind::Xls] { assert!(w.save(kind).is_err()); }
        assert!(w.save(pureoffice_opc::FileKind::Xlsx).is_ok());
    }
}
