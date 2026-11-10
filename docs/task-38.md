# task-38：xls 读入带格式 + xlsx 页面设置读写

2026-11-09。引擎都在 `crates/sheet`，界面在 `src/sheet`。

## xls 样式导入（`crates/sheet/src/xls_styles.rs`）

calamine 0.38 的 `worksheet_style` 只管 xlsx，xls 样式得自己按 MS-XLS BIFF8 解。

- `parse_globals`：全局子流里的 FONT（0x0031/0x0231）、FORMAT（0x041E）、
  XF（0x00E0）、PALETTE（0x0092）、BOUNDSHEET（0x0085，记录各表偏移）。
- `parse_xf`：CellXF / StyleXF 同一布局——byte6 对齐、byte9 是 fAtr*
  「不继承」位、border 包成 u32@10 和 u32@14、填充色 u16@18。fAtr* 位为 0
  的块从 ixfParent 样式 XF 继承一级。
- `parse_sheet`：每个表体收集单元格 ixfe（NUMBER/LABELSST/RK/FORMULA/
  BLANK/BOOLERR/LABEL/RSTRING/MULRK/MULBLANK）、ROW 的 ghost xf
  （u32@12 bit7 + bits16-27，只作用于没有单元格记录的位置）、COLINFO 的
  列 xf 和列宽。优先级：显式单元格 > 行 ghost > 列 xf。
- `apply`：逐个 BOUNDSHEET 子流解析后，把相同 ixfe 的连续行段攒成一块调
  `on_paste_styles`（`set_selected_sheet`/`cell`/`range` 搭选区）。ixfe=15
  或还原后等于默认样式的直接跳过——真实文件里未格式化的单元格全是 15。
  icv 0/64/65/32767 映射成 `Color::None`，8-63 走内置 56 色调色板
  （PALETTE 记录可覆盖）。BIFF 线型映射到 IronCalc 最近的 BorderStyle。
- `legacy::read` 末尾对 `Xls | Et` 调 `xls_styles::apply`。

## xls 写出侧修了两个真 bug（`crates/sheet/src/xls.rs`）

- cell XF 的 fAtr* 字节原写 0xF8，含义是数字格式 / 字体 / 对齐「从父样式
  继承」——真 Excel 打开会丢这些属性。改 0x3F 全自有。
- FONT 记录位置 4 是 BIFF 的保留空位（Excel 自己写个占位、不引用）。原
  来写 4 个 dummy 后从位置 4 开始放真字体，导致 `ifnt` 全错位。改 5 个
  dummy（0-4），真字体占 5+，`ifnt = k + 4`。

## xlsx 页面设置（`crates/sheet/src/pagesetup.rs`）

- `PageSetup`：纸张 / 方向 / 缩放比例 / fitToWidth·Height / 6 项页边距
  （英寸存储）/ 网格线 / 行号列号 / 水平垂直居中，`Default` 是 Excel 默认。
- 打开时 `pagesetup::parse` 逐表读进 `Workbook::print`（sheetPr
  pageSetUpPr + printOptions + pageMargins + pageSetup 四元组任一存在才
  有值，否则 None 返回默认）。`preserve` 本来就透传这些元素。
- `Workbook::set_page_setup` 记录 `print_dirty`；保存时 `pagesetup::apply`
  只重写脏表（在 `autofilter::apply` 之后按 sheetOrder 插/删四个元素；
  `sheetPr` 缺 `pageSetUpPr` 子元素时自建）。没编辑过的表保持透传原样。
- 「视图 › 打印 › 页面设置」对话框（`Dlg::PageSetup`，`ps_chip` 选择片 +
  厘米数字框）编辑当前表；单位厘米 = ×2.54 英寸。

## 测试（crates/sheet 26 个测试全绿）

- `xls_styles::parses_biff8_styles`：合成 BIFF8 记录流验证 FONT/XF/
  数字格式 / 边框 / 填充解析。
- `xls_styles::xls_styles_round_trip`：`save(Xls)` → `open` 断言粗体 /
  数字格式 / 居中对齐回来；再 `save(Xlsx)` 验证 styles.xml 写出
  formatCode / numFmtId、`open` 再读一致。
- `pagesetup::page_setup_round_trip`：`set_page_setup` → 保存断言 XML
  里有 `pageSetUpPr`/`orientation`/`fitToWidth`/`gridLines`/`margins`，
  重开 `page_setup` 完全相等。
- `pagesetup::passthrough_keeps_original`：未编辑的表不生成任何
  pageSetup 元素（透传路径不污染）。

## 截图（docs/screenshots/）

- `sheet-xls-styles.png`：.xls 打开后粗体表头、居中加粗单元格、"50%"
  数字格式；状态栏兼容模式提示更新为「保存时公式写为计算结果」。
- `sheet-page-setup.png`：视图 › 打印 › 页面设置 对话框（纸张 / 方向 /
  缩放 / 厘米页边距 / 打印选项）。
