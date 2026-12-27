# PureOffice

一个快速、本地优先的办公套件：文字、表格、演示、PDF、Markdown 在同一个窗口的标签里打开，Fluent 风格的 Ribbon 界面，使用 Rust + GPUI 绘制，面向 macOS 和 Windows。

## 组件与格式

| 组件 | 读写 | 读入（兼容模式） |
|---|---|---|
| 文字 | docx、docm、dotx、dotm、doc、rtf、md、txt | wps、odt、html |
| 表格 | xlsx、xlsm、xltx、xls、csv、tsv | xlsb、et、ods |
| 演示 | pptx、pptm、potx、ppsx、ppt | dps |
| PDF | 阅读、目录、搜索、选择；高亮／下划线／便签／手绘、批注撤销及原生保存；三个组件都能导出 PDF | 扫描件不含 OCR |
| Markdown | md | |

## 特性

- **Markdown HTML 导出**：Markdown 视图的“导出 HTML”命令生成浏览器可打开的 UTF-8 GFM 文档和响应式排版；原始 HTML 按文本转义，CSP 禁止脚本及外部资源加载。图片只允许本地文件和受限栅格 data URI，远程图片会被屏蔽；相对资源以源 Markdown 文件所在目录为基准，即使 HTML 另存到别处。无源文件路径的新建文档无法推断相对资源位置。此功能不是应用内 HTML 预览，导出不会保存或改写 Markdown 文档。可用 `cargo run -p pureoffice_core --example markdown_html -- crates/core/examples/markdown_html.md target/markdown-html.html` 生成示例。

- **透视输出列宽**：自有透视表由根 UI 在新建、重配和刷新时测量输出标签，仅扩展默认宽度列或实际宽度仍匹配自有自动拟合 witness 的列，并与透视操作记入同一撤销历史；XLSX `bestFit` 是该 witness 的持久化来源，保存时仅标记仍匹配的自有列。手动改宽会使 witness 失效；旧文件中没有 `bestFit` 的非默认宽度保持原样，不猜测为自动宽度。普通工作表和外来透视表不会因 `bestFit` 获得拟合权限。UI、图表锚点和内部 PDF 共用模型坐标；纯 sheet engine 不执行字体测量或自动扩宽。参见 [OOXML Column.bestFit](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.spreadsheet.column?view=openxml-3.0.1)；不据此声称外部应用互操作已验证。

- **分页写作**：A4/A3/A5/Letter 纸张，页边距、页眉页脚、页码、首页不同、奇偶页，所见即所得
- **Ribbon 界面**：开始 / 插入 / 页面布局 / 引用 / 审阅 / 视图 六页，样式卡、段落、查找替换、字数统计
- **DOCX 兼容**：标题样式、多级编号、表格（合并/拆分/标题行）、图片、批注、脚注尾注、公式（OMML ↔ LaTeX）、目录域、页码域；已验证内部往返，外部办公软件互操作仍待验证
- **办公组件**：目录窗格、屏幕目录、编辑标记、右键菜单、图片缩放/题注、表格浮动工具条、KaTeX 公式渲染、粘性格式刷
- **文档管理**：首页、六套中文模板、多标签、自动恢复（30s）、最近文件
- **图表与透视**：文字、表格和演示共用的 15 种图表（柱形／条形各含堆积与百分比、折线、面积、饼图、环形、散点、雷达、组合）；图表属性、配色与浮动定位；透视支持多个行列字段、多指标、五种聚合、报告筛选、重编辑、刷新、删除／转值和 XLSX 保存。应用内数值区间分组使用精确十进制边界和自有 manifest v4，外来数值分组仍只读；外来普通／日期透视表不接受新增数值分组，需从源数据新建。日期分组支持 1900 整数日期的年／季度／月、Calendar Days（月-日）层级、自有 Every N days（仅 Days，N=2..32767，非 ISO 周）和自有“日期与时间”分组。Every N 以源 min/max 或固定范围起点锚定闭区间，末桶截到终点、越界进入前后哨兵；自动 min=max 拒绝，跨虚构的 1900-02-29 日期范围拒绝；N>1 使用 manifest v6，原始 date cache／records 不增加派生字段。Calendar Days 使用完整 366 项闰年域和 manifest v5，独立 Days 按月日跨年合并。外来 interval>1 保持只读；外来 Days 仅接受逐项验证的 `MM-DD` 或英文 `d-MMM` 域及安全 raw-cache 映射。
- 自有“日期与时间”分组支持 Hours／Minutes／Seconds，可与 Year／Quarter／Month／Day 组合；严格按真实日期、整秒精度处理，不接受纯时刻（`0 <= serial < 1`）、源值或 bounds 端点落在虚构的 1900-02-29 整天（`60 <= serial < 61`，包括 60.x）、或小数秒；时间范围本身可以跨过虚构的 1900-02-29 日期。仅允许最多一相邻 double ULP 来容纳精确整秒序列号的二进制表示误差，不会把小数秒普遍舍入为整秒。仅时间单位按 clock component 跨日期合并；不是 duration 或任意 N 分钟区间。时间分组使用秒 ticks bounds、严格 v7 manifest，并保留原始源值和 raw cache records；外来时间分组保持只读。小时域为 00–23 加两端 sentinel，分钟／秒域各为 00–59 加两端 sentinel；这些是产品实现边界，不证明 Excel/WPS 互操作。依据：[OpenXML GroupByValues](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.spreadsheet.groupbyvalues?view=openxml-3.0.1)、[VBA Range.Group](https://learn.microsoft.com/en-us/office/vba/api/excel.range.group)、[MS-OI29500 rangePr](https://learn.microsoft.com/ms-my/openspecs/office_standards/ms-oi29500/26ccde01-7f1e-47eb-9973-80dad81e6e0e)。纯时刻、小数秒、手工离散分组和高级透视未完成；未声明 Excel/WPS 分桶互操作。数值 rangePr 的起点、终点、步长与桶边界仍须满足精确十进制往返和相邻可区分限制。
- **表格日期边界**：1904 XLSX/XLSM/XLTX 导入会清除 `workbookPr/@date1904` 标记，并只转换可识别日历格式的数值常量；XLS/ET 在恢复有效 XF 数字格式后执行同类转换，时钟／时长不平移。已有时钟格式单元格接受 24 小时制 `H:M[:S]` 文本并存为数值；越界数字时刻（如 `6:60`）被拒绝，普通文本和显式 apostrophe 文本不转换。固定版 `ironcalc_base 0.9.1` 本地补丁为 1900 serial 0／虚构 serial 60 建立共享序列日期层，并用于日期格式、DATE／DAY／MONTH／YEAR／WEEKDAY／DAYS360、日期文本解析及月／工作日序列路径；依赖 `NaiveDate` 的 ISO 周、DATEDIF／YEARFRAC 与金融算法仍拒绝虚构日期，早期结果未作完整兼容声明。规则依据和边界见 [vendor 补丁记录](vendor/PATCHES.md)。受限 macOS 原生主链已在 [重构进度](docs/RESTRUCTURE.md#10-进度2026-11-09) 记录的构建上通过；未直接测试 Excel/WPS 外部互操作。月份单独格式、图表／透视日期缓存、XLSB/ODS、公式内字面序列号、AM/PM 和 General／elapsed 文本输入等未完成。
- **XLS 日期格式与 WEEKNUM 子集**：XLS 写出以自定义 `FORMAT`／`XF` 保留 `m/d/yyyy`、`m/d/yy` 和 `yyyy-mm-dd`；WEEKNUM 仅支持一或两个参数的单元格公式 add-in 路径，条件格式和定义名称公式仍不支持。`WEEKNUM(60,21)` 可保留公式但结果为 `#NUM!`；ISO 周函数对 serial<61 明确拒绝，早期 ISO 兼容未验证。有限 macOS 原生测试范围与仍未覆盖的外部软件、跨平台及损坏／断电场景见 [重构进度](docs/RESTRUCTURE.md#10-进度2026-11-09)。
- **SmartArt（自有图示）**：支持文字、三套配色及填充／轮廓／阴影；限 1–32 个稳定 ID 节点的增删／重排／parent、normalized frame 与显式连接；支持 Process／Hierarchy／Cycle／List／Grid／Radial／Pyramid，草稿 Apply／Cancel 与 Undo／Redo，写入 PPTX v2 部件并导出内部 PDF。复杂外来图示只读保留；List／Grid／Radial／Pyramid 为自有 `cacheLayoutOnly`，不声明任意复杂 Office/WPS 互操作。受限原生验证与未覆盖边界见[重构进度](docs/RESTRUCTURE.md#10-当前支持范围与验证状态)。
- **艺术字与修订**：自有文字艺术字支持五种变形、效果编辑与 DOCX／DocxXML 往返，空文本仍保留样式。主文档中有效但当前模型不支持的 W14 效果及 preset/custom warp 以命名空间自包含 XML 在 DOCX／DocxXML 往返中保留，并提示其渲染外观可能不同；不承诺对这些外来效果的可视化或编辑保真。PDF 艺术字使用矢量路径并保留单份可搜索文字；倒影以裁剪后的矢量反射组和 128 段透明度近似连续淡出，单段渐变最大误差约 0.00137 opacity。非主文档 story 与 VML 艺术字仍不在此支持范围；外部办公软件互操作未验证。DocxXML 只校验实际建模 TextBox／文字样式中的 WordArt XML，不改变未知 Raw／inline 子树的原样保留路径。修订跟踪限正文段落及单个表格单元格内文字插入／删除；段落结构、格式、对象等不支持的操作在跟踪开启时拒绝并提示。macOS 原生主流程已验收（正文／单元格修订、审阅撤销重做、查找替换同步及 DOCX／PDF／恢复链）；真实 IME composition、单行粘贴和外部办公软件互操作未测。
- **艺术字 PDF 字体兼容**：优先使用系统字形轮廓回退；仍缺字体／字形时，仅该艺术字外观改为红框内可逆的 `U+XXXX` 标量编码（无字体依赖的矢量笔画），原文仍以单份可搜索文字保留，其余内容继续导出。导出／打印／预览会提示降级，不声明该外观保真；无效几何、路径预算及 XML 错误不会被此回退掩盖。
- **文字排版**：字体／字号框、字体颜色与突出显示调色板、清除格式、更改大小写、标题 1–6／引用／代码样式、固定值／最小值行距、段落底纹、插入符号、页面颜色；形状、图表、水印、页面边框、分栏、样式窗格、标尺与制表位、书签、交叉引用、题注、段落边框、表格样式、首字下沉、字符间距、竖排、大纲视图、邮件合并、比较文档、索引、自动更正、中文版式（拼音指南、带圈字符、双行合一）
- **表格编辑**：批注、设置单元格格式（⌘1）、垂直对齐、多关键字排序、分列、删除重复项、工作表移动／复制／隐藏／标签颜色、行高列宽与自适应、插入函数、超链接（⌘K）；格式刷、图片与形状、打印设置（打印区域／标题、页眉页脚、缩放、分页符）、保护工作表／工作簿、分级显示与分类汇总、套用表格格式与单元格样式、公式审核、高级筛选、单变量求解、模拟运算表、迷你图、切片器、拆分窗口、手动计算、分页预览
- **演示编辑**：设计页（幻灯片大小 16:9／4:3／16:10／A4，按比例缩放内容；单页背景色、应用到全部、重置）；切换页（无／切出／淡入／擦除／推进／覆盖／分割／缩放，方向、速度、自动换片、应用到全部）；文字删除线、上下标、突出显示、超链接（放映时单击打开 http/https/mailto）、编号列表、列表级别、行距与段前段后；图片按比例裁剪与重置；幻灯片浏览视图、节（新增／重命名／删除，PPTX 节列表往返）、隐藏幻灯片、循环放映、排练计时；页眉和页脚（日期、页脚文字、随增删移动自动更新的幻灯片编号域）；放映激光笔／画笔（墨迹不保存）；当前幻灯片导出 PNG。新增格式均有 PPTX 往返测试；旧 PPT 不能保存的文字格式和隐藏状态在保存前提示。另有文本框内部分文字格式、字体／段落对话框（上下标基线偏移、字符间距）、查找替换、主题与配色／字体方案、格式刷、批注、强调与路径动画、音视频（macOS 放映时原位播放）、艺术字、竖排文字、选择窗格、参考线／网格与吸附、动作设置、自定义放映、讲义与备注页、缩放定位
- **拼写检查**：文字、表格、演示输入时画波浪线，右键给出建议，审阅 › 校对 › 拼写检查（F7）逐词检查；macOS 用系统拼写词典，其他平台用内置英文词表
- **Markdown 保真**：未编辑保存保留原始字节；源码模式支持复杂语法、查找替换、撤销重做；恢复同时保留源码
- **导出**：DOCX（默认）、PDF（Quartz 直绘）、DocxXML、Markdown、纯文本；PDF 与文字界面共用脚注预留／续页、尾注末页布局，保留可搜索引用与正文；打印走 NSPrintOperation
- **本地优先**：文档在你的磁盘上，无账号、无云端、无追踪

## 构建与运行

图表、透视表及图示的具体支持范围与兼容边界见 [重构进度](docs/RESTRUCTURE.md#10-进度2026-11-09)；内部往返验证不等同于外部办公软件互操作验证。

```sh
# 需要 Rust 1.99+（rust-toolchain.toml 已锁定）、macOS 13+
cargo run --release

# 跑测试
cargo test --release

# 打包 .app（需要 Developer ID 证书做正式分发；adhoc 自用见 scripts/package.sh）
scripts/package.sh
```

## 目录结构

- `src/` —— GPUI 界面（`office/` 外壳+首页，`writer/` 分页写作器，`editor/` 笔记编辑器）
- `crates/core/` —— `pureoffice_core`：文档模型、DocxXML、DOCX / DOC / RTF / ODT、PDF 导出、打印（无 GPUI 依赖）
- `crates/opc/`、`crates/sheet/`、`crates/slides/`、`crates/pdf/`、`crates/spell/` —— OPC 与格式识别、表格、演示、PDF 渲染、拼写检查引擎
- `crates/perf/`、`tools/perf/` —— 引擎和窗口的耗时测量，见 [性能测试](docs/PERFORMANCE.md)
- `src/office/`、`src/ribbon.rs`、`src/fluent.rs` —— 外壳、Ribbon 框架、Fluent token
- `src/sheet/`、`src/slides/`、`src/pdfview/`、`src/mdview/` —— 各组件视图
- `assets/` —— 模板、图标、主题
- `tools/harness/` —— 无头 UI 驱动脚本（FDL_SCRIPT）
- `docs/` —— 架构、格式、里程碑与验收记录

## License

[MIT](LICENSE)。含 quiet.md 的部分代码；图标、IronCalc、hayro、krilla 等第三方部分见 NOTICE。
