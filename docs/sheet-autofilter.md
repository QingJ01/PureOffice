# 表格：自动筛选、填充柄、条件格式、选择性粘贴

2026-11-09 加上的四块功能，引擎都在 `crates/sheet`，界面在 `src/sheet`。

## 自动筛选

`crates/sheet/src/autofilter.rs` 自己读写 `<autoFilter>` 部件（IronCalc 不理解它，
`preserve::set_child` 负责在合并后的 sheet XML 里按规范顺序插入 / 移除）。

- `Workbook::toggle_filter`：以活动单元格为中心向四周扩展出连续数据区
  （`region`），首行是表头。已有筛选覆盖时再次调用 = 移除并恢复隐藏行。
- 表头单元格右侧的小箭头打开下拉：升序 / 降序（`sort_filter_col`，只重排
  可见行，和 Excel 一致）、值清单勾选（`filter_values`）、自定义筛选
  （`filter_custom`，六种比较符，单条件）、清除。
- `FilterCol::Raw` 原样保留我们不理解的 `filterColumn` 片段（top10、动态、
  颜色、日期分组、多条件），不写、不评估、也不隐藏行；`passes` 只处理
  Values / Custom。
- 保存时 `autofilter::apply` 先删掉合并 XML 里原有的 `<autoFilter>` 再插入
  当前状态；`Workbook::filters` 按表名存，重排工作表不串。

## 填充柄

选区右下角 6px 方点；按下进入 `filling` 拖动（画目标框），松手调
`Workbook::fill_to`：沿拖动长轴调 IronCalc 的 `auto_fill_rows` /
`auto_fill_columns`（支持向上、向左，序列识别数字 / 日期 / 数字后缀，
否则按公式平移复制），然后把选区扩到返回的范围。拖不出选区就不动。

## 条件格式

走 IronCalc 0.9.1 的 `UserModel`：`add_conditional_formatting` /
`get_conditional_formatting_list` / `delete_conditional_formatting`，渲染用
`get_extended_cell_style`（base 样式上叠 dxf / 色阶插值，`data_bar` 单独画）。

- 样式组「条件格式」菜单：突出显示单元格规则（cellIs：大于 / 小于 / 等于 /
  介于 / ≥ / ≤ × 4 种预设色，对话框在 `SheetView::dlg`）、双色 / 三色色阶、
  数据条、清除所选规则（`cf_clear` 删掉与选区相交的所有 sqref）。
- 数据条 `CfDataBar`：`value` 是归一化填充比例，`axis_position` 是零轴
  （全正数据时为 0）；负值从轴向左画。

## 选择性粘贴

剪贴板组「粘贴」拆成下拉：粘贴 / 仅公式 / 仅数值 / 仅格式，走
`Workbook::paste_part`。`Clip` 在 copy 时就抓好了 `text`（原始输入）、
`vals`（显示值）、`styles` 三个网格，粘贴时不需要再摸剪贴板结构。

- 仅公式：`paste_csv_string` 重新解析 `=…`，引用**不**随位置平移（v1 取舍）。
- 仅格式：`on_paste_styles` 会重选粘贴区，用完把选区改回去（同
  `set_font_name` 的做法）。

## 测试

`crates/sheet` 22 个测试全绿：`autofilter::tests`（cell 引用、XML 解析 +
`to_xml` 往返含 top10 透传、值筛选隐藏行、自定义条件）、
`filter_round_trip_and_apply`（保存 / 重开 / 移除）、`fill_handle_*`、
`paste_parts`、`conditional_formats_apply_clear_and_survive_xlsx`
（规则经 xlsx 往返、色阶插值盖掉 cellIs 填充、`cf_clear` 计数）。

## 截图（docs/screenshots/）

- `sheet-autofilter-panel.png` 筛选下拉面板、`sheet-autofilter-filtered.png`
  取消勾选后行被隐藏、`sheet-sort.png` 升序排序。
- `sheet-fill-handle.png` 填充柄拖完（选区扩到填充范围）。
- `sheet-cf-cellis-dialog.png` 突出显示规则对话框、`sheet-cf-cellis.png`
  小于 60 浅红填充深红字、`sheet-cf-colorscale-databar.png` 三色色阶 +
  蓝色数据条同屏。
- `sheet-paste-special-menu.png` 粘贴下拉、`sheet-paste-special-values.png`
  仅数值落到 E14:E18。
