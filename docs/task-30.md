# task-30：修订 / 脚注尾注 / 分节 / 图片环绕

> 范围 `app/crates/core`（模型、DocxXML、DOCX 读写、编辑内核）+ `app/src/writer`。
> 状态：**完成**（以 `scripts/check.sh` + `FDL_FUZZ_SEEDS=2000` 为准，见文末）。

## 模型（`crates/core/src/model.rs`）

- `Marks.tracked: Option<Tracked>` — `Tracked{kind: TrackKind, id, author, date}`，`TrackKind { Ins, Del }`。DOCX 的 `w:ins`/`w:del` 不再是导入即丢，整段标记进 RichText。
- `InlineKind::Note(NoteBody)` — `NoteBody{end: bool, body: RichText}`；脚注/尾注引用点是一个 `U+FFFC` 行内对象，正文存在对象里。
- `BlockKind::Section { setup: Box<PageSetup>, raw: String }` — `raw` 原样保留导入的 `w:sectPr`（改动页面设置时清空、导出重新生成）。
- `BlockKind::Image` 增加 `wrap: Option<ImageWrap>` — `{Square, Tight, TopBottom, InFront, Behind}`，`None` 嵌入型。

## DocxXML（`docxml.rs`）

- `<span track="ins|del" track-id track-author track-date>`（不用 `<del>`，和删除线区分）。
- `<footnote>…</footnote>`/`<endnote>…</endnote>`（含 `w:` 子节点的保留走 Other，保证 verbatim 往返）。
- `<img wrap="square|tight|top-bottom|front|behind">`。
- `<section paper portrait margin-* title-page even-odd sect="raw">` + `<header|footer|header-even|footer-even>` 子节点；`"section"` 进 `is_block_tag`。
- `tests/fixtures/all-blocks.xml` 加了四者的规范写法，`fixture_round_trips` 原样往返。

## DOCX（`docx.rs` + `docx/import.rs`）

- 写出：`runs()` 给 `tracked` 的 run 套 `<w:ins>`/`<w:del>`（删除走 `w:delText`）；`Note` 收集进 footnotes/endnotes 部件（`footnoteRef` 占位 + `w:footnoteReference`）；`Section` 写 `<w:pPr><w:sectPr>`，`raw` 未空时 verbatim、否则 `sect_children(setup)`；`wrap` 图写 `wp:anchor`（behindDoc、wrapSquare/wrapTight/wrapTopAndBottom/wrapNone）否则 `wp:inline`。
- 读入：`w:ins/w:del` → `cur_track` 标记；`w:footnoteReference`/`w:endnoteReference` → `InlineKind::Note`（`note_body` 解析存储的 `w:p` 为 RichText）；`Item::Section` 在对应段落后入流；`wp:anchor` → `wrap`（behindDoc/wrapNone/wrapTight/wrapTopAndBottom 判定）。
- 测试：`import_tracked_changes_preserved` / `import_footnotes` / `import_multi_section`（docx.rs 内）。

## 编辑内核（`editor/core.rs`）

- `insert_note(end, body)` / `note_at` / `set_note_body`（复用 `insert_object`/`set_object`）。
- `review_all(accept)` / `review_at(pos, accept)` / `has_tracked` / `tracked_at`：接受 = 删 `Del` 文本留 `Ins`，拒绝反之；保留的清掉 `tracked`。
- `insert_section_break(setup)`（仅顶层；新段落在其后）、`section_setup` / `set_section_page`（改 setup 时清 `raw`）。
- `set_image_wrap` / `image_wrap`。
- `fuzz_tests.rs` 新增第 22 步：insert_note / insert_section_break / review_all / set_image_wrap。

## 界面（`src/writer`）

- 修订着色：`editor/text.rs` `build_runs` — `Ins` 用主题蓝色 + 下划线，`Del` 红色 + `paint_strikes` 红线（覆盖已有删除线/颜色）。
- 脚注：`notes.rs`（`note_spans`/`note_numbers`/`label`/`note_at`）；`paint_line` 把 `U+FFFC` 注记画成上标编号（脚注流水号、尾注 †）；`paint_page` 底部 rail（细线 + `n 正文`，最多 6 行、占下边距 60% 内）；双击标记用 `EditComment` 对话框改正文（`note_edit_pos` 路由）。
- 分节：`layout.rs` 原子块 26px，`render.rs`/`paint_atomic` 画「分节符（下一页）」标签条；Ribbon 页面布局 › 分隔符 › 分节符（下一页）。
- 环绕：`layout.rs` `paginate` — `wrap` 的图 `overlay` 不占层高、`float_y/float_w` 给四周型/紧密型留出右侧通道并让后续文本块重新按变窄宽度排行；`paint_page` 三轮绘制（Behind 垫底、正文、其余浮层）；图片右键菜单加「嵌入型/四周型/紧密型/上下型/浮于/衬于」6 项（`ImageOp::Wrap`）。
- Ribbon：引用 › 脚注（插入脚注/插入尾注）；审阅 › 修订（接受/拒绝/全部接受/全部拒绝）；开始 › 字体 不变。

## 验证

| 检查 | 结果 |
|---|---|
| `cargo test --release -p pureoffice_core --lib` | ✅ 141 passed（含三新增 docx 测试 + fixture 往返） |
| `FDL_FUZZ_SEEDS=2000 random_edits` | 见 check.sh 尾注 |
| `cargo check`（我范围） | ✅ 0 错 0 警 |

## 已知取舍

- `Square`/`Tight` 的避让是「右侧留通道 + 整段重排」粒度，不是逐行按图片轮廓切行 —— Word 那种严格跟随轮廓换行后续再细化。
- 脚注 rail 最多画 6 行、正文不外溢：正文正文区不为 rail 让位（分节/页边距语义内可以接受）。
- 修订目前覆盖导入的 `w:ins/w:del` 的显示与接受/拒绝；编辑器自身「跟踪输入」尚未挂到 insert/delete 路径上。
- 尾注标记显示 `†`（脚注流水号机制复用），未做 word 的 lowercase roman。
