# 重构方案：Office 365 风格的多组件套件

> 状态：方案草稿，未动代码。日期 2026-11-08。
> 已定的前提：先做外壳再逐个做组件；xlsx / pptx 要求读写往返；macOS 与 Windows 同步支持；原笔记编辑器改造成 Markdown 组件，去掉独立的笔记库窗口。

## 1. 目标

一个窗口、一排标签，标签里可以混开五种文档：文字（docx）、表格（xlsx）、演示（pptx）、PDF、Markdown。视觉走 Office 365（Fluent 2）的路子：标题栏内嵌搜索框和快速访问工具栏，Ribbon 可以在完整和简化（单行）两种形态之间切换，「文件」进入 Backstage 全屏页，每个组件有自己的主题色。交互上参考 WPS：统一的首页和「新建」页按文档类型分区，不同类型的文档共用一排标签，最近文件跨类型列在一起。

功能对齐 Office 是长期方向，每个组件先定一个够用的范围（见第 5 节），之后按使用频率逐步加深。

## 2. 现状和需要改的地方

**外壳已经有可用的接缝。** `src/office/mod.rs` 的 `DocView` trait 把标签、保存、备份、状态栏和 Ribbon 都抽象好了，这部分设计可以保留。问题在于 `OfficeWindow<D: DocView>` 是单一类型参数，一个窗口只能装一种视图；`DocView::open` 返回 `Self`，trait 也不是对象安全的。

**Ribbon 是手写的。** `src/writer/ribbon.rs` 直接在渲染函数里拼按钮，命令状态（是否可用、是否按下）散在 `WriterView` 里。再加三个组件的话，每个都手写一遍不可行。

**平台相关代码集中在几处。** 带 `cfg(target_os = "macos")` 的文件有 15 个，影响最大的是 `crates/core/src/pdf.rs`（Quartz 直绘 PDF）和 `print.rs`（NSPrintOperation），这两块在 Windows 上没有对应实现。其余（剪贴板、更新、日志、原生标题栏）多数已经有回退分支，需要逐个确认。

**文档模型只有一种。** `pureoffice_core` 的 block 树适合文字和 Markdown，表格和演示需要全新的模型。

**笔记库和项目目录冲突。** 默认文档库是 `~/Documents/PureOffice`，和当前源码目录重合。这个问题在动手之前先解决（P0）。

## 3. 目标架构

### 3.1 crate 划分

```
crates/
  opc/        OPC 容器：zip、[Content_Types]、_rels、未知部件透传；DrawingML 共用部分（主题、颜色、形状几何、图片）
  core/       文字 + Markdown 引擎（现有 pureoffice_core，docx 读写改为依赖 opc）
  sheet/      表格：计算引擎封装、单元格样式、合并、冻结、筛选，xlsx 读写
  slides/     演示：幻灯片 / 版式 / 母版模型、形状树，pptx 读写
  pdf/        PDF：阅读（渲染、文本层、批注）和导出（跨平台）
  layout/     共用排版：文本测量接口、分页、导出 PDF 时的绘制指令
src/
  shell/      窗口、标签、首页、Backstage、标题栏、状态栏（由 office/ 改造）
  ribbon/     数据驱动的 Ribbon 框架和命令注册
  widgets/    颜色选择、字体选择、对话框外壳、查找栏、批注窗格等共用部件
  writer/  sheet/  slides/  pdfview/  markdown/    各组件的视图
```

依赖方向保持现有规则：界面依赖引擎，引擎之间只通过 `opc` 和 `layout` 共享，引擎 crate 都不依赖 GPUI，能单独测试和 fuzz。

docx、xlsx、pptx 三种格式都是 OPC 包，图片、主题、形状都用 DrawingML，把这部分抽成 `opc` 之后三个格式共用一套读写和透传逻辑。现有 docx 代码里的 zip 处理和 rels 管理是第一批搬过去的内容。

### 3.2 多组件外壳

`OfficeWindow<D>` 改成非泛型，标签里放一个封闭的枚举：

```rust
enum AnyDoc { Writer(Entity<WriterView>), Sheet(Entity<SheetView>), Slides(Entity<SlidesView>), Pdf(Entity<PdfView>), Markdown(Entity<MdView>) }
```

文档种类是固定的几种，用枚举分发比 trait 对象简单，也避开 `open -> Self` 的对象安全问题。`DocView` trait 保留，各视图照旧实现；`AnyDoc` 上写一层 `match` 转发。打开文件时按扩展名和文件头选择组件。状态栏字段按组件变化（文字显示页码字数，表格显示选区求和、平均、计数，演示显示第几张幻灯片），所以 `page_info` / `word_count` 这类方法改成一个返回状态栏条目列表的方法。

### 3.3 Ribbon 框架

Ribbon 改成数据驱动，结构是 标签页 → 分组 → 控件，每个控件绑定一个命令 id：

- 命令注册表：每个组件注册自己的命令，提供 `enabled` / `checked` / `value`（比如当前字号）的查询函数和执行函数。Ribbon、右键菜单、快捷键、标题栏搜索框都从这张表取命令，标题栏搜索（对应 Office 的「告诉我」）直接对命令名做模糊匹配。
- 布局：完整形态下每个分组声明几种尺寸（大按钮、小按钮带文字、只有图标、折叠成下拉），窗口变窄时从右往左逐级缩小，行为照 Office 的自适应规则。简化形态是单行，只放各分组的主要命令，其余进溢出菜单。
- 上下文标签：选中表格、图片、图表时出现对应的上下文标签页（表格设计、图片格式），用组件主题色标出。

现有 `writer/ribbon.rs` 的六个标签页是第一个迁移对象，迁移时用 `tools/harness/compare.py` 对比截图，确认完整形态下的按钮集合和行为没有变化（外观会因 Fluent 风格变化，对比的是功能清单）。

### 3.4 视觉

- 设计 token 在现有 `Theme::*` 之上加一层外壳 token：中性色阶、每个组件的主题色（文字蓝、表格绿、演示橙红、PDF 红、Markdown 灰紫，具体色值自己定）、圆角、阴影层级，亮色和暗色两套。
- 图标分两类。Ribbon 和菜单里的命令图标直接用 Fluent UI System Icons（微软开源，MIT 许可，有 20 / 24 / 28 等尺寸和常规 / 填充两种样式），把用到的几百个 SVG 编进二进制，许可声明写进 NOTICE。应用图标、五个组件图标和文件类型图标自己画一套 SVG：沿用 Fluent 的扁平、轻渐变、折角纸张这类视觉语言，但图形自己设计，不做「彩色方块上一个 W / X / P 字母」的构图，避免和微软的产品图标混淆。Microsoft 和 Office 的商标不使用，界面上的组件名用「文字 / 表格 / 演示」。
- 文件类型图标要注册到系统：macOS 写进 Info.plist 的 `CFBundleDocumentTypes` / `UTExportedTypeDeclarations`，Windows 写进安装包的文件关联，每个扩展名（见 4.1）对应一个图标。
- 字体沿用现有内嵌字体方案，Windows 上默认界面字体改为 Segoe UI + 微软雅黑。

### 3.5 平台

GPUI 本身支持 Windows（vendor 里的 gpui 0.2.2 带 DirectX 后端），平台差异集中在这几块：

| 功能 | macOS | Windows | 方案 |
|---|---|---|---|
| PDF 导出 | Quartz | 无 | 两边统一改用 krilla（纯 Rust，MIT/Apache），由 `layout` 输出的绘制指令驱动；Quartz 实现在新方案通过对比后删除 |
| PDF 阅读 | 无 | 无 | 首选 pdfium（pdfium-render 封装，Chrome 用的引擎，渲染、文本提取、批注、表单都成熟）；需要随应用分发 pdfium 动态库。备选 hayro（纯 Rust，免分发，但作者自己标注仍在实验阶段），放在同一个 trait 后面，做技术验证时对比 |
| 打印 | NSPrintOperation | 无 | 统一先生成 PDF，macOS 交给 NSPrintOperation，Windows 交给 pdfium 的打印接口或系统打印对话框 |
| 文件对话框、剪贴板 | 已有 | 需确认 | 用 GPUI 自带的平台接口，逐个检查现有 `cfg` 分支 |

CI 加一个 Windows 构建和测试任务，从 P0 开始每个提交都要在两个平台上通过 `scripts/check.sh` 对应的检查。

## 4. 各组件的引擎选型

**文字**：现有引擎继续用。docx 读写的容器部分迁到 `opc`。分页排版逻辑（`writer/layout.rs`）中和 GPUI 无关的部分移到 `layout` crate，供 PDF 导出共用。

**Markdown**：复用 block 编辑内核和 `paste.rs`（Markdown → block）、`markdown.rs`（block → Markdown）。改造点是存储：从文档库的 DocxXML 改成直接读写磁盘上的 `.md` 文件。Markdown 表达不了的 block（倒计时、按钮、提醒等）在这个组件里不提供，斜杠菜单按组件过滤。往返规则是：打开一个 .md、不做修改、保存，文件字节不变；需要一套 Markdown 往返测试集（CommonMark 规范用例 + GFM 表格、任务列表、脚注）。

**表格**：计算引擎采用 IronCalc（Rust，MIT/Apache 双许可，自带公式引擎和 xlsx 读写）。我们自己写的是网格视图：虚拟化渲染、选区、填充柄、编辑栏、格式、冻结窗格、筛选排序。要先做技术验证的一点是 IronCalc 的 xlsx 往返保真度，特别是它不认识的部件（图表、条件格式、数据验证、批注、透视表）会不会被丢掉。如果会丢，在 `opc` 层做部件透传：IronCalc 只负责工作表数据和公式，其余部件原样保留再写回。版本以 crates.io 当前版本为准，引入时锁定。

**演示**：Rust 生态里没有成熟的 pptx 库，模型和读写都自己写，用 quick-xml + `opc`。模型是 演示文稿 → 母版 → 版式 → 幻灯片 → 形状树，形状包括文本框、图片、表格、基本几何形状、组合。文本框内部复用文字引擎的 RichText 和排版。渲染器按 DrawingML 的预设几何（`prstGeom`）画形状，先支持最常用的二三十种。放映模式全屏、翻页、演讲者视图。动画和切换效果在模型里原样保留、读写往返，播放效果后做。

**PDF**：阅读（缩略图、目录、搜索、文本选择复制）、批注（高亮、下划线、便签、手绘）、页面操作（旋转、删除、重排、合并、拆分）。转换成 Word 这类功能不在近期范围。

### 4.1 文件格式兼容

国内用户手里大量是旧版二进制格式（.doc / .xls / .ppt）、WPS 自有格式和 GBK 编码的 CSV，兼容范围按下表定。「读写」指能打开、编辑、原格式保存；「读入」指能打开编辑，保存时提示另存为对应的新格式，标题栏显示「兼容模式」，和 Office 打开旧格式时的做法一致。

| 组件 | 读写 | 读入 | 说明 |
|---|---|---|---|
| 文字 | docx、docm、dotx / dotm（模板，打开即新建副本）、rtf、txt、md、html、doc | wps、odt | docm 里的宏原样保留，不执行 |
| 表格 | xlsx、xlsm、xltx、csv、tsv、xls | xlsb、et、ods | xlsb / ods 用 calamine（MIT）读数据和公式；xls 因为要写出，读写都自己按 BIFF8 实现，样式一起读 |
| 演示 | pptx、pptm、potx、ppsx（打开直接放映）、ppt | dps、odp | |
| PDF | pdf | | |
| Markdown | md、markdown、txt | | |

旧版二进制格式（.doc / .xls / .ppt）要能写出。做法：

- **写出走自己的模型**：不管文件最初从什么格式打开，保存成旧格式时都从内存模型重新生成，不尝试保留原 .doc 里的二进制记录。CFB 容器的写出用 `cfb` crate（支持创建复合文档），里面的流（WordDocument / Workbook / PowerPoint Document 等）按 [MS-DOC] / [MS-XLS] / [MS-PPT] 规范自己写。
- **兼容性检查**：保存成旧格式前先运行一遍检查，列出会丢失或降级的内容（比如旧格式不支持的新式图表、某些公式函数、单元格数量超过 65536 行 × 256 列、新版形状效果），让用户确认，Office 的「兼容性检查器」也是这个流程。检查规则写在各引擎里，和写出代码放在一起维护。
- **范围**：文字写出正文、段落和字符格式、样式、列表、表格、图片、页眉页脚、分节和页面设置、脚注尾注、批注；公式写成 Equation 3.0 对象难度很高，先写成图片并在兼容性检查里提示。表格写出单元格值、公式（BIFF8 的公式是编译后的 token，需要自己写公式编译器）、样式、合并、列宽行高、冻结、多工作表。演示写出幻灯片、母版、版式、文本框、图片、基本形状、表格、备注。
- **验证**：写出的文件必须能被 Office、WPS、LibreOffice 打开且内容正确。CI 上用 LibreOffice 无头模式把我们写出的文件转成 PDF 做比对（两个平台都能装），Windows CI 上有 Office 时再用它的自动化接口抽查。另外做「我们写 .doc → 我们读回」的往返测试和 fuzz。
- wps / et / dps 和 odt / ods / odp 暂时只读入。WPS 本身能正常打开 doc / xls / ppt，用户需要给 WPS 用户发文件时存成这三种即可。

各格式的处理要点：

- **识别靠文件头，不靠扩展名。** `PK` 开头是 OPC 包，再看 `[Content_Types].xml` 判断是文字、表格还是演示；`D0 CF 11 E0` 是 CFB 复合文档（doc / xls / ppt / wps / et / dps，以及加密后的 docx / xlsx / pptx）；`%PDF` 是 PDF；其余按文本处理。扩展名和内容对不上时按内容打开，并提示用户。
- **CFB 容器**：用 `cfb` crate 读取。.doc 和 .ppt 的解析在 Rust 里没有成熟方案，rwml、litchi、office_oxide 都还在 0.x 早期，先做一次评估：能用就封装，不能用就自己按 [MS-DOC] / [MS-PPT] 规范写读入，范围限定在正文、段落和字符格式、表格、图片、幻灯片里的文本框和图片。WPS 的 wps / et / dps 和 doc / xls / ppt 结构基本一致，用同一套解析，再处理 WPS 的扩展记录。
- **加密文件**：Office 加密过的 docx / xlsx / pptx 外层是 CFB 包着 `EncryptedPackage`，打开时弹密码框，用 office-crypto 解密。保存时保持加密（需要自己实现加密写出，ECMA-376 Agile Encryption）。
- **CSV / TSV**：编码自动检测（UTF-8、带 BOM 的 UTF-8、GBK / GB18030，用 encoding_rs + chardetng），保存时保持原编码；分隔符自动检测（逗号、分号、制表符）；打开时不自动把长数字转成科学计数法、不自动把 `001` 吃成 `1`（Excel 在这点上饱受诟病，WPS 会提示，我们照 WPS 做）。保存时提示只保存当前工作表、格式会丢失。
- **WPS 生成的 OOXML**：WPS 会写入自己的命名空间和扩展元素，读入时按未知部件透传，不报错、不丢弃。
- **往返规则**：所有 OOXML 格式里我们不认识的部件和元素原样保留，修改后写回时位置和内容不变。测试语料库要包含 Office、WPS、LibreOffice、Google Docs 导出的文件，每种来源都要覆盖。

## 5. 里程碑

每个阶段都要满足 `scripts/check.sh` 在 macOS 和 Windows 上通过，新增的引擎都有往返测试和 fuzz。

**P0 准备（约 1 周）**
- 源码目录移出 `~/Documents/PureOffice`，或者把默认文档库改名，避免应用把源码目录当文档库写入。
- 加 Windows CI；列出所有平台相关代码的清单和现状。
- 建 `opc` crate，把 docx 的 zip / rels / content types 处理搬过去，docx 测试全部通过。

**P1 外壳和文字迁移（约 4 周）**
- `AnyDoc` 枚举、非泛型 `OfficeWindow`、按扩展名选组件。
- Fluent 视觉 token、标题栏（快速访问工具栏 + 命令搜索）、Backstage、新首页（按类型新建、跨类型最近文件、模板）。
- 数据驱动 Ribbon 框架和命令注册表，文字组件全部迁移，完整 / 简化两种形态和自适应缩放。
- 图标：引入 Fluent UI System Icons；画应用图标、组件图标和文件类型图标，完成系统文件关联。
- 按文件头识别格式；文字组件增加 dotx、docm、rtf；评估 .doc / .wps 读入方案并实现，标题栏「兼容模式」；加密 docx 的打开。
- 退出标准：文字组件现有功能清单逐项可用，现有测试全部通过，.doc 语料库能打开且正文和基本格式正确。

**P2 Markdown 组件（约 2 周）**
- 笔记编辑器改为直接编辑 .md 文件，独立笔记库窗口和侧栏移除，`OpenNotes` 入口删掉。
- 已有笔记库用户的迁移：提供一次性导出为 .md 文件夹的功能。
- 退出标准：Markdown 往返测试集全部通过。

**P3 跨平台 PDF（约 4 周）**
- `layout` crate + krilla 导出，文字组件的 PDF 导出与现有 Quartz 输出做像素对比，通过后删掉 Quartz 实现。
- PDF 阅读器（pdfium，hayro 做对比验证）、批注、页面操作；统一打印路径。

**P4 表格（约 8 周）**
- 先做 IronCalc 保真度验证（一周，用一批真实 xlsx 测往返），再定透传方案。
- 网格视图、编辑栏、公式、格式、合并、冻结、排序筛选、多工作表、xlsx / xlsm 往返、导出 PDF。
- CSV / TSV 读写（编码和分隔符检测）；xls 读入（自写 BIFF8，含样式，写出在 P6）；xlsb、et、ods 读入。
- 图表放在 P4 后半段或单独一个阶段，DrawingML 图表模型和演示组件共用。

**P5 演示（约 10 周）**
- 模型、pptx / pptm / potx 读写、ppsx 直接放映、ppt / dps 读入、画布编辑（选中、拖动、缩放、旋转、对齐参考线）、缩略图栏、版式和母版、放映模式。
- 退出标准：一批真实 pptx 文件打开后，与 PowerPoint 导出的 PDF 逐页对比，差异在可接受范围内。

**P6 旧版格式写出（约 12 周）**
- 共用部分：CFB 写出、兼容性检查框架、LibreOffice 比对的 CI 任务。
- .doc 写出（约 4 周）、.xls 写出含 BIFF8 公式编译（约 4 周）、.ppt 写出（约 4 周）。
- 放在 P5 之后，是因为写出依赖三个模型都已经稳定；如果某种旧格式的需求更急，可以把对应的一项提前到该组件阶段的末尾。
- 退出标准：语料库里的文件经过「打开 → 存为旧格式」后，Office、WPS、LibreOffice 都能打开，比对差异只出现在兼容性检查已经提示过的内容上。

**P7 起：对齐加深**，按组件分别排期（文字的修订模式、表格的条件格式和数据透视、演示的动画播放等）。

周数是单人全职的粗估，P4 和 P5 的不确定性最大，各自的技术验证做完后再修正。

## 6. 测试

- 每种格式一个真实文件语料库（放在测试仓库或 LFS，不放主仓库），往返测试检查：结构等价、未知部件字节不变、Office 能正常打开（Windows CI 上可以用 Office 的自动化接口抽查，没有 Office 时退化为 schema 校验）。
- 表格和演示的编辑内核照文字的做法写 fuzzer：随机操作后检查不变量、撤销重做回到原状态、存盘再读回不变。
- 界面用现有 harness 截图，Ribbon 框架迁移时做逐组件的截图对比。

## 7. 主要风险

1. **IronCalc 的 xlsx 保真度**：如果它丢弃大量部件，透传层的工作量会明显增加。P4 第一周验证。
2. **pptx 渲染保真度**：DrawingML 很大，形状、文本自适应、主题字体解析都容易出现和 PowerPoint 不一样的结果。靠语料库逐页对比控制，范围按使用频率排。
3. **Windows 上的 GPUI**：输入法、高 DPI、字体回退可能有坑，P0 就开始在 CI 和真机上验证。
4. **跨平台 PDF 导出的文本**：krilla 需要已经排好的字形和字体数据，需要确认能从 GPUI 的文本系统拿到字形位置，或者在 `layout` 里自己调用整形库（rustybuzz / swash）。P3 开头先验证。
5. **pdfium 分发**：动态库每个平台 5 到 10MB 级别，需要处理签名和公证；如果不能接受，切换到 hayro 并承担它尚不成熟的风险。
6. **旧版二进制格式**：.doc / .ppt 的 Rust 解析库都不成熟，读入大概率要自己写，P1 和 P5 的估算里各留了余量。写出没有现成库可用，全部自己实现，其中最难的是 .xls 的公式编译和 .doc 的分段文本结构（piece table、FKP），这两项最容易拖期。另一个风险是 Office 对二进制格式里的小错误容忍度很低，文件结构差一点就会提示「文件已损坏」，所以 LibreOffice 比对和 Office 抽查必须从第一天就进 CI。
7. **范围**：五个组件每个都可以无限加深，每个阶段的退出标准要事先写清楚，阶段内不加计划外功能。

## 8. 参考项目

PureOffice 是 MIT 许可。MIT / Apache / BSD 许可的项目可以直接引用代码（保留许可声明）；MPL 的可以参考，引用代码时那几个文件要保持 MPL；AGPL 的只看设计思路，不复制代码。

| 项目 | 语言 / 许可 | 参考什么 |
|---|---|---|
| [ibisOffice](https://github.com/ibisjp/ibis-office/) | Rust + GPUI，AGPL-3.0 或商业许可 | 和本方案路线几乎一样（GPUI 绘制、docx / xlsx / pptx 编辑），看它的组件划分和渲染做法，不能复制代码 |
| [BetterOffice](https://github.com/openooxml/betteroffice) | Rust，Apache-2.0 | 原生 OOXML 引擎（docx / xlsx / pptx 编辑和渲染），编译到 WASM；可评估能否直接复用 pptx / xlsx 部分 |
| WordCraft / GridCraft / DeckCraft（ArtCraft） | Rust，MIT / Apache-2.0（以各仓库 LICENSE 为准） | 三个独立的 Word / Excel / PowerPoint 实现，预 Alpha；看 pptx 模型和 DrawingML 渲染 |
| [IronCalc](https://github.com/ironcalc/IronCalc) | Rust，MIT / Apache-2.0 | 表格计算引擎和 xlsx 读写（第 4 节已选用） |
| [Univer](https://github.com/dream-num/univer) | TypeScript，Apache-2.0 | 表格的交互和数据模型最成熟；导入导出等功能在付费版 |
| [gpui-component](https://github.com/longbridge/gpui-component) | Rust + GPUI，Apache-2.0 | 60 多个 GPUI 控件（表格、菜单、颜色选择、对话框等），可以直接用或参考，减少共用部件的工作量 |
| Apache POI（HWPF / HSSF / HSLF） | Java，Apache-2.0 | .doc / .xls / .ppt 读写最完整的开源实现，P6 写旧格式的主要参考 |
| xlwt | Python，BSD | BIFF8（.xls）写出，代码短，适合对照 |
| python-pptx / python-docx / openpyxl | Python，MIT | OOXML 的对象模型设计，以及大量边界情况的处理 |
| LibreOffice | C++，MPL-2.0 | 所有格式的导入导出过滤器（sw / sc / sd 的 filter 目录）；同时作为 CI 比对工具 |
| ElyOffice | Rust + GPUI 界面，底层 LibreOfficeKit | 另一条路线：界面自己画，文档引擎用 LibreOffice。我们不走这条路，但值得看它的取舍 |

**评估结果（2026-11-08，只读代码，未运行）**：
- 演示：以 DeckCraft（MIT / Apache 双许可，引擎不依赖界面）为主要参考，模型、预设几何（约 182 种）、DrawingML 读写最完整；但它保存时整份重新生成，模型内的未知属性会丢。保存策略改学 BetterOffice 的做法：未改动的部件原样复制，改过的幻灯片在 XML 层局部修补。
- 表格：计算用 IronCalc 0.9.1 的 `base`（`UserModel` 接口），它自己的 xlsx 写出会丢批注、数据验证、表格、图表、绘图、透视表，所以不用它保存。文件层自己写，参考 GridCraft 的部件透传和条件格式 / 数据验证模型，以及 BetterOffice 只修补 `<sheetData>` 的无损保存。
- 文字：WordCraft 的分段排版和中文禁则处理值得参考。
- BetterOffice 测试最多（一万两千多个，含真实文件语料和 fuzz），是 Apache-2.0，直接用代码要保留 NOTICE；它的 pptx-edit、xlsx 依赖协作库 yrs，不直接引入。

原计划的评估步骤：拉下 BetterOffice、DeckCraft、GridCraft，用同一批 pptx / xlsx 语料测打开和往返效果、看代码结构和测试覆盖。如果某个引擎质量够用，P4 / P5 改为在它上面开发，可以省下几周到几个月。

## 9. 和之前计划的关系

`CLAUDE.md` / `AGENTS.md` 现在写的是「当前重点是准备开源发布」「保持现有元素、顺序、行为、快捷键和文案」「侧栏沉在窗口底色上」，和这次重构的方向冲突。P0 开始时两份文件一起改：当前重点改为本方案，产品原则改为 Fluent 视觉规则，侧栏和笔记平面那条随笔记库移除一起删掉。

`docs/office-layer-plan.md`、`docs/nativeoffice-feature-map.md`、`docs/parity-diff.md` 是以 NativeOffice 为对标对象写的。新方案的对标对象换成 Office 本身的公开行为和 OOXML 规范（ECMA-376），之后不再以那个二进制为参照，这些文档转为历史记录，开源发布前决定是否保留在仓库里。

## 10. 进度（2026-11-09）

已完成并有测试覆盖：

| 部分 | 内容 | 位置 |
|---|---|---|
| OPC 与格式识别 | OPC 包读写（未知部件原样保留）、按文件头识别 27 种格式、容错的 CFB 读取 | `crates/opc` |
| 外壳 | 多组件标签（`Doc` 句柄）、Fluent 标题栏与命令搜索、首页（按类型新建、模板、最近）、Backstage、状态栏、自绘文件类型图标、Fluent UI System Icons | `src/office`、`src/fluent.rs`、`assets/fluent`、`assets/office-icons` |
| Ribbon 框架 | 数据驱动、经典 / 简化两种形态、按宽度逐级收缩、命令注册与搜索；拆分按钮下拉（`Ctl::Menu`）、组合框（`Ctl::Combo`）、Office 调色板（`palette`），下拉项按视图状态生成 | `src/ribbon.rs`、`src/fonts.rs` |
| 文字 | 新 Ribbon；docx / docm / dotx / dotm、rtf（读写）、doc（读写）、wps / odt / html（读入，兼容模式） | `crates/core/src/{doc,doc_write,rtf,odt}.rs`、`src/writer` |
| 表格 | IronCalc 计算；xlsx / xlsm / xltx 读写并保留图表、批注、数据验证、宏等部件；csv / tsv（编码与分隔符检测）；xls 读写；xlsb / et / ods 读入；网格编辑、公式栏、多工作表、格式、排序、冻结、PDF 导出；字体 / 字号下拉、调色板、边框菜单、数字格式列表、隐藏行列、按所选值筛选、查找替换栏；自动筛选（表头下拉、值列表、自定义条件、top10 / 动态 / 颜色筛选编辑、xlsx autoFilter 往返）、填充柄（序列 / 复制填充，含矩形两轴）、条件格式（cellIs、色阶、数据条、图标集、公式规则，读写随 IronCalc）、选择性粘贴（公式重算引用 / 数值 / 格式）、单元格合并拆分（mergeCells 往返）、整列 / 整行选区 | `crates/sheet`、`src/sheet` |
| 演示 | pptx 模型与读写（占位符 / 主题继承，未改动形状原样保留）；ppt 读写；编辑、缩略图、放映、PDF 导出；22 种预设形状（含直线、箭头）、旋转与翻转、填充 / 轮廓 / 线宽 / 箭头、字体与字号、排列层级、对齐、项目符号、按版式新建（空白演示自带 6 种版式） | `crates/slides`（`geom.rs`）、`src/slides` |
| PDF | hayro 阅读（缩略图、缩放、翻页、文字搜索）；krilla 跨平台导出 | `crates/pdf`、`crates/core/src/pdf_portable.rs`、`src/pdfview` |
| Markdown | 块编辑器直接编辑 .md，保存时原样往返 | `src/mdview` |

已知差距（下一步）：

- xls 写出：公式经 `crates/sheet/src/xls_formula.rs` 编译为 BIFF8 token（引用、跨表引用、运算符、约 120 个内置函数）；定义名称、整列引用、Excel 2007 以后的函数（IFERROR 等）仍写为计算结果。xls 读入带单元格格式（`xls_styles.rs` 自写 BIFF8 样式表：字体 / 字号 / 粗斜 / 字色 / 填充色 / 对齐 / 边框 / 数字格式，行级 ghost xf 和列 xf 也生效）；calamine 把 `>` / `>=` 解反，`legacy.rs::swap_gt` 已纠正。页面设置（sheetPr pageSetUpPr + pageSetup / printOptions / 页边距）在 `pagesetup.rs` 读写，未动过的表按原样透传；「视图 › 页面设置」对话框编辑，单位厘米。
- ppt 读入不含图片和母版样式；ppt 写出的表格仍是行列文本（OfficeArt 表格未写），组合（`msofbtSpgrContainer`）与切换（`SlideShowSlideInfoAtom`）已能往返。
- doc 读写在 task-40 后已含图片（PICF+Data 流，矢量格式只读）、列表（PlfLst/PlfLfo）、脚注与批注（子文档 + PLCF 引用）、修订标记；剩余差距：endnote、批注作者/日期、bullet 用 Symbol 字体字形、缺外来 .doc 语料回归。
- 演示：渐变、阴影、自由曲线、演讲者视图待做；旋转后的文字仍水平绘制；图表、SmartArt 显示为占位框。多选与组合、表格编辑、三种切换（fade/wipe/push）、嵌套组、列宽、单元格选区已做；.ppt 备注读 + best-effort 写（TextCharsAtom，未建 NotesContainer/persist 关联）。
- 表格：图表、数据透视表、打印设置待做。条件格式、自动筛选（含 top10 / 动态 / 颜色编辑）、合并拆分、整列选区均已落地（task-41，见 docs/task-41.md）；填充柄沿长轴 + 短轴矩形填充；「仅公式」按目标偏移重算引用。字体名经 `on_paste_styles` 写入；整列复制只搬已用行。
- 文字：文本框与形状待做。修订（接受/拒绝/导航）、脚注尾注（上标、页底栏、编辑批注）、分节（属性对话框）、图片环绕（wp:anchor + 布局避让）已做。
- 打印预览已做（writer/sheet/slides/pdf 共用 `src/print_preview.rs`，PdfView 页条 + 打印按钮走 PDFKit）。
- PDF 阅读器：文字搜索 + 跨页选择 + ⌘A + 双击选词 + 右键菜单（复制/高亮/全选/旋转页/删页/提取所选页/拆分/合并）+ 高亮批注增量写回 + 合并 PDF（页树追加）+ 提取/拆分（update 反向用法）+ 缩略图拖拽重排（/Kids 重写）+ 拖选 autoscroll 节流均已做。剩：无 ToUnicode 字体/扫描件无文字层（hayro 限制）。
- 笔记库停用代码已清理（`#[allow(dead_code)]` 摘除，`Workspace::new`/`DocOpen::path` 等删除）。
- 深色模式：已做。设置 › 外观可选跟随系统 / 浅色 / 深色（`settings::sync_dark` → `theme::set_dark`）；外壳用 `fluent::*` 的 Fluent 2 深色 token（窗口 0x1F1F1F、卡片 0x2D2D2D），文档内容经 `theme::adapt` 自动反相，纸面仍白。细节：对话框「×」走 `fluent::hover/pressed`（浅色 0xF0F0F0/0xE0E0E0 ↔ 深色 0x383838/0x4D4D4D）、说明文字走 `c(0x999999)` 适配、stub 占位页和 writer 纸面一样在 `theme::light` 区、toast 深色取 0x3B3B3B。截图见 docs/screenshots/dark/（d* 系列：首页 / Ribbon / 查找栏；m* 系列为旧笔记 UI）。
- 表格新功能截图：自动筛选面板与筛选结果（`sheet-autofilter-panel.png` / `sheet-autofilter-filtered.png`）、排序（`sheet-sort.png`）、填充柄（`sheet-fill-handle.png`）、条件格式对话框 / cellIs / 色阶 + 数据条（`sheet-cf-*.png`）、选择性粘贴菜单与结果（`sheet-paste-special-*.png`），都在 docs/screenshots/。
- Windows：代码路径已跨平台（PDF 导出、字体候选、CFB），尚未在 Windows 上构建验证，CI 未加。
