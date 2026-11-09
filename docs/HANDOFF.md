# 交接说明（2026-11-09）

给接手这个仓库的人或 AI。先读 `CLAUDE.md`（与 `AGENTS.md` 相同），再读 `docs/RESTRUCTURE.md`：方案在 §1–§9，进度和已知差距在 §10。本文只补充 §10 没写的上下文：做到哪一步、怎么验证、有哪些坑。

## 背景和用户的要求

PureOffice 原本是一个 GPUI 分页写作器，现在正改造成 Office 365（Fluent）风格的多组件套件，交互参考 WPS。组件有五个：文字、表格、演示、PDF、Markdown。用户已经定下的事项：

- 先做外壳，再逐个做组件。
- xlsx、pptx 必须能读写往返，旧格式 .doc / .xls / .ppt 也要能写出。
- macOS 和 Windows 同步支持。
- 原来的笔记编辑器改造成 Markdown 组件，独立的文档库窗口取消。
- 图标自己画或使用开源图标。不使用 Microsoft 的产品名和图标，组件名统一叫「文字 / 表格 / 演示」。
- 可以参考开源项目的代码重写，但不能移植 AGPL 代码。照着 MIT / Apache 代码移植的部分，在 `NOTICE` 里记一行来源。
- 用户的总目标是「完成整个开发」，也就是在功能上尽量对齐 Office / WPS。

## 当前状态

- 全部工作已合并到 `main`。
- `scripts/check.sh` 通过，即 `cargo test --release` 加 clippy 零警告。
- 只在 macOS 上构建和测试过；Windows 没有编译过，也没有 CI。

### 最近一轮做的事（RESTRUCTURE §10 表格里已登记）

- **Ribbon 框架（`src/ribbon.rs`）**：新增 `Ctl::Menu`（拆分按钮加下拉）、`Ctl::Combo`（字体、字号这类组合框）、`palette()`（Office 色板）和 `Items<V>`（下拉项在打开时按视图状态生成）。字体列表和渲染映射在 `src/fonts.rs`。
- **表格**：边框菜单、调色板、字体和字号、数字格式列表、隐藏行列、按所选值筛选、查找替换栏（⌘F 经 `DocCommand::Find` 路由）。引擎接口在 `crates/sheet/src/lib.rs`：`border`、`set_font_name`、`find`、`replace_all`、`filter_by_active`、`clear_filter`。
- **表格 .xls 写出公式**：`crates/sheet/src/xls_formula.rs` 把 A1 公式编译成 BIFF8 rgce，`xls.rs` 写出 FORMULA 记录（带缓存结果，字符串结果另写 STRING 记录）以及 SUPBOOK / EXTERNSHEET。不能编译的公式退回按计算值写出。
- **calamine 的比较运算符问题**：calamine 0.38 解码 .xls / .xlsb 时把 PtgGe（0x0C）和 PtgGt（0x0D）弄反了。`crates/sheet/src/legacy.rs::swap_gt` 在读入时纠正。升级 calamine 时要先确认它是否已经修好，修好了就删掉这个函数，否则会反向出错。
- **演示**：
  - `crates/slides/src/geom.rs` 提供 22 种预设几何的轮廓和旋转、翻转变换。
  - 模型新增 `flip_h` / `flip_v` / `arrow` / `restyled`，以及 `Run.font`。`restyled` 为真时，保存会用模型重写整个 `spPr`，否则只替换 xfrm 和 txBody。
  - .ppt 的形状类型与 MSOSPT 对照表、旋转、翻转、线宽、箭头都已读写。
  - 空白模板的版式从 2 种增加到 6 种。
  - Ribbon 新增「形状格式」选项卡：排列、对齐、旋转、填充、轮廓。
- **PDF 导出**：`pureoffice_core::pdf::Item::Poly` 在 Quartz（`pdf.rs`）和 krilla（`pdf_portable.rs`）两条路径都已实现。

### 演讲者备注（已完成）

`Slide.notes` / `notes_dirty`：读取沿 notesSlide 关系取 body 占位符文字；保存时已有备注页就只替换 body 的 txBody，没有就新建备注页，必要时新建备注母版（带自己的 theme 副本，并写入 `notesMasterIdLst`）。复制幻灯片会把备注复制成独立的备注页，删除幻灯片会一并删掉它的备注页。界面在画布下方有备注栏，往返测试见 `crates/slides/src/tests.rs::speaker_notes_round_trip`。.ppt 的备注还没处理。

### 做到一半：PDF 文本选择与复制

- 引擎（`crates/pdf`）：`nearest`、`line_rects`、`text_of`，有测试 `selects_a_span_of_text`，通过。
- 界面（`src/pdfview/mod.rs`）：在页面上拖选、蓝色高亮已经能用（脚本驱动截图确认过）。
- **没验证**：⌘C 复制。⌘C 在 Office 上下文里绑定的是 writer 的 `Copy` action，会先于 `on_key_down` 被消耗，所以最后一处改动是给 `PdfView` 加了 `.on_action(&crate::writer::Copy)`。这处改动没有编译，也没有跑过检查（`scripts/check.sh` 没跑）。接手后先 `cargo build --release --features devtools`，再用脚本验证：拖选、`key cmd-c`、`key cmd-f`、`key cmd-v`，查找框里应出现选中的文字。
- 还没做：跨页选择（现在选区限制在按下鼠标的那一页）、全选、双击选词、右键菜单。

## 下一步建议（按价值排序）

1. 收尾 PDF 文本选择与复制（见上一节）。文字和位置已经能取到（`crates/pdf`：`Pdf::chars` / `text` / `search`，实现是自定义 hayro `Device` 收集 `draw_glyph_run`），搜索栏和高亮在 `src/pdfview/mod.rs`；选择要在页面上做命中测试，把 `Char` 框映射成选区并写入剪贴板。
2. 表格：自动筛选下拉、填充柄、选择性粘贴、条件格式。条件格式在 IronCalc 里没有模型，需要自己读写 xlsx 的 `conditionalFormatting` 并在渲染时求值。
3. 文字：修订、脚注、分节、图片环绕。这部分在 `crates/core` 的编辑内核里，必须遵守 CLAUDE.md 的「改文档结构只经过 `editor::Core`」并补 fuzz 操作。
4. 清理停用的笔记库代码（`src/app.rs` 等，目前用 `#[allow(dead_code)]` 压着）。
5. Fluent 深色 token：目前 `settings::sync_dark` 被强制为浅色。
6. 在 Windows 上构建，并加 CI。

## 怎么验证

- 单元测试：`scripts/check.sh`。改了格式读写必须带往返测试，CLAUDE.md 有要求。
- 界面：`cargo build --release --features devtools`，再运行 `python3 tools/harness/run.py <脚本> tools/harness/lib_clean <输出目录>`。规则见 `tools/harness/README.md`：不碰真实剪贴板，不 `activate`，用 `pick` 选文件。截图是 2 倍分辨率，脚本坐标是窗口点，等于截图像素除以 2。首页点 (650, 223) 新建演示，`pick <文件>` 之后点 (58, 141) 打开文件。
- 旧格式的独立校验：.doc 用 `textutil -convert html` 读回；.ppt 用 `qlmanage -t` 生成缩略图；.xls 用 calamine 读回（注意上面说的比较运算符问题）。
- 还没有在真正的 Word、PowerPoint、Excel、WPS 里打开验证过生成的文件。这是目前最大的验证缺口，二进制格式尤其需要。

## 坑

- GPUI 里匹配了按键绑定的按键（例如 ⌘F 绑定到 Office 窗口的 `Find`）会走 action，不会到达视图的 `capture_key_down`，所以要在 `DocView::command` 里处理。
- Ribbon 是每帧重新构建的。`Item` 的文字不要用 `Box::leak` 生成，要么用静态字符串，要么用 `Item::text(String)`。
- 下拉面板用 `deferred` 加全窗口遮罩来关闭。折叠分组的弹层里不能再嵌套弹层，所以那里的 `Menu` 只显示主按钮。
- IronCalc 的 `update_range_style` 没有字体名这个路径，字体名只能用 `on_paste_styles` 写入，它会改变选区，调用后要恢复选区。
- 演示里旋转后的形状目前只有轮廓跟着旋转，文字仍水平绘制，选中框也不旋转。
- 引擎 crate 不依赖 GPUI；CLAUDE.md 要求不跑 rustfmt。
- 用户数据在 `~/Documents/PureOffice`，绝对不要碰。测试用的文档库一律通过 `PURE_OFFICE_HOME` 指到临时目录。
