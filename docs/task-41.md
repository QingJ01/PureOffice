# task-41：表格六项补齐

> 状态：**完成**。`cargo test --release -p pureoffice_sheet` 31 passed；`--bin pureoffice` 编译干净。
> 截图：`docs/screenshots/task-41/`。

## 1. 条件格式：图标集 + 公式规则

- `CfRuleInput::IconSet { thresholds, show_value }` 引擎侧已在；本轮补 UI 与单元格内渲染。
- Ribbon 条件格式菜单加预设「三色交通灯 / 箭头 / 旗帜 / 符号」（`Cfvo::Percent(0/33/67)`，`is_strict`），「使用公式…」走 `CF_OPS[6]` → `CfRuleInput::Formula`。
- `src/sheet/mod.rs::cf_icon_glyph`：命中 iconSet 的单元格左侧画图标字形，`flex_1` 间隔后右侧仍显示值；`show_value == false` 时只画图标。
- 往返测试 `cf_iconset_and_formula_survive_xlsx`（crates/sheet）。

## 2. 自动筛选：top10 / 动态 / 颜色

`FilterCol` 新增三个类型化变体（不再 `Raw` 透传）：

| 变体 | XML | apply |
|---|---|---|
| `Top10{col,val,top,percent}` | `<top10 top percent val>` | 列内数值排序取前/后 N 或 N%（percent → `ceil(n·val/100)`） |
| `Dynamic{col,kind}` | `<dynamicFilter type>` | `aboveAverage/belowAverage` 对列均值；日期窗口（today/thisWeek/thisMonth/… 16 种）对序列号，1900 系统，`date_window` 内 Howard Hinnant 公历换算 |
| `Color{col,dxf_id,by_fill,rgb}` | `<colorFilter dxfId cellColor>` | 单元格 fill/font 解析色与目标色比较；`rgb` 冗余保证会话内不依赖 dxf 解析 |

- `parse()` 优先匹配三者（`filterColumn` 仅含一种子规则时），其余仍 `Raw`。
- `filter_color` 无可变 styles 入口：借 `add_conditional_formatting`（XFD1048576 上的 `FALSE` 公式规则）注册 dxf，取 `dxf_id` 后删除规则，dxf 留在 `styles.dxfs` 随 xlsx 写出。
- UI：筛选箭头菜单加「高于/低于平均值」「今天/昨天/本周/本月」六个动态项；「按填充色/字体颜色筛选」取列内实际颜色做色板行（`filter_column_colors`）。自定义筛选对话框 `F_OPS` 扩到 10（前 N 项 / 后 N 项 / 前 N% / 后 N%），`apply_custom_filter` 分流到 `filter_top10`。
- 测试 `top10_dynamic_color_filters`：apply + xlsx 往返。

## 3. 填充柄矩形填充

`fill_to`：对角拖（源选区多行多列或横/纵拖出矩形）先行内 `auto_fill_rows` 后列内 `auto_fill_columns`，返回归一并集 —— Excel 的“沿短轴 + 长轴”语义。

## 4. 选择性粘贴「仅公式」重算引用

`shift_formula(s, dr, dc)`：词法级 A1 引用偏移器 —— `$` 钉轴、越界 `#REF!`（列 16384 / 行 1048576）、跳过双引号字符串、`'…'` 工作表引用、函数名、布尔量与 >3 字母列名。`paste_part(false, true, false)` 按目标起点相对复制源偏移调用。

## 5. 整列选区不截断

- 列表头 `select((1,c),(1_048_576,c))` 全程保留（IronCalc `set_selected_range` 不裁剪）；`copy()` 只把网格/`Clip::range` 钳到 used 区，Excel 语义「整列复制只搬已用行」，避免 1M 行 TSV。
- 副作用修复：表头选中整列/整行不再把视口滚到表格末尾（`select2` 的 `stay` 参数，`src/sheet/mod.rs:165`）。

## 6. 合并 / 拆分

- IronCalc `merge_cells / merge_cells_center / unmerge_cells` + `get_merged_cells`；随 xlsx `mergeCells` 往返。
- 渲染：被覆盖格只画合并区外圈边框；锚格 `el` 按 `merge_span` 扩宽；`merge_center` 改 toggle（选区落在已有 merge 上或 1×1 → unmerge）。
- 截图：`10-iconset-merge.png`（A7:B7 合并居中 + 图标集）、`20-merge-cmd.png`（A9:D9 合并）。

## 其余截图

- `21-fill-rect.png` 填充柄对角拖出 C3:F5。
- `24-col-select.png` 点 A 列表头选中 `A1:A1048576`。
- `25-filter-menu.png` 筛选箭头下拉：排序/自定义/动态六项/勾选清单。
- `26-dynamic-applied.png` 「高于平均值」应用后只剩 65、92 两行。
- `27-custom-filter.png` 自定义筛选对话框（10 个比较/Top N 操作符）。
- `28-paste-formula.png` E2 `=B2*2` 复制到 E3 → 仅公式：`fx` 栏 `=B3*2`，结果 130。
- `29-color-menu.png` C 列菜单：两个填充色板 + 字体色行 + 勾选清单。
- `30-color-applied.png` 粉色填充筛选后只剩 2、5 两行。

## 已知限制

- harness `type`/`key`/`commit` 的合成按键走 `window.dispatch_keystroke`，不进
  `capture_key_down`，也落不到 Sheet 的隐藏 TextField —— 选区态下无法脚本化
  单元格输入（real NSTextInputClient 路径 `nkey`/真实键盘正常）。粘贴公式验证
  用 fixture 里的公式 + Ribbon「复制」+ 粘贴菜单跑通。
