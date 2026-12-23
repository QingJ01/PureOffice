# vendor 补丁

## IronCalc 0.9.1 1900 日期序列

来源：crates.io `ironcalc_base 0.9.1`，原始归档 SHA-256：`ecf55ea346dcda5e0f0034d8300dc2d40ffbcb64e7c4db23bfa1d8a0cf11c738`。包声明 `MIT OR Apache-2.0`，两份许可证均随源码保留；将完整源码、测试和必要资源复制到 `vendor/ironcalc_base`，仅排除 Cargo registry 缓存元文件 `.cargo-ok` 与 `.cargo-checksum.json`。根 `Cargo.toml` 的 `[patch.crates-io]` 指向该目录，包版本仍为 0.9.1。

修改集中于：`src/formatter/dates.rs` 增加有界 `ExcelDate`／组件分解、Excel weekday、虚构日拒绝的 `NaiveDate` adapter、统一正向 serial 转换和有界 DATE 规范化；`src/formatter/format.rs`、`src/functions/date_and_time.rs` 迁移日期格式、DAY/MONTH/YEAR、WEEKDAY、DAYS360、DATE／DATEVALUE、EDATE/EOMONTH 与工作日序列路径；`src/functions/financial/financial_bonds.rs` 和 `src/tz/{os_tz,browser_tz}.rs` 改用统一正向转换；`src/constants.rs` 移除仅供旧 epoch 算术使用的 `EXCEL_DATE_BASE`，保留用于公历消费者的最小 serial 常量。测试覆盖序列边界、正反向转换、DATE 极值无 panic、格式与时间分数、日期字符串／DATEVALUE、基础公式；与选定 serial 语义直接冲突的上游期望逐项更新。

规则证据：Microsoft 官方说明确认 Excel 为兼容性保留 1900 闰年行为及 WEEKDAY 的已知早期缺陷（[说明](https://learn.microsoft.com/en-us/troubleshoot/microsoft-365-apps/excel/wrongly-assumes-1900-is-leap-year)）；serial 0=`1900-Jan-0`、MONTH(0)=1、YEAR(0)=1900 依据查证的 Pearson 第三方兼容参考（[Excel date/time](http://www.cpearson.com/excel/datetime.htm)）。本项目未直接运行或实测 Excel。独立期望表约束 serial 0、1、31、32、59、60、61、1462、2020 闰日及最大 serial，并拒绝负数和 MAX+1。

边界：`from_excel_date` 仍返回 `NaiveDate`，对 serial 0 和 60 明确报错；WEEKNUM 非 ISO 类型基于共享 serial weekday 计算，serial 0 明确拒绝；ISO WEEKNUM 类型 21 与 ISOWEEKNUM 对 serial<61 明确拒绝。DATEDIF/YEARFRAC 与金融算法不声称具备完整早期 serial 兼容，工作日只对已覆盖场景验证。bitcode 错误文本受 `cfg(debug_assertions)` 控制，测试分别精确断言 debug/release 文案，不更改 decoder 行为。引擎测试与 native 验收分别记录；当前 macOS 原生日期/WEEKNUM 主链范围见 `docs/RESTRUCTURE.md`，不代表 Office/WPS 外部互操作通过。

## IronCalc 规则公式按单元格求值

`src/model.rs` 增加公开的 `Model::evaluate_formula_at`，`src/user_model/common.rs` 增加同名转发：把为锚点单元格书写的英文公式放到另一个单元格的上下文里求值，相对引用随单元格偏移，ROW()/COLUMN() 返回该单元格，不写入任何单元格（复用条件格式已有的 `parse_internal_formula` 与 `evaluate_node_in_context`）。单格区域取其值，多格区域为 #VALUE!，数组取左上角，错误以文本返回。数据验证用它在被验证单元格的上下文里计算自定义公式、界限和文本长度。测试：`src/test/test_evaluate_formula_at.rs`，以及 `crates/sheet/src/data_validation.rs` 的验证测试。

## IronCalc 单表重算

`src/model.rs` 增加公开的 `Model::evaluate_sheet(sheet)`，`src/user_model/common.rs` 增加同名转发：先整体求值，再把其他工作表的 `sheet_data` 换回求值前的副本，只有指定工作表显示新结果。表格「手动计算」模式下的「计算工作表」（Shift+F9）用它。与 Excel 的差别：被计算的工作表引用其他表时用的是这些表的新结果，而不是它们屏幕上未更新的旧值。测试：`src/test/test_evaluate_sheet.rs`，以及 `crates/sheet/src/calcmode.rs` 的手动计算测试。

## IronCalc 记录运行时才知道的引用

`src/model.rs` 增加公开的 `Model::watch_computed_ranges(on)`，`src/user_model/common.rs` 增加同名转发：打开后，求值时记下公式文字里看不出的引用区域，即 INDIRECT、OFFSET 的结果，以及一端由它们算出的 `A1:OFFSET(…)`，连同读它的单元格；每次调用返回上次以来记下的内容。`src/functions/lookup_and_reference/mod.rs` 的 `fn_indirect`、`fn_offset` 和 `src/model.rs` 的 `get_range` 各记一次，条件格式的公式不记。默认关闭，不影响求值结果。`crates/sheet/src/whatif.rs` 用它决定模拟运算表的刷新顺序。测试：`src/test/test_computed_ranges.rs`。

## IronCalc 手动计算保留结果

`src/evaluation.rs` 增加公开的 `Model::evaluate_pending()` 和 `Model::has_pending_formulas()`，`src/user_model/common.rs` 增加同名转发：只计算还没有结果的公式（暂停计算时输入的），它们读取其他公式当前显示的结果；已有结果的公式保持原样，HYPERLINK 公式的链接和条件格式按显示的结果重新得出。上游在暂停期间输入的公式显示 `#ERROR!`，此时导出 xlsx 会直接 panic。

- `Model::from_workbook` 计算条件格式前先把已有结果的公式记为已计算（`keep_results`），上游会顺带重算规则涉及的单元格。
- `Evaluation` 增加 `paused`，由 `pause_evaluation` / `resume_evaluation` 设置：暂停时，新建、重命名、移动工作表和改定义名称（`src/new_empty.rs` 的 `reset_parsed_structures`）不再整体求值；删除工作表仍整体求值，让引用它的公式显示 `#REF!`。
- `src/user_model/autofill.rs` 的填充改用 `evaluate_if_not_paused`。

`crates/sheet/src/calcmode.rs` 用它实现「手动计算」：打开文件、撤销和输入公式都保留尚未更新的旧结果。测试：`src/test/user_model/test_evaluate_pending.rs`，以及 `crates/sheet/src/calcmode.rs` 的手动计算测试。

## IronCalc 粘贴文字的大小

`src/user_model/clipboard.rs` 把 `paste_csv_string` 的解析移到 `csv_records`，并公开 `csv_size(csv)`：返回粘贴会写入的行数和列数。受保护的工作表用它在写入前检查整个目标区域（`crates/sheet/src/lib.rs` 的 `Workbook::paste`）。测试：`test_evaluate_pending.rs` 的 `csv_size_is_what_a_paste_writes`，以及 `crates/sheet/src/protection.rs` 的测试。

## IronCalc 表格同步

`src/expressions/parser/mod.rs` 增加 `Parser::set_tables`，`src/model.rs` 增加公开的 `Model::set_tables(tables)`，`src/user_model/common.rs` 增加 `get_tables` 和 `set_tables` 转发：替换 `workbook.tables` 并交给解析器。上游的解析器只在创建时拿一份表格列表，表格「套用表格格式」新建、调整大小、自动扩展、改标题名或删除表后，`Table1[列]` 仍按旧的列表解析（新表直接报错）。`crates/sheet/src/tables.rs` 的 `sync_calc_tables` 在每次表结构变化后调用它。`crates/sheet/src/tables.rs` 的测试是 `structured_references_follow_new_grown_and_removed_tables` 和 `structured_references_survive_structure_edits_copies_and_files`，引擎侧是 `src/test/test_set_tables.rs`。

上游在解析时就把 `Table1[列]` 换成固定区域，丢掉了引用本身，已经输入的公式不随表扩展。现在 `Node::ReferenceKind` 和 `Node::RangeKind` 多一个字段 `table`（新文件 `src/expressions/parser/table_ref.rs`），记下这块区域当初写成的结构化引用：

- 求值仍用区域；公式栏、复制和填充显示 `Table1[列]`。手写的 `$B$2:$B$4` 没有这个标记，永远不跟着表变。
- 内部存的 R1C1 文本是区域加后缀：`R2C2:R4C2{"Table1[列]"}`，解析器认这个后缀。插入或删除行列使区域移动时，临时文本也带后缀；CF 规则里的公式不带。
- `Model::set_tables` 按新的表重新解析所有带标记的引用：表扩展、缩小、移动后跟着走，表或列改名后换成新名字（列先按 id 对应，别的列改成同名时不会错指；旧表里没有这一列或 id 有重复时才按名字），工作表副本里的指向副本自己的表；表或列已经没有时去掉标记，留下区域。返回是否有公式变化，由调用方重算。
- `#This Row` 随单元格变化，而公式是共享存储的，所以不记标记，行为同上游。
- 导出 xlsx 时写 `Table1[列]`；列名含字母、数字、空格、下划线以外的字符时仍写区域。
- `Model::get_cell_formula_ranges` 返回把结构化引用换成区域的公式，供追踪引用单元格和 XLS 导出使用。

## IronCalc 删除行列时缩小引用区域

`src/expressions/parser/stringify.rs`：删除的行或列只包含区域的首端或尾端时，这一端移到剩下的第一个或最后一个单元格，与 Excel 一致，例如 `SUM(C2:C4)` 删掉第 4 行后是 `SUM(C2:C3)`；上游写成 `SUM(C2:#REF!)`，公式报错。整块区域都被删除时仍是 `#REF!`。普通区域和结构化引用走同一条路，表格原来单独的处理去掉了。测试：`src/test/test_actions.rs` 的 `test_delete_the_ends_of_a_range`，以及 `crates/sheet/src/tables.rs` 的 `totals_and_sums_follow_when_the_first_or_last_record_goes`；上游 `test_delete_columns` 里注明与 Excel 不符的断言改成了 Excel 的结果。

## IronCalc 构建脚本不再每次重编

`build.rs` 不再调用 git，也不再监视 `.git/HEAD`、`.git/refs`：`INFO("release")` 固定返回引擎自己的版本（`v0.9.1`）。上游用 `git describe` 取版本号，放进本仓库后取到的是 PureOffice 的提交号；它监视的 `.git/HEAD` 在 `vendor/ironcalc_base` 里不存在，cargo 因此认为引擎每次都有改动，每条 cargo 命令都要重编引擎、`ironcalc`、`pureoffice_sheet` 和主程序。测试：`src/test/test_cell_info_n_sheets.rs`。

## IronCalc 条件格式跟随工作表

`src/new_empty.rs` 的 `duplicate_sheet` 和 `rename_sheet_by_index` 同时改写条件格式公式里的工作表名：副本里指向原表自己的引用改为指向副本，重命名后所有工作表的规则都用新名字；指向其他工作表的引用、文字里的表名和没有涉及的公式保持原样。上游只处理单元格公式和定义名称，规则仍指向原表，或在重命名后失效。`src/actions.rs` 增加 `Model::rename_sheet_in_cf`，并把逐项改写规则公式的函数改成接收一个改写函数（`map_cf_rule_formulas`），与插入删除行列共用。测试：`src/new_empty.rs` 的 `test_conditional_formatting_names_the_copied_or_renamed_sheet`，以及 `crates/sheet/src/sheets.rs` 的 `a_copys_rules_read_the_copy`。

## IronCalc 视图位置

`src/user_model/ui.rs` 增加公开的 `UserModel::get_top_left_visible_cell(sheet)`：返回任一工作表视图的首个可见行、列，不必先选中该表。上游只能通过 `get_selected_view` 读当前工作表。保存拆分窗口时用它写出主窗格的滚动位置（`crates/sheet/src/panes.rs`）。测试在 `src/test/user_model/test_view.rs`。

## IronCalc 函数目录

`src/lib.rs` 增加公开的 `function_names(language_id)`：按 IronCalc 函数目录顺序返回所有内建函数在该语言下的名称（复用私有 `Function::into_iter` 与 `to_localized_name`），供表格「插入函数」对话框搜索。只读，不改变解析或求值。测试 `test::test_function_names` 校验名称唯一且包含常用函数。

## XLS 日期格式与 WEEKNUM 子集

`crates/sheet/src/xls.rs` 不再把 `m/d/yyyy`、`m/d/yy` 折叠到 built-in 14，而以自定义 FORMAT/XF 保留原串；`yyyy-mm-dd` 同样经自定义格式写出。回归审计原始 FORMAT ID 与 XF 引用，并覆盖 XLS 重开及再存 XLSX。此处只记录这些明确格式，不外推为所有格式保真。

WEEKNUM 的写出／读回仅支持一或两个参数的单元格公式，经 BIFF add-in `PtgNameX`／`PtgFuncVar` 记录表达；来源校验只接受已验证 add-in SupBook/XTI。未知函数仍提示损失，条件格式与定义名称公式不支持。正常 add-in 来源正例已在所述 macOS 原生链覆盖；伪装来源 negative 和重复 metadata 排列只经自动化测试。真实 Office/WPS、跨平台、断电／损坏，以及早期 ISO<61 或虚构日金融语义仍未验证；详细 native 场景见 `docs/RESTRUCTURE.md`。

## calamine BIFF8 定义名称

NAME 读入保留局部工作表作用域及 hidden 元数据，提供 `defined_names_with_scope`；在全局链接就绪后使用现有完整公式解码器解析名称公式，跨表 PtgName 显式加作用域。Print_Titles 的整行／整列保持轴引用，而非转成 XLS 边界的有限区域。名称长度决定公式起点，避免菜单／帮助尾串误作 token；BIFF2–5 引用解释不变。Sheet crate 的原始 BIFF、作用域、公式及重算往返覆盖该补丁。IronCalc 无 hidden 名称字段，PureOffice 目前不能往返 visibility。

`vendor/gpui` 是 crates.io 的 gpui 0.2.2，`vendor/taffy` 是 taffy 0.9.0，`vendor/xattr` 是 xattr 0.2.3，`vendor/calamine` 是 calamine 0.38.0，都打了本地补丁。项目通过 `Cargo.toml` 的 `[patch.crates-io]` 使用这些目录。补丁处都带 `pureoffice:` 注释；完整列表以下表和 diff 为准。

和上游对比：

```sh
R=~/.cargo/registry/src/index.crates.io-*/
diff -ru $R/gpui-0.2.2/src vendor/gpui/src
diff -ru $R/taffy-0.9.0/src vendor/taffy/src
diff -ru $R/calamine-0.38.0/src vendor/calamine/src
```

升级上游时，按下表逐条重新打补丁，并在补丁处保留注释。

## GPUI 0.2.2

- `platform/windows/events.rs`: `VK_PROCESSKEY` 始终交给 IME，不在组合结束后重新派发成编辑快捷键，避免小狼毫退格、回车被处理两次。

| # | 文件 | 改动 | 用途 |
|---|---|---|---|
| 1 | `platform/mac/text_system.rs` | 光栅化时显式打开字体平滑（`set_allows_font_smoothing(true)`、`set_should_smooth_fonts(true)`） | 与原生 AppKit / Catalyst 文字一致（笔画墨量 5.73 vs 5.74 / 像素宽）；关闭时少约 15% |
| 2 | `platform/mac/text_system.rs` | 字形边界改用和光栅化相同字号的 CTFont 来量 | 系统字体会随字号切换光学尺寸（SF Text → SF Display），原来大标题字形左侧会被切掉一条 |
| 3 | `platform/mac/text_system.rs` | 名字以 `KaTeX_` 开头的字体，即使没有 `m` 字形也允许加载 | KaTeX 的符号字体（Size1–4、AMS、Caligraphic、Script）没有小写字母，原来会被拒绝加载 |
| 4 | `text_system/line_wrapper.rs`、`line_layout.rs` | 中文避头尾：`is_no_break_before`（闭合标点不在行首）、`is_no_break_after`（开标点不在行尾），两处换行算法都使用 | 正文、搜索摘要的中文换行符合中文避头尾规则 |
| 5 | `text_system/line.rs` | `paint_rows` / `paint_background_rows`：按显式给出的每行顶部位置绘制 | 行内含公式或按钮时各行高度不同 |
| 6 | `style.rs`、`styled.rs`、`taffy.rs` | `grid_col_widths(Vec<f32>)`：以像素给出网格列宽，覆盖 `grid_cols`；`repeat` 的字面量补上类型 | 表格列宽 |
| 7 | `elements/list.rs` | `ListState::estimated_scroll_metrics` / `scroll_to_estimated_offset`：未量过的行按平均行高估算 | 长文档的滚动条和拖动滚动条 |
| 8 | `platform.rs`、`platform/mac/platform.rs` | `PathPromptOptions.extensions`：限制 NSOpenPanel 可选的文件类型 | 导入对话框只列出 Markdown / 文本和 .xml 文件 |
| 9 | `platform/mac/window.rs` | `mouseDownCanMoveWindow` 返回 NO，新增 `start_window_move`（延后执行 `performWindowDragWithEvent`） | 透明标题栏不再自己拖动窗口，也不再盖住应用按钮；应用自己标出可拖动区域 |
| 10 | `platform/mac/metal_renderer.rs`、`window.rs`、`platform.rs` | `render_to_bgra` / `Window::render_offscreen`：把场景渲染到离屏纹理再读回；`Window::needs_draw` | 脚本截图和录屏，窗口被遮挡或锁屏时也能用（devtools） |
| 11 | `window.rs` | `DispatchEventResult` 改为 `pub`（`Window::dispatch_event` 的返回类型） | devtools 回放事件时调用 `dispatch_event` |
| 12 | `platform/mac/text_system.rs` | 合成斜体：要斜体而字体没有斜体字面时（含 CoreText 回退到的字体），换成一个「倾斜孪生」FontId，光栅化时错切 14°（WebKit 的合成倾斜角），字形边界相应加宽 | 中文斜体像浏览器一样倾斜；原来苹方没有斜体，中文斜体显示为正体 |
| 13 | `text_system/line.rs` | 文字与背景装饰的场景排序边界包含居中、右对齐后的字形位置及超宽文字 | 图片描述不再穿透浮动工具栏，避免工具栏看起来透明 |
| 14 | `platform/mac/text_system.rs`、`platform/mac.rs`、`platform.rs` | `font_ids_by_postscript_name` 一个名字对应多个 FontId，CoreText 回退来的字体按字形数挑出同一份字体；新增 `check_fallback_glyphs` 供测试调用（`editor::text::tests`） | 系统回退用的苹方（PingFangUI.ttc）和下载的 PingFang.ttc 都叫 `PingFangSC-Regular`，字形表不同；原来按名字查到另一份，编辑器里的中文画成错字 |
| 15 | `platform/windows/directx_renderer.rs` | 调试构建编译着色器时，路径按宽字符串传给 `D3DCompileFromFile`（原来 `to_str().unwrap()`） | 仓库放在含中文等非 ASCII 字符的目录下也能跑调试构建 |
| 16 | `platform/windows/clipboard.rs` | 读剪贴板时文字、图片、复制的文件一起读（原来只取第一个认得的格式）；新增位图（`CF_DIB`，转成 PNG）；复制的图片文件读成图片，其他文件的路径按行分开（原来连成一串） | 截图工具放进剪贴板的位图能粘贴，不再贴出截图文件的路径；从资源管理器复制的图片能粘贴 |
| 17 | `elements/div.rs` | `paint_scroll_listener`：只在一个方向上可滚动的容器，只接收偏向这个方向的滚动（横向量大于竖向量才横滚，反之才竖滚）。原来竖向滚轮在只能横滚的容器上会被转成横滚，触控板竖滑带的少量横向分量也会照单全收；原有的方向锁只在两个方向都有量时才生效，单向容器另一方向恒为 0，所以从不触发 | 竖着滚动经过宽表格时，表格不再跟着左右滑动；在表格上横向滑动仍然能横滚 |

| 18 | `platform/linux/wayland/client.rs`、`platform/linux/x11/client.rs` | 外观变化时先复制窗口句柄，释放 client 的 RefCell 借用后再触发窗口回调 | 避免回调重新访问平台、更新菜单时触发重复借用 panic |
| 19 | `platform/mac/metal_renderer.rs`、`platform/windows/directx_renderer.rs` | 画路径用的两张整窗纹理（中间纹理和 4× MSAA 纹理）改为某一帧有路径时才创建，后续无路径帧距最后使用超过 1 秒时释放；窗口尺寸变化时丢掉，下次用到再按新尺寸建。Apple GPU 上 MSAA 纹理用 `Memoryless`（采样只在片上 tile 内存里，渲染过程里清空、只存 resolve 结果） | 原来每个窗口常驻这两张纹理，2560×1600 时约 80MB；路径只用于连续圆角、进度波浪和提示箭头，编辑器里平时一条都不画。抗锯齿不变 |
| 20 | `elements/img.rs`、`elements/image_cache.rs` | 图片缓存增加不触发加载的 `peek`；显式尺寸图片可选择延迟到可见区域绘制时才解码 | 卡片裁剪范围之外的图片不再预先解码；原始像素、尺寸和动图播放保持不变 |
| 21 | `platform/mac/metal_atlas.rs` | 删除图片时立即移除 tile 索引，再递减所属纹理的引用计数 | 避免共享纹理仍被使用时残留旧索引，导致重复删除或复用失效 tile |
| 22 | `platform/mac/window.rs`、`window.rs` | 窗口释放时退役输入和异步激活回调；回调运行后不再回填已关闭窗口；关闭后忽略排队事件并停止合成拖动计时器；输入／激活错误附带回调上下文 | 避免放映窗口按 Esc／末页点击退出后，迟到的事件再访问已移除窗口（`window not found`） |
| 23 | `window.rs`、`window/prompts.rs` | 按 GPUI 实际字体与换行布局测量 prompt 详情，并以保守 glyph-width 上界保护缺少真实字体度量的平台；超过窗口预算时使用回退卡片，标题和操作区固定，正文在有界视口内滚动；遮罩在正文完成内部滚动后截断滚轮冒泡，阻断背景鼠标按下及左／右键抬起、点击和快捷键传播，Escape 仍取消 | 长兼容性警告不再把标题、取消和保存操作挤出屏幕 |
| 24 | `window/prompts.rs` | 短版和可滚动的回退提示共用阻挡鼠标命中背景的全窗遮罩 | 点击提示按钮或遮罩不再误操作表格等背景内容 |
| 25 | `window.rs`、`elements/div.rs` | 提示请求记下所属元素本帧的 hitbox（`set_tooltip_source`）；`prepaint_tooltip` 先对本帧全部 hitbox 做一次命中测试，所属 hitbox 不再处于悬停（被之后绘制的遮挡层盖住）时，可见性检查按未悬停处理并清掉提示。上游原来只比较鼠标位置和元素的旧边界（源码里的 TODO） | 打开打印预览、全屏放映或模态对话框时，正在显示的功能区提示立即消失，不再留在覆盖层上面 |
| 26 | `platform/test/window.rs` | 测试窗口的 `start_window_move` 改为空操作（原来 `unimplemented!()`） | GPUI 测试可以点击标题栏拖动区域（模态对话框打开时盖在标题栏上的遮挡层） |


## taffy 0.9.0

| 文件 | 改动 | 用途 |
|---|---|---|
| `compute/grid/track_sizing.rs` | 「超出限制」阶段只对受影响的轨道分配空间，增长上限只看 `fit-content()` 参数。这是从 taffy 0.13 移植的修复 | 跨多个 auto 行的合并单元格在 min-content 约束下原来不会撑高这些行 |

## xattr 0.2.3

| 文件 | 改动 | 用途 |
|---|---|---|
| `src/sys/mod.rs` | Linux/Android 下 `ENOATTR` 映射为 `::libc::ENODATA` | 解决现代 libc crate 在 Linux GNU 下没有 `ENOATTR` 常量导致的编译错误 |

## calamine 0.38.0

`src/xls.rs` 的 `PtgStr` 解码将字符串内容中的双引号转义为公式的双双引号，避免 CF 字符串常量在 XLS 重开时被前缀解析器截短。覆盖 BIFF5、BIFF8 压缩／UTF-16 字符串及 Sheet CF 常量往返。

`src/xls.rs` 另保留工作簿公式解码上下文和各表作用域名称标签，公开 `decode_formula_tokens` 供表格适配层解码已校验的 CF token；复用实际 XTI、编码和局部名称，避免另造一个不识别外部表索引的公式 reader。`worksheet_rule_records` 提供筛选／CF／CF12 原始记录（排除嵌入图表等子流），`palette_record` 提供差分颜色表；记录解释及 RefN／AreaN 偏移在仓库适配层处理。

| 文件 | 改动 | 用途 |
|---|---|---|
| `src/xls.rs` | 修正 BIFF8 `PtgRef`/`PtgArea` 的 `ColRelU` 绝对标志；同一工作簿、单一工作表的 BIFF8 `PtgRef3d`/`PtgArea3d` 按 `RgceLoc` 解码行列并经 XTI 的 `itab_first` 找工作表，按需引用/转义工作表名；为 BIFF8 这四种操作数增加最小长度检查。BIFF2–5 解码路径保持上游实现 | 保留 XLS 混合绝对引用、整行/整列引用、中文及含空格/撇号工作表名和单表 3D 引用；不扩展跨工作表范围或外部工作簿引用 |

`src/datatype.rs` 为 `ExcelDateTime` 增加公开的 `is_1904()`：旧格式读入层需要知道序列号的纪元，才能把 1904 日期系统的日期换算到 1900 系统（时长不换算）。

`src/xls.rs` 仅当 PtgNameX 的 XTI 指向 add-in SupBook 且 XTI 的两个 sheet 标记均为 -2 时，解析 AddinUdf 名称；SupBook 需为 ctab=1/cch=0x3A01。ShortXLUnicodeString 只接受合法 compressed ASCII 或 UTF-16 编码，AddinUdf 只恢复带已验证 add-in 来源的 WEEKNUM 名称；PtgName、普通外部工作簿名称和未知 UDF 不按名称文本重解释。来源标记仅保留直接的 PtgNameX operand；该 operand 参与二元或百分号等运算时会清除标记。覆盖 PtgNameX 的 ref/value/array class token，截断 token/非法长度或 flag 不解析。写出端使用 PtgNameX、PtgFuncVar 和最小 add-in SupBook／ExternName／XTI 记录；范围仅为单／双参数单元格公式，CF 与定义名称公式编译仍不支持 WEEKNUM。依据 [AddinUdf](https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-xls/3adbcd79-0922-41cd-9778-ee8f8ce031a4)、[ShortXLUnicodeString](https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-xls/05162858-0ca9-44cb-bb07-a720928f63f8)、[PtgNameX](https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-xls/f9eba5de-1ff6-4d52-9753-f9c1e446c774) 及 SupBook、ExternSheet/XTI、PtgFuncVar、Ftab 规范。此为本仓库内部的有限 XLS 读回路径，未测 Office/WPS 外部互操作。

## 删掉的上游文件

`gpui/examples/image/black-cat-typing.gif`（4.3 MB）只在 `examples/gif_viewer.rs` 和 `examples/opacity.rs` 里用到，这两个示例不参与本项目的构建；为了减小仓库体积删掉了。
