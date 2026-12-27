# 架构

自有日期透视输出列宽由根 UI 在创建、配置和刷新路径测量，只增长仍为默认宽度或实际宽度匹配自有自动拟合 witness 的模型列，且与透视操作处于同一 WorkbookHistory 步骤。XLSX `bestFit` 是 witness 的持久化来源；保存仅标记仍匹配 witness 的自有输出列，手动改宽会使 witness 失效。旧文件里没有 `bestFit` 的非默认宽度保持原样、不猜测为自动宽度；普通工作表和外来透视不会从该属性取得拟合权限。UI、图表锚点和内部 PDF 共用模型几何；纯 sheet engine 不执行字体测量或自动列宽。`bestFit` 语义参见 [OOXML Column](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.spreadsheet.column?view=openxml-3.0.1)，不代表已验证外部应用互操作。

本文说明 Markdown 编辑器的文档模型、渲染、撤销与保存边界。五组件的当前支持范围和验证状态以 [RESTRUCTURE.md §10](RESTRUCTURE.md) 为准，避免把阶段记录误作当前缺口。

多组件保存与恢复由 `src/office/mod.rs` 的 `DocView` 协议协调；保存／模态关闭后恢复活动视图焦点的共用策略位于 `src/office/focus.rs`。

演示引擎（`crates/slides`，无 GPUI）把规则表格合并保存为 OOXML 单元格跨度；PPTX `pPr/defRPr` 段落默认字号也由读写路径保留，避免默认字号变化造成表格行框漂移。动画模型及子集边界见 RESTRUCTURE §10。

未知布局 SmartArt 仍作为缓存图形组与原始五个 diagram parts 保留；仅在 `dsp:sp/@modelId` 与 `dgm:pt/@modelId` 一对一、简单文字内容完全一致时开放 1–32 节点的文字编辑。共享 data/drawing parts、`prSet`、`presAssocID`、`presOf`、歧义映射或复杂文字均保持只读并给出原因。布局、连接、节点结构、格式和缓存几何不建模；这一边界由 `crates/slides/src/smartart_ooxml.rs` 的跨度修补实现。

表格外来透视表从标准 XLSX 定义与缓存映射至可编辑模型；删除／转值前先提交待保存的单元格编辑，使首次撤销恢复透视表。无 PureOffice range manifest 的标准分类图表可按其单元格公式刷新；只接受本地工作簿单格／一维引用，且刷新仅替换缓存 XML，保持 `numRef` 类型、公式、扩展、样式和轴不变。`numRef` 数值类别打开时只按缓存点值和原 `formatCode`（缺省按 `General`）格式化，不读取工作表源数据；显式刷新才重读源值，保存／重开前后保持一致。显式属性编辑会规范化未建模样式，但保留名称／类别／数值引用结构及缓存类型；范围重绑会替换原公式绑定。解析支持范围与只读项见 RESTRUCTURE §10。

应用内透视数值区间分组独立于日期分组，基于有界精确十进制边界计算；空起点／终点分别使用源最小值／最大值，普通桶左闭右开且最后桶包含终点，超界值进入哨兵桶。精度、100000 单元格预算超限，或 OOXML rangePr 起点／终点／步长，以及生成桶边界，均须经有限 double 最短往返字符串解析回 ExactDecimal 后与原值相等且相邻边界可区分；否则拒绝；外来普通／日期透视表不接受新增数值分组，须从源数据新建。PureOffice 自有 XLSX manifest v4 记录配置，native cache records 保留原始数值；没有自有 manifest 的外来数值分组仍只读，未据第三方桶结果验证 Excel/WPS 分桶兼容。细节和限制见 RESTRUCTURE §10。

日期透视支持年／季度／月、Calendar Days（月-日）层级、自有透视表 Every N days（仅 `units=[Days]`、N=2..32767）及自有“日期与时间”组。Every N 以源 min/max 或固定范围 S 为锚点，按闭区间 `[S+kN, min(S+(k+1)N-1,E)]` 分桶；要求 S<E，自动 min=max 与跨虚构 serial 60 的范围拒绝。N>1 使用 manifest v6 和 `rangePr groupInterval=N`；v3/v5 与 v4 形状保持不变。Calendar Days 使用完整 366 项 `MM-DD` 域加 bounds 哨兵，独立 Days 按月日合并年份，自有配置使用 v5。时间组按秒精度验证真实日期序列值（`1 <= serial < MAX_DATE_SERIAL+1`，拒绝 serial 60、纯时刻及小数秒）；支持 Hours、Minutes、Seconds 与年／季度／月／日组合，时间分量在未选择日历单位时跨日期合并，不是 duration 或任意 N 分钟区间。时间 bounds 使用明确的秒 ticks，要求 S<E；自有含时间单位的配置使用严格 manifest v7，raw date sharedItems 与 cache records 保留原始日期／整秒时间，不添加派生记录字段。外来时间分组仍只读，未知或损坏 manifest fail-closed 并保留 opaque parts。小时域含 24 项与前后 sentinel，分钟／秒域各含 60 项与 sentinel；这些是本地分组域，不构成外部互操作承诺。纯时刻 serial 0..1、小数秒及 Excel/WPS 分桶互操作不支持／未验证。参考 [OpenXML `GroupByValues`](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.spreadsheet.groupbyvalues?view=openxml-3.0.1)、[VBA `Range.Group`](https://learn.microsoft.com/en-us/office/vba/api/excel.range.group) 与 [MS-OI29500 `rangePr`](https://learn.microsoft.com/ms-my/openspecs/office_standards/ms-oi29500/26ccde01-7f1e-47eb-9973-80dad81e6e0e)。外来 Days 仍仅在域顺序、午夜边界、auto flags、interval absent 或 1 及 raw 映射均可验证时可编辑；外来 interval>1 保持只读，未知 locale／caption、custom domain 或 malformed layout 保留只读。详见 RESTRUCTURE §10。

表格 1904 日期转换是有限的导入路径：XLSX 系列验证并从保存用包中清除 `workbookPr/@date1904`，只平移可识别日历格式的数值常量；XLS/ET 在恢复有效 XF 数字格式后按同一规则转换，时钟和时长不平移。XF 数字格式继承只按 CellXF 的 `fAtrNum` 与有效父 StyleXF 数字格式字段解析，不代表其他 `fAtr*` 字段均已实现。已有时钟格式单元格接受 24 小时制 `H:M[:S]` 输入为数值时刻；越界数字时刻（如 `6:60`）被拒绝，普通文本与 apostrophe 文本不转换；AM/PM、General／elapsed 文本不在此范围。仓库固定版 `ironcalc_base 0.9.1` 补丁将 1900 serial 0／虚构 serial 60 保存在共享序列日期层，并迁移日期显示、基础日期公式、日期文本解析和序列月／工作日路径；ISO WEEKNUM type 21 与 ISOWEEKNUM 对 serial<61 明确拒绝，DATEDIF／YEARFRAC 与金融算法不声明完整支持早期 serial 或虚构日期。该规则参考 Microsoft 1900 闰年说明与第三方 Pearson 兼容说明，未直接实测 Excel/WPS；受限 macOS 原生主链的构建及场景见 RESTRUCTURE §10，不外推为外部办公软件互操作。具体证据、测试与边界见 `vendor/PATCHES.md`。月份单独格式、公式内字面序列号、图表／透视日期缓存及 XLSB/ODS 均不宣称完成，验收状态见 RESTRUCTURE §10。

这些显式日期格式（`m/d/yyyy`、`m/d/yy`、`yyyy-mm-dd`）使用自定义 `FORMAT`／`XF`，避免斜杠日期格式折叠到内置 14；WEEKNUM 的 BIFF add-in 编码仅覆盖一或两个参数的单元格公式，不支持条件格式或定义名称。ISO WEEKNUM type 21 与 ISOWEEKNUM 对 serial<61 明确返回 `#NUM!`；早期 ISO 语义与虚构日期的金融兼容仍未验证。最新 macOS 原生日期/WEEKNUM 主链及未测范围见 RESTRUCTURE §10；没有据此宣称真实 Excel/WPS 或跨平台互操作。

## 套件总览

```
src/office/   OfficeWindow：标签（Doc 句柄）、标题栏与命令搜索、首页、Backstage、状态栏
  ├─ handle.rs   DocHandle：每个组件的 Entity<V: DocView> 的对象安全句柄；`load` 读文件（任何线程），`show` 建视图（主线程）
  ├─ opening.rs  在后台依次打开文件，慢的显示「正在打开」和取消
  └─ strip.rs    标题栏、Ribbon、状态栏各是一个缓存的视图，显示的内容没变就沿用上一帧
src/ribbon.rs 数据驱动 Ribbon（Tab → Group → Ctl → Cmd），经典/简化、按宽度收缩
src/fluent.rs 外壳 token、组件主题色、Fluent 图标
src/writer/   文字（分页）     ← crates/core：docx / doc / rtf / odt / DocxXML，pdf 导出
src/sheet/    表格             ← crates/sheet：IronCalc + xlsx 部件保留 / csv / xls
src/slides/   演示             ← crates/slides：pptx 模型与读写、ppt
src/pdfview/  PDF 阅读         ← crates/pdf：hayro 渲染
src/mdview/   Markdown         ← editor::Editor（下文的块编辑器）+ core::markdown
src/export_pdf.rs  表格、演示 → core::pdf 绘制指令 → Quartz（macOS）/ krilla（其他平台）
crates/opc/   OPC 包、sniff 格式识别、cfb_read 容错复合文档读取（所有引擎共用）
src/spell/    拼写检查的波浪线、右键建议、拼写检查对话框 ← crates/spell：分词、内置词表、用户词典（macOS 先问 NSSpellChecker），见 docs/spell.md
```

Writer 自身的修订跟踪在无 GPUI 的 `crates/core` 编辑内核中实现；文字的插入／删除、回车和合并段落、粘贴或插入的多段文字、列表、表格、图片和分隔线，以及跨段、跨单元格的删除和替换都有记录，供审阅、撤销和重做。行内对象的修改不建模，跟踪开启时由编辑入口拒绝并提示；这不是对所有外来修订类型的完整支持。整段内容的修订在 `crates/core/src/editor/revise.rs`，删除在同一目录的 `erase.rs`：段落末尾（图片、分隔线和分页符则是它自己）是不是新的或已删除，记在 `Block::paragraph_mark`，整个表格看每一行的 `row_revisions`；**一次粘贴或一次删除里的文字、段落末尾和表格用同一个编号、作者和时间**，审阅时是一条，一起接受或拒绝。接受删除后，合并成的一段用最后一段的格式（和 Word 一样，不开修订时用第一段的）；单元格、高亮块、分栏之间不合并段落。改动这里以后，用 `FDL_FUZZ_SEEDS=2000 cargo test --release random_tracked` 多跑一些：它随机编辑后逐条或全部拒绝，结果必须和开始时一样，存成 docx 再打开也一样。DOCX 用 `w:trackRevisions` 和 `w:docVars` 中的 `PureOffice.RevisionAuthor` 保存本地设置，缺少该变量时使用本地默认作者；外来修订的作者不会覆盖本地设置。核心和格式往返有自动化覆盖；本批 macOS 原生主流程已验收，真实 IME composition、单行粘贴和外部办公软件互操作未测。

打开文件：`opening.rs` 在后台线程上调用 `handle::load`：`DocOpen::family()` 用 `sniff` 判断组件，再由各组件的 `…File::read` 读完并解析；回到主线程后 `handle::show` 用结果建视图。**解析只写在 `read` 里**，`from_file` 不再读盘。几个文件按顺序打开；卡片上的「取消」只跳过正在读的这个，⌘W 连同排队的一起取消。保存：视图按目标扩展名选写出器；兼容模式（只能读入的格式）不绑定路径，保存时另存为新格式。

xlsx 的工作表 XML 几乎全是单元格，而筛选、打印、图表、批注等功能只读写单元格以外的部分（`crates/sheet/src/cells.rs`）。打开时，引擎读完后先把各表的单元格从 `Package` 里拿开（`Aside`），这些功能读完再放回；写法少见的表不拿开。保存时，引擎写出的行单独放在 `Rows` 里，`Workbook::package` 的各步骤看到的 `sheetData` 是空的，最后才放进去。**新增的保存步骤如果要读写单元格，先调用 `rows.put(pkg, part)`**，分级显示、单元格锁定和模拟运算表就是这样做的。测试版本里每次打开和保存都会再用完整的 XML 做一遍，两次结果必须相同。

表格改动后只计算受影响的公式（`vendor/ironcalc_base` 的 `dependencies.rs`、`incremental.rs`），依赖从公式文字里的引用得出；数组、循环引用和增删行列等情形退回全部重算，见 vendor/PATCHES.md。F9 用 `evaluate_all()`。**新增每次都要重算的函数时，把它加进 `dependencies.rs` 的 `always_runs`。** 撤销历史（`crates/sheet/src/history.rs`）按每 1024 行一块保存，没变的块在各步之间共用。状态栏统计和查找由 `src/sheet/scans.rs` 在主线程上每次只做 4 ms，中间让出去画界面；`Workbook::content_key` 的数没变就不重算。

演示的幻灯片放在 `Shared` 里（`crates/slides/src/shared.rs`），`Package` 的各个部件是 `Arc`：复制演示文稿只复制指针，第一次修改时才复制那一张，所以撤销历史、保存和自动备份的副本都很便宜。

文字／表格／演示的文件保存先经过 `src/compatibility.rs`：各引擎生成 GPUI-free 的 `opc::compatibility::Report`，已知损失须显式确认，阻止项不可绕过；取消不修改文件、路径或 dirty。等待期间拒绝重复保存，确认前重算报告，变化则重新询问，最后原子写入。五个组件的写入都在后台进行（`src/saving.rs`）：主线程只用 `copy_to_save` 复制文档，写完才标为已保存；复制之后的修改仍算未保存，期间再次保存和另存为依次排队，关闭标签、窗口和退出等写盘结束。报告只覆盖已识别的损失，不是完整保真保证。XLSM／PPTM 恢复包使用对应宏类型，恢复校验与表格读回按内容识别；成功恢复不绑定原路径，成功保存后才清理恢复记录。

XLS 值／公式读入由 `legacy.rs` 经 vendored calamine 完成，样式由 `xls_styles.rs` 补读；`xls_formula.rs` 将支持的公式编译为 BIFF8 token。整轴限定在 XLS 的 65536×256 边界；区域坐标和各轴相对标志分别归一化，跨表 token 通过 XTI 解析。calamine 的 BIFF8 补丁不替代 `swap_gt` 比较运算纠正，也不扩展多表跨度／外部工作簿。导出空值且有效样式索引为 0 的坐标时不发 BLANK，避免把默认字体差异扩散为整个使用矩形的显式格式；非默认单元格／行／列样式仍经过原格式路径。

BIFF8 样式使用标准 FONT 索引承载字体名／族／字号及粗体、斜体、下划线、删除线，并使用标准 cell-XF 属性位；XF15 默认样式在原始值／公式读入后安装，并同步到引号数字文本导入时生成的 XF。只有精确匹配冻结旧版 PureOffice 特征时才采用旧字体／XF 解释，数字格式字面大小写保留。XLS 行高通过稀疏 ROW 记录写出数据行及显式自定义／隐藏／空行元数据，读入后直接安装行属性；表格渲染中的 wrap 与纵向对齐独立处理。

`xls.rs` 从默认及有效引用样式构造确定性的共享 56 色 BIFF8 调色板，写出字体、纯色填充、基本边框颜色、九种模型边框样式和对角线元数据；主题／tint 转为当前 RGB 外观，`None` 保持字体自动色、无填充和可见自动边框的不同语义，非法颜色或超过 56 色阻止 XLS 保存。`xls_styles.rs` 分离固定内建色和可变调色板并读取对角线；非实心填充仍为既有前景色近似。仓库内 `preserve.rs` 适配 XLSX 标准 `diagonalUp`／`diagonalDown` 与规范边框名称，同时读取先前的小写拼写，不改 vendor。

界面 border canvas 和表格 PDF 共用 GPUI-free 的 `src/sheet/borders.rs`，把九种样式展开为实线段，保留双线间隙、上下对角线及普通／合并格的视口边界；`slantDashDot` 采用中等 dash-dot 近似。先裁取可见区间再展开图案，避免为离屏点线创建大量元素。合并对角线用锚点的完整区域，周边保留各格样式。表格 PDF 同时输出纯色填充、字体颜色、边框和合并区域，并处理隐藏行列、缩放、分页裁切与网格开关。XLS 的 `legacy.rs` 在 XF 绘制后恢复 calamine 读出的合并元数据，清空覆盖格内容但保留样式，避免调用会重铺样式的合并编辑 API；`xls.rs` 每 1026 个合并区写一条 MERGEDCELLS，合并格直接序列化模型中的 XF 样式，不把相邻格的显示边框写成内部边。

macOS 原生已验证 50%／100%／200% 缩放、Ribbon 编辑／撤销、XLSX／XLS／XLS→XLSX 新进程读回及应用内 PDF。超过 1026 个合并区仅有引擎回归，未做原生验收；图案／渐变填充仍不支持完整模型绘制。此范围不证明 Office/WPS 互操作、Windows/Linux 实机、GPU 根因或整体旧格式完成。

表格网格与 PDF 共用无 GPUI 的文本断行 helper：词边界、中日韩字符及长词字素回退，分别由 GPUI shaping 和 PDF 测量提供宽度。网格在普通／合并区域内显式逐行定位，保持横向及整块纵向对齐和裁切，未换行值仍为单行；编辑器、公式栏与命中区域不变。表格 PDF 传递字体族、字号、粗斜体、下划线、删除线和颜色，并处理换行、纵向对齐及单元格／合并格／分页带裁切。PDF reader 采用 ActualText 修复 Quartz 共享中日韩字形的搜索歧义，不做部首归一化；portable 按已安装字体族、粗斜体及逐字回退解析字体，只有自动化回归，未原生验收。macOS 原生覆盖 50%／100%／200%、编辑 Undo/Redo、PDF 搜索及新进程读回；跨页带裁切仅自动化覆盖，外部软件和其他平台未验证。

DOC 批注的标准 PLC、作者／bookmark／日期二进制结构集中在 `crates/core/src/doc_comments.rs`；reader 保留冻结旧版结构的兼容分支，writer 在正文 flatten 后插入 reference 并统一调整段落、脚注、尾注和范围 CP。UI 的批注导航仍使用原块／字节范围，定位单元格时映射到外层表格的分页位置，不能把精确文字选区改成整单元格编辑选区。DOCX 批注按真实段落及显式换行读入，不用 `text_all().trim()` 拼接正文。


PureOffice 是一个单进程 GPUI 应用（Rust，约 4 万行）。一篇文档在内存里是一棵 block 树（`model.rs`），在磁盘上是一份 DocxXML 文件（`docxml.rs`）。编辑器把这棵树画成一个虚拟化列表。

仓库是一个 Cargo workspace，分两个 crate：

- **`crates/core`（`pureoffice_core`，约 1 万行）**：文档引擎。包括模型、DocxXML、编辑内核和撤销、磁盘上的文档库、Markdown / HTML 导入和 Markdown 导出。它不依赖 GPUI，可以单独编译和测试（`cargo test -p pureoffice_core`），fuzzer 也在这里。
- **根 crate（`pureoffice`）**：GPUI 应用，即窗口、视图、渲染、菜单和浮层。`main.rs` 把 `pureoffice_core` 的模块重新导出到 crate 根，`editor/mod.rs` 重新导出 `editor::core` 和 `editor::table_ops`，所以应用里仍然写 `crate::model`、`super::core`。

依赖只能从应用指向 core。core 里的模块只引用 core 里的模块。

```
main.rs ─ 窗口
  └─ app.rs  Workspace（窗口根视图）
       ├─ store.rs        文档库：docs/*.xml + index.json（见 FORMAT.md）           [core]
       ├─ sidebar / home / search / trash / tree / docmenu / docinfo / modes
       └─ editor::Editor（view.rs）   打开的那篇文档
            └─ editor::Core（core.rs） 文档 + 选区 + 撤销栈                        [core]
```

## 分层

| 层 | 文件 | 职责 | 规则 |
|---|---|---|---|
| 模型 | `model.rs` | `Document` / `Block` / `BlockKind` / `RichText`（文本 + 样式 run）/ 行内对象 `Inline { kind, xml }` | 纯数据。`BlockKind::nests()` 决定哪些 block 能有子级 |
| 格式 | `docxml.rs` | DocxXML ⇄ `Document` | 未知元素原样保留为 `Raw`；行内对象保留原文、读入时解析一次类型；写出的格式稳定，见 FORMAT.md |
| 编辑内核 | `editor/core.rs`、`editor/table_ops.rs` | 所有改文档的操作：输入、删除、合并、缩进、转换、拖动、表格、折叠、行内对象、撤销 | 在 `pureoffice_core` 里，不碰 GPUI，能直接单测和 fuzz |
| 编辑视图 | `editor/view.rs` + 其余 `editor/*` | 键鼠事件 → Core 调用；浮层、菜单、各 block 的交互 | 改文档只经过 Core（下文） |
| 渲染 | `editor/render.rs`、`editor/text.rs` | block → GPUI 元素；`text.rs` 是自绘富文本元素 | 只读文档 |
| 应用 | `app.rs` 等顶层模块 | 侧栏、主页、搜索、回收站、文档树、导入导出、打印 | 通过 `Store` 读写磁盘 |

## 编辑流程

一次编辑的顺序是固定的：

1. 视图收到事件，调用 `core.checkpoint(kind)`。它记一个撤销快照，把 `generation` 加一，并置 `dirty`。连续输入（同一 block、相邻两次间隔不到 700ms）合成一步。
2. 调用 Core 的操作方法修改 `core.doc` / `core.sel`。
3. 调用 `Editor::changed()`：
   - 先 `core.reveal_caret()`：如果选区（或块选区）两端被折叠藏起来了，就展开把它藏起来的标题或列表项；
   - 有改动时发 `EditorEvent::Changed`，同时刷新查找结果、斜杠菜单和 @ 面板。
4. `Workspace` 收到 `Changed` 后调用 `schedule_save`，500ms 后 `flush()` 写盘。写盘失败时改动保持未保存，顶栏显示错误，切换文档、新建、退出前会询问。保存失败对话框支持重试、重新载入磁盘内容、另存恢复副本；重新载入同时重置编辑器及同文档窗口的状态。退出检查所有窗口，处理单个冲突后重新检查，仍有冲突时不会退出。系统退出阶段仍保存失败的正文存入本地应用数据目录的 `pureoffice/recovery/<文档库标识>/`，下次打开同一文档库时恢复为新文档，不覆盖磁盘原版。

Core 的不变量由 `crates/core/src/editor/fuzz_tests.rs` 在每一步随机编辑后检查：

- 选区落在可见的光标停靠点上，两端在同一作用域（同一单元格或正文）；
- block id 唯一，run 不越界、不重叠；行内对象的 run 里只有 U+FFFC；
- 分栏比例和为 1，表格的合并格不重叠；
- 只有 `nests()` 的 block 和容器（引用、高亮块、分栏、列）有子级；
- 代码块里没有样式和行内对象；
- 存盘再读回结果不变；
- 撤销到底再重做到头，回到同一状态。

### 直接修改的例外

结构性修改（增删、移动 block，合并、拆分文本）全部在 Core 里。少数**只改单个 block 属性**的地方仍在视图模块里通过 `core.block_mut(id)` 直接写，前后同样是 `checkpoint` / `changed`：

- 图片尺寸、裁剪、描述（`image.rs`）
- 倒计时设置（`countdown.rs`）
- 代码块名称（`caption.rs`）
- 图标、封面（`cover.rs`）
- 标题重命名（`view.rs`）
- 若干勾选、折叠切换（`view.rs`、`render.rs`）

它们不改树结构，所以不会破坏上面的不变量。新增的结构性操作一律写进 Core，并在 fuzzer 的 `step` 里加一种随机操作。

## 撤销

- 每一步是整篇 `Document` 的快照（`Snapshot`），存在 `VecDeque` 里。`Block` 是写时复制的 `Arc`（`model.rs`），没改的 block 在各步之间共用，一步只多占改动的部分。上限是 500 步，并且约 256MB；文档再长也至少保留 20 步。
- 两个版本之间改了哪些 block，由 `changes.rs` 按指针比较得出，不读文字。**只在内容真的变化时才写 block**：给字段赋同样的值也会复制它，让它被当成改过。
- 文档图标和折叠状态不进历史：撤销和重做时，`keep_outside_history` 保留它们当前的值。
- `generation` 在每次改动（包括折叠）时递增。渲染缓存、目录、字数统计都靠它判断是否需要重算。

长文档每一步仍要复制顶层 block 的指针，2 万段约 0.3 ms。各组件的实测数字和口径见 [PERFORMANCE.md](PERFORMANCE.md)。

## 渲染与虚拟化

- 页面是一个 GPUI `List`。条目依次是：标题区（`Item::Header`）、每个可见的顶层 block、`Item::Below`（引用列表）。
- 文本、标题、列表这类 block 的子级各自成一行（`flattens`）。容器类 block 的子级画在容器那一行里面。
- `sync_items` 给每一行算一个 key，即 `hash_block`。它和上一帧的 key 比较，只 `splice` 前后缀之外变化的区间，所以只有变化的行重新测量高度。
- `hash_block` 对文本只取长度。原因：列表每帧都会重新测量可见行，同长度的修改（比如对整段 ⌘B）最多让屏幕外某一行的缓存高度暂时过期。对文本本身做哈希，在百万字文档上每次按键要多花约 3ms。实测记录在 `render.rs` 的注释里。
- 滚动条用 vendor GPUI 新增的 `ListState::estimated_scroll_metrics`：没量过的行按平均行高估算（见 vendor/PATCHES.md）。

### 文字组件的分页

- `src/writer/layout.rs` 只测量：每个顶层 block 得到一份 `Laid`（断行、高度、脚注等）。`flow.rs` 把它们放到页上，并记住每一页从哪里开始（`Start`）。
- 每次改动后只测量改过的 block，从它所在的页开始重新放，直到某一页的起点和原来一样，后面的页原样保留。会影响更后面的变化（公式和脚注编号、目录高度、图片文件）先变成那些 block 自己的改动，再开始放。增删或移动分节符、改纸张、页边距和分栏时全部重新放。
- 列表编号只看相邻的同级项（`layout::items`，和 `core::ordered_number`、各种导出格式一致）：连着的有序项依次加一，中间隔了别的 block 就重新从 1 数，要接着数就在 `seq` 里写明。编号列的宽度由同一列表里最宽的编号决定。改动后只改写这个列表后面各项的编号文字，位数变了才重新测量整个列表。表格单元格里的段落由 `layout::cell_paras` 展开（含嵌套项和编号），测量、屏幕和 PDF 都用它。单元格里的表格由 `lay_table`、`table_el`（屏幕）和 `paint_table`（PDF）递归处理，图片、图表、文本框和分隔线（`layout::is_box`）也在这里测量和绘制。
- 表格从当前位置开始放，放不下的行到下一页（`Chunk.cuts` 是可以断开的位置，`Placed.part` 是这一页上的那一段）。放得进一页的行不拆开，合并的单元格不拆开行；比一页还高的行在两行文字之间断开。标题行在每一页重复，重复的部分（`Placed.again`）不能点击和选中。
- 单元格里的点击、拖选、方向键、Tab 和多选单元格的命令在 `src/writer/cells.rs`。点击和拖选用画出来的行（`LineHit`）定位，竖排单元格每列一个、`down` 为真；拖到别的单元格才变成单元格选区（`cell_sel`），没有选中单元格时，单元格命令作用于光标所在的那一个。
- 复制、剪切和粘贴在 `src/writer/clip.rs`。复制时同时放上纯文本、DocxXML 和 HTML；粘贴时依次取 DocxXML、HTML、RTF、图片、纯文本，纯文本不当作 Markdown。文档里的图片都放在应用数据目录的 `assets`（`media_root()`），不放进文档库；导出时两处都找（`store::own_file`），因为以前插入的图片在文档库里。
- 引用和高亮块自己不占行。里面每一段记着外面的 `Frame`，`Page::frames`（正文）和 `layout::cell_frames`（单元格）据此算出每一页上竖线、底色和图标的位置，屏幕和 PDF 都用它。
- docx 里没有框线的表格带 `table_style::PLAIN` 样式，显示、打印和保存时都不画线。分栏写成这样的单行表格；导入文档库时（`ImportOptions::columns`）读回分栏，在文字组件里仍是表格，因为页面排版还不能把分栏并排放。
- 长文档分段排：打开时先排约 64 KB 文字，之后每帧花约 8 ms 排下一段，期间 `pages_stale` 为真。**要用到全部页的功能先调用 `all_pages`**（导出、打印、字数统计、交叉引用）。
- `flow_tests.rs` 在随机编辑的每一步，把结果和从头排版逐页比较（`PURE_LAYOUT_SEEDS=0..2000` 可以加大次数）。

## 内存与缓存

- 文档图片使用共享缓存，保护各窗口仍在显示的图片。离屏解码缓存超过 64 MiB 时优先淘汰最久未使用的项，其余离屏项在 30 秒后回收；每 2 秒检查一次，同时清理 GPU 图集。最多并发解码两张图片，已失效的排队请求跳过解码。原图不降采样，动图仍保留原有解码与播放方式。
- 已指定宽高的图片到实际可见绘制时才启动加载，避免首页卡片被裁剪的正文图片提前解码。首页文档预览最多缓存最近使用的 128 篇。
- 全文搜索的纯文本通过 `Arc<str>` 在解析缓存、窗口列表和文件历史间共享。切换文档前保存成功、且没有其他窗口使用旧文档时，释放旧文档的完整 XML 冲突检测基线；重新打开时重新建立基线。
- Metal / DirectX 的路径中间纹理按需创建，在后续无路径帧中回收。Apple GPU 的多重采样使用片上内存，保持抗锯齿采样数不变。

## 模块地图

文档引擎（`crates/core/src/`）：

| 模块 | 内容 |
|---|---|
| `model.rs` | 文档模型，包括行内对象类型、`display_title` |
| `docxml.rs` | DocxXML 解析与序列化；`to_inline` 构造行内对象 |
| `store.rs` | 文档库读写、索引恢复、回收站、设置；`image_path` |
| `changes.rs` | 两个版本的 block 列表之间的差异；按 block 缓存算出来的东西（`PerBlock`） |
| `paste.rs` | HTML / Markdown → block（粘贴和导入共用）。`html_to_blocks` 只留笔记能显示的格式，`html_to_rich` 留下字体、字号、颜色、缩进等全部格式（文字组件） |
| `clip.rs` | 复制的内容 → 给别的应用的纯文本和 HTML |
| `markdown.rs` | 导出 Markdown |
| `lang.rs` | 代码语言表 |
| `palette.rs` | 文字色、背景色、高亮块色板（RGBA，不依赖 GPUI；`theme.rs` 转成 GPUI 颜色） |
| `time.rs` | 日期换算、本地时区、当前时间 |
| `editor/core.rs` | 编辑内核 |
| `editor/table_ops.rs` | 表格操作和单元格选区（`CellSel`） |
| `editor/clip.rs` | 文字组件的复制（`copied`）和粘贴（`paste_doc`、`paste_lines`）：选中的那部分文档树、批注、样式和编号 |
| `editor/fuzz_tests.rs` | 随机编辑 fuzzer |

应用顶层（`src/`）：

| 模块 | 内容 |
|---|---|
| `main.rs` | 入口；`FDL_SCRIPT` 脚本模式（仅 `devtools` 特性）；重新导出 `pureoffice_core` 的模块 |
| `guides.rs` | 文档库是空的时放入内置的「开始指南」（只放一次） |
| `app.rs` | `Workspace`：两栏窗口、打开 / 新建 / 保存 / 删除、保存状态、提醒调度 |
| `html.rs` / `printing.rs` / `transfer.rs` | 导出 HTML / PDF、打印、导入导出的界面 |
| `clipboard.rs` | 剪贴板（`Clip`：纯文本、自己的 DocxXML、HTML、RTF、图片）的读写，以及脚本模式的模拟剪贴板 |
| `sidebar.rs` / `tree.rs` | 左栏与文档树（子文档、移动到） |
| `home.rs` / `trash.rs` | 主页、回收站 |
| `search.rs` | 搜索弹窗、高级搜索 |
| `docmenu.rs` / `docinfo.rs` / `modes.rs` | 「…」菜单、文档信息、编辑 / 阅读切换和快捷键面板 |
| `theme.rs` | 设计 token：`craft` 色阶、语义颜色 `Theme::*`、命名颜色的显示色、阴影 `shadow_*`、字阶、笔记面板尺寸 |
| `ui.rs` / `input.rs` | 共用小部件（菜单外壳、菜单行、白色药丸按钮、提示、Toast）、单行输入框 |
| `highlight.rs` | 代码高亮 |
| `assets.rs` | 编进二进制的图标、字体、封面图库 |
| `devtools.rs` | 脚本驱动，只在 `--features devtools` 构建里编入（见 tools/harness/README.md） |

编辑器（`src/editor/`）：

| 模块 | 内容 |
|---|---|
| `view.rs` | `Editor` 实体：状态、键鼠处理、`changed()` |
| `keymap.rs` / `menus.rs` | 快捷键绑定、斜杠菜单和转换菜单的数据 |
| `render.rs` / `text.rs` | 页面渲染、富文本元素 |
| `field.rs` | 多行输入框（Markdown 源码）的排版：逐行保存，只重排改动的行 |
| `overlays.rs` | 手柄、斜杠 / + 菜单、块菜单、浮动工具栏 |
| `drag.rs` / `gap.rs` | 拖动 block、点击 block 间隙 |
| `table.rs` / `grid.rs` | 表格（界面部分；操作在 core 的 `table_ops.rs`）、分栏 |
| `image.rs` / `file.rs` / `cover.rs` | 图片、视频或文件、图标与封面 |
| `math.rs` | 公式（katex-rs 生成 HTML，再自行排版） |
| `link.rs` / `links.rs` | 链接面板与卡片；@文档 与引用列表 |
| `button.rs` / `countdown.rs` / `reminder.rs` / `subpages.rs` | 按钮、倒计时、日期提醒、子页面列表 |
| `emoji.rs` / `emoji_picker.rs` | 表情数据与面板 |
| `catalogue.rs` / `find.rs` / `reading.rs` / `scrollbar.rs` / `caption.rs` | 目录、查找替换、阅读模式与信息行、滚动条、代码块名和图片描述 |

## 界面语言

界面支持简体中文与英文，偏好保存在 `Preferences::english`。静态文案使用 `settings::text` / `label` 的统一映射，成对文案使用 `settings::tr`，带参数的文案使用 `localized_format!`。菜单表保留稳定的原始标签，在显示时翻译；搜索同时匹配英文标签与原有关键词。输入框保留原始 placeholder，在渲染时翻译，切换语言时刷新所有窗口。

用户标题、正文、附件名和已保存的按钮文字不作为翻译键；只有空标题等界面默认值随语言变化。Core 的存储诊断在应用层用已知模板翻译，保留路径、文档 ID 和系统错误原文，文档引擎不依赖界面语言。语言回归检查覆盖界面翻译键、菜单表、日期提醒，以及用户内容和诊断参数的保留。

## 文件夹与文件操作撤销

文件夹是索引中的 `Meta::folder` 条目，只允许文件夹作为父级。Core 的 `store/folders.rs` 负责旧树迁移、层级校验和同级排序；应用的 `folders.rs`、`sidebar_drag.rs`、`home_folder.rs` 负责文件夹页面、拖拽和动画。

新建、复制、重命名、移动、删除和恢复的撤销与文档正文撤销分开。存储层在写锁内记录实际成功的文件操作，避免将其他实例的变化纳入当前操作；异步拖拽落盘后用实际记录替换预览记录。撤销前检查文件状态和层级，正文读自当前磁盘，不恢复旧正文快照。管理操作修改标题时同步修正编辑器及其历史快照中的光标边界。
