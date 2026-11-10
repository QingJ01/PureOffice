# task-35：文字·文本框与简单形状（w:txbxContent + preset geometry）

新块类型 `TextBox`：原子块（caret 不进入，body 在 `block.text`），
docx 双向走 `w:txbxContent`，渲染为带边框的固定尺寸框，双击弹对话框
编辑正文。四个 preset shape：rect / ellipse / line / rightArrow。

## 1. 模型（crates/core/src/model.rs）

```rust
pub struct TextBox {
    pub w: Option<f32>, pub h: Option<f32>,           // px
    pub fill: Option<ColorName>,                     // #hex 或调色板名
    pub stroke: Option<ColorName>, pub stroke_w: f32,// pt
    pub shape: BoxShape,                             // Rect/Ellipse/Line/Arrow
    pub wrap: Option<ImageWrap>,                     // 同图片的浮动
}
```

`BoxShape`：`name()`→docxXML/`a:prstGeom` 名，`of()`→读入（oval/
straightConnector1/arrow 等别名归一），`vml()`→VML 标签。

风格选 Section 式的原子块（参考任务说明）：`has_text` 保持 false，
光标不进入；body 存 `block.text` 作为内联内容（`<br/>`=换行）。

## 2. docxXML（crates/core/src/docxml.rs）

写：`<text-box shape width height fill stroke stroke-width wrap>{inline}</text-box>`
（`stroke-width` 为 1 时省略；`fill/stroke` 存 ColorName 原文）。
读：解析属性后 `Block::new(BlockKind::TextBox(t), inline_text(...))`。
`wrap_of`/`wrap_name` 从 img arm 抽出共用。
**`is_block_tag` 加了 `text-box`**——`<p>` 内的 `<text-box>` 读成嵌套块而不是
inline（fuzz 抓到：格内/容器里曾写成 `<p><text-box/></p>` 丢块身份）。

## 3. docx 导出（crates/core/src/docx.rs）

`textbox()`：一个 `w:p > w:r > mc:AlternateContent`——

- `mc:Choice`（wps）：`w:drawing > wp:inline`（有 wrap 时 `wp:anchor` +
  对应环绕元素）>`a:graphicData`（wps URI）>`wps:wsp`：
  `cNvSpPr txBox=1`、`a:xfrm`（EMU）、`a:prstGeom`、`a:solidFill`、
  `a:ln`，body 在 `wps:txbx > w:txbxContent > w:p`（`runs(&b.text)`）。
- `mc:Fallback`：`w:pict > v:shape`（style 用 pt，`fillcolor`/
  `strokecolor`/`stroked`）+ `v:textbox > w:txbxContent`（plain text）。

`color_hex()`：ColorName → `#hex`/调色板名（`palette::bg_color`→
`text_color`→hex6），未知回退 000000。

## 4. docx 导入（crates/core/src/docx/import.rs）

- `Seg::TBox(TextBox, RichText)`，`Para.textboxes`，assemble 时
  逐块 `Block::new`。
- `run()` 的 `w:drawing`/`w:pict`/`mc:AlternateContent` arm 先试
  `textbox_of`（`w:txbxContent` 存在即文本框），再走图片路径；
  `mc:AlternateContent` 无文本框时先 `w:drawing`（Choice 图）后
  `w:pict`（VML 兜底图）。
- `textbox_of`：尺寸取 `wp:extent`（EMU）或 `v:shape style`（pt），
  颜色取 VML `fillcolor/strokecolor/stroked` 或 `a:solidFill`/`a:ln`，
  shape 取 `o:shapeType`/VML 名，**`a:prstGeom` 优先于 VML**；
  `wp:anchor` 映射 wrap（与图片同）。

## 5. Core ops + fuzz（editor/core.rs, fuzz_tests.rs）

- `insert_textbox(t) -> Option<BlockId>`：**只限顶层**（`path(at).len()==1`；
  格内/容器内返回 None，fuzz 抓到 `<p>` 嵌套丢身份）。插入空 Text 段落
  跟随，caret 落进去。
- `textbox(id)`、`set_textbox_body(id, body)`（kind 守卫 + 无变化 no-op）。
- fuzz arm 22 → `below(7)`，新增子分支：`insert_textbox`（形状随机），
  50% 再接 `set_textbox_body`。2000 种子过。

## 6. Writer UI（src/writer/）

- **layout.rs**：`atomic_h`（高=`h` vs body 行数取大，限 0.8 页高）、
  `kind_tag` ordinal 21 + 几何/环绕入 hash、wrap 传播进 `chunks()`、
  float 宽度用 `t.w`（不再 `images::block_w`）。
- **render.rs**：`paint_atomic` TextBox arm——`w×h` 边框框，
  fill=`box_color`（`#hex` 或 `editor_theme::callout_bg` 调色板名），
  stroke→`border`，body 文本居中溢出隐藏；Line 画一条横线，Ellipse
  `rounded_full`，Arrow 前缀 `➜`；双击→`open_textbox_edit`。
- **mod.rs/docview.rs**：`textbox_edit: Option<BlockId>`，
  `open_textbox_edit` 复用 `open_comment_edit`（id="textbox"）；
  `DialogResult::EditComment` 优先路由 `set_textbox_body`；
  `Cancelled` 清 `textbox_edit` + `note_edit_pos`。
- **ribbon.rs**：插入 › 插图组 新增「文本框」（`text_box_settings` icon）→
  `insert_textbox(TextBox::default())`。

## 7. 验证

- `cargo test -p pureoffice_core --release --offline --lib`：145 passed。
  新增 `textbox_round_trip`（wps+v:shape 写出、几何/颜色/加粗 body 读回）、
  `import_vml_textbox`（VML-only 路径）。
- `all-blocks.xml` fixture 加两条 `<text-box>`，`fixture_round_trips` ok。
- `FDL_FUZZ_SEEDS=2000`：ok（抓到并修掉两处 `<p>` 嵌套丢身份）。
- harness：`task35-boxes.png`（4 形状渲染+浮动环绕）、
  `task35-dialog.png`/`task35-edited.png`（双击→对话框→正文改写落盘）、
  `task35-insert.png`/`task35-inserted.png`（ribbon 插入 200×80 默认框）。
