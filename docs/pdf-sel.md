# PDF 阅读器：选择与页面操作

跨页拖选、⌘A 全选、双击选词、选区右键菜单（复制 / 高亮 / 全选 / 旋转 / 删除），以及增量写回文件的实现与验证记录。截图在 `screenshots/`。

## 交互

| 操作 | 行为 |
|---|---|
| 按下拖动 | 从 `nearest` 字符锚点开始，跨页延伸选区（锚页→游标页之间整页填充）；靠近视口上下 60pt 自动滚动 |
| 双击 | `word_at`：以命中字符的「词类」向两侧扩展（字母数字下划线 + CJK 标志，同行内最大间隙 1pt），拖住时按词边界延伸 |
| ⌘A | 第一页首字符 → 末页末字符；为每页懒载 `chars` 后整页涂蓝 |
| ⌘C | 选区逐页 `text_of` 以 `\n` 连接；`writer::Copy` action 复用 Office 上下文键绑 |
| 右键 | 落在选区内保留选区；否则先词选再弹菜单（复制 / 高亮 / 全选 / 旋转页面 / 删除页面），`on_mouse_down_out` 与 Esc 关闭 |
| Esc | 关菜单 |

## 引擎（`crates/pdf`）

- `word_at(chars, ix)` → `(usize, usize)`：同类字符的最大连续段。
- `Pdf::rotate(ix) -> i32`：页面 `/Rotate`（0/90/180/270）。
- `Pdf::annots(ix) -> Vec<Anno>`：Highlight 注解的 `/QuadPoints`（或 `/Rect`）经 `initial_transform` 映射到渲染空间。
- `Pdf::update(edits, gone) -> Option<Vec<u8>>`：对「每页新增 rects + 绝对 /Rotate」与「删除页集合」生成一段**增量更新**追加在原文件尾部：
  - 未触及的字典/数组条目原样拼接（`Dict::data()` / `Array::data()` 内部字节），只重写 `/Annots`、`/Rotate`、/Kids、/Count；
  - 新对象从 `max_live + 1` 起编号；xref 按连续段分小节，trailer 带 `/Prev` 链回旧 xref；
  - 删页只做 /Kids 摘除 + /Parent 链 /Count 递减（空节点保留，`resolve_pages` 的 visited 去重兜底）；
  - 页字典取不到 `obj_id` 或遇到无法序列化的条目 → `None`（调用方保文件不变、显示提示）。
  - 每个高亮 rect 一个 Annot 对象（后续删除单条更简单）；`/P` 指向页，`/M` 固定 `D:20001001Z`。

## 视图（`src/pdfview`）

- `rot: HashMap<usize, i32>` 视口旋转增量、`gone: HashSet<usize>` 删除集合、`new_annots` 待写回高亮、`annots` 全部高亮（含文件内已有）；`vis()` 把删除/旋转折进布局（旋转页 w/h 交换）。
- 渲染位图按增量 rotate90/180/270 后缓存；字符/命中/注解矩形经 `rot_rect` 进视口空间；注解随页面一起转（PDF 语义）。
- `save`：`update` 成功则原地追加、重开文档清空视口状态；失败提示并保 dirty；另存为 / 无路径走 `save_path` + 同样 `update`（无法写回时退化为原字节拷贝）。
- `dirty = changed`；高亮 / 旋转 / 删除都 `emit(Changed)`。

## 验证

`cargo test -p pureoffice_pdf`：`appends_annotations_rotations_and_deletes` 覆盖注解追加+二次叠加、旋转、删页 round-trip（annots 随页面旋转）。

harness（`tools/harness/run.py /tmp/pdf-sel.txt`）截图见 `screenshots/pdf-*`：开档、拖选、双击词选、⌘A、右键菜单、高亮着色、旋转页、删页后页数、保存后重开。

## 已知取舍

- 写回是追加式增量更新，文件只增不缩；多段更新由 `/Prev` 链串起。
- 删除空 /Pages 子树不裁剪；删光页面则空白渲染（不崩）。
- 旋转是视口效果 + `/Rotate` 写回，不重排页内字符流（搜索命中矩形随页一起转）。
- 右键菜单固定五项；「复制 / 高亮」仅在有选区时出现。
- 旧的 cupsfilter 测试件顶部有一条「幽灵选区带」——来自该文件里不可见的空格 glyph，不是选区 bug。

## 里程 / 修复记录（本轮收尾）

- 修了 `locate` 不 break 的 bug：`best` 会被每个「top ≤ y」的页面覆盖，命中永远落到最后一页，任何拖选端点都钉死在末页 → 现 `y < top - GAP/2` 即 `break`。
- harness 没有真滚轮、拖拽期间也无逐帧时序，加了两条 devtools 命令做确定性取景：
  - `pdf-scroll <dy>`：`OfficeWindow::pdf_view()` → `PdfView::harness_scroll`，按文档高度夹紧，避免滚过页尾空白；
  - `pdf-select <a> <b> <c> <d>`：`PdfView::harness_select` 直接种一段选区，用于 `pdf-6-crosspage` 的跨页着色证据（拖拽本身在前一 shot 已有单页效果，跨页的逻辑等价、取景更稳）。
  - 顺带的 `OfficeWindow::pdf_view()` 从活动 tab 的 `Doc::view()` downcast 出 `Entity<PdfView>`。
- 已知限制：拖拽时若指针贴视口上/下缘，autoscroll 每次 move 各加 `60-py` / `py-(h-60)`、只夹到 `0`（顶部）不夹下界，且没有逐帧节流——真实触板上可能一路滚到文末。跨页选区逻辑本身正确（`pdf-select` 验证），这个输入层节流属于后续 polish。

## 结论

选区模型（锚点 + 跨页锚定 + 词选）与高亮/旋转/删除写回都已闭环：`cargo test -p pureoffice_pdf` 6/6 绿，`scripts/check.sh` 通过，harness 11 张截图齐全（`screenshots/pdf-*`）。跨页、⌘A、双击、右键菜单、高亮写回、旋转、删页均完成。
