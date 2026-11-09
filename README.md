# PureOffice

一个快速、本地优先的办公套件：文字、表格、演示、PDF、Markdown 在同一个窗口的标签里打开，Fluent 风格的 Ribbon 界面，使用 Rust + GPUI 绘制，面向 macOS 和 Windows。

## 组件与格式

| 组件 | 读写 | 读入（兼容模式） |
|---|---|---|
| 文字 | docx、docm、dotx、dotm、doc、rtf、md、txt | wps、odt、html |
| 表格 | xlsx、xlsm、xltx、xls、csv、tsv | xlsb、et、ods |
| 演示 | pptx、pptm、potx、ppsx、ppt | dps |
| PDF | 阅读；三个组件都能导出 PDF | |
| Markdown | md | |

## 特性

- **分页写作**：A4/A3/A5/Letter 纸张，页边距、页眉页脚、页码、首页不同、奇偶页，所见即所得
- **Ribbon 界面**：开始 / 插入 / 页面布局 / 引用 / 审阅 / 视图 六页，样式卡、段落、查找替换、字数统计
- **DOCX 兼容**：标题样式、多级编号、表格（合并/拆分/标题行）、图片、批注、脚注尾注、公式（OMML ↔ LaTeX）、目录域、页码域，与 Word 打开互认
- **办公组件**：目录窗格、屏幕目录、编辑标记、右键菜单、图片缩放/题注、表格浮动工具条、KaTeX 公式渲染、粘性格式刷
- **文档管理**：首页、六套中文模板、多标签、自动恢复（30s）、最近文件
- **导出**：DOCX（默认）、PDF（Quartz 直绘）、DocxXML、Markdown、纯文本；打印走 NSPrintOperation
- **本地优先**：文档在你的磁盘上，无账号、无云端、无追踪

## 构建与运行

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
