# 拼写检查

文字、表格、演示共用的英文拼写检查。分两层：

- **引擎** `crates/spell`（`pureoffice_spell`，不依赖 GPUI）：分词、查词、纠错建议、用户词典。
- **界面** `src/spell/`（根 crate 的 `crate::spell`）：全局 `Speller`、红色波浪线、右键建议菜单、「审阅 › 拼写检查」对话框、Ribbon 分组、设置开关。

组件只需要实现一个 trait、在三处调用现成函数；本文件说明怎么接。

## 1. 引擎

```rust
pub fn words(text: &str, opts: &Options) -> Vec<Word<'_>>        // 要检查的词（字节区间）
pub struct Options { ignore_uppercase, ignore_digits, ignore_internet }   // 默认全为 true
pub trait Backend: Send + Sync { fn check(&self, w: &str) -> Option<bool>; fn suggest(&self, w: &str) -> Option<Vec<String>>; }
impl Speller {
    pub fn new(backend: Option<Box<dyn Backend>>, user: UserDict) -> Self;
    pub fn misspelled(&self, text: &str) -> Vec<Range<usize>>;           // 拼错的词，字节区间，升序
    pub fn misspelled_at(&self, text: &str, ix: usize) -> Option<Range<usize>>;
    pub fn is_correct(&self, word: &str) -> bool;
    pub fn suggest(&self, word: &str, max: usize) -> Vec<String>;       // 最好的在前，大小写随原词
    pub fn add_word(&self, w: &str) -> io::Result<bool>;                 // 添加到词典（写文件）
    pub fn remove_word(&self, w: &str) -> io::Result<bool>;
    pub fn ignore_all(&self, w: &str);                                   // 全部忽略（本次运行）
    pub fn generation(&self) -> u64;                                     // 判定可能变了就加一
}
```

分词规则：撇号（`don't`、`teacher’s`）和连字符两边各算一个词（`wrod-play` 只标 `wrod`；`co-`、`re-` 这类前缀不算错）；含数字的词、全大写缩写（`NASA`、`NASA's`）、网址 / 邮箱 / 路径默认跳过；中日韩文字不检查；少于两个字母的不查。

查词顺序：全部忽略 → 用户词典 → 后端（macOS 的 NSSpellChecker）→ 内置词表（无后端、后端不回答时）。macOS 后端只在主线程调用；从不调用 `learnWord:`（那会改动所有应用共享的词典），「添加到词典」只写我们自己的用户词典。

### 内置词表

- 来源：Webster's Second New International Dictionary（1934，公有领域，macOS / BSD 的 `/usr/share/dict/web2`），加上 `crates/spell/data/supplement.txt`（本项目编写，MIT：缩略形式、现代词、地名、不规则变化，并删掉 `untill`、`dont` 这类会掩盖常见错拼的条目）。词频排名取自 macOS man 手册的词频统计（只用计数，不含原文），仅用于建议排序。
- 规模：236,408 词，其中 7,578 个有词频排名；压缩后 `data/en.dict.z` 约 603 KB（617,253 字节），编进二进制；首次使用时解压约 12 ms，常驻约 6 MB。macOS 上有系统后端时通常不会加载。
- 词形变化（复数、-ed、-ing、-er/-est、-ly、-ness 等）和英式拼写（colour、realise、centre、defence）由规则推导，不逐条收录。
- 重新生成：

  ```sh
  cargo run --release -p pureoffice_spell --example gen_dict -- \
      /usr/share/dict/web2 /usr/share/man crates/spell/data/supplement.txt crates/spell/data/en.dict.z
  ```

### 用户词典

`office::app_dir()/spell/user.dic`，UTF-8，每行一个词，`#` 开头是注释，原子写入。测试里 `app_dir()` 在临时目录（或 `PURE_OFFICE_HOME`）。

## 2. 界面 API（`crate::spell`）

```rust
pub fn speller() -> &'static Speller;
pub fn enabled() -> bool;                         // 设置 › 通用 › 输入时检查拼写
pub fn set_enabled(on: bool, cx: &mut App);       // 保存设置并重绘所有窗口
pub fn misspelled(text: &str) -> Arc<[Range<usize>]>;   // 按文本缓存；关闭时返回空
pub fn without_caret(ranges: &[Range<usize>], caret: Option<usize>) -> Vec<Range<usize>>;

pub struct Squiggle { pub x: Pixels, pub width: Pixels, pub baseline: Pixels }
pub fn squiggles(ranges: &[Range<usize>], line: Range<usize>, baseline: Pixels, x_for: impl Fn(usize) -> Pixels) -> Vec<Squiggle>;
pub fn layout_squiggles(layout: &editor::text::TextLayout, ranges: &[Range<usize>]) -> Vec<Squiggle>;   // TextField 排好的行
pub fn paint(window: &mut Window, squiggles: &[Squiggle], zoom: f32);
pub fn layer(zoom: f32, lines: impl FnOnce(Bounds<Pixels>, &mut Window, &mut App) -> Vec<Squiggle> + 'static) -> impl IntoElement;

pub struct SpellMenu { pub word: String, pub range: Range<usize>, pub suggestions: Vec<String>, pub position: Point<Pixels> }
impl SpellMenu {
    pub fn at(text: &str, ix: usize, position: Point<Pixels>) -> Option<SpellMenu>;
    pub fn rows(&self, on_pick: impl Fn(&MenuChoice, &mut Window, &mut App) + 'static) -> Vec<AnyElement>;
    pub fn el(&self, on_pick: impl Fn(&MenuChoice, &mut Window, &mut App) + 'static) -> AnyElement;
    pub fn popup(&self, window: &Window, on_pick: impl Fn(&MenuChoice, &mut Window, &mut App) + 'static,
                 on_close: impl Fn(&mut Window, &mut App) + 'static) -> Vec<AnyElement>;   // 菜单 + 点外面关闭的遮罩
    pub fn apply(&self, choice: &MenuChoice);
}
pub enum MenuChoice { Replace(String), IgnoreAll, AddToDictionary }

pub trait SpellSource: Focusable + Sized + 'static {
    type Key: Clone + PartialEq + 'static;
    fn spell_segments(&self, cx: &App) -> Vec<(Self::Key, String)>;
    fn spell_replace(&mut self, key: &Self::Key, range: Range<usize>, text: &str, window: &mut Window, cx: &mut Context<Self>) -> bool;
    fn spell_reveal(&mut self, key: &Self::Key, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>);
    fn spell_start(&self, cx: &App) -> Option<(Self::Key, usize)> { None }
    fn spell_family(&self) -> Family;
    fn spell_dialog(&mut self) -> &mut Option<Entity<SpellDialog>>;
}
pub fn open_dialog<V: SpellSource>(v: &mut V, window: &mut Window, cx: &mut Context<V>);
pub fn ribbon_group<V: SpellSource>(check_id: &'static str, live_id: &'static str) -> ribbon::Group<V>;
```

`TextField`（`src/input.rs`）有一个可选的 `spell: Option<fn(&str) -> bool>`：设了它、输入时检查拼写开着、且函数认这段文字时，字段在自己的行上画波浪线（光标所在的词除外，密码框不画）。默认 `None`。另有 `offset_at(point)`（窗口坐标 → 字节）和 `replace_range(range, text)`（替换一段文字，走字段自己的撤销），右键菜单用。

## 3. 三个组件的接法

### 3.1 `SpellSource`

| 组件 | Key | 段 | `spell_start` | 替换 |
|---|---|---|---|---|
| 文字 | 段落的 block id（表格单元格、高亮块、分栏里的段落各有 block） | `Core::units()` 里的文字段；跳过标题和代码块；链接、修订删除的文字按字节换成空格，不查 | 选区起点 | `checkpoint` → `Core::replace_in_block` → `changed()`，修订模式下照常留痕 |
| 表格 | `(sheet, row, col)` | 当前工作表的字符串常量单元格（不查公式、数字、日期、错误值），按行列排序 | 光标所在及之后的第一个单元格 | 单元格设值 + 历史记录；受保护的单元格提示并返回 false |
| 演示 | `(slide, find::Place)` | 每页按 z 序：文本框和形状、表格单元格（合并区只算左上角），组合里的也算；备注放在每页最后；艺术字不查 | 当前页 | `checkpoint()` + `find::replace`（保留 run 格式），和「查找和替换」同一条路 |

### 3.2 对话框与 Ribbon

- 「审阅 › 校对」组：文字 `rb-rv-spell` / `rb-rv-spell-live`（和原有的字数统计、自动更正同组），表格 `sh-rv-spell` / `sh-rv-spell-live`，演示 `sl-rv-spell` / `sl-rv-spell-live`（放在已有的 `sl-review` 页最前）。
- F7：文字是 `Writer` 上下文的 `SpellCheck` 动作；表格在就绪状态的按键处理里；演示在 `on_key` 里，紧挨 F5。
- 对话框是视图根元素的子元素（演示放在 `ext_layers`），`modal_open` 在它打开时为真（演示经 `ext_modal`）。打开前先提交正在编辑的单元格 / 结束文本框编辑。

### 3.3 波浪线

- **文字**（`src/writer/render.rs` 的 `paint_line`）：正文、表格单元格、高亮块、文本框的每一行在画光标之前调用 `writer::spell::paint_line`，x 用 `LineHit::x_at`，基线是行顶 + 该行基线。光标所在段跳过光标所在的词；内容遮罩之外的行不画。
- **表格**：网格里的字符串单元格用 `StyledText` 的高亮画（单行和自动换行都是），每个画出的单元格把 `TextLayout` 记下来给右键用；正在编辑的单元格不画，由单元格编辑器（`TextField`，以 `=` 开头的不查）画。只画可见的行列。
- **演示**：画布上叠一层 `spell::layer`，按 `text::layout`（文本框）或 `text::table_items`（表格单元格）算出每个错词的位置，结果按（文字、尺寸、边距、`generation`）缓存。跳过：旋转的形状、竖排文字、艺术字、隐藏的形状、母版视图、放映。原地编辑的文本框排除光标所在的词；在 `TextField` 里编辑的单元格交给字段画。备注和单元格编辑字段都开了 `spell`。

### 3.4 右键菜单

- **文字**：右键先用 `pos_at` 找到段和字节，`SpellMenu::at(prose)`；建议行用文字组件自己的菜单行样式放在原有右键菜单（文字菜单或表格菜单）最上面，后接分隔线。
- **表格**：网格原来没有右键菜单。就绪状态下用记下的 `TextLayout` 命中单元格里的词并选中该单元格；编辑状态下用字段的 `offset_at`。菜单用 `SpellMenu::popup`。替换时按位置在单元格当前内容里重新找最近的那个错词，再走单元格设值。
- **演示**：画布右键命中最上面的文本框（不旋转、非竖排），`Frame::from_px` 换到文本框坐标后用行的 `offset_at`；`TextField` 编辑中则问字段。`SpellMenu::popup`。

「全部忽略」「添加到词典」由 `SpellMenu::apply` 处理，`generation()` 变了，各处缓存自动失效。

### 3.5 设置

- `Preferences.spell_check`（默认开）在「设置 › 通用 › 输入时检查拼写」，读取用 `spell::enabled()`；Ribbon 的开关调用 `spell::set_enabled`，两边共用同一个设置。
- 关闭后：不画波浪线，右键不出建议；「拼写检查」对话框照常可用。
- 分词选项（忽略全大写、含数字的词、网址）目前没有界面，默认都忽略；需要时调用 `speller().set_options(..)`。

### 3.6 还没做的

- 文字的文本框只画波浪线：右键建议和对话框不进文本框（文本框正文走 `set_textbox_body`，不在 `Core::units()` 里）。
- 表格只查当前工作表；批注、图表标题、形状文字对话框以外的地方不查（形状文字对话框的字段有波浪线）。
- 演示的旋转形状、竖排文字、艺术字、母版视图不画波浪线；右键不进表格单元格（对话框会查）；SmartArt / 图表里的文字不查。

## 4. 测试

- 引擎：`cargo test --release -p pureoffice_spell`。
- 界面：`PURE_OFFICE_HOME=$(mktemp -d) cargo test --release --features gpui/runtime_shaders spell`。测试共用全局 `speller()` 和设置开关，用 `spell::test_lock()` 串行，用 `spell::unique_word(..)` 造不会互相干扰的生词；测试里的用户词典只在内存里。`spell::take_painted()` 取出上一帧 `paint` 画过的波浪线。`gpui::*` 的通配导入会带进 GPUI 的 `test` 宏，测试模块里要 `use std::prelude::v1::test;`。
- 各组件一个 GPUI 测试：`writer::spell::tests::writer_squiggles_suggestions_dialog_and_switch`、`sheet::spell_ui::tests::sheet_squiggles_suggestions_dialog_and_switch`、`slides::spell::tests::slides_squiggles_suggestions_dialog_and_switch`，都覆盖：错词处有波浪线、右键第一个建议替换并能撤销、对话框逐词更改并能逐步撤销、关掉开关后不画也不出菜单。`cx.debug_bounds` 不会在元素消失后清掉旧值，判断「已关闭」要看视图状态。
