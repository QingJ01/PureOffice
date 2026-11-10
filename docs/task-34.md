# task-34：修订 ops 补全 + 脚注原位编辑 + 分节属性

task-30 的收尾：把「接受/拒绝」从全文/单点扩到**范围**和**导航**，
脚注从「双击标记」扩展到**页底栏直接编辑**，分节符有了**属性对话框**。

## 1. Core ops（crates/core/src/editor/core.rs）

- `review_all(accept)` — 已有（task-30）。接受=保 ins 删 del；拒绝=删 ins 保 del，
  保留段的 `tracked` 清空。
- `review_at(p, accept)` — 已有：按 w:id（或同 kind 连续段）整条接受/拒绝。
- **`review_range(from, to, accept) -> usize`** — 新增：只对 `from..=to`
  覆盖的 tracked span 生效（`range_in` 按块求交），返回改写的块数。
  语义同 review_all：接受→保 ins 删 del；拒绝→删 ins 保 del。
- **`next_tracked(p, forward) -> Option<Pos>`** — 新增：文档序遍历所有
  tracked span 起点，`p` 之后（forward=true）/之前（false）的最近一个，
  两端环绕。返回 span 起点 Pos，供 caret 跳转。

两个新 op 都进 `fuzz_tests.rs` step arm 22 的子分支（review_range 用当前
selection，next_tracked 用 sel.head + 随机方向）。

## 2. Writer UI（src/writer/）

### 审阅 ribbon（ribbon.rs 修订组）
- 新列「接受所选 / 拒绝所选」→ `review_selection`（selection 折叠时 toast）。
- 新列「上一条修订 / 下一条修订」→ `step_tracked(forward)`：caret 落到
  `next_tracked` 返回的 Pos，`reveal_caret` + `autoscroll_pending` 滚入视野。

### 脚注页底栏原位编辑（render.rs 脚注栏）
- 栏行从 `(no, body)` 改为 `(no, Pos, body)`（Pos 指向 U+FFFC marker）。
- 每行挂 `on_mouse_down`：单击=caret 落到 marker 并滚入；**双击=
  `open_note_edit(Pos)`**——抽出的公共入口（标记双击和栏行共用），
  `note_edit_pos` 路由 `DialogResult::EditComment` 到 `set_note_body`。

### 分节符属性（render.rs Section arm + docview.rs）
- 分节符行挂 `on_mouse_down`：双击→`open_section_setup(id)`，弹同一个
  页面设置对话框，**种子取 `section_setup(id)`**（不是文档默认 setup）。
- 新增 `WriterView.sect_edit: Option<BlockId>`：开对话框时记录 id，
  `DialogResult::PageSetup` 命中时写 `set_section_page(id)` 而不是
  `self.setup`；`Cancelled` 也清（避免下一次页面设置误路由）。

## 3. 验证

- `cargo test -p pureoffice_core --release --lib`：143 passed（新加
  `review_range_accepts_only_in_range`、`next_tracked_walks_the_changes`）。
- `FDL_FUZZ_SEEDS=2000 random_edits_keep_the_model_valid`：9.1s ok。
- `cargo test --release --bin pureoffice`：60 passed。
- `scripts/check.sh` 全绿（含两套 features 的 clippy -D warnings）。
- harness：dclick 分节符 → 页面设置（种子 14.8×21 = A5 节）；
  dclick 脚注栏行 → 编辑批注（种子=脚注 1 正文）；审阅 tab 截图显示
  4 列修订控件。
