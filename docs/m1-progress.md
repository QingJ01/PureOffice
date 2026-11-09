# M1 进度：writer 独立分页管线骨架

> 依据 `docs/pureoffice-feature-map.md`（PureOffice 的 writer 是独立管线：`writer::layout` 自己分页、`writer::render` 按页绘制、`WriterView` 自实现输入）落地的第一版。
> 参考截图：`/tmp/nomap/shots/`；本版截图：`docs/screenshots/m1/`。
> 状态：**可跑、可编辑、可按页显示**；Ribbon 是空壳（除缩放/切 tab），文本框级排版与 io 属 M2。

## 1. 已完成（本里程碑）

| 文件 | 内容 |
|---|---|
| `crates/core/src/page.rs`（新） | `Paper`（A4/A3/A5/B5/16 开/Letter/Legal，毫米）· `Margins`（普通/窄/适中/宽/公文预设，twips 精确）· `HeaderFooter`（`{page}`/`{total}`）· `PageSetup`（纸张/方向/边距/页眉页脚/首页不同）· `px↔twips↔pt↔mm` 换算 · `sect_pr()` 输出 PureOffice 同款 `11906×16838 / 1440 1800 / 850 992` · `summary()` 供 Ribbon「当前」组 · 8 个单测 |
| `crates/core/src/store.rs` | `Meta.page: PageSetup`（`#[serde(default)]`，默认 A4 不写出）+ `Store::set_page()` |
| `crates/core/src/model.rs` + `docxml.rs` + `markdown.rs` | `BlockKind::PageBreak` + 本地扩展 `<page-break/>` 读写 + Markdown 导出 `<!-- page break -->` |
| `crates/core/src/lib.rs` | `pub mod page;` |
| `src/writer/layout.rs`（新，含 9 个单测） | `paginate(doc, setup) -> Pages`；`Pages / Page / Band / Placed / Line`；`can_break`、`run_style`、`para_lines`、`marker_for`、`fingerprint`；规则：页首丢段前距、段内按行切分跨页、标题 keep-with-next（不孤行）、原子块（表格/图片/分隔线）整体放置且超高块独占页、`PageBreak` 强制翻页 |
| `src/writer/render.rs`（新） | `paint_page`（纸面 + 页眉 + 页脚页码 + 每行文本 + 原子块）、`render_pages`、`fit_page`（整页适配，100% 上限）、`find_block`、`status_text` |
| `src/writer/ribbon.rs`（新） | 6 个 tab（开始/插入/页面布局/引用/审阅/视图）+ 分组（剪贴板/字体/段落/样式/编辑/表格/插图/页/页眉页脚/链接与批注/页面设置/分隔符/目录/标题级别/题注/批注/校对/显示/显示比例）；切 tab、100%/页宽/放大/缩小已可用，其余为占位按钮；「页面布局 → 当前」显示 `PageSetup` 摘要 |
| `src/writer/mod.rs`（新） | `WriterView`：打开库中最近文档（含 `Meta.page`）、`Render`（tab 条 + Ribbon + 页面区 + 状态栏）、`EntityInputHandler`（IME/键入走 `Core::insert_text`）、`on_key`（Enter/Backspace/←→/⌘Z/⇧⌘Z）、`changed()` 按 `fingerprint` 增量重排、滚动页码 |
| `src/main.rs` | `mod writer;` + `PURE_OFFICE_WRITER=1` 时以 `WriterView` 为根视图（`office::OfficeWindow` 在 M4 取代这个开关） |
| `src/editor/*` | 仅 `PageBreak` 的最小渲染（编辑器里显示「分页符」），其余 editor 代码未动 |

验证：
- `cargo build --release --locked` ✅；`cargo build --release --features devtools` ✅（脚本驱动截图用）
- `cargo test --release -p pureoffice_core` ✅ 105 passed
- 截图（1280×797 窗口，`PURE_OFFICE_WRITER=1`，500 段文档 31 页）：`m1-page1.png` / `m1-page2.png` / `m1-tab-layout.png` / `m1-tab-view.png` / `m1-typed.png`


## 1.5 M1.5（真实 shaping / run 绘制 / 选区定位）已完成部分

| 差距 | 状态 | 实现 |
|---|---|---|
| G1 行宽估算 | **已改真实 shaping** | `paginate(doc, setup, measure)`：`WriterView::repaginate` 传入 `WindowTextSystem::shape_text`（按 run 折行），测试仍用 `para_lines` 估算（`paginate_est`）。分页在 `render` 里做（需要 `Window`），`changed()` 只置 `pages_stale` |
| G2 行内 run | **已按 run 绘制** | 每行 `canvas` 内 `text_system().shape_line(...)` + `build_runs`（复用 `editor::text` 的 spec/颜色/粗斜/下划线/删除线），逐行 paint；标题/代码/引用的字号字体走 `RunStyle` |
| G3 选区/定位 | **已实现** | 点击命中（`line_hits` 记录每行 bounds+text+runs，`index_for_x` 反查 offset）、拖选、`writer::*` 动作表（`MoveLeft/Right/Up/Down`、`Select*`、`Home/End`、`⌘A`、`Backspace/Delete/Enter`、`⌘Z/⇧⌘Z`、`⌘C/X/V`）+ `key_context("Writer")` 绑定；选区按 `unit_ix` 文档序计算，逐行 `paint_quad` 高亮；caret 用 `x_for_index` 精确到字节 |
| 选区语义 | 修正 | `Core::select_all` 会升级成 block 选择（页面不画），writer 改为整篇文本选区 |
| probe 收尾 | 已删 | `src/editor/page_probe.rs` 与 `editor/{mod,render,view}.rs` 三处 hook 全部移除；editor 只剩 `PageBreak` 的最小支持（render 22 行、overlays 2 行） |

**M1.5 仍未做（留给 M2）**：
- 行内公式/图片（inline object 目前按 U+FFFC 占位绘制，不渲染 katex/图片）；
- 段落对齐（左/中/右/两端）与首行缩进、行距设置未进 `RunStyle`（`Align` 读到了但 `paint_page` 未用）；
- 上下键按"字节列"近似，不是 Word 的"视觉列"（x 保持）；
- 自动滚动（caret 移出视口时不跟随）。

## 2. 与参考实现的差距（按优先级）

| # | 差距 | 影响 | 归属 |
|---|---|---|---|
| G1 | **行宽是估算**（CJK 1em / 拉丁 0.5em），不是真实 shaping；一行可能提前/延后换行 | 观感（右边缘不齐）、断页位置与真机有 1–2 行误差 | M1.5：`para_lines` 改用 `Window::text_system` 的 line layout，`layout` 需要拿到 shaper |
| G2 | **行内 run（粗体/斜体/颜色/链接）不绘制**，一行按纯文本画 | 富文本显示丢失 | M1.5：`paint_line` 按 `RichText::spans()` 切 `StyledText` |
| G3 | 无选区、无点击定位、上下键不移动（只能 ←→ 在块内） | 编辑体验 | M1.5 |
| G4 | 无 io：不改盘、无备份/恢复；状态栏恒为「尚未保存为文件」 | 不能真正保存 | M2（`writer/io.rs`，对齐 `open/save_with/recovery_dir`） |
| G5 | 表格是简单网格、图片是占位框 | 保真度 | M2（`layout_table` 跨页重复表头、图片解码） |
| G6 | 无导航/目录窗格、无四角裁切标记、无底部右侧图标 | 版式细节 | M2 |
| G7 | Ribbon 按钮只有切 tab / 缩放可用 | 功能 | M2（接 `writer::*` 动作与 dialogs） |
| G8 | 页眉默认为空；页脚只有页码 | 与参考图纸的差距 | 数据已支持，M2 加编辑入口 |

## 3. 给队友的接线点（公开 API）

`crate::writer::WriterView`（`src/writer/mod.rs`）：

```rust
pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self
pub fn changed(&mut self, cx: &mut Context<Self>)          // 重排 + notify
pub fn current_page(&self) -> usize
pub fn set_zoom(&mut self, zoom: f32, cx: &mut Context<Self>)  // 0 = 页宽
pub fn zoom_used(&self) -> f32
pub fn insert_text(&mut self, text: &str, cx: &mut Context<Self>)
pub fn backspace(&mut self, cx: &mut Context<Self>)
pub fn enter(&mut self, cx: &mut Context<Self>)
pub fn undo(&mut self, cx: &mut Context<Self>) / pub fn redo(&mut self, cx: &mut Context<Self>)
pub fn move_caret(&mut self, dx: i32, cx: &mut Context<Self>)
pub fn caret_on(&self, id: BlockId, line: &layout::Line) -> bool
pub core: pureoffice_core::editor::Core      // 文档 + 选区 + 撤销
pub setup: PageSetup                  // 页面设置（Ribbon/对话框改这里，再 changed()）
pub pages: layout::Pages
pub path: Option<PathBuf>             // io.rs 落地后由保存流程填写
pub ribbon: ribbon::RibbonState       // 当前 tab
```

模块内公开项：
- `writer::layout::{paginate, Pages, Page, Band, Placed, Line, RunStyle, can_break, para_lines, run_style, fingerprint, BODY_SIZE, BODY_LINE, MARKER_W}`
- `writer::render::{paint_page, render_pages, fit_page, find_block, status_text, desk, BASE_SCALE, PAGE_GAP, SHEET_PAD}`
- `writer::ribbon::{RibbonTab, RibbonState, render_ribbon, TABS_H, BODY_H}`

**dialogs 接线**：`mod dialogs;` 我加（已约定），入口当前可从 Ribbon 占位按钮换成 `dialogs::open_*`，页面设置对话框改 `WriterView.setup` 后调用 `changed()`。

## 4. 下一步（M1.5 → M2）

1. M1.5：真实 shaping + run 绘制（G1/G2）+ 选区/点击定位（G3）。
2. M2：`writer/io.rs`（打开/保存/备份）+ `writer/dialogs.rs` 接线 + Ribbon 命令 + 样式集（正文/标题 1-3）+ 表格/图片。
3. M2 后半：`pureoffice_core::docx` 的导出接到「文件 → 另存为 DOCX」；页面设置写回 `Meta.page`。
4. 收尾时删除 `src/editor/page_probe.rs` 与三处 hook（`editor/mod.rs`、`render.rs`、`view.rs` 各一行），保持 editor 零改动。

## 5. 已知的跨人依赖

- `crates/core/Cargo.toml`：zip 9 的 `deflate-flate2` 会让 `flate2` 没有压缩后端（构建直接 `compile_error!`）。我补了一行
  `flate2 = { version = "1", default-features = false, features = ["rust_backend"] }`；
  若 docx-engine 改成 `features = ["deflate-flate2-zlib-rs"]` 可以删掉这行，二选一，别两个都删。
- 当前 `cargo test --bin pureoffice` 会被 `src/writer/dialogs.rs`（writer-dialogs 在写）的编译错误挡住；`src/writer/mod.rs` 里还没有 `mod dialogs;`，所以主二进制不受影响。
