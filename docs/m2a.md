# M2a：WriterView 接入 OfficeWindow（启动 → 首页 → 新建/模板 → 分页写作 → 保存/备份）

> 状态：**接线完成、可跑**。`OfficeWindow<WriterView>` 成为默认启动路径；`PURE_OFFICE_WRITER=1` 仍是裸 WriterView 开发入口。
> 截图：`docs/screenshots/m2a/`。参考实现形态见 `docs/pureoffice-feature-map.md` §4-§6。

## 1. 已接线

| 项 | 落点 | 说明 |
|---|---|---|
| `DocView` 实现 | `src/writer/docview.rs`（新，~400 行） | `open/title/path/dirty/save/command/backup_snapshot/page_info/word_count/kind_label/save_state/zoom_pct`；`DocOpen::{Blank,Template,File,Backup}` 四来源全部处理 |
| `EventEmitter<DocViewEvent>` | 同上 | `changed()` → `Changed`（tab 圆点 + 30s 备份计时）；保存成功 → `Saved` |
| `Focusable` | 同上 | 焦点交给 shell 的 `switch_tab` |
| 窗口入口 | `src/main.rs` | `mod office;` + 默认 `OfficeWindow::<writer::WriterView>::new`；`PURE_OFFICE_WRITER=1` 保留裸视图 |
| 菜单/快捷键 | `src/main.rs` | `office::bind_keys` + `office::set_menus` + `writer::dialogs::bind_keys`；`writer::bind_keys` 里新增 **`Office` 上下文**的整套绑定 |
| `OpenNotes` | `src/main.rs` | 订阅 `OfficeEvent::OpenNotes` → 开一个 `app::Workspace` 窗口（笔记库） |
| Finder/CLI 打开 | `src/main.rs` | 命令行文件参数 → `office::push_open` → 首窗存为 `DocOpen::File` tab |
| 备份内容 | `docview.rs::backup_snapshot` | **DocxXML 序列化**；`DocOpen::Backup` 用 `docxml::parse` 还原（30s 恢复通道现在带内容） |
| 模板 | `docview.rs` | `DocOpen::Template` → 解析 `assets/templates/{id}.xml` + 同名 JSON 的 `page_setup`（serde 部分字段）；`<toc/>` 暂为 `Raw` 块 |
| 保存 | `docview.rs::save_to` | `.docx`（`pureoffice_core::docx::export`，带 `PageSetup`/TOC 域）· `.xml`（DocxXML）· `.md` · `.txt`；`⇧⌘S`/无路径时弹系统保存面板 |
| 对话框 | `writer/dialogs.rs` 挂载 | `mod dialogs;` + `cx.subscribe_in` 收 `DialogResult`；页面设置/页眉页脚/插入表格/公式/超链接/目录/字数/字体/段落已接，其余 5 个变体留 M2 映射 |
| Ribbon 按钮 | `writer/ribbon.rs` | B/I/U/S 与 12 个对话框入口已接（`open_page_setup` 等） |
| 外壳焦点修复 | `src/office/mod.rs`（1 行） | `OfficeWindow::new` 里 `window.focus(&this.focus)`：首页原本没有子元素拿焦点，⌘N/⌘S 全无响应 |

嵌入时 WriterView 自动隐藏自己的 tab 条与状态栏（`embedded` 字段）：shell 已经有这两条，避免重复。`PURE_OFFICE_WRITER=1` 的裸视图仍显示。

## 2. 验证

- `cargo build --release --locked` ✅（零 warning：writer/office 模块）
- `cargo test --release --locked -p pureoffice_core` ✅ 108 passed
- `cargo test --release --locked --bin pureoffice` ✅ 56 passed（含 `settings::localization_tests`；为此补了 12 条中英对照：打开/首页/图片/分页符/文件/查找 (⌘F)/导入 DOCX/尚未保存为文件/文字文稿1/中文(中国)/目录占位/两条 toast）
- devtools 截图（`PURE_OFFICE_HOME=/tmp/probe-libs/b100`，1280×797）：
  - `m2a-home.png` 首页：左侧 新建文字文档/打开/开始/最近使用/模板/文档恢复/笔记库，右侧 6 张模板卡 + 最近使用
  - `m2a-blank.png` ⌘N → `文字文稿1` tab + A4 空白页 + caret（页码 1/1、字数 0）
  - `m2a-typed.png` 键入两行正文（正文而非标题，见 §3）
  - `m2a-template.png` 工作报告模板：标题/目录占位/三级标题/表格/编号列表整篇渲染
  - `m2a-pagesetup.png` 页面布局 → 页面设置… 对话框，字段回填模板的 2.54/3.17/21/29.7/1.5/1.75
  - `m2a-after-dialog.png` 取消后回到文档；此时两个 tab（文字文稿1 • + 工作报告）
- **恢复通道 round-trip（实测）**：`PURE_OFFICE_HOME=/tmp/... PURE_OFFICE_AUTOSAVE_SECS=1` 打开工作报告模板并输入文字，1 秒后自动写入
  `<home>/recovery/doc-1.bak` + `doc-1.json`；`.bak` 是完整 DocxXML——`<title>2026 年度工作报告</title>`、`<toc levels="1-3"/>`、`<h1>一、总体情况</h1>`、表格全部在内，`doc-1.json` 记录 id/title/path/saved_at。恢复入口（首页 → 文档恢复）读同一对文件后走 `DocOpen::Backup` → `docxml::parse`。
- `PURE_OFFICE_HOME` 现在生效（`office::app_dir()` 支持该环境变量，参考实现同款开关）；此前的实现无视它，测试会把备份写进真实的 `~/Library/Application Support/PureOffice`。

## 3. 本次改动顺带修掉的两个真实问题

1. **新文档的第一行打到标题里**：`Core::new` 在标题为空时把光标放在 `TITLE`，而 writer 只画 block 树，正文页上看不到标题 → 新建文档后第一行"消失"。`docview::build` 现在把光标放到第一个正文 block（tab 标题仍取 `doc.title`，M2 再做"首行即标题"）。
2. **首页无键盘焦点**：`OfficeWindow::new` 没调用 `window.focus`，⌘N/⌘S/⌘W 全无响应（截图四张全一样）。已在 `office/mod.rs` 补一行。

## 4. 剩余差距（按优先级，皆与 M2 主线重合）

| # | 差距 | 说明 |
|---|---|---|
| D1 | **Ribbon 归 tab 而非窗口** | 参考实现 ribbon 在窗口层；我们暂在 WriterView 内（shell 未画 ribbon，所以视觉不重复）。M4 收口时把 Ribbon 移到 `OfficeWindow`，WriterView 只留页面区 |
| D2 | `save` 的对话框路径 | 走 `cx.prompt_for_new_path`，未接 `pick`（devtools 需要 `pick` 才能无头测保存；M2 接 `transfer.rs` 的 pick 通道） |
| D3 | `<toc/>` 只是占位 | 现在画虚线占位并在 DOCX 里导出真实 TOC 域；屏上目录（含页码）M2 用 `layout::Pages` + 标题列表生成 |
| D4 | 对话框结果 5 个未映射 | FontStyle/Paragraph/InsertComment/EditComment/InsertCaption → M2 的样式集与批注模型 |
| D5 | 首页图标/中文化 | 首页是 office-shell 的英文/暗色（`settings::english()` 默认 true）；参考实现为浅色中文 |
| D6 | 查找替换条未挂 | `writer::dialogs::FindBar` 已有实体，M2 接 `FindEvent` 与命中扫描 |
| D7 | 未保存提示 | shell 有 `confirm_quit`，但 `dirty()` 只在成功编辑后为真；关闭窗口流程未做端到端验证 |
| D8 | ~~数据目录不可重定向~~ | 已修：`app_dir()` 支持 `PURE_OFFICE_HOME`（测试/便携安装）+ 截图与备份验证都在 `/tmp` 下跑 |
| D9 | `save` 未做 end-to-end | `save_to` 本身已写 `.docx/.xml/.md/.txt`，但系统保存面板在无头脚本里需要 `pick` 通道（M2 接 `transfer.rs` 的 `save_path`） |
