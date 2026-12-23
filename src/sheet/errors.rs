use super::*;

#[cfg(test)]
pub(super) fn inline(message:SharedString)->Div {
    crate::fd::error(message).w_full().flex_none().whitespace_normal()
}

fn conditional_labels(error:&str)->(&'static str,&'static str) {
    let error=error.to_ascii_lowercase();
    if error.contains("range") {
        ("应用区域无效：请输入单元格或矩形区域，如 A1:B10。","Invalid range: enter a cell or rectangular range, such as A1:B10.")
    } else if error.contains("second") {
        ("条件无效：请填写第二个值。","Invalid condition: enter the second value.")
    } else if error.contains("value")||error.contains("text constant") {
        ("条件无效：请输入数值；文本请加双引号（如 \"30)\"）；公式以 = 开头。","Invalid condition: enter a number, quote literal text (such as \"30)\"), or start a formula with =.")
    } else if error.contains("formula")||error.contains("delimiter") {
        ("公式无效：请检查括号、引号及末尾多余字符。","Invalid formula: check brackets, quotes, and trailing characters.")
    } else if error.contains("changed")||error.contains("not found")||error.contains("index") {
        ("规则已变更：请重新打开管理器后重试。","The rule has changed. Reopen the manager and try again.")
    } else {
        ("规则操作失败：请检查条件与应用区域后重试。","Could not update the rule. Check its condition and range, then try again.")
    }
}

fn name_labels(error:&str)->(&'static str,&'static str) {
    let error=error.to_ascii_lowercase();
    if error.contains("already exist") {
        ("名称已存在：同一作用域内的名称不能重复。","This name already exists in the selected scope.")
    } else if error.contains("invalid name")||error.contains("invalid defined name")&&!error.contains("formula") {
        ("名称无效：使用字母、数字、下划线或点，不能是单元格地址，且不超过 255 个字符。","Invalid name: use letters, digits, underscores or dots; no cell addresses; maximum 255 characters.")
    } else if error.contains("scope")||error.contains("worksheet") {
        ("作用域无效：请选择现有工作表或工作簿。","Invalid scope: choose an existing worksheet or the workbook.")
    } else if error.contains("empty") {
        ("引用位置不能为空：请输入有效的单元格或区域引用。","Refers to cannot be empty. Enter a valid cell or range reference.")
    } else if error.contains("not found") {
        ("名称已不存在：请重新选择名称后重试。","This name no longer exists. Select a name and try again.")
    } else {
        ("引用位置无效：请检查工作表名称、区域、括号及末尾多余字符。","Invalid reference: check the worksheet, range, brackets, and trailing characters.")
    }
}


fn data_validation_labels(error:&str)->(&'static str,&'static str) {
    let error=error.to_ascii_lowercase();
    if error.contains("range") {
        ("应用区域无效：请输入单元格或矩形区域，如 A1:B10。","Invalid range: enter a cell or rectangular range, such as A1:B10.")
    } else if error.contains("first") {
        ("验证条件无效：请填写第一个值或公式。","Invalid validation rule: enter the first value or formula.")
    } else if error.contains("second") {
        ("验证条件无效：介于／不介于需要填写第二个值。","Invalid validation rule: enter the second value for between/not between.")
    } else if error.contains("formula")||error.contains("delimiter") {
        ("验证公式无效：请检查括号、引号及末尾多余字符。","Invalid validation formula: check brackets, quotes, and trailing characters.")
    } else if error.contains("not found")||error.contains("index") {
        ("验证规则已变更：请重新选择后重试。","The validation rule has changed. Select it again and retry.")
    } else {
        ("数据验证操作失败：请检查条件、公式与应用区域后重试。","Could not update data validation. Check the rule, formulas, and range, then try again.")
    }
}

fn sheet_rename_labels(error:&str)->(&'static str,&'static str) {
    let error=error.to_ascii_lowercase();
    if error.contains("already exists") {
        ("工作表名称已存在：请使用其他名称。","This sheet name already exists. Choose another name.")
    } else if error.contains("invalid sheet index") {
        ("目标工作表已不存在：请关闭后重试。","The target sheet no longer exists. Close this dialog and try again.")
    } else {
        ("工作表名称无效：请检查名称长度及禁止字符。","Invalid sheet name: check its length and forbidden characters.")
    }
}

pub(super) fn conditional(error:&str)->SharedString {let (zh,en)=conditional_labels(error);crate::settings::tr(zh,en).into()}
pub(super) fn defined_name(error:&str)->SharedString {let (zh,en)=name_labels(error);crate::settings::tr(zh,en).into()}
pub(super) fn sheet_rename(error:&str)->SharedString {let (zh,en)=sheet_rename_labels(error);crate::settings::tr(zh,en).into()}
pub(super) fn data_validation(error:&str)->SharedString {let (zh,en)=data_validation_labels(error);crate::settings::tr(zh,en).into()}
fn tool_labels(error:&str)->(&'static str,&'static str) {
    let error=error.to_ascii_lowercase();
    if error.contains("threaded") {("此工作表包含线程批注，批注只读。","This sheet has threaded comments; notes are read-only.")}
    else if error.contains("needs text") {("批注内容不能为空。","A comment needs text.")}
    else if error.contains("locked cells") {("区域中有受保护的锁定单元格，不能更改。请先在「审阅」中撤销工作表保护。","The range has locked cells of a protected sheet. Unprotect the sheet on the Review tab first.")}
    else if error.contains("merged cell") {("合并单元格挡住了要写入的位置，工作表没有改动。请先取消合并单元格，再试一次。","Merged cells are in the way, so nothing was changed. Unmerge them and try again.")}
    else if error.contains("array formula") {("不能更改数组公式的一部分，工作表没有改动。请选择不含该数组的区域。","Part of an array formula can't be changed, so nothing was changed. Choose a range without the array.")}
    else if error.contains("sort key") {("排序依据无效：请为每个条件选择区域内的列。","Invalid sort key: choose a column inside the range for each level.")}
    else if error.contains("at least one column")||error.contains("column is outside") {("请至少选择区域内的一列。","Choose at least one column inside the range.")}
    else if error.contains("last column") {("分列结果超出最后一列。","The split fields run past the last column.")}
    else if error.contains("visible sheet") {("工作簿至少要保留一张可见工作表。","A workbook must keep at least one visible sheet.")}
    else {("操作失败，请检查所选区域后重试。","The operation failed. Check the selection and try again.")}
}
pub(super) fn comment(error:&str)->SharedString {let (zh,en)=tool_labels(error);crate::settings::tr(zh,en).into()}
pub(super) fn tool(error:&str)->SharedString {let (zh,en)=tool_labels(error);crate::settings::tr(zh,en).into()}

/// What the sheet engine refuses, in the user's words; other messages
/// already are.
pub(super) fn engine(error:&str)->SharedString {
    let e=error.to_ascii_lowercase();
    if error==pureoffice_sheet::tables::MERGED {return crate::fd::bi(error).into();}
    if ["merged cell","array formula","locked cells"].iter().any(|k|e.contains(k)) {tool(error)} else {error.to_string().into()}
}
/// A 模拟运算表 that couldn't follow an edit.
pub(super) fn data_table(error:&str)->SharedString {
    let e=error.to_ascii_lowercase();
    if error==pureoffice_sheet::whatif::CIRCLE {return crate::settings::tr("模拟运算表没有更新：几张表互相引用，得不出稳定的结果。","The data tables weren't updated: they read each other in a circle.").into()}
    if e.contains("merged cell")||e.contains("array formula") {crate::settings::tr("模拟运算表没有更新：它的输入单元格或结果在合并单元格或数组公式里。","A data table wasn't updated: an input cell or result is in a merged cell or an array formula.").into()} else {engine(error)}
}

#[cfg(test)]
mod tests {
    use super::{conditional_labels,name_labels,sheet_rename_labels,inline};
    use gpui::{Styled,relative,WhiteSpace};

    #[test]
    fn inline_error_uses_a_full_width_wrapping_row() {
        let mut row=inline("条件无效：请检查输入。".into());
        assert_eq!(row.style().size.width,Some(relative(1.).into()));
        assert_eq!(row.style().size.height,None);
        let text=row.text_style().as_ref().unwrap();
        assert_eq!(text.white_space,Some(WhiteSpace::Normal));
        assert!(text.text_overflow.is_none());
    }

    #[test]
    fn conditional_errors_are_short_localized_instructions() {
        let (zh,en)=conditional_labels("Invalid value syntax: raw parser detail");
        assert_eq!(zh,"条件无效：请输入数值；文本请加双引号（如 \"30)\"）；公式以 = 开头。");
        assert!(en.contains("start a formula with ="));assert!(!zh.contains("raw parser"));
        assert_eq!(conditional_labels("Invalid text constant").0,zh);
        assert_eq!(conditional_labels("A second conditional-format value is required").0,"条件无效：请填写第二个值。");
        for error in ["Unbalanced formula delimiters","Invalid formula or trailing input","Formula cannot be empty"] {assert_eq!(conditional_labels(error).0,"公式无效：请检查括号、引号及末尾多余字符。");}
        assert_eq!(conditional_labels("Invalid conditional formatting range: bad").0,"应用区域无效：请输入单元格或矩形区域，如 A1:B10。");
        for error in ["rule changed","rule not found","index out of bounds",""] {let (zh,en)=conditional_labels(error);assert!(!zh.is_empty());assert!(!en.is_empty());assert!(!zh.contains("Invalid"));}
    }

    #[test]
    fn refused_moves_say_what_is_in_the_way() {
        assert!(super::tool_labels(pureoffice_sheet::tools::MERGED).0.starts_with("合并单元格挡住了"));
        assert!(super::tool_labels(pureoffice_sheet::tools::ARRAY).0.starts_with("不能更改数组公式的一部分"));
        // The engine's own words too; ours stay.
        assert_eq!(super::engine("Cannot edit a cell that is part of a merged cell"),super::tool(pureoffice_sheet::tools::MERGED));
        assert_eq!(super::engine("Cannot clear the range because it contains array formulas"),super::tool(pureoffice_sheet::tools::ARRAY));
        assert_eq!(super::engine(pureoffice_sheet::tables::MERGED),super::SharedString::from(crate::fd::bi(pureoffice_sheet::tables::MERGED)));
        assert_eq!(super::engine("表不能与其他表重叠 / Tables can't overlap").as_ref(),"表不能与其他表重叠 / Tables can't overlap");
    }

    #[test]
    fn name_errors_explain_validation_without_parser_output() {
        for error in ["Invalid name: raw detail","Name: Invalid defined name"] {assert!(name_labels(error).0.starts_with("名称无效："));}
        assert_eq!(name_labels("Name: Defined name already exists").0,"名称已存在：同一作用域内的名称不能重复。");
        assert!(name_labels("Scope: Invalid sheet index").0.starts_with("作用域无效："));
        assert!(name_labels("Refers to cannot be empty").0.starts_with("引用位置不能为空："));
        for error in ["Formula: Invalid defined name formula","Unbalanced formula delimiters",""] {assert_eq!(name_labels(error).0,"引用位置无效：请检查工作表名称、区域、括号及末尾多余字符。");}
        assert!(name_labels("Defined name not found").0.starts_with("名称已不存在："));
    }

    #[test]
    fn sheet_rename_errors_are_short_and_localized() {
        assert_eq!(sheet_rename_labels("Sheet already exists: 'Data'.").0,"工作表名称已存在：请使用其他名称。");
        assert_eq!(sheet_rename_labels("Invalid name for a sheet: ''.").0,"工作表名称无效：请检查名称长度及禁止字符。");
        assert_eq!(sheet_rename_labels("Invalid sheet index").0,"目标工作表已不存在：请关闭后重试。");
    }
}
