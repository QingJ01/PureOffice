# 真实格式验证报告（task-43）

> 基线：`cf84ec3f21841`（HEAD，2026-11-09 19:28 -0800）的源码快照
> 验证日期：2026-11-09
> 工具：macOS 15.7.9 / `unzip -t` / `textutil` / `qlmanage -t`（QuickLook）/ libxml2(lxml 6.1.3) /
> openpyxl 3.1.5 / python-docx 1.2.0 / python-pptx 1.0.2 / Pillow 12.3.0 / calamine 0.38.0
> 原则：**不启动、不自动化 Office / WPS 等任何外部办公应用**；只读验证，不改产品代码。

---

## 0. 结论速览

| 格式 | 生成 | 第三方读回 | QuickLook 渲染 | 结论 |
|---|:--:|---|:--:|---|
| `.docx` | ✅ 9.8 KB / 16 部件 | ❌ python-docx 报 XML 错（`word/settings.xml` 非良构） | ❌ 解析失败 | **P0：`settings.xml` 属性间缺空格，所有 docx 导出都有** |
| `.doc` | ✅ 18.9 KB | ✅ textutil 读回文字与粗/斜/下划线/表格 | ✅ | 可用；脚注/批注/图片/列表/修订已写读回（task-40），其余 P2 |
| `.xlsx` | ✅ 6.3 KB / 11 部件 | ✅ openpyxl：值、公式、`autoFilter`、条件格式、字体、边框 | ✅ | 通过 |
| `.xls` | ✅ 3.5 KB | ✅ calamine：9×4 区域、值与 BIFF8 公式 `SUM(B2:B5)` | ✅ | 通过（筛选/条件格式不写入，见 §6） |
| `.pptx` | ✅ 14 KB / 28 部件 | ✅ python-pptx：标题/表格 2×2/组合/`p:transition fade` | ✅ | 通过 |
| `.ppt` | ✅ 12 KB | ⚠️ 自读回：2 页；**表格退化成文本框、组合被摊平、切换丢失** | ✅（首屏与 pptx 像素一致） | 可用但有损（P1/P2） |
| `.pdf` | ✅ 18.4 KB | — | ✅ | 渲染器通过（只覆盖核心 PDF 后端，见 §6） |

**一句话**：表格与演示的 OOXML 侧结构干净、可被独立库读回；文字的 `.docx` 有一处**高严重度**的 XML 良构问题，会挡住严格解析的读者（QuickLook、python-docx、libxml2），必须优先修。

---

## 1. 方法与边界

### 1.1 为什么验证 HEAD 快照

验证开始时工作区有未提交的「文本框（`BlockKind::TextBox`）」改动，`pureoffice_core` 编不过：

```
error[E0004]: non-exhaustive patterns: `&model::BlockKind::TextBox(_)` not covered
  --> crates/core/src/docx.rs:446
  --> crates/core/src/docxml.rs:987
  --> crates/core/src/markdown.rs:95
```

报告定稿时工作区仍在改动中，`crates/core/src/docx.rs:1945` 是一段没写完的 VML 字符串（`error: expected one of ) , . ? or an operator, found #`），也就是说**本报告的全部结果对应已提交的 HEAD**，不对应某一刻的半成品工作区。因此用只读方式取稳定基线，不打断正在改代码的同事：

```sh
git archive HEAD | tar -x -C /tmp/po-head     # cf84ec3，工作树零改动
```

> 说明：`word/settings.xml` 的缺陷在**当前工作区**同样存在（`crates/core/src/docx.rs:1334-1335`），不是快照独有的老问题。

### 1.2 三方对拍的定义

| 方向 | 工具 | 说明 |
|---|---|---|
| 生成 | `tools/verify/gen`（本任务的夹具生成器，path 依赖到指定源码树的 `crates/*`） | 调用各引擎公开导出 API，不走 UI |
| 读回 1（独立实现） | python-docx / openpyxl / python-pptx / calamine / textutil | 与被测实现无共享代码 |
| 读回 2（结构） | `unzip -t`、自写 `opc_check.py`（ZIP CRC、`[Content_Types].xml`、所有 `.rels` 解析、部件可达性）、libxml2 良构检查 | 只查包与 XML 规范，不查语义 |
| 渲染 | `qlmanage -t`（QuickLook 系统渲染）+ Pillow 统计非白像素 | 渲染失败/空白会暴露解析或布局问题 |

特意**没有**做的事：不调用 Word/Excel/PowerPoint，不打开打印面板（仓库规则），不跑 GUI（避免抢焦点）。

### 1.3 复现

```sh
SRC=/tmp/po-head tools/verify/run.sh /tmp/verify-run      # 或 SRC 省略 = 当前工作区
# 产物 /tmp/verify-run/*.{docx,doc,xlsx,xls,pptx,ppt,pdf} + ql/*.png + summary.txt
```

---

## 2. 夹具内容（代表性文档）

| 组件 | 覆盖要素 | 产物 |
|---|---|---|
| 文字 | 标题 1/2、粗/斜/下划线/删除线/颜色/上标、**修订（插入+删除）**、**脚注**、行内公式（OMML）、公式文本、**批注锚点**、**四周环绕图**（`wrapSquare`）、合并单元格表格（4×2，首行表头）、分页符、页眉 + 页码页脚、真实 TOC 域 | `writer.docx`、`writer.doc` |
| 表格 | 5 行数据（中文/数字）、`=SUM(B2:B5)`、`autoFilter A1:C5` + 自定义条件 `>3`、条件格式 `cellIs >4`（浅红填充）、细边框、字体「黑体」、填充柄序列 | `sheet.xlsx`、`sheet.xls` |
| 演示 | 封面标题、标题文本框、**2×2 表格**、**组合（组内含圆）**、**淡入切换** | `slides.pptx`、`slides.ppt` |
| PDF | 标题 + 正文 + 红框单元格（中英混排），A4 595×842 | `writer.pdf` |

> 夹具代码：`tools/verify/gen/src/main.rs`；读回工具：`tools/verify/{opc_check,readback}.py`、`gen/src/bin/{xls-read,docx-roundtrip,ppt-read}.rs`。

---

## 3. 分格式详情

### 3.1 `.docx` —— 一个 P0，其余全部达标

**包结构（通过）**

```
[Content_Types].xml  _rels/.rels  docProps/{app,core}.xml
word/{document,styles,settings,numbering,fontTable,comments,footnotes,header1,footer1}.xml
word/theme/theme1.xml  word/media/image1.png  word/_rels/document.xml.rels
```

- `unzip -t`：`No errors detected`
- `opc_check.py`：`ok=True parts=16 errors=0 warnings=0 unreachable=0`（Override 全存在、rels 全解析、无孤立部件）
- 部件语义抽查（XSD 顺序/写法均正确）：
  - 修订：`<w:ins w:id …><w:r><w:t>新增</w:t></w:r></w:ins>`、`<w:del …><w:r><w:delText>删除</w:delText></w:r></w:del>` —— 删除用 `w:delText` 是**对的**（常见错误写法是 `w:t`）。
  - 批注：`commentRangeStart → run → commentRangeEnd → commentReference`（`CommentReference` 样式）齐全。
  - 脚注：`footnotes.xml` 含 separator / continuationSeparator / 正文；正文引用 `<w:footnoteReference w:id="0"/>` 与部件一致。
  - 环绕图：`<wp:anchor …><wp:simplePos/><wp:positionH relativeFrom="column">…<wrapSquare w:wrapText="largest"/>`，`behindDoc="0"`。
  - TOC：`<w:instrText> TOC \o "1-3" \h \z \u </w:instrText>` + `PAGEREF` + `_Toc…` 书签；`<w:updateFields w:val="true"/>`。
  - 页眉/页脚：`headerReference/footerReference`，页脚 `PAGE` 域。

**致命问题：`word/settings.xml` 不是良构 XML**

```
<w:settings xmlns:w="http://…/main"xmlns:m="http://…/math">
                                   ↑ 少一个空格
```

- libxml2：`attributes construct error, line 1, column 138`
- QuickLook：`parser error : Couldn't find end of Start Tag settings` → 无缩略图
- python-docx：`XMLSyntaxError: attributes construct error` → 完全打不开
- 对比：`textutil`（Cocoa 解析器宽松）能读，且把该部件修好后 **QuickLook 立即能出图、python-docx 能读**（见 §4 复现），证明问题仅此一处。

**影响面**：夹具里 8 个 docx（1 个合成 + 6 个模板 + 1 个 OMML 样例）**全部**命中，与该 `const` 是否被使用无关。Word 不在本机无法实测，但按 OOXML 规范这是非良构 XML，属于必然的兼容风险（Word 通常会提示「内容有问题，需要修复」）。

**根因**（当前工作区行号）：

```rust
// crates/core/src/docx.rs:1334（当前工作区；快照 1253）
<w:settings xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"\
// crates/core/src/docx.rs:1335
xmlns:m=\"http://schemas.openxmlformats.org/officeDocument/2006/math\">\
```

Rust 字符串里的 `\`+换行会吃掉换行**和**下一行行首缩进，于是两段属性粘在一起。同文件的 `APP_PROPS`（`docx.rs:1242`）在 `\` 前留了空格，所以 `docProps/app.xml` 是正常的 —— 照那个写法即可。

**风险项（P2）**：脚注 id 用 `-2/-1/0`，而 Word 惯例是 separator=`-1`、continuationSeparator=`0`、正文从 `1` 起。当前内部自洽（引用也是 0），严格读者可能把 id 0 当成分隔符。

### 3.2 `.doc` —— 可用；脚注/批注/图片/列表/修订均已读回（task-40）

- `file(1)`：`Composite Document File V2 Document … Word`（由 `crates/core/assets/base.doc` 模板写出）。
- `textutil -convert txt/html`：正文完整；HTML 里 `<b>/<i>/<span.s1 underline>/<span.s2 line-through>`、居中标题、带边框表格都在。task-40 后 textutil 读回还包含脚注正文与批注正文（作为尾段文字），图片锚点被正常消化。
- QuickLook：✅（非白 2%，字号层级可辨）。

**task-40 新增（MS-DOC 逐项核对实现 + 往返测试 `notes_lists_and_pictures`）**

| 特性 | 读 | 写 |
|---|---|---|
| 内嵌图片 | U+0001 锚点 + sprmCPicLocation → Data 流 PICF，PNG/JPEG/WMF/EMF 签名嗅探，提取到 `assets/` | `BlockKind::Image` → PICF + OfficeArtInlineSpContainer（pibBlip），写 `/Data` 流 |
| 列表 | sprmPIlfo/PIlvl + PlfLst/PlfLfo → Bullet/Ordered（nfc 0x17=无序） | Bullet→lsid1（\u{F0B7} 符号），Ordered→lsid2（"%1."） |
| 脚注 | footnote 子文档 + PlcffndTxt/Ref → `InlineKind::Note` | U+0002 引用 + 分隔符段（注 0-2）+ 正文段落 |
| 批注 | U+0001/0005 锚定区间 + PlcfandTxt/Ref + annotation 子文档 → `doc.comments`+`Marks::comment` | Marks::comment 首个 run 开闭锚点，注释段 0x02+0x05 引导 |
| 修订 | sprmCFRMarkDel/Ins → `Marks::tracked`（Del 附带删除线） | `Marks::tracked` ↔ 同上 |

**已知限制（MVP）**：批注作者/日期不往返（andTxt FRD 无该字段）；批注只锚定首个带标记 run 的区间；bullet 字距用 Symbol 字体名 \u{F0B7}（无 Symbol 字体的查看器显示可能不同）；endnote 未实现；图片经 `image` crate 归一化为 PNG/JPEG（矢量 WMF/EMF 只读不写）。

### 3.3 `.xlsx` —— 通过

| 检查 | 结果 |
|---|---|
| `unzip -t` | No errors |
| OPC | `ok=True parts=11 errors=0 warnings=0 unreachable=0` |
| XML 良构 | 全部部件通过 |
| openpyxl 值 | `城市/销量/备注`、`北京 3`、`上海 5`、`北京 7`、`广州 9`、`=SUM(B2:B5)`、`合计` |
| 自动筛选 | `auto_filter: A1:C5`；`filterColumn colId=1 → customFilters(operator=greaterThan, val=3)` |
| 条件格式 | `B2:B5 cellIs greaterThan 4`；`styles.xml` 有对应 `dxfs count=1`（`dxfId=0` 不悬空） |
| 样式 | 数据区 `font.name=黑体`、`border.left` 存在 |
| 元素顺序 | `dimension → sheetViews → sheetData → autoFilter → conditionalFormatting`，符合 `CT_Worksheet` 顺序 |
| QuickLook | ✅（非白 8%） |

**小瑕疵（V-07）**：`workbook.xml` 写出空元素 `<definedNames></definedNames>`（合法但多余，Excel 自身不写）。另外根 `_rels/.rels` 里 `extended-properties` 排在 `officeDocument` 之前（合法，但按顺序取主部件的朴素消费者会误判 —— 本报告第一版检查器就踩了，已改成按 Type 识别）。

### 3.4 `.xls` —— 通过（BIFF8）

- `file(1)`：`CDFV2 Microsoft Excel`（由 BIFF8 写出，非模板）。
- **calamine**（独立实现）：`sheets=["Sheet1"]`、`9 行 × 4 列`，值逐格正确；公式区读出 `SUM(B2:B5)`，缓存结果 `24` 正确。
- QuickLook：✅（非白 13%，内容最多）。
- 未覆盖：`.xls` 不写筛选与条件格式（`crates/sheet/src/xls.rs` 无相关代码），本次夹具的这两项在 `.xls` 中预期缺失，**不算缺陷**，但需在文档里写明「xls 只保证值/公式/基本样式」。

### 3.5 `.pptx` —— 通过

| 检查 | 结果 |
|---|---|
| `unzip -t` / OPC | No errors；`ok=True parts=28 errors=0 warnings=0 unreachable=0` |
| XML 良构 | 全部部件通过 |
| python-pptx | 2 页；第 2 页 `[PLACEHOLDER, PLACEHOLDER, AUTO_SHAPE, TABLE, GROUP]`；表格 2×2（`项/值`、`行1/42`）；`groups=1` |
| 切换 | `p_transition=1`、`transition_fade=True`；XML `<p:transition spd="med"><p:fade/></p:transition>` 位于 `clrMapOvr` 之后、`</p:sld>` 之前（正确顺序） |
| 表格 XML | `<a:tbl><a:tblPr firstRow="1"/><a:tblGrid><a:gridCol w="2000000"/><a:gridCol w="3000000"/>…`，单元格 `txBody + tcPr` 完整 |
| 组合 XML | `<p:grpSp>` 含 `nvGrpSpPr`/`grpSpPr`（`chOff/chExt`）与子 `p:sp`；`cNvPr/@id` 全页唯一（1–7） |
| QuickLook | ✅ 首屏渲染与 `.ppt` 逐像素一致（sha256 相同） |

### 3.6 `.ppt` —— 可打开，但三处有损

自读回（`ppt::import`，同一实现，只验往返一致性）：

```
slides=2
 slide0: shapes=3 text=["", "", "真实格式验证"]
 slide1: shapes=5 text=["", "", "真实格式验证·演示", "项\t值\n行1\t42"]
         tables=0 groups=0 transition=None
```

| 编号 | 现象 | 证据 |
|---|---|---|
| V-04 | 表格退化成文本框（**已修，剩余限制**） | `ppt.rs` 仍按行列文本写出（OfficeArt 表格不写），但保存 .ppt 时状态栏提示「表格已按行列文本保存」；测试 `ppt_keeps_table_cell_text` 断言四个单元格文本往返保留 |
| V-05 | 组合被摊平（**已修**） | `ppt.rs` 写出 `msofbtSpgrContainer(0xF003)` 嵌套结构，读入 `read_tree`/`read_level` 还原 `Kind::Group`（frame 取子形状并集）；测试 `ppt_keeps_transitions_and_groups` 断言 `groups=1`、子形状 2 个、offset 保持 |
| V-06 | 切换效果丢失（**已修**） | 写 `SlideShowSlideInfoAtom(0x03F9)`（效果/速度/方向），读入同名 atom 还原 `Transition{Fade,Wipe,Push}` + `Direction`；测试同 `ppt_keeps_transitions_and_groups` |

QuickLook：✅ 首屏正常（说明 CFB 容器、母版、文本框写入没问题）。
**元数据污染（V-08，信息级）**：`file(1)` 显示 `Name of Creating Application: Microsoft PowerPoint`、`Last Saved Time/Date: Mon Apr 7 21:47:14 2003` —— 来自 `crates/slides/assets/empty.ppt` 模板，不是本产品自己写的。`.doc` 同理（`Os: MacOS, Version 10.4`）。若要对外发布，建议清理 SummaryInformation。

### 3.7 `.pdf` —— 渲染器通过（覆盖有限）

- `%PDF-1.3`，1 页，A4；`/Producer (macOS Version 15.7.9 (Build 24G830) Quartz PDFContext)`
- QuickLook：✅，缩略图里标题/正文/红框与红色居中文字全部正确（非白 1%）。

**覆盖说明**：本次调用的是 `pureoffice_core::pdf::render(&PdfDoc)`（核心绘制后端），**没有**覆盖 `src/writer/pdf.rs::to_pdf_doc` 的「排版结果 → 绘制指令」转换（它在 GPUI 侧，需要 GUI 构建；而当前工作区暂时编不过完整 app）。因此 `writer.pdf` 只能证明 PDF 后端与字体/CJK 正常，不能证明「文字组件另存为 PDF」的版式正确。

---

## 4. 修复验证（settings.xml）

只对导出产物的**副本**做一处空白修复，用来确认「其余 docx 内容无问题」：

```python
# 把 main"xmlns:m 改成 main" xmlns:m
```

结果：

| 读者 | 修前 | 修后 |
|---|---|---|
| libxml2 解析全部部件 | 1 个部件失败 | 0 个失败 |
| QuickLook | 解析错误、无缩略图 | 出图（491×800 页面） |
| python-docx | XMLSyntaxError | `ok=True`：11 段、表格 4×2、页眉「验证页眉」、页脚「1」、A4 7560310×10692130 EMU |
| textutil | 可读 | 输出与修前**逐字节相同**（21 行） |

> 修复副本只用于定位问题，未写回仓库。

---

## 5. 问题清单（V-01/V-07 → task-44；V-04/05/06 → task-45；V-02/03 与 task-40 重叠）

| 编号 | 严重度 | 问题 | 位置 | 建议 | 验收 |
|---|---|---|---|---|---|
| ~~**V-01**~~ | ~~P0~~ **已修** | ~~`word/settings.xml` 属性间缺空格，非良构 XML；所有 docx 导出被严格解析器拒绝~~ | `crates/core/src/docx.rs` 的 `SETTINGS` const（已补空格） | ~~照 `APP_PROPS` 在行尾 `\` 前补空格~~ | **已验证**：python-docx 读回 ok、`qlmanage -t` 出图（tools/verify/run.sh 复跑全绿）；`check_xml` 已升级为 roxmltree 严格解析所有 xml/.rels 部件（挡同类回归；另拦住了 w:document 漏声明 `xmlns:mc`/`xmlns:v`/`xmlns:o` 的 bug，已修） |
| ~~V-02~~ | ~~P1~~ **已修** | ~~`.doc` 丢失脚注正文~~ | `crates/core/src/doc_write.rs`（task-40 写 footnote 子文档：U+0002 引用 + PlcffndRef/Txt + 分隔符段） | — | **已验证**：`notes_lists_and_pictures` 往返断言 + textutil 读回含「脚注内容一」 |
| ~~V-03~~ | ~~P1~~ **已修** | ~~`.doc` 修订摊平~~ | 同上（task-40：sprmCFRMarkDel/Ins ↔ `Marks::tracked`，删除文字带删除线读回） | — | **已验证**：同上测试断言 `tracked=Del` 往返 |
| V-04 | P1 | `.ppt` 表格写成文本框 | `crates/slides/src/ppt.rs` `collect_tree` | 保留行列文本 + UI/文档标注（OfficeArt 表格仍不写） | `ppt_keeps_table_cell_text` 绿 + 保存提示 |
| V-05 | P1 | `.ppt` 组合被摊平、组信息丢失 | `ppt.rs` `collect_tree`/`read_tree` | 写 `msofbtSpgrContainer` 嵌套容器，读入还原 `Kind::Group` | `groups=1`、子形状与 offset 正确（已绿） |
| V-06 | P1 | `.ppt` 切换效果完全不写 | `ppt.rs` `transition_atom`/`read_transition` | 写 `SlideShowSlideInfoAtom(0x03F9)` + 我们的效果/速度/方向映射 | 读回 Fade/Wipe/Push + 方向（已绿） |
| ~~V-07~~ | ~~P2~~ **已修** | ~~`.docx` 脚注 id 用 `-2/-1/0`，与 Word 的 `-1/0/1+` 惯例不符~~ | `crates/core/src/docx.rs`（footnotes 写出） | ~~分隔符用 -1/0，正文从 1 起并同步 `footnoteReference`~~ | **已验证**：导出 footnotes.xml 现为 `-1/0/1+`，`footnoteReference w:id="1"` 同步；`export_import_footnotes_round_trip` 断言 |
| V-08 | P2 | `.xlsx` 写出空 `<definedNames></definedNames>` | `crates/sheet`（IronCalc 保存路径/保留逻辑） | 空时省略 | openpyxl 读后无该元素 |
| V-09 | 信息 | `.ppt`/`.doc` 的 SummaryInformation 继承模板（显示 Microsoft PowerPoint 2003 / MacOS 10.4） | `crates/slides/assets/empty.ppt`、`crates/core/assets/base.doc` | 导出后覆写标题/应用名/时间 | `file(1)` 不再显示外部应用名 |
| V-10 | 信息 | `Presentation` 的 `slides[i].dirty` 必须手动置 true，否则 `save()` 静默丢弃对 `shapes/transition` 的修改；`next_shape_id` 不计未入列的 shape | `crates/slides/src/lib.rs`（公开字段 + `save`） | 提供 `mark_dirty(ix)`，或在文档/测试里写清 | 现有往返测试补一条「push shape 后 save 可见」 |

> 说明：V-10 是本任务写夹具时踩到的真实 API 坑（第一次生成的 pptx 里我加的形状全丢了），不是产品 bug，但会绊住集成方，值得在 `crates/slides` 的文档注释里点名。

---

## 6. 覆盖缺口 / 未验证项

1. **Word / Excel / PowerPoint 本体未测**：仓库规则禁止自动化 Office 进程，本机也未安装。所有"Word 会不会报错"的判断都是基于规范与严格解析器的推断，不是实测。
2. **`src/writer/pdf.rs::to_pdf_doc` 未覆盖**：需要 GUI 构建（当前工作区编不过 app），只验证了核心 PDF 后端。
3. ~~**`.doc` 的修订/脚注/图片**~~（task-40 已按 MS-DOC 实现并往返验证：footnote/annotation 子文档、`PICF`+Data 流、PlfLst/PlfLfo 列表、sprmCFRMark 修订）。剩余未验证项：外来 .doc 语料覆盖（本机无 Word/WPS 真文件）、bullet 字体名、endnote、复杂表格保真。
4. **`.xls` 的样式细节**（字体/边框/数字格式）：calamine 只给值；未用第三方库核样式（Linux 上的 `xls2csv`/`ssconvert` 本机没有）。
5. **`.ppt` 需要独立读者**：目前只有同一 crate 的读回；QuickLook 只渲染首屏。
6. **加密/宏/大文件/异常路径**未纳入（本任务只要"代表性文档"）。

---

## 7. 复现与产物

```sh
# 生成 + 全部检查（约 1 分钟，依赖已编译）
SRC=/tmp/po-head tools/verify/run.sh /tmp/verify-run
cat /tmp/verify-run/summary.txt
```

- 汇总：`/tmp/verify-run/summary.txt`
- 缩略图：`/tmp/verify-run/ql/*.png`
- 读回原始 JSON：`/tmp/verify-run/readback.json`
- 产物（未入库）：`writer.{docx,doc,pdf}`、`sheet.{xlsx,xls}`、`slides.{pptx,ppt}`

工具代码已放在仓库里（任务允许的 `tools/` 范围）：

| 文件 | 作用 |
|---|---|
| `tools/verify/run.sh` | 一键生成 + 三方对拍 + 汇总 |
| `tools/verify/gen/` | 夹具生成器（独立 workspace，path 依赖按 `SRC` 注入） |
| `tools/verify/opc_check.py` | OPC 结构检查（Content-Types / rels / 可达性） |
| `tools/verify/readback.py` | python-docx / openpyxl / python-pptx 读回 |
| `tools/verify/gen/src/bin/xls-read.rs` | calamine 读 `.xls` |
| `tools/verify/gen/src/bin/docx-roundtrip.rs` | 自读回 `.docx`（往返一致性） |
| `tools/verify/gen/src/bin/ppt-read.rs` | 自读回 `.ppt`（结构损失定位） |

> 只读原则的例外说明：`tools/verify/gen` 是**新增的验证脚本**（任务写范围 `tools/`），不参与产品构建；`git archive` 快照与所有产物都在 `/tmp`，没有改动任何产品源码或用户文档库。
