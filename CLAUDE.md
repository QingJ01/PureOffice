# 开发约定（给 AI 助手和人）

先读 README.md 和 docs/ARCHITECTURE.md。本文件与 AGENTS.md 内容相同，修改时两份一起改。

## 当前重点：多组件办公套件

按 docs/RESTRUCTURE.md 推进：一个窗口里的文字、表格、演示、PDF、Markdown 五个组件，Office 365（Fluent）风格界面，交互参考 WPS。进度和已知差距见该文档第 10 节。

## 产品原则

- 外壳（标题栏、Ribbon、首页、Backstage、状态栏）用 `fluent::*` token 和 `assets/fluent` 图标；文档内容仍用 `Theme::*`。
- 每个组件实现 `office::DocView`，Ribbon 用 `ribbon::Ribbon` 数据声明，命令自动进入标题栏搜索。
- 不使用 Microsoft / Office 的产品名、商标和产品图标；组件名用「文字 / 表格 / 演示」。
- 打开文件按内容识别（`pureoffice_opc::sniff`），扩展名只用来区分纯文本类和 WPS 同构格式。只能读入的格式以兼容模式打开，保存时另存为新格式。

## 代码

- **不跑 rustfmt。** 代码是刻意的紧凑风格，新代码照周围代码的风格写，注释密度也一样。
- **引擎 crate 都不依赖 GPUI**：`crates/opc`（OPC 包、格式识别、CFB 读取）、`crates/core`（文字与 Markdown、doc/rtf/odt、PDF 导出）、`crates/sheet`（表格，IronCalc）、`crates/slides`（演示，pptx/ppt）、`crates/pdf`（PDF 渲染，hayro）、`crates/spell`（拼写检查，见 docs/spell.md）。格式读写改动必须带往返测试。`crates/perf` 是性能测量工具：`cargo run --release -p pureoffice_perf -- check` 检查耗时有没有超出 `crates/perf/baseline.json` 里的预算，`tools/perf/run.py` 测真实窗口，见 docs/PERFORMANCE.md。
- **文档引擎在 `crates/core`（`pureoffice_core`），不依赖 GPUI。** 模型、格式、编辑内核、文档库、导入和 Markdown 导出放这里，只能引用 core 里的模块；界面代码放根 crate。见 docs/ARCHITECTURE.md。
- **改文档结构只经过 `editor::Core`。** 顺序是：`checkpoint` → Core 方法 → `Editor::changed()`。新增结构性操作时，同时在 `fuzz_tests.rs` 的 `step` 里加一种随机操作。
- 能有子级的只有 `BlockKind::nests()` 的 block 和容器（引用、高亮块、分栏、列）。代码块里没有样式和行内对象。
- **DocxXML 写出的格式要稳定。** 改了读写逻辑，`crates/core/tests/fixtures/all-blocks.xml` 必须仍能原样往返。新增 block 类型时，把它的规范写法加进这个 fixture。
- **颜色用 `Theme::*` 语义 token**，其次是 `theme::craft` 色阶（`c(craft::N300)`）。只有实测值才写十六进制并注明出处。阴影用 `theme::shadow_*`，菜单外壳用 `ui::popover` / `ui::menu_row`。
- 改了 `vendor/` 的代码，同步更新 vendor/PATCHES.md。
- 改了文档库目录布局、会让旧版本误读时，把 `store::FORMAT` 加一。Meta 的新字段一律 `#[serde(default)]`。

## 提交前

```sh
scripts/check.sh        # cargo test --release + clippy --all-targets 零警告
```

改了编辑内核时，多跑一些随机种子：`FDL_FUZZ_SEEDS=2000 cargo test --release random_edits`。

只移动代码、不改外观的重构，用 `tools/harness/compare.py` 对比改动前后的截图，必须完全一致（见 tools/harness/README.md）。

想每次提交自动检查：`git config core.hooksPath scripts/hooks`。

发布版本时，把两个 `Cargo.toml` 的版本号一起更新。未经用户明确要求，不创建提交。

## 用户数据（绝对不要碰）

- 产品名 PureOffice，二进制 `pureoffice`，默认文档库 `~/Documents/PureOffice`。那是使用者的真实数据：不要提交进仓库，不要删改里面的文件。导入文档时提取的图片写到应用数据目录（`office::app_dir()`），不写进用户的文档文件夹。别的应用的进程和数据一律不碰，结束进程只能匹配本仓库自己编译出来的二进制。
- 本地预览版是 `dist-preview/PureOffice.app`，用 `scripts/preview.sh` 启动或更新，用的也是默认文档库。应用首次启动时，由 `src/guides.rs` 在空文档库中初始化编入二进制的「开始指南」，不覆盖已有文档库。
- 
- 
- 测试用的文档库一律放在临时目录，用 `PURE_OFFICE_HOME` 指定。

## UI 脚本（tools/harness）

规则见 tools/harness/README.md，要点：

- 不用真实系统剪贴板，`key cmd-v` 只在 `clip` 之后用。
- 不用 `activate` 抢焦点。
- 不点这些：
  - 设置 › 文档库的「在访达中显示」；
  - 链接和「网页搜索」；
  - 打印；
  - 快速查看。
- 不用 `open` 命令。
- 选文件用 `pick`。

## 环境注意

- shell 是 zsh：没有匹配的通配符会直接报错，`--include=*.rs` 这类参数要加引号。
- `grep` 实际是 ugrep。
- macOS 的 `sed -i` 要写成 `sed -i ''`。
- 没有 `timeout` 命令。
