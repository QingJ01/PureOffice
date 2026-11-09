# M4：表格结构编辑（行列增删 / 合并拆分 / 列宽拖动）

> 任务 task-18。范围：`crates/core/src/model.rs`、`src/writer/**`。
> 状态：**完成**（task-18）。`cargo build --release --locked` 绿；`pureoffice_core` 129 passed；`--bin pureoffice` 56 passed。
> task-19（KaTeX 屏上公式）落定后已补跑合并导出与截图两条验证。

## 1. 关键发现：结构操作引擎已在 core

`crates/core/src/editor/table_ops.rs`（约 480 行，含 7 个单测）已经有完整的表格结构编辑，模型层不需要新写 `TableOps`：

| 能力 | API |
|---|---|
| 选单元格 / 整行 / 整列 | `Core::select_cells(CellSel{anchor,head,kind})`、`CellSelKind::{Range,Rows,Cols}`、`cell_range()`、`selected_cells()`、`cell_of(BlockId)` |
| 插入行/列 | `table_insert(table, cols: bool, at: usize)` |
| 删除选中行/列（全选则删表） | `table_delete_selected()` |
| 合并 / 拆分 | `table_merge()` / `table_unmerge()`（gridSpan+vMerge 语义，`merged_selected()` 定位） |
| 列宽 / 均分 | `table_set_width(table, col, px)` / `table_distribute(table)` |
| 表头 | `table_toggle_header_row/col()` |
| 单元格属性 | `table_set_bg/valign/clear_cells`、`table_move_selected` |

模型层 `Table`/`TableCell` 已有 `colspan/rowspan/covered()/merge()/unmerge()/insert_row/insert_col/delete_rows/delete_cols/ncols()`（`model.rs` 4xx-5xx）。
**DOCX `gridSpan`/`vMerge` 导出与 `col_widths` 也已通**（`docx.rs` → `TableGrid`/`vMerge`，core 测试覆盖）。

## 2. 本次新增（writer 端 UI）

| 项 | 实现 | 落点 |
|---|---|---|
| 单元格渲染 + 命中 | 表格按 `col_widths` 比例铺真实单元格（含 colspan/rowspan 尺寸），每次绘制记录 `CellHit{table,row,col,bounds,last_col}`；选中单元格用 `Theme::selection()` 底色 | `render.rs`（Table 分支、`CellHit`）、`WriterView::cell_hits` |
| 点选 / 拖选单元格 | 左键落到单元格：`caret_in_cell` + `CellSel{kind:Range}`；拖动更新 `head`（矩形选区）；点击文区空白会清掉单元格选区 | `mod.rs::on_table_click/on_table_move` |
| 右键结构菜单 | 9 项：上方/下方插入行、左侧/右侧插入列、删除行、删除列、合并单元格、拆分单元格、均分列宽（`ui::popover` + `deferred/anchored`，定位在点击处） | `mod.rs::table_menu_el` |
| 键盘入口（与参考实现同名 action 风格） | `⌥⌘↩` 下方插入行、`⌥⌘→` 右侧插入列、`⌥⌘⌫` 删除行、`⌥⌘D` 删除列、**`⌥⌘J` 合并、`⌥⌘K` 拆分**（`⌥⌘M` 已被批注占用）；`Esc` 关闭右键菜单；`Writer`/`Office` 两个 context 都绑 | `mod.rs::table_op`、`actions!` |
| 列宽拖动 | 单元格右边缘 ±4px 起拖，**相邻两列按像素增量此增彼减、总宽不变**（Word 规则），实时重排 | `mod.rs::on_table_move` + `table_set_width` |
| ⌘A 升级 | 点单元格时已置单格选区，所以单元格内按一次 ⌘A = 选中整表，再按一次 = 整篇；再点单元格重新从单格开始 | `mod.rs::select_all` |
| 插入表格 | 对话框结果（`InsertTable{rows,cols}`）现在直接建表并插入（列宽 100px/列，空段落格） | `mod.rs::insert_table` |

`CellHit`/`cell_hits` 与既有 `line_hits` 同一套"上一帧位置"模式：绘制时填充、点击时读取。

## 3. 验证

| 检查 | 结果 |
|---|---|
| `cargo build --release --locked` | ✅ |
| `cargo test --release --locked -p pureoffice_core` | ✅ **129 passed**（含 `table_ops` 的 merge/split/insert/delete/move 7 个测试 + 新增导出测试） |
| `cargo test --release --locked --bin pureoffice` | ✅ 56 passed |
| 右键菜单截屏 | ✅ `docs/screenshots/m4/m4-table-menu.png`（真实单元格 + 9 项菜单定位在点击处 + 当前格高亮） |
| 选中整表 | ✅ `docs/screenshots/m4/m4-table-selected.png`（点格 + 一次 ⌘A） |
| 合并后截图 | ✅ `docs/screenshots/m4/m4-table-merged.png`（4×4 合并为 1 格，选区高亮） |
| 合并后 DOCX `gridSpan`/`vMerge` | ✅ 端到端：`⌘A` → `⌥⌘J` → `⌘S` 导出的 docx 含 `gridSpan` 13 处、`vMerge` 13 处；另有单测 `merged_table_exports_grid_span_and_v_merge`（2×2 合并 → `w:gridSpan w:val="2"` + `w:vMerge w:val="restart"`，拆分后两者消失） |

## 4. 实现细节（复核用）

- **合并导出的单测**在 `crates/core/src/editor/table_ops.rs::tests::merged_table_exports_grid_span_and_v_merge`：合并后 `Table` 的 `colspan/rowspan = 2/2`、其余槽位 `is_covered()`，导出后解压 `word/document.xml` 断言 gridSpan/vMerge，拆分后再断言标记消失。
- **列宽拖动**：拖动 `col` 的右边界时，`col` 与 `col+1` 此增彼减（各自 `MIN_WIDTH` 兜底），总宽不变。
- **选区清除**：点击正文空白 / 打开右键菜单外的位置会清掉 `cell_sel`，避免残留高亮。

## 5. 与参考实现的差异

- 参考实现用**浮动工具条**（feature-map §表格交互）；本轮先做**右键菜单 + 键盘**（可测、可发现），浮动条是纯装饰层，`table_op` 已把命令抽象好，加浮动条只需换 UI 不改逻辑。
- 行/列的"bar 拖动移动"（`table_move_selected`）已有 core 支持，UI 未接（下一轮）。
- 单元格内富文本编辑沿用 writer 的段落/run 管线；单元格内多段落的行高按 writer `run_style` 计算，与表格行高（26px×rowspan）是两套度量——超出会裁剪，已知取舍。

## 5. 交接与冲突记录

- task-19（writer-dialogs，Katex 屏上公式）在改 `src/writer/{mod,render,layout}.rs`；我按其口径只做函数级增改。
  本轮撞到一处：`mod.rs` 里他们新加的双击公式重开对话框调用 `open_equation_dialog(&src, cx)` 少了 `window` 参数——已修成 `(&src, window, cx)`（不改其逻辑）。
- 我的改动集中在 `mod.rs`（table 段）、`render.rs`（Table 分支 / `CellHit`），与公式的 `equations::` / `eq_geom` 代码不重叠。
