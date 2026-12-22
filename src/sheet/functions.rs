//! 插入函数: IronCalc's function catalogue (`calc::function_names`) in the
//! 函数库 categories, searchable by name or description; choosing one puts
//! `=NAME(` in the cell editor.

use super::*;

pub const CATEGORIES: [(&str, &str); 11] = [("常用函数", "Most used"), ("财务", "Financial"), ("逻辑", "Logical"), ("文本", "Text"), ("日期与时间", "Date & time"), ("查找与引用", "Lookup & reference"), ("数学与三角", "Math & trig"), ("统计", "Statistical"), ("工程", "Engineering"), ("信息", "Information"), ("数据库", "Database")];

/// Names per category 1.. (index 0, 常用, is [`COMMON`]).
const GROUPS: [&str; 10] = [
    "PMT PV RATE NPER FV PPMT IPMT NPV MIRR IRR XIRR XNPV ISPMT RRI SLN SYD NOMINAL EFFECT PDURATION TBILLYIELD TBILLPRICE TBILLEQ DOLLARDE DOLLARFR DDB DB CUMPRINC CUMIPMT ACCRINT ACCRINTM DISC FVSCHEDULE INTRATE PRICEDISC PRICEMAT RECEIVED YIELDDISC YIELDMAT DURATION MDURATION PRICE YIELD ODDFPRICE ODDFYIELD ODDLPRICE ODDLYIELD COUPDAYBS COUPDAYS COUPDAYSNC COUPNCD COUPNUM COUPPCD AMORDEGRC AMORLINC VDB",
    "AND FALSE IF IFERROR IFNA IFS LAMBDA LET NOT OR SWITCH TRUE XOR BYCOL BYROW MAP REDUCE SCAN MAKEARRAY",
    "CONCATENATE EXACT VALUE T VALUETOTEXT CONCAT FIND LEFT LEN LOWER MID RIGHT SEARCH TEXT TRIM UNICODE UNICHAR CHAR CLEAN CODE ASC ARRAYTOTEXT DOLLAR ENCODEURL FINDB FIXED LEFTB LENB MIDB NUMBERVALUE PROPER REPLACE REPLACEB RIGHTB SEARCHB UPPER REPT TEXTAFTER TEXTBEFORE TEXTSPLIT TEXTJOIN SUBSTITUTE REGEXEXTRACT REGEXREPLACE REGEXTEST",
    "YEAR DAY MONTH EOMONTH DATE DATEDIF DATEVALUE EDATE NETWORKDAYS NETWORKDAYS.INTL TIME TIMEVALUE HOUR MINUTE SECOND TODAY NOW DAYS DAYS360 WEEKDAY WEEKNUM WORKDAY WORKDAY.INTL YEARFRAC ISOWEEKNUM",
    "ADDRESS AREAS CHOOSE CHOOSECOLS CHOOSEROWS COLUMN COLUMNS EXPAND INDEX INDIRECT HLOOKUP HSTACK HYPERLINK FILTER LOOKUP MATCH OFFSET ROW ROWS SORT SORTBY UNIQUE VLOOKUP VSTACK WRAPCOLS WRAPROWS XLOOKUP XMATCH TRIMRANGE TAKE DROP TOCOL TOROW TRANSPOSE FORMULATEXT",
    "SIN COS TAN ASIN ACOS ATAN SINH COSH TANH ASINH ACOSH ATANH ABS PI LN LOG LOG10 SQRT SQRTPI ATAN2 ACOT ACOTH COT COTH CSC CSCH SEC SECH POWER EXP FACT FACTDOUBLE SIGN INT EVEN ODD CEILING CEILING.MATH CEILING.PRECISE FLOOR FLOOR.MATH FLOOR.PRECISE ISO.CEILING MOD QUOTIENT MROUND TRUNC GCD LCM BASE DECIMAL PRODUCT RAND RANDBETWEEN RADIANS DEGREES ROUND ROUNDDOWN ROUNDUP SUM SUMIF SUMIFS SUMX2MY2 SUMX2PY2 SUMXMY2 MMULT SEQUENCE RANDARRAY ECMA.CEILING SUBTOTAL ROMAN ARABIC COMBIN COMBINA SUMSQ MDETERM MINVERSE MUNIT MULTINOMIAL SERIESSUM SUMPRODUCT PERCENTOF",
    "AVERAGE AVEDEV AVERAGEA AVERAGEIF AVERAGEIFS COUNT COUNTA COUNTBLANK COUNTIF COUNTIFS MAXIFS MINIFS GEOMEAN MAX MIN BETA.DIST BETA.INV BINOM.DIST BINOM.DIST.RANGE BINOM.INV CHISQ.DIST CHISQ.DIST.RT CHISQ.INV CHISQ.INV.RT CHISQ.TEST CONFIDENCE.NORM CONFIDENCE.T COVARIANCE.P COVARIANCE.S DEVSQ EXPON.DIST F.DIST F.DIST.RT F.INV F.INV.RT F.TEST FISHER FISHERINV GAMMA GAMMA.DIST GAMMA.INV GAMMALN GAMMALN.PRECISE HYPGEOM.DIST LOGNORM.DIST LOGNORM.INV NEGBINOM.DIST NORM.DIST NORM.INV NORM.S.DIST NORM.S.INV PEARSON PHI POISSON.DIST STANDARDIZE STDEV STDEV.P STDEV.S STDEVA STDEVPA T.DIST T.DIST.2T T.DIST.RT T.INV T.INV.2T T.TEST VAR.P VAR.S VARPA VARA WEIBULL.DIST Z.TEST BETADIST HYPGEOMDIST LOGNORMDIST NEGBINOMDIST NORMSDIST TDIST BETAINV BINOMDIST CHIDIST CHIINV CHITEST CONFIDENCE COVAR CRITBINOM EXPONDIST FDIST FINV FTEST GAMMADIST GAMMAINV LOGINV MODE NORMDIST NORMINV NORMSINV PERCENTILE PERCENTRANK POISSON QUARTILE RANK STDEVP TINV TTEST VAR VARP WEIBULL ZTEST CORREL RSQ INTERCEPT SLOPE STEYX FORECAST FORECAST.LINEAR FORECAST.ETS FORECAST.ETS.CONFINT FORECAST.ETS.SEASONALITY FORECAST.ETS.STAT FREQUENCY GROWTH LINEST LOGEST MODE.MULT MODE.SNGL PERCENTILE.EXC PERCENTILE.INC PERCENTRANK.EXC PERCENTRANK.INC PERMUT PERMUTATIONA PROB QUARTILE.EXC QUARTILE.INC TREND TRIMMEAN LARGE MEDIAN SMALL RANK.AVG RANK.EQ SKEW SKEW.P HARMEAN GAUSS KURT MAXA MINA",
    "BESSELI BESSELJ BESSELK BESSELY ERF ERF.PRECISE ERFC ERFC.PRECISE BIN2DEC BIN2HEX BIN2OCT DEC2BIN DEC2HEX DEC2OCT HEX2BIN HEX2DEC HEX2OCT OCT2BIN OCT2DEC OCT2HEX BITAND BITLSHIFT BITOR BITRSHIFT BITXOR COMPLEX IMABS IMAGINARY IMARGUMENT IMCONJUGATE IMCOS IMCOSH IMCOT IMCSC IMCSCH IMDIV IMEXP IMLN IMLOG10 IMLOG2 IMPOWER IMPRODUCT IMREAL IMSEC IMSECH IMSIN IMSINH IMSQRT IMSUB IMSUM IMTAN CONVERT DELTA GESTEP",
    "ISNUMBER ISNONTEXT ISTEXT ISLOGICAL ISBLANK ISERR ISERROR ISNA NA ISREF ISODD ISEVEN ERROR.TYPE ISFORMULA ISOMITTED TYPE SHEET N CELL INFO SHEETS",
    "DAVERAGE DCOUNT DGET DMAX DMIN DSUM DCOUNTA DPRODUCT DSTDEV DVAR DVARP DSTDEVP",
];

const COMMON: &str = "SUM AVERAGE IF COUNT MAX MIN SUMIF SUMIFS COUNTIF COUNTIFS VLOOKUP XLOOKUP INDEX MATCH IFERROR ROUND TEXT TODAY DATE CONCAT TEXTJOIN LEFT RIGHT MID LEN AND OR RANK.EQ SUMPRODUCT";

/// (name, arguments, 说明, description) for the common functions.
const HELP: &[(&str, &str, &str, &str)] = &[
    ("SUM", "number1, [number2], …", "计算单元格区域中所有数值的和。", "Adds all the numbers in a range of cells."),
    ("AVERAGE", "number1, [number2], …", "返回参数的平均值（算术平均值）。", "Returns the average (arithmetic mean) of its arguments."),
    ("COUNT", "value1, [value2], …", "计算区域中包含数字的单元格个数。", "Counts the cells that contain numbers."),
    ("COUNTA", "value1, [value2], …", "计算区域中非空单元格的个数。", "Counts the cells that are not empty."),
    ("COUNTBLANK", "range", "计算区域中空单元格的个数。", "Counts the empty cells in a range."),
    ("MAX", "number1, [number2], …", "返回一组数值中的最大值。", "Returns the largest value in a set of values."),
    ("MIN", "number1, [number2], …", "返回一组数值中的最小值。", "Returns the smallest value in a set of values."),
    ("IF", "logical_test, [value_if_true], [value_if_false]", "判断条件是否成立，成立返回一个值，否则返回另一个值。", "Returns one value if a condition is true and another if it is false."),
    ("IFS", "logical_test1, value_if_true1, …", "检查多个条件，返回第一个成立条件对应的值。", "Checks conditions and returns the value for the first true one."),
    ("IFERROR", "value, value_if_error", "表达式出错时返回指定值，否则返回表达式本身的值。", "Returns a value you specify if a formula evaluates to an error."),
    ("IFNA", "value, value_if_na", "表达式为 #N/A 时返回指定值。", "Returns a value you specify if the expression is #N/A."),
    ("AND", "logical1, [logical2], …", "所有参数均为 TRUE 时返回 TRUE。", "Returns TRUE if all arguments are TRUE."),
    ("OR", "logical1, [logical2], …", "任一参数为 TRUE 时返回 TRUE。", "Returns TRUE if any argument is TRUE."),
    ("NOT", "logical", "对参数的逻辑值求反。", "Reverses the logic of its argument."),
    ("SWITCH", "expression, value1, result1, …, [default]", "根据表达式的值返回对应结果。", "Evaluates an expression against a list of values and returns the matching result."),
    ("SUMIF", "range, criteria, [sum_range]", "对满足条件的单元格求和。", "Adds the cells that meet a criterion."),
    ("SUMIFS", "sum_range, criteria_range1, criteria1, …", "对满足多个条件的单元格求和。", "Adds the cells that meet several criteria."),
    ("COUNTIF", "range, criteria", "计算满足条件的单元格个数。", "Counts the cells that meet a criterion."),
    ("COUNTIFS", "criteria_range1, criteria1, …", "计算满足多个条件的单元格个数。", "Counts the cells that meet several criteria."),
    ("AVERAGEIF", "range, criteria, [average_range]", "返回满足条件的单元格的平均值。", "Averages the cells that meet a criterion."),
    ("AVERAGEIFS", "average_range, criteria_range1, criteria1, …", "返回满足多个条件的单元格的平均值。", "Averages the cells that meet several criteria."),
    ("MAXIFS", "max_range, criteria_range1, criteria1, …", "返回满足条件的单元格中的最大值。", "Returns the maximum among cells that meet criteria."),
    ("MINIFS", "min_range, criteria_range1, criteria1, …", "返回满足条件的单元格中的最小值。", "Returns the minimum among cells that meet criteria."),
    ("SUMPRODUCT", "array1, [array2], …", "返回对应数组元素乘积之和。", "Returns the sum of the products of corresponding array elements."),
    ("ROUND", "number, num_digits", "按指定位数四舍五入。", "Rounds a number to a specified number of digits."),
    ("ROUNDUP", "number, num_digits", "向远离零的方向舍入。", "Rounds a number up, away from zero."),
    ("ROUNDDOWN", "number, num_digits", "向零的方向舍入。", "Rounds a number down, toward zero."),
    ("INT", "number", "向下取整为最接近的整数。", "Rounds a number down to the nearest integer."),
    ("MOD", "number, divisor", "返回两数相除的余数。", "Returns the remainder after division."),
    ("ABS", "number", "返回数字的绝对值。", "Returns the absolute value of a number."),
    ("POWER", "number, power", "返回数字的乘幂。", "Returns a number raised to a power."),
    ("SQRT", "number", "返回正平方根。", "Returns a positive square root."),
    ("PRODUCT", "number1, [number2], …", "返回所有参数的乘积。", "Multiplies its arguments."),
    ("RAND", "", "返回 0 到 1 之间的随机数。", "Returns a random number between 0 and 1."),
    ("RANDBETWEEN", "bottom, top", "返回指定范围内的随机整数。", "Returns a random integer between the numbers you specify."),
    ("SUBTOTAL", "function_num, ref1, …", "返回列表或数据库中的分类汇总。", "Returns a subtotal in a list or database."),
    ("VLOOKUP", "lookup_value, table_array, col_index_num, [range_lookup]", "在表格首列查找值，并返回同一行中指定列的值。", "Looks in the first column of a table and returns a value from the same row."),
    ("HLOOKUP", "lookup_value, table_array, row_index_num, [range_lookup]", "在表格首行查找值，并返回同一列中指定行的值。", "Looks in the top row of a table and returns a value from the same column."),
    ("XLOOKUP", "lookup_value, lookup_array, return_array, [if_not_found], [match_mode], [search_mode]", "在区域中查找匹配项，并返回另一区域中对应的值。", "Searches a range and returns the matching item from another range."),
    ("INDEX", "array, row_num, [column_num]", "返回区域中指定行列交叉处的值。", "Returns the value at a row and column of a range."),
    ("MATCH", "lookup_value, lookup_array, [match_type]", "返回查找值在区域中的相对位置。", "Returns the relative position of an item in a range."),
    ("XMATCH", "lookup_value, lookup_array, [match_mode], [search_mode]", "返回项目在数组中的相对位置。", "Returns the relative position of an item in an array."),
    ("LOOKUP", "lookup_value, lookup_vector, [result_vector]", "在单行或单列中查找值。", "Looks up a value in a one-row or one-column range."),
    ("CHOOSE", "index_num, value1, [value2], …", "根据索引号从值列表中选择一个值。", "Chooses a value from a list by index."),
    ("OFFSET", "reference, rows, cols, [height], [width]", "返回相对于给定引用偏移的引用。", "Returns a reference offset from a given reference."),
    ("INDIRECT", "ref_text, [a1]", "返回由文本字符串指定的引用。", "Returns a reference specified by a text value."),
    ("ROW", "[reference]", "返回引用的行号。", "Returns the row number of a reference."),
    ("COLUMN", "[reference]", "返回引用的列号。", "Returns the column number of a reference."),
    ("FILTER", "array, include, [if_empty]", "按条件筛选区域。", "Filters a range by conditions."),
    ("SORT", "array, [sort_index], [sort_order], [by_col]", "对区域的内容排序。", "Sorts the contents of a range."),
    ("UNIQUE", "array, [by_col], [exactly_once]", "返回区域中的唯一值。", "Returns the unique values in a range."),
    ("TRANSPOSE", "array", "转置区域的行和列。", "Swaps the rows and columns of a range."),
    ("HYPERLINK", "link_location, [friendly_name]", "创建打开网页或文件的链接。", "Creates a link to a web page or file."),
    ("TEXT", "value, format_text", "按指定数字格式将数值转换为文本。", "Formats a number as text with a format code."),
    ("CONCAT", "text1, [text2], …", "连接多个文本字符串。", "Joins several text strings."),
    ("CONCATENATE", "text1, [text2], …", "连接多个文本字符串。", "Joins several text strings."),
    ("TEXTJOIN", "delimiter, ignore_empty, text1, …", "用分隔符连接多个文本。", "Joins text with a delimiter."),
    ("LEFT", "text, [num_chars]", "返回文本开头的指定个数字符。", "Returns the leftmost characters of a text."),
    ("RIGHT", "text, [num_chars]", "返回文本末尾的指定个数字符。", "Returns the rightmost characters of a text."),
    ("MID", "text, start_num, num_chars", "从文本指定位置起返回指定个数字符。", "Returns characters from the middle of a text."),
    ("LEN", "text", "返回文本的字符个数。", "Returns the number of characters in a text."),
    ("FIND", "find_text, within_text, [start_num]", "查找文本位置（区分大小写）。", "Finds one text inside another (case-sensitive)."),
    ("SEARCH", "find_text, within_text, [start_num]", "查找文本位置（不区分大小写）。", "Finds one text inside another (not case-sensitive)."),
    ("SUBSTITUTE", "text, old_text, new_text, [instance_num]", "用新文本替换旧文本。", "Substitutes new text for old text."),
    ("REPLACE", "old_text, start_num, num_chars, new_text", "替换文本中的部分字符。", "Replaces characters within text."),
    ("TRIM", "text", "删除文本中多余的空格。", "Removes extra spaces from text."),
    ("UPPER", "text", "将文本转换为大写。", "Converts text to uppercase."),
    ("LOWER", "text", "将文本转换为小写。", "Converts text to lowercase."),
    ("PROPER", "text", "将每个单词的首字母大写。", "Capitalizes the first letter of each word."),
    ("VALUE", "text", "将文本转换为数字。", "Converts text to a number."),
    ("REPT", "text, number_times", "按指定次数重复文本。", "Repeats text a given number of times."),
    ("TEXTSPLIT", "text, col_delimiter, [row_delimiter], …", "按分隔符拆分文本。", "Splits text by delimiters."),
    ("TODAY", "", "返回当前日期。", "Returns today's date."),
    ("NOW", "", "返回当前日期和时间。", "Returns the current date and time."),
    ("DATE", "year, month, day", "返回指定日期的序列号。", "Returns the serial number of a date."),
    ("YEAR", "serial_number", "返回日期的年份。", "Returns the year of a date."),
    ("MONTH", "serial_number", "返回日期的月份。", "Returns the month of a date."),
    ("DAY", "serial_number", "返回日期是当月的第几天。", "Returns the day of the month."),
    ("WEEKDAY", "serial_number, [return_type]", "返回日期是星期几。", "Returns the day of the week."),
    ("DATEDIF", "start_date, end_date, unit", "计算两个日期之间的天数、月数或年数。", "Calculates the days, months or years between two dates."),
    ("EDATE", "start_date, months", "返回指定月数之前或之后的日期。", "Returns the date a number of months before or after."),
    ("EOMONTH", "start_date, months", "返回指定月数之前或之后的月末日期。", "Returns the last day of the month before or after."),
    ("NETWORKDAYS", "start_date, end_date, [holidays]", "返回两个日期之间的工作日数。", "Returns the number of working days between two dates."),
    ("WORKDAY", "start_date, days, [holidays]", "返回指定工作日数之后的日期。", "Returns the date a number of working days away."),
    ("HOUR", "serial_number", "返回时间的小时数。", "Returns the hour of a time."),
    ("MINUTE", "serial_number", "返回时间的分钟数。", "Returns the minute of a time."),
    ("RANK.EQ", "number, ref, [order]", "返回数字在列表中的排位。", "Returns the rank of a number in a list."),
    ("MEDIAN", "number1, [number2], …", "返回一组数的中值。", "Returns the median of the numbers."),
    ("LARGE", "array, k", "返回数据集中第 k 个最大值。", "Returns the k-th largest value."),
    ("SMALL", "array, k", "返回数据集中第 k 个最小值。", "Returns the k-th smallest value."),
    ("STDEV.S", "number1, [number2], …", "基于样本估算标准偏差。", "Estimates standard deviation from a sample."),
    ("PMT", "rate, nper, pv, [fv], [type]", "计算固定利率下贷款的每期付款额。", "Calculates the payment for a loan at a constant rate."),
    ("FV", "rate, nper, pmt, [pv], [type]", "返回投资的未来值。", "Returns the future value of an investment."),
    ("PV", "rate, nper, pmt, [fv], [type]", "返回投资的现值。", "Returns the present value of an investment."),
    ("NPV", "rate, value1, [value2], …", "返回一系列现金流的净现值。", "Returns the net present value of cash flows."),
    ("IRR", "values, [guess]", "返回一系列现金流的内部收益率。", "Returns the internal rate of return of cash flows."),
    ("ISNUMBER", "value", "值为数字时返回 TRUE。", "Returns TRUE if the value is a number."),
    ("ISTEXT", "value", "值为文本时返回 TRUE。", "Returns TRUE if the value is text."),
    ("ISBLANK", "value", "值为空时返回 TRUE。", "Returns TRUE if the value is blank."),
    ("ISERROR", "value", "值为任意错误值时返回 TRUE。", "Returns TRUE if the value is any error."),
];

/// Every function IronCalc evaluates, in its catalogue order.
pub fn all_names() -> Vec<String> {
    calc::function_names(pureoffice_sheet::LANG).unwrap_or_default()
}

pub fn help(name: &str) -> Option<(&'static str, &'static str, &'static str)> {
    HELP.iter().find(|h| h.0 == name).map(|h| (h.1, h.2, h.3))
}

/// The names category `cat` lists, among `names`.
pub fn in_category(names: &[String], cat: usize, query: &str) -> Vec<String> {
    let q = query.trim().to_lowercase();
    let pool: Vec<String> = if !q.is_empty() {
        // Searching covers every category.
        names.to_vec()
    } else if cat == 0 {
        COMMON.split(' ').filter(|n| names.iter().any(|x| x == n)).map(str::to_string).collect()
    } else {
        let group: Vec<&str> = GROUPS[cat - 1].split(' ').collect();
        names.iter().filter(|n| group.contains(&n.as_str())).cloned().collect()
    };
    if q.is_empty() { return pool }
    let mut hits: Vec<(u8, String)> = pool.into_iter().filter_map(|n| {
        let lower = n.to_lowercase();
        let rank = if lower.starts_with(&q) { 0 } else if lower.contains(&q) { 1 } else if help(&n).is_some_and(|h| h.1.contains(query.trim()) || h.2.to_lowercase().contains(&q)) { 2 } else { return None };
        Some((rank, n))
    }).collect();
    hits.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.len().cmp(&b.1.len())).then(a.1.cmp(&b.1)));
    hits.into_iter().map(|h| h.1).collect()
}

pub struct FunctionDialog {
    pub search: Entity<TextField>,
    pub category: usize,
    pub selected: Option<String>,
    pub names: Vec<String>,
    /// The cell editor's text when the picker opened mid-formula.
    pub editing: Option<String>,
}

impl SheetView {
    /// 插入函数 (⇧F3).
    pub fn open_insert_function(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.refuse(super::protect_ui::Guard::Cell, cx) { return; }
        if self.dlg.is_some() { return }
        let text = self.field.read(cx).text.clone();
        let editing = (self.mode != Mode::Ready && text.starts_with('=')).then_some(text);
        if editing.is_none() && !self.settle(cx) { return }
        let search = cx.new(|cx| TextField::new(crate::settings::tr("搜索函数，如 SUM、查找", "Search, e.g. SUM or lookup"), cx));
        self._subs.push(cx.subscribe_in(&search, window, |v, _, ev: &TextFieldEvent, w, cx| match ev {
            TextFieldEvent::Submit => v.apply_insert_function(w, cx),
            TextFieldEvent::Cancel => v.close_dlg(w, cx),
            TextFieldEvent::Changed => {
                if let Some(Dlg::Function(d)) = &mut v.dlg {
                    let q = d.search.read(cx).text.clone();
                    d.selected = in_category(&d.names, d.category, &q).into_iter().next();
                }
                cx.notify();
            }
            _ => {}
        }));
        let names = all_names();
        let selected = in_category(&names, 0, "").into_iter().next();
        self.dlg = Some(Dlg::Function(FunctionDialog { search: search.clone(), category: 0, selected, names, editing }));
        window.focus(&search.focus_handle(cx));
        cx.notify();
    }

    pub(super) fn apply_insert_function(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dlg::Function(d)) = &self.dlg else { return };
        let Some(name) = d.selected.clone() else { return };
        let text = match &d.editing { Some(t) => format!("{t}{name}("), None => format!("={name}(") };
        self.dlg = None;
        self.field.update(cx, |f, cx| f.set_text(&text, cx));
        self.mode = Mode::Edit;
        window.focus(&self.field.focus_handle(cx));
        cx.notify();
    }

    pub(super) fn function_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(Dlg::Function(d)) = &self.dlg else { return div().into_any_element() };
        let tr = crate::settings::tr;
        let accent = fluent::accent(Family::Sheet);
        let query = d.search.read(cx).text.clone();
        let list = in_category(&d.names, d.category, &query);
        let cats = CATEGORIES.iter().enumerate().map(|(i, (zh, en))| {
            crate::fd::chip(("fn-cat", i), tr(zh, en), query.trim().is_empty() && i == d.category, Family::Sheet).on_click(cx.listener(move |v, _, _, cx| {
                if let Some(Dlg::Function(d)) = &mut v.dlg {
                    d.category = i;
                    d.search.update(cx, |f, cx| f.set_text("", cx));
                    d.selected = in_category(&d.names, i, "").into_iter().next();
                }
                cx.notify();
            })).into_any_element()
        }).collect::<Vec<_>>();
        let total = list.len();
        let rows = list.into_iter().take(300).enumerate().map(|(i, n)| {
            let on = d.selected.as_deref() == Some(n.as_str());
            let pick = n.clone();
            div().id(("fn-row", i)).h(px(26.)).px(px(8.)).flex().items_center().rounded(px(3.)).text_size(px(12.)).cursor_pointer()
                .when(on, |d| d.bg(fluent::accent_soft(Family::Sheet)).text_color(accent))
                .when(!on, |d| d.hover(|d| d.bg(fluent::hover())))
                .on_click(cx.listener(move |v, ev: &ClickEvent, w, cx| {
                    if let Some(Dlg::Function(d)) = &mut v.dlg { d.selected = Some(pick.clone()); }
                    if ev.click_count() >= 2 { v.apply_insert_function(w, cx) } else { cx.notify() }
                }))
                .child(n)
                .into_any_element()
        }).collect::<Vec<_>>();
        let about = d.selected.as_deref().map(|n| {
            let (args, zh, en) = help(n).unwrap_or(("…", "", ""));
            div().flex().flex_col().gap(px(4.))
                .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(format!("{n}({args})")))
                .when(!zh.is_empty(), |d| d.child(div().text_size(px(12.)).text_color(fluent::text_secondary()).child(tr(zh, en))))
        });
        div().w_full().min_w_0().flex().flex_col().gap(px(10.))
            .child(crate::fd::input(&d.search))
            .child(div().flex().flex_wrap().gap(px(4.)).children(cats))
            .child(div().id("fn-list").h(px(220.)).overflow_y_scroll().border_1().border_color(fluent::divider()).rounded(px(4.)).p(px(2.))
                .children(rows)
                .when(total == 0, |d| d.child(div().p(px(8.)).text_size(px(12.)).text_color(fluent::text_secondary()).child(tr("没有匹配的函数", "No matching functions")))))
            .children(about)
            .child(crate::fd::hint(tr("确定后在单元格中输入参数，按 Enter 完成。", "After OK, type the arguments in the cell and press Enter.")))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{all_names,in_category,COMMON,GROUPS,HELP};

    #[test]
    fn every_function_has_one_category_and_help_names_exist() {
        let names = all_names();
        assert!(names.len() > 400);
        for n in &names {
            let n_cats = GROUPS.iter().filter(|g| g.split(' ').any(|x| x == n)).count();
            assert_eq!(n_cats, 1, "{n}");
        }
        for g in GROUPS.iter().chain([&COMMON]) {
            for x in g.split(' ') { assert!(names.iter().any(|n| n == x), "{x}"); }
        }
        for h in HELP { assert!(names.iter().any(|n| n == h.0), "{}", h.0); }
    }

    #[test]
    fn search_ranks_prefix_matches_first_and_reads_descriptions() {
        let names = all_names();
        let hits = in_category(&names, 3, "sum");
        assert_eq!(hits[0], "SUM");
        assert!(hits.iter().any(|n| n == "SUMIFS"));
        assert!(in_category(&names, 0, "查找").iter().any(|n| n == "VLOOKUP"));
        assert_eq!(in_category(&names, 0, "")[0], "SUM");
        assert!(in_category(&names, 4, "").contains(&"TODAY".to_string()));
    }
}
