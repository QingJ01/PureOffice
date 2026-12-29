# 重构方案：Office 365 风格的多组件套件

本方案仍记录长期目标与架构决策；§10 是当前能力和限制的唯一汇总。阶段已验证项按自动化、macOS 原生、外部互操作与跨平台分别标明；没有验证的维度不从其他维度的通过结果推定。
## 1. 目标

一个窗口、一排标签，标签里可以混开五种文档：文字（docx）、表格（xlsx）、演示（pptx）、PDF、Markdown。视觉走 Office 365（Fluent 2）的路子：标题栏内嵌搜索框和快速访问工具栏，Ribbon 可以在完整和简化（单行）两种形态之间切换，「文件」进入 Backstage 全屏页，每个组件有自己的主题色。交互上参考 WPS：统一的首页和「新建」页按文档类型分区，不同类型的文档共用一排标签，最近文件跨类型列在一起。

功能对齐 Office 是长期方向，每个组件先定一个够用的范围（见第 5 节），之后按使用频率逐步加深。

## 2. 初始设计问题（历史背景，当前实现见 §10）

**外壳已经有可用的接缝。** `src/office/mod.rs` 的 `DocView` trait 把标签、保存、备份、状态栏和 Ribbon 都抽象好了，这部分设计可以保留。问题在于 `OfficeWindow<D: DocView>` 是单一类型参数，一个窗口只能装一种视图；`DocView::open` 返回 `Self`，trait 也不是对象安全的。

**Ribbon 是手写的。** `src/writer/ribbon.rs` 直接在渲染函数里拼按钮，命令状态（是否可用、是否按下）散在 `WriterView` 里。再加三个组件的话，每个都手写一遍不可行。

**平台相关代码集中在几处（规划期观察，非当前状态）**：当时 macOS Quartz PDF／NSPrintOperation 没有 Windows 对应实现。当前打印分支已移至 `src/printing.rs`：macOS 与 Windows 有实现，Linux 明确不支持；当前验证状态见 §10，代码存在不等同于平台验收。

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

**Markdown**：复用 block 编辑内核；未编辑 `.md` 保存保留原始字节。兼容范围见 §10 与 [GFM fixture 来源说明](../crates/core/tests/fixtures/gfm-0.29-spec.README.md)。复杂 HTML 保留为惰性源码，不代表视觉渲染；脚注是产品扩展，不属于官方 GFM。

**表格**：计算引擎采用 IronCalc（Rust，MIT/Apache 双许可，自带公式引擎和 xlsx 读写）。我们自己写的是网格视图：虚拟化渲染、选区、填充柄、编辑栏、格式、冻结窗格、筛选排序。要先做技术验证的一点是 IronCalc 的 xlsx 往返保真度，特别是它不认识的部件（图表、条件格式、数据验证、批注、透视表）会不会被丢掉。如果会丢，在 `opc` 层做部件透传：IronCalc 只负责工作表数据和公式，其余部件原样保留再写回。版本以 crates.io 当前版本为准，引入时锁定。

**演示**：Rust 生态里没有成熟的 pptx 库，模型和读写都自己写，用 quick-xml + `opc`。模型是 演示文稿 → 母版 → 版式 → 幻灯片 → 形状树，形状包括文本框、图片、表格、基本几何形状、组合。文本框内部复用文字引擎的 RichText 和排版。渲染器按 DrawingML 的预设几何（`prstGeom`）画形状，先支持最常用的二三十种。放映模式全屏、翻页、演讲者视图。动画和切换效果在模型里原样保留、读写往返，播放效果后做。

**PDF**：阅读（缩略图、目录、搜索、文本选择复制）、批注（高亮、下划线、便签、手绘）、页面操作（旋转、删除、重排、合并、拆分）。转换成 Word 这类功能不在近期范围。

### 4.1 文件格式兼容

国内用户手里大量是旧版二进制格式（.doc / .xls / .ppt）、WPS 自有格式和 GBK 编码的 CSV，兼容范围按下表定。「读写」指能打开、编辑、原格式保存；「读入」指能打开编辑，保存时提示另存为对应的新格式，标题栏显示「兼容模式」，和 Office 打开旧格式时的做法一致。

| 组件 | 读写 | 读入 | 说明 |
|---|---|---|---|
| 文字 | docx、docm、dotx / dotm（模板，打开即新建副本）、rtf、txt、md、html、doc | wps、odt | docm 里的宏原样保留，不执行 |
| 表格 | xlsx、xlsm、xltx、csv、tsv、xls | xlsb、et、ods | 旧格式数据和公式通过 calamine（MIT）读入；xls 由自身 BIFF8 writer 写出，样式另行解析；本地 calamine 补丁见 vendor/PATCHES.md |
| 演示 | pptx、pptm、potx、ppsx（打开直接放映）、ppt | dps、odp | |
| PDF | pdf | | |
| Markdown | md、markdown、txt | | |

当前格式增量已通过 macOS 原生验收：DOCM 编辑与恢复保留 VBA／未知包部件，含宏另存 DOCX 被阻止；DOTM／POTX 保存新副本且原件不变；ODP 导入两页样式、图片、表格、分组与备注后保存／重开 PPTX。ODP 的未知对象、母版绘图、动画等会报告未支持，不声称完整格式保真。宏仅保留而不执行；加密 OOXML 现在可用密码打开（见 HANDOFF「加密文档」）；外部软件兼容未验证。

旧版二进制格式（.doc / .xls / .ppt）要能写出。做法：

- **写出走自己的模型**：不管文件最初从什么格式打开，保存成旧格式时都从内存模型重新生成，不尝试保留原 .doc 里的二进制记录。CFB 容器的写出用 `cfb` crate（支持创建复合文档），里面的流（WordDocument / Workbook / PowerPoint Document 等）按 [MS-DOC] / [MS-XLS] / [MS-PPT] 规范自己写。
- **兼容性检查（已接入）**：各引擎生成已知损失报告，文字／表格／演示共用保存前提示；取消不写盘、不改路径／dirty，普通降级必须显式确认，确认前重算报告。宏丢弃、XLS 超过 65536 行 × 256 列、非现代格式的图表／透视／SmartArt 直接阻止；XLS 未支持公式转缓存值、CSV／TSV 只导出第一张等明确提示。macOS 原生验证了三组件取消／确认／读回、宏与超限阻止、XLSM／PPTM 恢复、原子写入失败后重试；报告变化重询和原生保存面板默认 PPTM 后缀尚未做 UI 验证。
- **目标范围（尚未全部实现）**：文字写出正文、段落和字符格式、样式、列表、表格、图片、页眉页脚、分节和页面设置、脚注尾注、批注；公式写成 Equation 3.0 对象难度很高，计划先写成图片并在兼容性检查里提示。表格写出单元格值、公式（BIFF8 的公式是编译后的 token，需要自己写公式编译器）、样式、合并、列宽行高、冻结、多工作表。演示写出幻灯片、母版、版式、文本框、图片、基本形状、表格、备注。当前 DOC 的页面／复杂对象、XLS 的部分公式和高级结构、PPT 不支持的图片类型／复杂表格／母版等仍有损失；警告与内部往返不等于补齐这些能力。
- **验证**：写出的文件必须能被 Office、WPS、LibreOffice 打开且内容正确。CI 上用 LibreOffice 无头模式把我们写出的文件转成 PDF 做比对（两个平台都能装），Windows CI 上有 Office 时再用它的自动化接口抽查。另外做「我们写 .doc → 我们读回」的往返测试和 fuzz。
- wps / et / dps 和 odt / ods / odp 暂时只读入。WPS 本身能正常打开 doc / xls / ppt，用户需要给 WPS 用户发文件时存成这三种即可。

各格式的处理要点：

- **识别靠文件头，不靠扩展名。** `PK` 开头是 OPC 包，再看 `[Content_Types].xml` 判断是文字、表格还是演示；`D0 CF 11 E0` 是 CFB 复合文档（doc / xls / ppt / wps / et / dps，以及加密后的 docx / xlsx / pptx）；`%PDF` 是 PDF；其余按文本处理。扩展名和内容对不上时按内容打开，并提示用户。
- **CFB 容器**：用 `cfb` crate 读取。.doc 和 .ppt 的解析在 Rust 里没有成熟方案，rwml、litchi、office_oxide 都还在 0.x 早期，先做一次评估：能用就封装，不能用就自己按 [MS-DOC] / [MS-PPT] 规范写读入，范围限定在正文、段落和字符格式、表格、图片、幻灯片里的文本框和图片。WPS 的 wps / et / dps 和 doc / xls / ppt 结构基本一致，用同一套解析，再处理 WPS 的扩展记录。
- **加密文件**：加密 OOXML 使用 CFB 包裹 `EncryptedPackage`。实现支持 Agile/Standard 解密与 Agile AES-256 写入；后台解密后按明文 OOXML 内容路由。已加密源默认以明文编辑，但源文件身份会继续受保护：未显式选择有效加密密码时不能覆盖源文件或其别名；敏感文档不写明文恢复副本。加密 Writer 文档的内嵌图片以内存 data URI 保存并在导出时重新嵌入，不写入应用 assets。此处没有独立 Office/WPS 样本互操作验证，不能据此声称外部兼容性已确认。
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

## 10. 当前支持范围与验证状态

已完成并有测试覆盖：

| 部分 | 内容 | 位置 |
|---|---|---|
| OPC 与格式识别 | OPC 包读写（未知部件原样保留）、按文件头识别 27 种格式、容错的 CFB 读取 | `crates/opc` |
| 外壳 | 多组件标签（`Doc` 句柄）、Fluent 标题栏与命令搜索、首页（按类型新建、模板、最近）、Backstage、状态栏、自绘文件类型图标、Fluent UI System Icons | `src/office`、`src/fluent.rs`、`assets/fluent`、`assets/office-icons` |
| Ribbon 框架 | 数据驱动、经典 / 简化两种形态、按宽度逐级收缩、命令注册与搜索；拆分按钮下拉（`Ctl::Menu`）、组合框（`Ctl::Combo`）、Office 调色板（`palette`），下拉项按视图状态生成 | `src/ribbon.rs`、`src/fonts.rs` |
| 文字 | 新 Ribbon；docx / docm / dotx / dotm、rtf（读写）、doc（读写）、wps / odt / html（读入，兼容模式） | `crates/core/src/{doc,doc_write,rtf,odt}.rs`、`src/writer` |
| 表格 | IronCalc 计算；xlsx / xlsm / xltx 读写并保留图表、批注、数据验证、宏等部件；csv / tsv（编码与分隔符检测）；xls 读写；xlsb / et / ods 读入；网格编辑、公式栏、多工作表、格式、排序、冻结、PDF 导出；字体 / 字号下拉、调色板、边框菜单、数字格式列表、隐藏行列、按所选值筛选、查找替换栏；自动筛选（表头下拉、值列表、自定义条件、top10 / 动态 / 颜色筛选编辑、xlsx autoFilter 往返）、填充柄（序列 / 复制填充，含矩形两轴）、条件格式（cellIs、色阶、数据条、图标集、公式规则，读写随 IronCalc）、选择性粘贴（公式重算引用 / 数值 / 格式）、单元格合并拆分（mergeCells 往返）、整列 / 整行选区 | `crates/sheet`、`src/sheet` |
| 演示 | PPTX 模型与读写（占位符／主题继承，未改形状原样保留）；PPT 读写；编辑、缩略图、放映、Presenter 与 PDF；合并表格网格（PPTX cell spans，旧 PPT 规则组推导网格）；段落 pPr/defRPr 默认字号读写；有界母版／布局继承；Animation pane 和可撤销的 appear/fade/fly/wipe/zoom 对象效果、点击／与前一效果／上一效果后触发、时长／延迟、重排／删除、播放、复制目标清理及最终态 PDF | `crates/slides`、`src/slides`；未知 PPTX timing 保留只读并逐项警告；旧 PPT AnimationInfo 有界导入顶层唯一普通形状的手动点击、整对象构建且背景参与的 Cut／Appear、Fade、Wipe、Fly 子集；Fade／Wipe／Fly 使用明确 500 ms 默认值（源 Atom 无 duration），Cut／Appear 为 0 ms。未知／自动／分组或母版目标／现代时间树并存等使整页静态只读并写入页内警告标记；标记不保存原始 PPT 动画字节，旧 PPT 动画写回不支持，外部软件可能丢弃警告扩展；非规则 PPT 表格组保留为 drawable group 并警告；其他预算见下文 |
| PDF | hayro 阅读（缩略图、缩放、翻页、文字搜索）；krilla 跨平台导出 | `crates/pdf`、`crates/core/src/pdf_portable.rs`、`src/pdfview` |
| Markdown | 块编辑器直接编辑 .md，保存时原样往返 | `src/mdview` |

已知差距（下一步）：

- xls 写出：公式经 `crates/sheet/src/xls_formula.rs` 编译为 BIFF8 token（引用、同工作簿跨表引用、整行／整列、运算符和支持的内建函数）；`crates/sheet/src/xls_names.rs::plan` 为受支持的工作簿／工作表作用域名称写 NAME 记录，引用／区域定义及公式中的 PtgName 引用有往返与重算覆盖，写出路径见 `crates/sheet/src/xls.rs`。名称定义限于引用／区域并集；任意表达式型名称和部分内建名称不保留，非法名称会阻止保存。跨多工作表 3-D 跨度、外部工作簿及部分新函数（如 IFERROR）仍不支持；未支持公式在确认后写为计算结果。整轴按 XLS 的 65536 行／256 列边界保存，不能跨格式保持无限范围语义。混合 `$` 与反向区域按两个坐标轴独立归一化。calamine 0.38.0 已 vendor，修正 BIFF8 四类引用 token 的列号／相对标志／最大行／XTI 映射及表名引用；`legacy.rs::swap_gt` 仍纠正 `>` / `>=`，但不改写字符串及带引号的表名。本会话 macOS 原生 XLSX→XLS、取消／确认、特殊表名、公式读回、改源数据重算、Undo/Redo、再次保存与新进程读回已验收；不是 Office/WPS 互操作验收。
- XLS 基本样式与行布局：`xls.rs` 按标准 BIFF8 FONT 索引写出、`xls_styles.rs` 按该索引读入字体名／族／字号／粗体／斜体／下划线／删除线；XF15 在原始值／公式读入后安装为默认样式，也覆盖引号数字文本生成的 XF；数字格式字面内容保留大小写。仅精确匹配冻结旧版 PureOffice 特征时使用旧字体／XF 解释。稀疏 ROW 记录保留数据行及显式自定义／隐藏／空行元数据；引擎测试覆盖隐藏行、边界和空行元数据，原生验证行高为 48／32 磅。渲染时换行不再覆盖 Top／Center／Bottom 纵向对齐。默认空白不因字体差异扩散为海量 BLANK，显式格式化空白保留。Office/WPS 互操作、宋体安装及字形、GPU 启动根因和 Windows/Linux 均未由此批验证。页面设置（sheetPr pageSetUpPr + pageSetup / printOptions / 页边距）在 `pagesetup.rs` 读写，未动过的表按原样透传；「视图 › 页面设置」对话框编辑，单位厘米。
- XLS 颜色与边框：`xls.rs` 从默认 XF 及实际引用的单元格／行／列样式构造确定性的共享 56 色 BIFF8 PALETTE，序列化字体、纯色填充、基本边框颜色、九种模型边框样式和对角线元数据；主题／tint 按当前 RGB 外观解析，不保留主题关系。`None` 按字体自动色／无填充／可见自动边框分别编码；无效 RGB／主题／tint 或超过 56 种有效颜色会阻止 XLS 保存。`xls_styles.rs` 分离固定内建色和可变调色板并读入对角线；非实心填充仍为既有前景色近似，不是完整图案支持。`preserve.rs` 在 XLSX 读写中保留标准 `diagonalUp`／`diagonalDown`，写出九种模型边框的规范名称并兼容旧小写名，未改 vendor。56 色通过、57 色阻止和旧字体回归通过本会话 macOS 原生验收。
- 表格绘制与合并：界面单一 canvas 与 PDF 共用 `src/sheet/borders.rs` 的纯几何，绘制九种模型边框、双线间隙及上下对角线；`slantDashDot` 近似为中等 dash-dot。普通／合并单元格保留视口边界修正，合并周边按各格边缘绘制，对角线覆盖整块合并区域，不移动数据或表头。表格 PDF 新增纯色填充、字体颜色、边框与合并格，遵循隐藏行列、缩放、分页和网格开关。XLS 读入恢复合并区域，写出按每条 MERGEDCELLS 最多 1026 个区域分片，合并 XF 使用原始各格样式而非相邻格描边解析结果。macOS 原生验证了 50%／100%／200% 缩放、Ribbon 编辑与撤销、XLSX／XLS／XLS→XLSX 新进程读回及应用内 PDF。超过 1026 个合并区仅有引擎回归，未做原生验收；图案／渐变填充不支持完整模型绘制，Office/WPS、Windows/Linux 和 GPU 根因仍未验证，不代表整体旧格式保真完成。
- ppt 已读写 PNG/JPEG 图片、标准备注关联、含矩形合并跨度的规则网格真表格及有界 MainMaster／TitleMaster 子集；组合（`msofbtSpgrContainer`）与切换（`SlideShowSlideInfoAtom`）可往返。旧 PPT AnimationInfo 仅按上表子集导入；页内扩展保存只读警告，不保留原始二进制动画，也不写回旧 PPT。重叠／缺口／内部绘图等不能映射的表格、超出五级或复杂母版属性、未支持媒体及未知记录仍明确报告，不声称任意 PPT 无损往返。
- doc 读写含图片（PICF+Data 流，矢量格式只读）、列表（PlfLst/PlfLfo）、修订标记；脚注／尾注采用标准 CP-only 正文 PLC、相对子文档 CP、引用索引与 ccpEdn，支持 UTF-16／跨 piece 代理对及旧版输出兼容读取。批注采用 PlcfandTxt／PlcfandRef、作者表、annotation bookmark 与 ATRDPre10／Post10，支持跨样式／跨段落／表格内连续范围、Unicode 多行正文、作者和分钟级日期；冻结旧版批注也可读并转换。批注编辑／撤销、取消保存保护、显式确认及新进程读回、同段导航已通过 macOS 原生验收；脚注尾注编辑／往返及内部 PDF 也已验收。剩余差距：注释正文富文本／对象、自定义编号与分隔符、批注讨论树／重叠范围／精确零长度锚点／resolved 状态、日期秒与时区、bullet 的 Symbol 字形、更多外来 .doc 语料和外部互操作；已知限制在保存前提示。
- 演示：多色标／透明／径向／矩形渐变，单一内／外阴影的透明度、模糊、偏移、比例／斜切／对齐／随形状旋转已接入属性编辑、PPTX、共享画布／PDF 图层及可搜索文字，并通过 macOS 原生验收；已应用未保存样式的崩溃恢复与键盘历史也通过。tiled／path-shape 渐变、effectDag／多重阴影等仍保留原始内容而非完整编辑。独立演讲者／观众窗口已实现，单屏双窗的同步、备注隔离、键鼠导航、重入、缩放及源标签／主窗关闭回收通过 macOS 原生验收；P 保留同窗口视图，编辑中 F5 先提交。自动选择其他显示器已有代码，真实双屏、OS 全屏及跨平台未验证。数值型二次／三次贝塞尔曲线支持新建、顶点编辑和 PPTX／PDF 往返；公式、arc 与复合填充仍原样保留。旋转文字已接入透明画布层及可搜索 PDF，任意角手柄、编辑撤销、PPTX 新进程重开和内部 PDF 搜索／选择通过 macOS 验收；未扩展完整竖排／upright 语义和混合 run 样式。支持的图表和图示已改为模型化编辑与绘制，范围见下表。多选与组合、表格编辑、三种切换（fade/wipe/push）、嵌套组、列宽、单元格选区已做；.ppt 标准 NotesContainer／persist 备注关联读写及旧 instance-6 兼容已完成。
- 表格：图表与数据透视表已落地，范围见下表。条件格式、自动筛选（含 top10 / 动态 / 颜色编辑）、合并拆分、整列选区均已落地（task-41，见 docs/task-41.md）；填充柄沿长轴 + 短轴矩形填充；「仅公式」按目标偏移重算引用。字体名经 `on_paste_styles` 写入；整列复制只搬已用行。网格与 PDF 共用无 GPUI 的词／中日韩字符／字素断行规则；网格在普通／合并格内实测逐行绘制、横向及整块纵向对齐并裁切；未换行的文本单行绘制，放不下时越过相邻的空单元格显示（`src/sheet/spill.rs`，网格、PDF 与分页共用），遇到有内容的单元格或合并区域才裁切，数字不越界，编辑器和公式栏不变。表格 PDF 支持字体族、字号、粗斜体、下划线、删除线、颜色、换行、纵向对齐及单元格／合并格／分页带裁切。ActualText 修复 Quartz 共享中日韩字形的搜索歧义且保留真实部首；portable 字体族解析和逐字回退仅自动化验证。macOS 原生已验证 50%／100%／200%、编辑 Undo/Redo、PDF 搜索和新进程读回；跨页带裁切仅自动化覆盖，portable 原生、跨平台及外部软件互操作未验证。
- 文字：复制、剪切和粘贴保留文字格式、列表、表格、图片、批注和样式，也接受其他应用复制的 HTML、RTF 和图片；修订开启时，粘贴的内容记为一条插入修订，引用、高亮块、分栏和代码块变成普通段落，文本框、图表和附件略过。文本框支持文字编辑，艺术字支持五种变形、两色渐变、辉光与倒影；任意外来预设和自定义字体效果仍非完整实现。修订跟踪正文和表格单元格里的文字插入／删除、回车和合并段落，粘贴或插入的多段文字、列表、表格、图片和分隔线，以及跨段、跨单元格的删除和替换（打字、回车、粘贴、剪切），支持定位、接受／拒绝、撤销／重做；页面左侧用竖线标出有修订的段落，新增或删除的表格行、分隔线和分页符有底色，图片有边框；DOCX、DocxXML 和恢复格式保存本地作者及修订元数据。公式等行内对象和页眉页脚修改不建模，跟踪开启时拒绝并提示；不能据此视为支持全部外来修订类型。自动化往返已覆盖；本批 macOS 原生主流程已验收，真实 IME composition、单行粘贴及外部办公软件互操作未测。脚注尾注（引用、正文编辑、脚注预留／续页、尾注末页，界面和 PDF 共用分页）、分节（属性对话框）、图片环绕（wp:anchor + 布局避让）已做。

### 常用功能补齐（2026-12-20，对照 WPS／主流办公软件的差距清单）

- 文字：字体／字号组合框、字体颜色与突出显示调色板、清除格式、更改大小写（`Core::change_case`，入 fuzz）、样式库 标题 1–6／引用／代码、行距 多倍／最小值／固定值、段落底纹（屏幕与 PDF 绘制）、插入符号、页面颜色（DOCX `w:background` 往返）。第二批（2026-12-21）：形状库（预设几何、文字、填充／轮廓／环绕，`wps:wsp` 往返）、图表（`word/charts` 部件往返，15 种类型与表格、演示共用，编辑数据／更改类型）、水印（文字／图片）、页面边框（`w:pgBorders`）、分栏（`w:cols`，含分隔线）、样式窗格（新建／修改／基于／删除）、标尺（拖动缩进、页边距、制表位）与制表位（四种对齐、前导符）、书签、交叉引用与更新域（REF／PAGEREF／SEQ）、题注（图／表／公式／自定义标签，按标签编号）、段落边框（`w:pBdr`）、表格样式（内置样式加标题行／首列／镶边行／汇总行，`w:tblLook`）、首字下沉（`w:framePr`）、字符间距、单元格和文本框竖排（`tbRl`）、大纲视图（升降级、移动章节、折叠、显示级别）、邮件合并（CSV／xlsx 数据源、合并域、预览、合并到新文档）、比较文档（差异生成修订）、索引（XE 标记、INDEX 域、按拼音排序）、自动更正（替换表、句首大写、符号和破折号）、中文版式（拼音指南 `w:ruby`、带圈字符 `EQ \o\ac`、双行合一 `w:eastAsianLayout`）。doc／rtf／odt 不写这些特性，兼容性报告列出损失。已知差距：整节竖排；邮件合并不写数据源链接（`w:mailMerge`）；比较文档不生成格式修订，内容不同的表格和图片直接取修订版；引擎导出的 INDEX 域缓存不带页码；自动更正不处理粘贴和输入法组字。
- 表格：批注（新建／编辑／删除／显示全部，XLSX 往返，随插删行列移动）、垂直对齐、设置单元格格式对话框（⌘1，数字／对齐／字体／边框／填充）、自定义多关键字排序、分列、删除重复项、工作表移动／复制／隐藏／标签颜色（XLSX 往返，XLS 保留顺序与隐藏）、行高／列宽对话框与自适应、插入函数（497 个 IronCalc 函数，vendor 补丁「IronCalc 函数目录」）、超链接（⌘K，工作簿内位置）；XLS 不写超链接与标签颜色（保存前提示）。第二批（2026-12-21）：格式刷（单击／双击连续）；图片与形状（xdr 锚点往返、浮动拖放、PDF）；打印设置（打印区域／打印标题定义名称、三段页眉页脚 &P &N &D &T &F &A、缩放为 N 页宽高、方向纸张边距、手动分页符，PDF 与打印预览共用分页）；保护工作表／锁定单元格／保护工作簿结构（SHA-512 密码哈希）；图表新增堆积／百分比柱形条形、面积、散点、环形、雷达（`pureoffice_opc::chart` 共用模型，XLSX／PPTX／DOCX 往返）；多级分组与分级显示栏、分类汇总；套用表格格式（15 种内置样式、汇总行、带状行列、自带筛选、随输入和插删扩展，tables 部件往返）与单元格样式库（cellStyles 往返）；公式审核（追踪引用／从属箭头、显示公式、错误检查列表）；高级筛选、单变量求解、单／双变量模拟运算表（dataTable 公式往返）；迷你图（折线／柱形／盈亏、高低点，x14 扩展往返，PDF）；表格切片器（slicer／slicerCache 往返，外来切片器原样保留）；拆分窗口（pane split 往返，与冻结互换）；手动／除模拟运算表外自动计算（calcPr 往返，F9／Shift+F9，vendor 补丁「IronCalc 单表重算」）；分页预览（页边界、页码水印、拖动分页符，rowBreaks／colBreaks 往返）。xls／et 的兼容性报告列出这些损失。已知差距：方案管理器未做；透视表切片器只保留不交互；表格样式颜色为近似值，结构化引用不随 IronCalc 重算；拆分条不可拖动；分页预览不能拖动打印区域外边界；手动计算下排序等少数引擎操作仍会求值。
- 演示：设计页（幻灯片大小、背景）、切换页（八种切换、方向、速度、自动换片）、删除线／上下标／突出显示／超链接／编号／缩进／行距与段间距、图片按比例裁剪、页眉和页脚（幻灯片编号为 `a:fld` 域）、节（`p14:sectionLst`）、隐藏幻灯片、循环放映、排练计时、幻灯片浏览视图、放映激光笔／画笔、导出 PNG、插入表格（主题色表头加色带）与选中表格时才出现的「表格工具」上下文选项卡（`ribbon::contextual_tab`）。均有 PPTX 往返测试，旧 PPT 不能保存的部分在兼容性报告中列出。第二批（2026-12-21）：文本框内部分文字格式（编辑时开始选项卡只作用于选中文字）、字体／段落对话框（上下标基线偏移、字符间距、`marL`／`indent` 缩进）、查找替换（⌘F／⌘H，含组合、表格、备注）、主题与配色／字体方案、格式刷、批注（审阅选项卡，`ppt/comments` 往返）、强调与动作路径动画（含自定义路径）、音频／视频插入（`p14:media`；放映时单击视频在原位播放画面和声音，再单击暂停／继续，换页即停；macOS 用 AVPlayer 取帧经 `gpui::surface` 绘制，媒体缓存在应用数据目录 `media-cache/`，其他平台只显示海报）、艺术字（预设、轮廓／阴影／发光／映像、`a:prstTxWarp` 转换，与文字共用渲染器）、竖排文字（`bodyPr vert`）、选择窗格（重命名、隐藏、拖动调整次序）、参考线／标尺／网格与吸附（`viewProps.xml`）、动作设置（`a:hlinkClick`）、自定义放映（`p:custShowLst`）、讲义与备注页 PDF、缩放定位（读外来 slide zoom 的 Fallback）。已知差距：艺术字效果按整个文本框统一；缩放定位缩略图不随目标幻灯片更新；运行程序／宏动作只保留不执行；备注里的查找命中不高亮；标尺和网格的显示状态不保存。
- 拼写检查（2026-12-21，`crates/spell` + `src/spell`）：文字、表格、演示都有输入时的波浪线、右键建议（全部忽略、添加到词典）和 审阅 › 校对 › 拼写检查（F7）对话框，每次更改是一步撤销；macOS 先问 NSSpellChecker，其他平台用内置英文词表和用户词典，中文不检查。已知差距：文字的文本框只画波浪线；演示的旋转／竖排形状和艺术字不画；表格的对话框只查当前工作表，批注和图表标题不查（见 docs/spell.md §3.6）。
- 不在范围内：云端协作、VBA 执行、AI 助手、Power Query、规划求解。
- 以上界面有单元测试和 GPUI 测试覆盖；三个组件的各个 Ribbon 选项卡（1440 宽）都做过实机截图检查，实机试过的功能有文字的图表和水印、表格的迷你图、演示的部分文字格式、查找、选择窗格、批注和视频放映，以及三个组件的拼写检查。其余新对话框尚未逐一实机验收。

### 七项功能支持范围

手动离散分组本批自动化验证：`scripts/check.sh` workspace 836 passed／0 failed／19 ignored，vendored IronCalc 2770 passed／0 failed／8 ignored，指南 round-trip 1 passed、Guide assets 匹配，normal 与 devtools workspace all-target Clippy 通过。隔离 macOS 原生证据分属两个 binary，不能合并声称最终版全矩阵通过：较早的 `1ab6…` 通过 typed／分页／640×480／opaque／受控 SIGKILL 检查，但之后在数值 5 标签碰撞失败；最终 `4dd6…` 复验碰撞／typed／General／Unicode／保存后新进程读回／PDF 通过，未在该版重跑分页、640×480、恢复或 opaque。Office/WPS、IME／其他 locale、Windows/Linux 原生均未验证。主分支 CI 显示三项失败，但日志取回返回 `BlobNotFound`，失败原因未判定。

自有日期透视输出列宽由根 UI 在创建、配置和刷新时测量，只扩展仍为默认宽度或实际宽度匹配自有自动拟合 witness 的模型列；列宽与透视操作一起进入 WorkbookHistory。XLSX `bestFit` 是 witness 的持久化来源，保存时仅标记仍匹配的自有输出列，手动改宽会使 witness 失效。没有 `bestFit` 的旧非默认宽度保持原样，不猜测为自动宽度；普通工作表和外来透视不会因该属性取得拟合权限。UI、图表锚点和内部 PDF 使用同一模型几何；纯 sheet engine 不做字体测量或自动扩宽。参见 [OOXML Column.bestFit](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.spreadsheet.column?view=openxml-3.0.1)，不代表外部应用互操作已验证。

本会话执行的隔离 macOS 原生增量验收（不是用户自测）区分两个 binary：宽度主链通过的较早 binary `7b1209d3…` 随后的 640×480 wheel 序列曾使背景从 row 7 变为 row 23；最终 wheel binary SHA-256 `97994016d1a2e73db0416461082e529812576a83e3ce4649a4b50e4a237144cd`（mapped inode `3802510`）通过 row 7 原序列及正文实际滚动、边界、scrim、title/footer、Cancel／Escape、1500×1000 和关闭后的正常 grid wheel。最终 wheel binary 未重跑宽度完整主链与其他先前日期／foreign 矩阵；详细覆盖、恢复记录及未验证边界见 [HANDOFF.md](HANDOFF.md)。这些受限 macOS 原生结果不代表外部 Office/WPS/LibreOffice 互操作，也不关闭本节其它高级功能 TODO。

**DOCX／DocxXML 艺术字安全边界（本批）**：DOCX 主文档只接受规范 namespace 路径和六个 preset（`textNoShape`、`textCurveUp`、`textCurveDown`、`textWave1`、`textInflate`、`textDeflate`）；`textNoShape` 不带 guide，CurveUp／CurveDown／Inflate／Deflate 仅接受 `adj` 与 `val <integer>`（各自上限依次为 0.56338、0.56338、0.2、0.375），Wave 仅接受 `adj1` 0..0.2 和 `adj2` -0.1..0.1 的 `val <integer>`。文本填充／轮廓／效果须与当前 writer 语义树一致，且只支持文本框内统一的 run 效果；未知 preset、自定义 guide／warp、外来或不一致 effects、混合 run 效果、正文文本框外 W14 effects 及 VML textpath 均拒绝导入。预检覆盖主文档、styles、comments、footnotes、endnotes 和 section 实际引用的 header/footer；这些非主文档部件出现艺术字时在媒体提取前以 Unsupported 和部件路径拒绝，不映射成可编辑对象；不扫描自定义 XML 或其他未知部件。DocxXML 只对实际建模的 TextBox 校验已支持 `art-*` 属性；`art-size` 限有限数值 `2/1.5..3276/1.5`（不要求半点量化），序列化使用最短可往返 `f32` 表示，并为兼容旧产品输出接受下边界 `1.333`；未知／非法值拒绝。未知 block／inline 子树仍走既有 Raw 路径，不递归解释其中嵌套的 `text-box`；这不是 DOCX opaque 子树保留。空文本艺术字输出带字号样式的 run，避免文本为空时丢失艺术字样式。任意外来 preset／custom guide／effects 的编辑、DOCX opaque 保留及完整矢量 PDF 均未完成；本批未做原生或 CI 验收。

| 功能 | 已实现的操作与存储 | 边界 |
|---|---|---|
| 图表 | 共用模型与 Canvas／PDF 渲染；表格插入、属性重编辑、逐系列草稿、显式读取及源签名检查、刷新、删除、配色、浮动拖动／缩放与分页 PDF；演示类型、配色、CSV 数据编辑和逐系列草稿 Apply；同轴 Column+Line Combo 使用全局系列顺序、共用类别／数值轴和系列级颜色；XLSX 绘图锚点、PPTX 图框及 chartSpace 往返。根 crate 的 GPUI 自动化通过真实点击覆盖 Slides 系列草稿布局、裁剪滚动、Apply／Cancel、历史及模态隔离；这是自动化覆盖，不是原生 UI 验收 | Combo 限 2–64 个系列、总数值点不超过 10,000，且至少一个 Column、一个 Line；不支持次轴、其他混合类型或完整外来样式编辑。没有一般 Office/WPS 互操作承诺。饼图限单系列非负数；外来刷新仅接受本地单格／一维引用与一致类别绑定，拒绝外部／3-D／名称／联合／结构化引用；数值类别保持 `numRef`，以原缓存 `formatCode` 和 IronCalc 格式器展示；刷新只修补缓存，属性编辑可能规范化未建模样式；未知／不支持类型保留原部件。此阶段未启动原生 UI，也未验证外部办公软件互操作 |
| 数据透视表 | 标准 XLSX pivotTableDefinition／pivotCacheDefinition／records 的 worksheet／defined-name／table 源、多行／列／页字段、所选项和 Sum / Count / Average / Min / Max；新建与外来导入均可重编辑、刷新、删除／转值、统一撤销，编辑外来部件使用独立缓存并保留未知部件；删除／转值先提交单元格编辑，使首次撤销恢复透视表；应用内数值区间分组通过自有 manifest v4 与 raw numeric cache records 保存／往返；日期 Calendar Days（月-日）可与 Year／Quarter／Month 组成最多四层，自有配置使用 manifest v5；自有 Every N days（N=2..32767、仅 Days）使用 manifest v6，raw dates／records 保持原始结构；自有含时间单位的日期与时间组使用严格 manifest v7；自有手动离散分组支持有序多层，可同时分组多个 raw 字段并以较早生成字段嵌套，成员保持 typed identity，未分配值保留；含独立草稿 Apply／Confirm／Reload、组与成员搜索分页、refresh 按唯一 header 重绑及 history；使用 v9 manifest 写入并兼容读取 v8，manual 轴采用 General 显示标签并原子拒绝与未分组标签碰撞 | 限制源与输出规模，布局／样式规范化；应用内数值分组用精确十进制计算：S<E、I>0，普通桶 [L,U)，最后桶 [L,E]，超界值进入 <S／>E 哨兵桶；空起点／终点分别自动取源 min／max，自动 min=max 拒绝；长度≤128 字符、指数 -18..100、小数精度≤18；OOXML rangePr 起点／终点／步长，以及生成桶边界，均须经有限 double 最短往返字符串解析回 ExactDecimal 后与原值相等且相邻边界可区分；否则拒绝；超精度或 100000 逻辑单元格／桶预算也拒绝。外来任意数值分组仍只读；引擎拒绝向外来普通／日期透视表新增 numeric 分组，UI 禁用该模式并提示从源数据新建。日期限定为 1900 整数 serial（拒绝虚构的 1900-02-29 整天；含时间组拒绝 `60 <= serial < 61` 的全部值，包括 60.x）：Calendar Days 固定 366 个 `MM-DD` 日域、独立 Days 按月日跨年合并；Every N days 以 S 锚定闭区间 `[S+kN,min(S+(k+1)N-1,E)]`，要求 S<E，自动 min=max 拒绝、跨虚构的 1900-02-29 日期范围不支持，末桶截到 E，边界外进入独立哨兵，标签为完整 ISO 起止日期。外来 Days 仅接受逐项确证的 `MM-DD`／英文 `d-MMM` 域、午夜范围与 interval absent 或 1；外来 interval>1 保持只读，配置外来 pivot 新增 N>1 被拒绝。未声称 Excel/WPS 分桶兼容。外来 `discretePr` 仅在 base/par 链、typed `sharedItems` 与 `groupItems` 映射严格验证时可编辑；未知、混合或 malformed 结构（包括生成 `cacheField` 的未知兄弟子元素）继续只读 opaque 并保留原部件；生成字段的外部名称／caption 保留，内部逻辑索引仍按顺序生成；含未被记录或筛选使用的 raw `sharedItems` 值的缓存目前仍只读；纯时刻、小数秒和高级透视仍未完成；自有日期时间组仅支持真实日期整秒。计算项、外部／OLAP、show-values-as、复杂扩展、切片器和不支持的页筛选也保持只读。XLS 不保留数值分组并给出明确兼容性损失；透视缓存不在工作表常量的 1904 epoch 转换范围内，日期缓存边界见下方 Sheet 日期说明。 |
| SmartArt 图示 | 自有节点草稿支持 1–32 个稳定 ID 节点增删／重排／parent、normalized frame、显式 connections 和七布局（Process／Hierarchy／Cycle／List／Grid／Radial／Pyramid）；直线／横／纵肘形及最多 64 点的 normalized 自由折线路由共用画布、PDF 与缓存几何，保存为严格 v4（旧 v1/v2/v3 独立解码）；文字、三套配色、填充／轮廓／阴影、Apply／Cancel 与 Undo／Redo。外来图示保留原样并提供两个独立副本命令：Editable cache copy 严格转为可编辑普通组；Execute layout copy 从 data+layout XML 运行有界 snake／lin／composite 子集，不依赖绘图缓存，生成新 ID 普通组，不取得外来部件所有权。副本先保存并重开校验，再提交撤销历史；原对象不被替换 | 外来布局仅支持 `ch`／`self`／sequence `followSib`、`presOf`、`cnt`／`var(dir)` 分支、行列 snake／lin，以及 w/h/l/t/ctrX/ctrY 命名几何约束；snake／lin 的 `w(node)` 宽度因子仅接受缺省或恒等 `fact=1`，非恒等系数显式报不支持（当前不实现该约束的尺寸求解）。字节／深度／节点／数据点／展开数、引用、环和几何均有限制。未实现通用约束求解器；未知算法、参数、规则、约束、布局元素或无法无损转写的缓存形状均报不支持，不使用缓存几何代替执行结果。缓存副本不接受图像／嵌入对象、自定义 preset 调整及未建模扩展；执行副本文字／样式为明确的简化表示。真实外部 fixture 由 `PUREOFFICE_POI_SMARTART`／`PUREOFFICE_LO_SMARTART` 指向本地文件运行，不随仓库分发；未实测的外部互操作不得据此推断。List／Grid／Radial／Pyramid 仍是自有 `cacheLayoutOnly`，不代表任意 Office/WPS 互操作 |
| 外来 SmartArt 验证矩阵 | 外部文件可通过 `PUREOFFICE_POI_SMARTART`／`PUREOFFICE_LO_SMARTART` 本地可选测试运行，文件不随仓库分发 | [Apache POI `SmartArt.pptx` default snake](https://raw.githubusercontent.com/apache/poi/trunk/test-data/slideshow/SmartArt.pptx) 已运行并生成 5 个可编辑形状；删除或污染 drawing cache 时执行结果相同，且与污染缓存几何不同。[LibreOffice `hProcess3`](https://github.com/LibreOffice/core/blob/970e4f2194616485e9585b370f965cb61a34e096/sd/qa/unit/data/pptx/smartart-linear-rule.pptx) 被明确拒绝（`foreign presentation child has no data mapping`）；背景箭头几何未测量、无几何通过。原生视觉及外部办公软件互操作未验证。缓存副本拒绝 `custGeom`、隐藏形状、垂直／旋转文字、strike、自定义项目符号／间距、未知 preset geometry、部分连接引用及非默认 root-group 旋转／翻转；缺省边距及部分 inset 按 OOXML 默认值读写，显式零值也往返；Canvas 与 PDF 共用按 inset 感知的富文本预览，保持混合 run、旋转和文字阴影，原生视觉保真仍未验证 |
| 修订跟踪 | 正文和表格单元格内文字的插入／删除与替换，回车和合并段落，粘贴或插入的多段文字、列表、表格、图片和分隔线（一次粘贴是一条修订）；跨段、跨单元格、整个表格、图片、分隔线和分页符的删除与替换（一次删除是一条修订）；审阅列表显示作者、日期、文本，可定位并接受／拒绝；设置与修订标记支持撤销／重做，DOCX `w:trackRevisions`／`w:docVars`、DocxXML 和恢复往返；合并域等域（连同域代码）、拼音指南、带圈字符、字符间距、双行合一和超链接文字的插入／删除可往返，除超链接外改格式的修订也可往返 | 把表格粘贴到单元格上、公式和脚注等行内对象、代码块、插入分页符、分节符、目录、文本框、图表、附件及页眉页脚修改均不建模；跟踪开启时拒绝并提示（粘贴时略过），关闭后可继续这些操作。引用、高亮块、分栏和代码块粘贴为普通段落。不是所有外来修订类型的完整实现。macOS 原生主流程已验收：正文／单元格 Ins/Del；当前／全部／选区审阅及即时 Undo/Redo；FindBar／Replace All 计数 2→0→2→0；foreign Ins 内部及混合批量原子拒绝；DOCX 保存后新进程读回并继续编辑；PDF 插入蓝色下划线／删除红色删除线；精确 PID SIGKILL 后恢复作者设置与新增修订、恢复后审阅 Undo、另存后新进程读回。真实 IME composition、单行粘贴及外部办公软件互操作未测 |
| 艺术字 | 填充、轮廓、阴影、字号、五种变形及强度、两色渐变、辉光、倒影；自有艺术字编辑／撤销、DOCX／DocxXML 往返；空文本仍保留样式 | DOCX 仅接受主文档中能由当前模型无损表示的 warp/effects；非主文档 story 的艺术字明确拒绝。DocxXML 对实际建模 TextBox 严格校验 `art-*`，通用 Raw／inline 子树保持原路径。PDF 为效果栅格层加可搜索文本，不是完整矢量艺术字；任意外来效果编辑、opaque 保留及外部互操作未完成；本批未做原生或 CI 验收 |
| Markdown | CommonMark 0.31.2：652 个官方语义样例通过；[GFM 0.29 fixture／来源](../crates/core/tests/fixtures/gfm-0.29-spec.README.md)：672 个（670 启用、2 上游禁用），双 golden 矩阵为 661 个旧版匹配、9 个现代版本差异；源码／直接导出／DocxXML 三路径严格核对所选 golden。产品全扩展 672 源例 fidelity 通过；脚注单列为产品扩展。对齐 GFM 列可编辑并往返；单列单一一致的段落对齐可导出，混合 per-cell 对齐无法由 GFM 表示，按默认分隔符导出。script/style 精确 raw-source span 在可编辑标题前后通过 Markdown／DocxXML 回归（仅验证源码保真） | 单独成段的图片（含替代文字）显示为图片，替代文字即图片描述；带标题、行内或外套链接的图片仍是源码块。复杂内容以惰性源码块保留，不执行 HTML／脚本或声称视觉渲染；未编辑字节/BOM/CRLF 与资源冲突保护仍保留。编辑后保存时，用户自己的本地图片按原位置写相对链接，不复制，找不到的也保留链接；应用自己的图片复制到 `assets/`。导出 PDF 与导出 HTML 内容相同，由系统 WebView 按 A4 浅色排版，不加载网络图片（Linux 暂无） |
| 崩溃恢复 | 全部脏标签定时备份、连续输入不延迟；元数据与内容单文件原子写；恢复校验、失败保留、成功保存清理；关闭前备份，失败阻止关闭 | 兼容旧双文件备份；恢复副本不自动覆盖原路径；正常重启及 crash630 五组件范围、rootfix 一个 PPT 动画子情景的 SIGKILL 已验收，覆盖面与未测边界见下文；恢复记录按唯一 ID 操作 |

外来手动分组若嵌套成员依赖仅由隐藏排除项保留、但已不在记录／筛选／较低层显式成员中的 raw 值，目前保持只读并保留原部件；不开放会在刷新或编辑时丢失父域的链。

SmartArt 受限 macOS 原生验收使用 binary SHA-256 `26deb1663d287cb4655a084a38147c9d699f15680289b9e26b80dbab66c23a5b`：主链及新 PID 两轮保存／PDF、640×480 的 32 节点编辑、受控 SIGKILL 恢复、七布局和 synthetic opaque 两轮部件保持通过。主录像不含后续补测；补测证据仅为截图与文件审计。PDF 无裁剪仅验证 primary Radial，不外推至 32 节点或手动重叠。

自有“日期与时间”分组保留一个逻辑字段布局：最细单位为源 base，derived fields 按从小到大追加；cache records 仅写 raw-width 项，不生成 Cartesian domain。含时间组要求至少一个时间单位、`day_interval=1` 且无 numeric group；seconds bounds 必须是递增 ticks，auto min=max 拒绝，范围可跨虚构的 1900-02-29 日期，但源值与端点拒绝整天（`60 <= serial < 61`，包括 60.x）。自动／固定 bounds 均为秒精度；仅允许最多一相邻 double ULP 来容纳精确整秒序列号的二进制表示误差，不会把小数秒普遍舍入为整秒；ISO 输入严格为 `YYYY-MM-DDTHH:mm:ss`（UI 接受一个空格分隔符并规范化），不接受 timezone、fractional seconds、纯时刻或非真实日期。v7 `date_group` 仅允许 `field`、`units`、`bounds_seconds`，旧 v3/v5/v6 manifest 结构保持不变。time sharedItems 保存整秒 `<d>` 原始日期时间，包含 date flags；不写 `groupInterval`。时间组的界限与桶逻辑只承诺 PureOffice 内部一致性，未声称外部兼容。规范参考：[OpenXML GroupByValues](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.spreadsheet.groupbyvalues?view=openxml-3.0.1)、[VBA Range.Group](https://learn.microsoft.com/en-us/office/vba/api/excel.range.group)、[MS-OI29500 rangePr](https://learn.microsoft.com/ms-my/openspecs/office_standards/ms-oi29500/26ccde01-7f1e-47eb-9973-80dad81e6e0e)。

Calendar Days macOS 原生复测（fresh binary SHA-256 `266d747ec186305bf919c59851a63a97a88c49cec5fee33e79bda9815ff330b1`，mapped inode `3709942`）覆盖自有 Days／四层、小窗口、原子拒绝、manifest v5 两次保存与三个独立读回进程、PDF 和当前构建 SIGKILL；外来 Year/Month 加 Days 通过。外来 Days 手工 fixture 首轮缓存错误已由正确 fixture 重跑替代（未改产品代码）。v6 单字节变异只读，普通编辑保存后 manifest 与 7 个 parts 原样保留且新进程仍只读；Days→XLS 仅显示通用 pivot 提示，Cancel 才阻止继续；640×480 提示正文顶／底滚轮不影响背景 row 5。Office/WPS 互操作未验证，证据与录屏见 [HANDOFF.md](HANDOFF.md)。

上文 Calendar Days 原生报告中的“v6 单字节变异只读”来自尚未实现 Every N 的历史构建；它当时把 v6 当作未知版本。当前合法 Every N 使用完整 manifest v6；仅将 v5 的 version 改为 6 而缺少 `day_interval` 的文件仍 fail-closed，当前复测保留 manifest 与 5 个 parts。旧报告不表示当前合法 v6 被拒绝。

包含图表／透视的表格必须使用 XLSX 系列格式，包含图表／图示的演示必须使用 PPTX 系列格式；不静默写入丢失对象的旧格式。

**Sheet 日期系统与时刻输入（有限支持）**：XLSX／XLSM／XLTX 对 `workbookPr/@date1904=1|true` 做 XML 验证，并在保存用包中清除标记；清除逻辑局部重写根 workbook 的直属 `workbookPr` 开始标签，支持合法元素前缀、单双引号、等号空白和 XML 字符引用，失败关闭。XLS／ET 在样式恢复后按 `fAtrNum` 与有效父 StyleXF 数字格式字段解析有效 XF 数字格式；DateMode=1 仅将识别到 `y` 或 `d` 的非公式数值常量加 1462，时钟／时长和普通数值不平移，之后重算公式并置转换标记。已有时钟格式单元格接受 24 小时 `H:M[:S]` 文本为数值；越界数字时刻（如 `6:60`）被拒绝，普通文本与 apostrophe 文本不转换。该路径不覆盖月份单独格式、其他 XF `fAtr*`、公式内字面序列号、AM/PM、General／elapsed 文本、图表／透视日期缓存或 XLSB／ODS。

独立 1900 对照曾在引擎补丁前发现 serial 0 显示 `#VALUE!`、serial 1 显示 `1899-12-31`；固定版 `ironcalc_base 0.9.1` 本地补丁现使用共享序列日历处理 serial 0／虚构 serial 60，并迁移日期显示、基础公式、解析及月／工作日运算。`from_excel_date` 对 serial 0／60 明确报错；普通 WEEKNUM 基于共享 serial weekday 计算并拒绝 serial 0，ISO WEEKNUM 类型 21／ISOWEEKNUM 对 serial<61 明确返回 `#NUM!`。依赖真实公历日期的 DATEDIF／YEARFRAC 与金融算法不声明兼容虚构日；其他早期金融／ISO 周／工作日范围也未完整验证。规则依据为 Microsoft 1900 闰年说明与 Pearson 第三方兼容资料，未直接实测 Excel。月份单独格式、公式内字面序列号、图表／透视日期缓存及 XLSB／ODS 仍未完成或验收。

历史 1900 原生 smoke（该本机检查发生于当前引擎补丁之前）将 B2 从 10 改为 11，Undo 恢复 10、Redo 恢复 11，另存并新进程读回；B2=11、原始数值 serial 0／1／1462 和 workbookPr date1904=0 均保留。三个测试进程无错误并已关闭。证据位于 `/Users/devin/.devin-files/date-system-native/run primary`，录屏为 `/Users/devin/screencasts/date-system-native/date-system-native-edited.mp4`。该夹具使用 General 格式数值，不验证日历格式显示，也不作为当前引擎补丁的 native 验收证据。换算实现前的 1904 smoke 显示双语不支持状态，且无绑定表格的空白回退；Cmd-S 后 AXCancel 取消保存面板，未产生文件。保存面板被 harness 浮窗遮挡，结果由 AX 检查而非像素确认。

最新受限 macOS 原生批次使用 fresh binary SHA-256 `2e030067aaf945e0b40380201b5cc6f58e40b647e43e2928eb1c08771522e6d1`，计划主链均通过：冻结 1900 与边界/WEEKNUM、默认 DATE 格式 XLS/XLSX 新进程读回、多工作表、1904 连续两次保存与时钟输入、非法 `date1904=yes` 拒绝且取消后无产物、两类未保存工作簿实际 SIGKILL 后恢复／另存／新进程读回而无二次平移。正常 add-in 来源的 WEEKNUM 正例通过原生路径；伪装来源 negative 与重复 metadata 排列仅自动化覆盖。

XLS 只保留一／二参数 WEEKNUM 单元格公式的 BIFF add-in 路径；未知函数仍报告损失，条件格式与定义名称公式不支持。`m/d/yyyy`、`m/d/yy`、`yyyy-mm-dd` 通过自定义 FORMAT/XF 保留并覆盖 XLS→重开→XLSX。上述原生批次不验证真实 Office/WPS、跨平台、断电／损坏、早期 ISO<61 的外部兼容或虚构日金融算法；这些仍是未完成边界。

GFM 原生 QA 批次编号 630（非自动化测试总数）覆盖真实可编辑的对齐 escaped-pipe 表格（Count 2→3）、Before 标题、嵌套任务即时撤销／重做、惰性 raw marker 应用／撤销／重做／取消；新 .md 保存后新进程打开，script/style 除有意 marker 外精确保留，普通重启恢复通过。它不代表 HTML 视觉渲染验收。

crash630 原生批次在五个标签均有脏改动、且确认五份定时快照后，对已核验的仓库进程执行 SIGKILL；同一 home Recovery、五个新本地保存文件和新进程重开均为 5/5。范围限 Writer 段落、Sheet B1/B2 与已刷新图表、Slides SmartArt 文本、PDF 便签及 Markdown 标题／计数／任务；输入哈希不变，备份只在安全保存后清除。证据位于 `/Users/devin/.devin-files/crash630/`（final-state630、sigkill、restoration、saved-file audit）；录屏已交付。此五组件矩阵不含动画。

独立 legacy-PPT rootfix 原生批次另验证一个动画恢复子情景：Wipe 2.4 s、Left 与 `RECOVER_WIPE_ROOT` 已进入快照；核验并仅 SIGKILL PID 18955 后 Recovery 1/1，Wipe 恢复播放 left→right，slide 3 的 Automatic 动画保持静态并带只读警告；另存恢复副本及 PPTX 新进程读回通过。原始 PPT 字节未变。主流程还验证 Preview／Escape 后 Duplicate 的 Cmd-Z／Cmd-Shift-Z、动画字段与命令搜索焦点保护、Audience 直接关闭及 Writer 历史。证据在 `/Users/devin/.devin-files/legacy-animation-native/run-rootfix`，录屏在 `/Users/devin/screencasts/legacy-ppt-rootfix-native/legacy-ppt-rootfix-native-edited.mp4`。此结果只扩展一个具体场景，不表示完整动画 SIGKILL 支持；Fade／Appear、组／母版／现代时间树、其他方向 Undo／Redo、多效果重排，以及硬件断电／磁盘损坏仍未验收。

本会话 macOS 原生验收（测试代理执行）还覆盖合并表格、外来透视、五组件焦点、动画编辑／历史／播放／Presenter 及文本框共享换行；rootfix 的单一 legacy-PPT 动画 SIGKILL 子情景单独限定如上。最新 fresh-home `scripts/check.sh` 结果见 HANDOFF；跨平台原生行为、Office/WPS 外部互操作和真实打印仍未验证；非网格表／母版右边缘墨迹变化最多 4px，未造成换行／裁切。

### 其他组件与跨平台状态

- 打印预览已做（writer/sheet/slides/pdf 共用 `src/print_preview.rs`；macOS 使用 PDFKit，Windows 有打印后端，Linux 经 CUPS `lp` 打印到默认打印机；Linux 未实机验收）。
- PDF 阅读器：文字搜索、跨页选择、双击选词、页旋转／删除／重排／合并／提取／拆分；高亮、下划线、便签和手绘写入原生批注与外观流，窗格可删除／编辑便签并撤销重做；支持只读本地目录书签。macOS 原生验收覆盖四类批注、保存后与新进程读回、90°／180°基线、滚动命中、保存失败保护及崩溃恢复副本。引擎测试还覆盖 270°／文字矩阵旋转、未知批注透传与外观、间接数组、畸形输入及循环书签；外部 URI 不导航。剩：无 ToUnicode 字体／扫描件无文字层，OCR 不在当前能力内；外部软件和真实打印未验证。
- 笔记库停用代码已清理（`#[allow(dead_code)]` 摘除，`Workspace::new`/`DocOpen::path` 等删除）。
- 深色模式：已做。设置 › 外观可选跟随系统 / 浅色 / 深色（`settings::sync_dark` → `theme::set_dark`）；外壳用 `fluent::*` 的 Fluent 2 深色 token（窗口 0x1F1F1F、卡片 0x2D2D2D），文档内容经 `theme::adapt` 自动反相，纸面仍白。细节：对话框「×」走 `fluent::hover/pressed`（浅色 0xF0F0F0/0xE0E0E0 ↔ 深色 0x383838/0x4D4D4D）、说明文字走 `c(0x999999)` 适配、stub 占位页和 writer 纸面一样在 `theme::light` 区、toast 深色取 0x3B3B3B。截图见 docs/screenshots/dark/（d* 系列：首页 / Ribbon / 查找栏；m* 系列为旧笔记 UI）。
- 表格新功能截图：自动筛选面板与筛选结果（`sheet-autofilter-panel.png` / `sheet-autofilter-filtered.png`）、排序（`sheet-sort.png`）、填充柄（`sheet-fill-handle.png`）、条件格式对话框 / cellIs / 色阶 + 数据条（`sheet-cf-*.png`）、选择性粘贴菜单与结果（`sheet-paste-special-*.png`），都在 docs/screenshots/。
- Windows：已有 PDF 导出、字体候选、CFB 与原生打印代码；CI 包含 Windows 构建和 Linux 检查。本次会话仅在 macOS 运行，Windows 构建／实机／真实打印及外部办公软件互操作仍需独立验证。
