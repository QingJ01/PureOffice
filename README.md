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

- **透视输出列宽**：自有透视表由根 UI 在新建、重配和刷新时测量输出标签，仅扩展仍为默认宽度的模型列，并与透视操作记入同一撤销历史；模型宽度写入 XLSX，UI、图表锚点和内部 PDF 共用模型坐标。非默认／自定义列宽（含已自动扩宽或用户手动缩窄的列）不持续重拟合；纯 sheet engine 不执行字体测量或自动扩宽。

- **分页写作**：A4/A3/A5/Letter 纸张，页边距、页眉页脚、页码、首页不同、奇偶页，所见即所得
- **Ribbon 界面**：开始 / 插入 / 页面布局 / 引用 / 审阅 / 视图 六页，样式卡、段落、查找替换、字数统计
- **DOCX 兼容**：标题样式、多级编号、表格（合并/拆分/标题行）、图片、批注、脚注尾注、公式（OMML ↔ LaTeX）、目录域、页码域；已验证内部往返，外部办公软件互操作仍待验证
- **办公组件**：目录窗格、屏幕目录、编辑标记、右键菜单、图片缩放/题注、表格浮动工具条、KaTeX 公式渲染、粘性格式刷
- **文档管理**：首页、六套中文模板、多标签、自动恢复（30s）、最近文件
- **图表与透视**：表格和演示的柱形／条形／折线／饼图；图表属性、配色与浮动定位；透视支持多个行列字段、多指标、五种聚合、报告筛选、重编辑、刷新、删除／转值和 XLSX 保存；应用内透视支持十进制数值区间分组及自有 XLSX manifest 往返，外来数值分组仍只读，且外来普通／日期透视表不接受新增数值分组、需从源数据新建。日期分组支持 1900 整数日期的年／季度／月、Calendar Days（月-日）层级及自有透视表的 Every N days（仅 Days，N=2..32767，非 ISO 周）；N>1 以源 min/max 或固定范围起点锚定闭区间，末桶截到终点，越界分别进入前后哨兵，并用完整 ISO 起止日期作标签。自动 min=max 拒绝，跨虚构 serial 60 的多日范围拒绝；N>1 用自有 manifest v6 保存，原始 date cache／records 不增加派生字段。外来 interval>1 保持只读，外来透视表不能新增 N>1 分组。Calendar Days 仍用完整 366 项闰年域、自有 manifest v5，独立 Days 按相同月日跨年合并；导入的外来 Days 仅接受逐项验证的 `MM-DD` 或英文 `d-MMM` 域及安全的 raw-cache 映射，其余只读保留。小时／分钟／秒、小数日期、手工离散分组和高级透视仍未完成；未声明 Excel/WPS 分桶互操作。OOXML rangePr 的起点、终点和步长，以及所有生成桶边界，均须经有限 double 最短往返字符串解析回 ExactDecimal 后与原值相等；相邻桶边界也必须可区分，否则拒绝
- **表格日期边界**：1904 XLSX/XLSM/XLTX 导入会清除 `workbookPr/@date1904` 标记，并只转换可识别日历格式的数值常量；XLS/ET 在恢复有效 XF 数字格式后执行同类转换，时钟／时长不平移。已有时钟格式单元格接受 24 小时制 `H:M[:S]` 文本并存为数值；越界数字时刻（如 `6:60`）被拒绝，普通文本和显式 apostrophe 文本不转换。固定版 `ironcalc_base 0.9.1` 本地补丁为 1900 serial 0／虚构 serial 60 建立共享序列日期层，并用于日期格式、DATE／DAY／MONTH／YEAR／WEEKDAY／DAYS360、日期文本解析及月／工作日序列路径；依赖 `NaiveDate` 的 ISO 周、DATEDIF／YEARFRAC 与金融算法仍拒绝虚构日期，早期结果未作完整兼容声明。规则依据和边界见 [vendor 补丁记录](vendor/PATCHES.md)。受限 macOS 原生主链已在 [重构进度](docs/RESTRUCTURE.md#10-进度2026-11-09) 记录的构建上通过；未直接测试 Excel/WPS 外部互操作。月份单独格式、图表／透视日期缓存、XLSB/ODS、公式内字面序列号、AM/PM 和 General／elapsed 文本输入等未完成。
- **XLS 日期格式与 WEEKNUM 子集**：XLS 写出以自定义 `FORMAT`／`XF` 保留 `m/d/yyyy`、`m/d/yy` 和 `yyyy-mm-dd`；WEEKNUM 仅支持一或两个参数的单元格公式 add-in 路径，条件格式和定义名称公式仍不支持。`WEEKNUM(60,21)` 可保留公式但结果为 `#NUM!`；ISO 周函数对 serial<61 明确拒绝，早期 ISO 兼容未验证。有限 macOS 原生测试范围与仍未覆盖的外部软件、跨平台及损坏／断电场景见 [重构进度](docs/RESTRUCTURE.md#10-进度2026-11-09)。
- **图示、艺术字与修订**：演示的流程／层级／循环图示支持文字、配色、填充／轮廓／阴影，PPTX 往返及 PDF 输出；文字艺术字支持曲线／波浪／膨胀／收缩、两色渐变、辉光、倒影与 DOCX 往返，PDF 使用效果图层并保留可搜索文字。修订跟踪限正文段落及单个表格单元格内文字插入／删除；段落结构、格式、对象等不支持的操作在跟踪开启时拒绝并提示。macOS 原生主流程已验收（正文／单元格修订、审阅撤销重做、查找替换同步及 DOCX／PDF／恢复链）；真实 IME composition、单行粘贴和外部办公软件互操作未测。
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
- `crates/opc/`、`crates/sheet/`、`crates/slides/`、`crates/pdf/` —— OPC 与格式识别、表格、演示、PDF 渲染引擎
- `src/office/`、`src/ribbon.rs`、`src/fluent.rs` —— 外壳、Ribbon 框架、Fluent token
- `src/sheet/`、`src/slides/`、`src/pdfview/`、`src/mdview/` —— 各组件视图
- `assets/` —— 模板、图标、主题
- `tools/harness/` —— 无头 UI 驱动脚本（FDL_SCRIPT）
- `docs/` —— 架构、格式、里程碑与验收记录

## License

[MIT](LICENSE)。含 quiet.md 的部分代码；图标、IronCalc、hayro、krilla 等第三方部分见 NOTICE。
