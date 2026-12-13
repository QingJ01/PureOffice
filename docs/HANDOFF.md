# 交接说明

本文只保留当前工作约定与交接状态，不按功能批次重复记录历史。组件支持范围和验证维度以 [RESTRUCTURE.md §10](RESTRUCTURE.md) 为准；自动化、macOS 原生、外部互操作与跨平台验收彼此独立。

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

- 本文面向接手者；方案与组件边界以 RESTRUCTURE.md §10 为准，本文不逐批记流水账。
- 本会话自动化检查：Ribbon 下拉焦点、外来 SmartArt 文字编辑后的既有基线为 603 passed、0 failed、18 ignored；外来图表刷新矩阵扩展前基线为 605 passed、0 failed、18 ignored；图表调用方整合及工作表重命名 UI 回归（GFM QA 增量前）的 fresh-home `scripts/check.sh` 为 621 passed、0 failed、18 ignored。**621 是仓库自动化结果计数，不是原生图表场景数。**SmartArt 的主要文字编辑／撤销／保存／重开／复制／PDF／正常退出后重启恢复通过本会话 macOS 原生验收（测试代理执行）；动画、共享 parts、`prSet`／`presAssocID`／`presOf` 变体仅有自动化覆盖，失败序列化的原生行为未测。共享 data/drawing parts 及这些关联变体只读。外来 XLSX 图表 primary native batch（测试代理执行）通过刷新、属性、历史、保存、PDF、正常重启恢复及外部引用拒绝场景；工作表重命名的原生流程也已通过，包括标签和 Ribbon 模态隔离回归，恢复只验证正常退出后重启。以上不是完整图表矩阵，也不表示外部 Office/WPS 互操作通过。
- 本批本地自动化（非 CI）：workspace tests 为 762 passed、0 failed、19 ignored；另选跑的 ignored `library_round_trips` 为 1 passed，IronCalc 为 2770 passed、8 ignored，Bundled guide assets 1 项匹配；normal/devtools all-target Clippy 均通过。`scripts/check.sh` 的 21 个 test-result 行合计 3533 passed、0 failed、27 ignored（含 vendored IronCalc 与 filtered invocation，不是 workspace-only 计数）。
- 本会话 macOS 原生验收（测试代理执行）：合并表格 UI、PPT/PPTX/PDF 与恢复；外来透视表重编辑、刷新、读回、删除、转值与恢复；五组件保存取消、Sheet 模态关闭后的焦点恢复；动画编辑／历史／放映／Presenter／复制删除／PDF；以及共享文本框换行，均通过。非网格母版／表格右边缘墨迹最多变化 4px，未换行或裁切。
- 最新 macOS 原生复测（fresh binary SHA-256 `36728283b8b89ff17437afeb1d35bd711b0d69e8a876ea273564b9e15a22bdaa`）：1600×1200／640×480 长兼容警告的滚轮与鼠标／键盘模态隔离、Escape／Cancel、Save anyway 独立副本（其 74 个 pivot/cache/records/relationship 部件与源文件逐字节一致）、只读新进程复核均通过；短 prompt、numeric XLS 阻止提示取消、数值分组直接确定／Undo／Redo、自有 XLSX 新进程／manifest v4 和 PDF 关键页也通过。numeric 主链 SIGKILL 仅在旧 build `7c459c98` 通过，该 numeric 场景当前未重跑（本批 Calendar Days 构建的 SIGKILL 结果见下一项）；这些结果不证明 Excel/WPS 分桶互操作，也不替代本节列出的其他未验矩阵。
- 本会话自动化检查还验证了 PPTX 合并表格 cell span 与段落默认字号读写：20pt 默认字号重开不降为 18pt、表格行框保持一致。11 页独立 fixture 和 2 页供给演示经 PPTX 往返后，两条 PDF 后端的文本与像素回归相同。
- Sheet 透视表删除／转值前提交待处理单元格编辑（`src/sheet/analysis.rs`）；每个操作保持单一 WorkbookHistory 步骤，保存不清空历史，首次撤销恢复透视定义、输出和缓存。
- Sheet 日期透视支持 Calendar Days（月-日）与 Year／Quarter／Month 层级，以及自有透视表 Every N days（N=2..32767，仅 Days）：按源 min/max 或固定范围起点锚定闭区间 `[S+kN, min(S+(k+1)N-1,E)]`，S<E，末桶截到 E，越界值进独立哨兵，完整 ISO 起止日期作标签；自动 min=max 和跨虚构 serial 60 的范围拒绝。N>1 使用 manifest v6 与 `rangePr groupInterval=N`，raw dates／records 不加派生内容，旧 v3/v5 与 v4 形状不变。Calendar Days 仍为 366 项月日域、独立 Days 跨年合并、自有配置 v5；外来 Days 只接受严格验证的已知布局，外来 interval>1 与向外来透视表新增 N>1 保持只读／拒绝。自有“日期与时间”分组已支持 Hours／Minutes／Seconds，限真实日期整秒并使用 manifest v7；纯时刻和小数秒仍未支持，外来时间组只读。该批仅自动化验证，未做原生 UI 或外部互操作验收；“手工离散分组未完成”是当时状态，后续实现范围见 `RESTRUCTURE.md` §10；高级透视仍未完成；未声明 Excel/WPS 分桶互操作。
- Calendar Days 原生验收（fresh binary SHA-256 `266d747ec186305bf919c59851a63a97a88c49cec5fee33e79bda9815ff330b1`，mapped inode `3709942`）：自有 Days／四层、小窗口、原子拒绝、manifest v5 连续两次保存及三个独立读回进程、PDF、当前构建 SIGKILL 均通过。独立外来 Days 手工 fixture 首轮缓存错误由正确 fixture 重跑替代，未改产品代码；外来 Year/Month 加 Days 通过。v6 单字节变异在 UI 中只读；普通编辑保存后 manifest 与 7 个 parts 原样保留，新进程仍只读。Days→XLS 显示通用 pivot 兼容提示，只有 Cancel 阻止继续；640×480 提示正文滚动到顶／底时背景 row 5 固定。证据主链：`/Users/devin/.devin-files/calendar-days-native/final-state.json`、`/Users/devin/screencasts/calendar-days-native/calendar-days-native-edited.mp4`；delta：`/Users/devin/.devin-files/calendar-days-delta/final-state.json`、`/Users/devin/screencasts/calendar-days-delta/calendar-days-delta-edited.mp4`。以上不代表 Office/WPS 互操作通过。
- GFM 原生 QA 批次编号 630（非自动化测试总数）：实测对齐且含 escaped-pipe 的表格可编辑，Count 从 2 改为 3；Before 标题、嵌套任务即时撤销／重做，以及惰性 raw marker 的应用／撤销／重做／取消均通过。另存新 .md 后新进程打开成功；script/style 载荷除有意插入的 marker 外精确保留，普通退出重启恢复通过。此结果不代表 HTML 视觉渲染验收。
- 独立 crash630 原生恢复批次通过 5/5：同一隔离应用的五个标签均有脏改动，先确认五份定时快照后才对已核验的仓库应用进程执行 SIGKILL。同一 home 的 Recovery 恢复了 Writer 段落、Sheet B1/B2 与已刷新图表、Slides SmartArt 文本、PDF 便签、Markdown 标题／计数／任务；原始输入哈希不变，备份保留到安全保存。随后另存五个本地文件并新进程重开 5/5。证据：/Users/devin/.devin-files/crash630/final-state630.json、sigkill-audit.json、restoration-audit.json、saved-file-audit.json；录屏已另行交付。
- 独立 legacy-PPT rootfix 原生主批次（测试代理执行）：Animation Ribbon Preview→End to Automatic→Escape→Duplicate 后 Cmd-Z 3 张、Cmd-Shift-Z 4 张，无需画布重聚焦；Duration／命令搜索输入保护、Audience 直接关闭后的 Cmd-D／Cmd-Z、Writer 历史和动画字段历史也通过。独立 Wipe 文本场景的 Undo／Redo、复制／移动／删除，以及编辑后 PPTX 新进程读回通过。定时快照包含 Wipe 2.4 s、Left 和 `RECOVER_WIPE_ROOT`；仅对核验的仓库进程 PID 18955 执行 SIGKILL 后 Recovery 1/1，恢复播放方向为 left→right，Automatic 动画仍静态；另存恢复副本并新进程读回通过。原始 PPT 字节不变，警告只在第 3 页；四个进程均无应用／GPU 错误且已结束。证据：`/Users/devin/.devin-files/legacy-animation-native/run-rootfix`；录屏：`/Users/devin/screencasts/legacy-ppt-rootfix-native/legacy-ppt-rootfix-native-edited.mp4`。
- SIGKILL 范围需分开理解：crash630 的五组件 5/5 矩阵不含动画；rootfix 只额外验证上述一个 legacy-PPT Wipe／Automatic 警告恢复样例，不代表完整动画矩阵或其他五组件场景。Writer 修订恢复与 Sheet 日期透视表恢复另有受限场景的原生 SIGKILL 验收；这不外推到其他修订类型、日期透视变体或复杂透视矩阵。硬件断电、磁盘损坏、其他动画变体和艺术字仍未验证。外部办公软件兼容、Windows/Linux 原生行为及真实打印也未验证。
- 外来 XLSX 透视表的普通 worksheet cache、行／列／页字段与 sum/count/average/min/max 可编辑；外来日期分组有既有受限支持，但外来数值分组、计算项、外部／OLAP、show-values-as、复杂扩展、切片器等只读保留并提示。应用内数值区间分组使用精确十进制桶、manifest v4 与 raw cache records，仅承诺 PureOffice 自有 XLSX 往返；除内部十进制限制外，OOXML rangePr 的起点、终点和步长，以及所有生成桶边界，均须经有限 double 最短往返字符串解析回 ExactDecimal 后与原值相等；相邻桶边界也必须可区分，否则拒绝；外来普通／日期透视表的 numeric 配置被拒绝，应从源数据新建。外部互操作限制见 RESTRUCTURE §10，未声称 Excel/WPS 桶结果兼容。动画只可编辑已建模的 appear/fade/fly/wipe/zoom 子集；未知 timing 树保留只读。PPT 母版、旧 PPT 表格网格推断和尺寸预算也只支持 §10 所列子集。
- 先读 AGENTS.md，改代码不跑 rustfmt；测试 home 用临时 PURE_OFFICE_HOME，不碰 ~/Documents/PureOffice。未获授权不提交／推送。

- 最新 Every N macOS 原生复测（binary SHA-256 `71a32f1e26f6c4a01b458bb9c91c449696c89331546070c0f675ef935c418a60`，inode `3742354`）：独立闰年源新建 N=2，无手动列宽调整；UI 与内部 PDF 完整显示 `2024-02-28 – 2024-02-29`、`2024-03-01 – 2024-03-02`、`2024-03-03 – 2024-03-03`，total 58，B3 命中且 Columns 轴标题完整。
- 同一 binary 的 create／config／refresh 均以单步 Undo／Redo 同时恢复透视状态和列宽，Columns 标题与列宽在 fresh XLSX read 中保留；v5 Day→N7→Day 保持原 `MM-DD` 汇总 58；N=7 固定／自动范围用例均为 total 41；N=1 错误保留且 Escape 不提交。
- Synthetic external N 透视只读，5 个 parts 字节不变且 fresh read 仍只读；外来 ordinary/date 的 Every N 模式 disabled，真实点击无变化。640×480 对话框滚轮到 top／bottom 时背景 row 5 不动。
- 30 秒 autosave 后 PID 59024 SIGKILL→同 home PID 59263→fresh PID 59385，恢复 N5／B2=4、total 43，且扩展列宽完全一致。证据：`/Users/devin/.devin-files/every-n-width-native/final-state.json`、`/Users/devin/screencasts/every-n-width-native/every-n-width-native-edited.mp4`。Office/WPS 未验；其余 invalid 场景未全部 native，YearMonth／None 逆向转换未 native，chart anchor 和 custom non-default width 仅自动化覆盖。保留的 PID 52606 未触碰。旧 PDF failure `a7a1ff07` 已由本复测修复，不再是当前阻塞。
- 上一条 Calendar Days 原生报告中的“v6 单字节变异只读”是当时尚未实现 Every N 的历史构建结论；当前合法 Every N 配置使用 manifest v6。当前构建中仅把 v5 manifest 的 version 改为 6、仍缺 `day_interval`，依旧 fail-closed；manifest 与 5 个 parts 保留。不得把旧构建的未知版本结果解释为当前合法 v6 不支持。
- 本会话已分阶段验证自有“日期与时间”透视主流程（自动化与隔离 macOS 原生验收，详见下节；外部 Office/WPS/LibreOffice 互操作未验证）：单一 date_group 使用明确 Days／Seconds bounds；Hours／Minutes／Seconds 可与 Year／Quarter／Month／Day 组合，时间值与端点限真实日期整秒，纯时刻／小数秒／serial 60 源值或端点拒绝，范围可跨 serial 60，自动 min=max 拒绝。小时、分钟、秒分别输出 26／62／62 项含哨兵域；clock-only 分组按相同分量跨日合并。含时间组使用严格 v7 keys `field`／`units`／`bounds_seconds`，source snapshot／worksheet serial 保持不变，time base sharedItems 写整秒 `<d>`，records 仅含 raw-width `<x>`，外来时间分组只读且配置被拒绝。列宽拟合沿用根 UI；XLSX `bestFit` 是自动宽度持久化来源，默认未自定义宽列可拟合，已有自动宽列仅在 witness 与实际宽度匹配时可继续增长；旧文件无 `bestFit` 的非默认宽度和手动修改的非默认宽度均保持原样、不猜测或重拟合。列宽与透视操作保存在同一 WorkbookHistory 步骤，engine 不测字体。
- 日期与时间初版自动化（补充修复前的历史基线）：engine date 过滤 22 passed，UI／PDF date 过滤 17 passed，v7 两次保存回归 1 passed；最终 `scripts/check.sh` workspace 788 passed／0 failed／19 ignored（另 5 个 doctest target 均 0 passed／0 failed），独立 round-trip 1 passed、Guide assets 匹配、IronCalc 2770 passed／8 ignored，normal 与 devtools all-target Clippy 均通过，`git diff --check` 通过。Workspace 总数不含 round-trip、Guide 或 IronCalc。日志：`/Users/devin/.devin-files/pureoffice-timegroup-engine-1794655023.log`、`/Users/devin/.devin-files/pureoffice-timegroup-ui-pdf-1794655058.log`、`/Users/devin/.devin-files/pureoffice-timegroup-engine-manifest-1794655182.log`、`/Users/devin/.devin-files/pureoffice-timegroup-check-1794655222.log`、`/Users/devin/.devin-files/pureoffice-timegroup-clippy-normal-1794654985.log`、`/Users/devin/.devin-files/pureoffice-timegroup-clippy-devtools-1794655006.log`。
- 补充修复的 GPUI 来源重载回归：repro-before `/Users/devin/.devin-files/pureoffice-time-draft-repro-before-3-1794656394.log` 在真实点击 Reload 后失败，草稿实际为 `[Hours]` 而预期 `[Minutes]`；修复后 `datetime_existing_pivot_reload_preserves_invalid_time_draft_until_confirm` 通过，证明重绑保留无效 Minutes／bounds 草稿、Confirm 拒绝不变更 workbook/pivots/history、错误 source Reload 保留草稿，修正字段后 Confirm 消费最新 draft。Reload 由测试真实点击 `pivot-load-fields`，控件先滚到 dialog clip 内。最终 UI 定向过滤 5 passed／0 failed／0 ignored（含该测试与错误文案映射测试），fix-after 日志：`/Users/devin/.devin-files/pureoffice-timegroup-ui-verified-1794658088.log`。
- 新增 `datetime_v7_engine_mutation_matrix` 独立汇总／history／refresh／manifest-version／预算回归：1 passed／0 failed；synthetic XML `groupBy=hours/minutes/seconds` 用 `VALID_GROUP_PT` 目标缺席于可编辑 pivots、`sheet.pivots` compatibility issue 明确报告 unsupported/read-only 与 editing disabled，并在 fresh reopen 复核；该 fixture 唯一导入的可编辑 pivot 是无关的普通 `PT`（`pivotTable7.xml`），对它配置 time spec 的原子拒绝仅是独立 foreign pivot 拒绝覆盖，不是 time PT 可编辑性证据；保存后目标三 parts 字节一致且 fresh reopen 仍不导入目标：1 passed／0 failed／0 ignored（197 filtered）。synthetic 结果不是 Office 互操作证据。日志：`/Users/devin/.devin-files/pureoffice-timegroup-matrix-final-1794657237.log`、`/Users/devin/.devin-files/pureoffice-foreign-time-readonly-1794658448.log`。
- 补充修复后的最终 `scripts/check.sh`：workspace **792 passed／0 failed／19 ignored**（不含 round-trip、Guide 或 IronCalc）；5 个 workspace doctest target 均 0 passed／0 failed；独立 round-trip 1 passed，Guide assets 匹配，IronCalc 2770 passed／0 failed／8 ignored。normal 与 devtools all-target Clippy 均通过。完整日志：`/Users/devin/.devin-files/pureoffice-timegroup-final2-check-1794658139.log`；显式 Clippy 日志：`/Users/devin/.devin-files/pureoffice-timegroup-final2-clippy-normal-1794658139.log`、`/Users/devin/.devin-files/pureoffice-timegroup-final2-clippy-devtools-1794658139.log`。

## 界面约定：弹窗

所有组件的对话框、侧窗格和内嵌工具条都用 `src/fd.rs`（Fluent 弹窗组件）：卡片 8px 圆角、标题加 ✕、底部按钮右对齐且主按钮在最后，主按钮和选中态用组件主题色（`fluent::accent(Family)`）；输入框 32 高、4px 圆角，单位写在框内（`input_unit`）；选项用 `segments`/`segment`，可多选的用 `chip`，开关用 `checkbox`；提示和错误用 `message`/`error`；颜色用 `SWATCHES` 色板，不要求手输十六进制。界面文字用 `settings::tr(中文, English)`，不要写「中文 / English」并排；旧代码里的并排字符串在显示前过 `fd::bi`（状态栏已统一处理）。文字组件的对话框经 `writer/dialogs/widgets.rs` 适配到同一套组件。

## 加密文档

- 引擎在 `crates/opc/src/crypto.rs`：读 Agile（Office 2010 起，AES + SHA-1/256/384/512）和 Standard（Office 2007，AES-ECB + SHA-1）；写 Agile AES-256 / SHA-512、10 万次迭代，带完整性 HMAC 和 `\x06DataSpaces` 流。往返、错误密码和 HMAC 有单元测试；**没有用 Office/WPS 或其他实现交叉验证过**，Standard 读取也没有真实样本测试。
- 打开：加密 CFB 文件在后台读取、解密并按解密后的 OOXML 内容路由；结果携带源文件身份，不经全局明文缓存。按产品决定，已加密文件打开后**默认不加密保存**，但未显式设置有效密码时不能覆盖受保护源文件或其文件别名。
- 加密：标题栏锁形按钮（docx / xlsx / pptx 系列）设置、修改或移除下一次保存使用的密码。恢复副本为明文：加密源和启用密码后的文档不生成明文恢复副本；启用保护时仅清理当前标签自己的历史恢复文件，失败会阻止关闭／退出并显示错误。加密 Writer 文档的内嵌图片在内存中保留为 data URI，导出时重新嵌入，不写入应用 assets。关闭有未保存保护内容的标签会提示保存、丢弃或取消。
- 边界：支持实现中的 Agile/Standard 读取与 Agile 写入；这不等于已通过独立 Office/WPS 样本互操作验证。加密格式覆盖、标准加密变体及外部兼容性仍需独立样本验证。

## 当前剩余差距（对照 pureoffice-remaining-audit.md）

已核对原审计中会重复开发或结论已过期的条目：Sheet 图表／透视撤销由 `crates/sheet/src/history.rs::WorkbookSnapshot` 同步快照，覆盖图表、透视、单元格模型；Sheet／Slides 图表及 SmartArt、Writer 文本框／WordArt 已有 PDF 绘制分支；PDF 恢复快照已实现；Windows PDF 打印后端已存在；外来透视、PPTX 动画、ODP 子集也已接入。勿把这些记作缺失功能。

1. **XLS 公式／名称语义仍为子集**：`crates/sheet/src/xls_names.rs::plan` 会为有效工作簿／工作表作用域名称写出 NAME 记录；支持定义为引用／区域并集的名称，`crates/sheet/src/xls_formula.rs::compile_with_names` 将公式中的名称写成 PtgName，实际写出路径在 `crates/sheet/src/xls.rs`。任意表达式型名称、未支持的内建名称、跨多工作表 3-D 跨度、外部工作簿引用及部分新函数（如 IFERROR）仍不支持；非法名称／不支持定义会警告或阻止保存。BIFF8 只容纳 65,536×256 范围；无法编译的公式须确认后降级为缓存值。
2. **外来 Sheet 图表不是通用图表编辑器**：`crates/opc/src/chart.rs` 仅有 Column／Bar／Line／Pie，组合图表和完整样式不建模；公式刷新限本地单格／一维引用与一致类别轴，外部、3-D、名称、联合、结构化引用及不明确缓存拒绝刷新；刷新仅修补缓存，显式属性编辑会规范化未建模样式。
3. **外来透视与演示保持子集边界**：外来数值分组、计算字段／项、外部或 OLAP cache、show-values-as、切片器及复杂扩展保持只读并逐项报告（`crates/sheet/src/pivot_foreign.rs`、`crates/sheet/src/compatibility.rs`）。应用内数值区间分组单独建模，精确十进制计算并以自有 manifest v4／raw cache records 往返；不据现有第三方结构样本宣称 Excel/WPS 分桶互操作。数值输入长度最多 128 字符、指数仅支持 -18 至 100 且小数精度最多 18 位；OOXML rangePr 起点／终点／步长和所有生成桶边界还须满足有限 double 最短往返后精确相等及相邻可区分，否则拒绝。超过输入范围或 100000 逻辑单元格／桶预算也拒绝。外来日期分组透视缓存存 ISO 日期，原样保留；自有 Calendar Days（月-日）、Every N days 与日期+时分秒组有界支持（分别使用 manifest v5／v6／v7），外来时间分组保持只读；自有手动离散分组已有限实现（单一 raw 字段多个 typed 成员组、UI 草稿与搜索分页、唯一 header refresh 重绑、history 与 v8／`discretePr` 保存、General 标签碰撞原子拒绝）；外来 `discretePr` 只读 opaque 并保留原部件。未知 SmartArt 不转换布局，仅在数据节点与缓存形状的 `modelId` 一对一且简单文字相同时允许文本编辑，复杂／歧义项仍只读（`crates/slides/src/smartart_ooxml.rs`）。旧 PPT `AnimationInfo` 仅有界导入顶层唯一普通形状的手动点击、整对象构建且背景参与的 Cut／Appear、Fade、Wipe、Fly 子集；Fade／Wipe／Fly 使用明确的 500 ms 导入默认值（源 Atom 没有 duration），Cut／Appear 为 0 ms。未知、自动、分组／母版目标或现代时间树并存等不支持记录使整页静态只读并带页内警告；标记仅保存警告、不保留原始 PPT 动画字节，旧 PPT 动画写回不支持，外部软件可能丢弃警告扩展（`crates/slides/src/ppt_animation.rs`、`crates/slides/src/animation.rs`）。PPTX motion path、repeat、shape trigger 等仍保留只读并禁用该页动画编辑。

   **Sheet 日期系统与时刻输入（有限支持）**：XLSX／XLSM／XLTX 对 `workbookPr/@date1904=1|true` 做 XML 验证，并在保存用包中清除标记；`clear_flag` 局部重写根 workbook 的直属 `workbookPr` 开始标签，支持元素前缀、单／双引号、等号空白与字符引用，清除失败按 `InvalidDateSystem` 返回。XLS／ET 在恢复样式后按 `fAtrNum` 与有效父 StyleXF 数字格式字段解析有效 XF 数字格式；DateMode=1 仅将识别到 `y` 或 `d` 的非公式数值常量加 1462，时钟／时长与普通数值不平移，随后重算公式并置 `date1904_converted`。已有时钟格式单元格接受 24 小时制 `H:M[:S]` 文本并转换为数值；越界数字时刻（如 `6:60`）被拒绝，普通文本与显式 apostrophe 文本不转时间；AM/PM、General／elapsed 文本不在支持范围内。

   最新受限 macOS 原生日期/WEEKNUM 批次使用 fresh binary SHA-256 `2e030067aaf945e0b40380201b5cc6f58e40b647e43e2928eb1c08771522e6d1`，计划主链通过：冻结 1900 与边界/WEEKNUM、默认 DATE 格式 XLS/XLSX 新进程读回、多工作表、1904 连续两次保存与时钟输入、非法 `date1904=yes` 拒绝及取消后无产物、两类未保存工作簿实际 SIGKILL 后恢复／另存／新进程读回且无二次平移。WEEKNUM 正常 add-in 来源正例通过原生路径；伪装来源 negative 与重复 metadata 排列仅自动化覆盖。`m/d/yyyy`、`m/d/yy`、`yyyy-mm-dd` 由自定义 FORMAT/XF 保留；WEEKNUM 仅支持一／二参数单元格公式，CF／定义名称仍不支持，ISO 周 serial<61 明确拒绝。此批不覆盖真实 Office/WPS、跨平台、断电／损坏、早期 ISO 周互操作或虚构日金融算法。固定版 `ironcalc_base 0.9.1` 的 serial 0/60 共享序列层、格式化、基础日期公式、文本解析及月／工作日路径见 `vendor/PATCHES.md`；依据 Microsoft 1900 闰年说明和 Pearson 第三方兼容说明，未直接实测 Excel。月份单独格式、公式内字面序列号、图表／透视日期缓存及 XLSB／ODS 仍未完成或验收。
4. **导入与阅读深度尚非完整互操作**：ODP 未知对象、母版绘图和动画会警告（`crates/slides/src/odp.rs`）；CommonMark 0.31.2 的 652 个样例通过。[GFM 0.29 fixture 来源](../crates/core/tests/fixtures/gfm-0.29-spec.README.md)：672 个围栏（670 启用、2 上游禁用），双 golden 矩阵为 661 个旧版匹配、9 个现代版本差异；源码／直接导出／DocxXML 三路径按所选 golden 检查。产品全扩展 672 源例 fidelity 通过；脚注是独立产品扩展。script/style 精确保留为惰性 raw-source span，Markdown／DocxXML 回归不代表 HTML 视觉渲染验收。PDF 扫描图无文本层时会在首次使用时本地 OCR（英语／简体中文，表单除外；`crates/pdf/src/ocr.rs`）。
5. **打印与格式待验证边界**：macOS／Windows 有 PDF 打印实现；Linux 的 `print_pdf` 交给 CUPS `lp`（默认打印机、一份，无打印对话框；`run` 的 HTML 打印路径在 Linux 仍不支持）。Linux 分支只经 CI 编译，未实机打印。crash630 已对所列五类内容验证受控 SIGKILL；独立 rootfix 另覆盖一个 Wipe／Automatic legacy-PPT 动画恢复样例；另有受限场景的 Writer 修订恢复与 Sheet 日期透视表 SIGKILL 验收。这些记录均不代表完整动画支持；硬件断电／磁盘损坏、其他动画变体、艺术字及复杂透视矩阵仍未验证。外部 Office/WPS 往返、Windows/Linux 原生交互与真实打印也未验证，不应由其他测试推断通过。

以上按“代码确有缺口”与“只有验证缺口”分开；完整支持／限制及本会话测试代理执行的 macOS 原生结果见 [RESTRUCTURE.md §10](RESTRUCTURE.md)。

## 怎么验证

- 自动化：使用临时目录设置 PURE_OFFICE_HOME 后运行 scripts/check.sh；格式修改还需定向往返测试。
- 组件原生验证使用隔离文档库与 UI harness；具体规则见 tools/harness/README.md。日志／截图应能分辨打开、保存、恢复前后状态。
- Office/WPS 外部互操作、跨平台运行、强制进程终止和真实打印必须分开标明，不能由内部往返推断。

## 坑

- GPUI 里匹配了按键绑定的按键（例如 ⌘F 绑定到 Office 窗口的 `Find`）会走 action，不会到达视图的 `capture_key_down`，所以要在 `DocView::command` 里处理。
- Ribbon 是每帧重新构建的。`Item` 的文字不要用 `Box::leak` 生成，要么用静态字符串，要么用 `Item::text(String)`。
- 下拉面板用 `deferred` 加全窗口遮罩来关闭。折叠分组的弹层里不能再嵌套弹层，所以那里的 `Menu` 只显示主按钮。
- IronCalc 的 `update_range_style` 没有字体名这个路径，字体名只能用 `on_paste_styles` 写入，它会改变选区，调用后要恢复选区。
- 演示旋转文字通过透明预览层绘制，编辑时隐藏旧字形及其阴影，退出编辑后重绘；不要用不透明 PDF 预览替代透明层。
- 引擎 crate 不依赖 GPUI；CLAUDE.md 要求不跑 rustfmt。
- 用户数据在 `~/Documents/PureOffice`，绝对不要碰。测试用的文档库一律通过 `PURE_OFFICE_HOME` 指到临时目录。

## 自有透视输出列自动拟合宽度

- 修复前回归已复现：新建长标题 Hours 透视并自动拟合、保存重开、配置 Y/M/D/Hour 后，断言 `Year axis should grow past the saved Hours witness` 失败。
- 修复后由 `PivotAutoFitWidths` 保存列索引到模型 px 宽 witness；仅自有 pivot 可持有。加载只从输出表 `<col bestFit="1|true">` 恢复，并要求 XML 宽度乘 `COLUMN_WIDTH_FACTOR` 与模型宽度在 4 ULP 内相等；保存时仅对仍匹配的列写 `bestFit`。用户／外部改变宽度后 witness 失效，旧文件中没有 `bestFit` 的非默认宽度不推测为自动宽度。band 分段保留当前 worksheet XML 节点上的其他属性；默认 `style=0`／`hidden=0` 可由模型规范化为省略。
- 修复后 Hours→保存重开→Y/M/D/Hour→拟合根回归通过，最终完整日志中的测试为 `auto_fitted_hour_width_survives_save_and_grows_for_year_axis ... ok`。Engine bestFit 往返、相邻列分段（直接断言 `style`／`hidden` 属性保留）、手动变宽失效，以及重叠／缺 width band 和 future manifest 的 bestFit fail-closed 断言：1 passed，日志 `/Users/devin/.devin-files/pureoffice-width-engine-final-1794659808.log`；带 bestFit 的 synthetic foreign fixture 保持无 witness：1 passed，日志 `/Users/devin/.devin-files/pureoffice-width-foreign-final-1794659703.log`。最终定向 root `pivot_` filter：10 passed／0 failed，覆盖 create/configure/refresh/remove/convert 的 width-witness history、Hours→Year grow/save/reopen、图表锚点、PDF 几何和普通裁切，日志 `/Users/devin/.devin-files/pureoffice-width-root-history-final-1794659806.log`。
- Normal 与 devtools workspace all-target Clippy 均通过，日志分别为 `/Users/devin/.devin-files/pureoffice-width-clippy-normal-final-1794659808.log`、`/Users/devin/.devin-files/pureoffice-width-clippy-devtools-final-1794659808.log`。`scripts/check.sh` 退出码 0：workspace 795 passed／0 failed／19 ignored，额外 round-trip 1 passed，Guide assets 匹配，IronCalc 2770 passed／0 failed／8 ignored。最终日志 `/Users/devin/.devin-files/pureoffice-width-check-final-1794659808.log`。
- 上述是列宽实现交付时的检查状态；其后原生增量验收见下一节。该轮未启动 GUI／原生 QA，未验证 Excel/WPS/LibreOffice 互操作；`date-time-native` 失败证据和列出的进程均未触碰。构建重复出现既有 vendored 警告 `warning: use of deprecated type alias libc::uint32_t: Use u32 instead.`；未修改 vendor。

## 日期与时间透视：原生宽度与 modal wheel 增量验收

以下是本会话执行并交付的隔离 macOS 原生验收记录（不是用户自测），不代表外部 Office/WPS 互操作，也不表示本批所有功能或 TODO 均已完成。

- 较早的宽度 binary `7b1209d3…` 通过 fresh Hours 自动宽度 171.438 px／`bestFit=1`、新进程读回、Y/M/D/H 增长至 207.058 px、Undo/Redo、再次保存新进程及 PDF Year 标题完整；另有七层、refresh、Rows/Columns、delete/convert Undo、foreign/malformed、v5 逆向等通过记录。随后同 binary 的 640×480 wheel 序列出现 row 7→23，首错后停止；不能把该 binary 记作滚轮通过。
- 最终滚轮 binary SHA-256 `97994016d1a2e73db0416461082e529812576a83e3ce4649a4b50e4a237144cd`（mapped inode `3802510`）通过 640×480 原组合，背景首行为 row 7 且关闭后仍为 row 7；另分段验证 body bottom/top、scrim、title、footer，正文实际滚动，Cancel／Escape、1500×1000、七个周期 checkbox、ISO bounds／Apply、Cancel 不新增 history，以及关闭后普通 grid wheel 仍可滚动。
- 该最终 binary 还通过 saved-v7 成功／失败 Reload 保留 Seconds 与 invalid-ISO draft；fractional 值转 Calendar／EveryN 的原子拒绝；整数 Time→N7→Time→YM→Time→None 的预期金额总计 100；future99 保存后六个 opaque parts 字节一致及新进程只读；旧无 `bestFit` 的 171 px 文件保持原宽；Minutes／Seconds 内部 PDF 第 7 页双 ISO 哨兵完整、金额总计 100；equal／reversed／subsecond／虚构 1900-02-29 bounds 拒绝且保留 draft。
- 受控恢复记录为 PID 91512 SIGKILL→同 home 恢复 PID 91722→fresh PID 91827：磁盘为 Hours／金额 2，真实 autosave 为七层 v7／金额 4／总计 102 且有 7 个 `bestFit`；恢复后另存、新 PID 继续配置、Undo／保存，manifest 七列宽 witness 与 snapshot 一致。这是受控进程终止测试，不是断电测试，也不是本次文档／代码收尾期间执行的进程操作。
- 范围边界：最终滚轮 binary 没有重跑宽度完整主链、foreign H/M/S、malformed7、Rows/Columns、delete/convert 等上一 binary 覆盖（两轮之间产品差异限 modal wheel handler）。外部 Office/WPS/LibreOffice 互操作、穷尽 native invalid／ULP／NaN／blank／text／min=max、native 手动列宽来源均未验证；180 px 是独立文件控制，不据此声称原生手动宽度处理通过。高级透视、图表、SmartArt、修订、Markdown/PDF、加密、1904、跨平台等剩余清单保持原样。旧 CI failure 日志不可读；等待新 commit 的 CI，不据旧日志下结论。
- 证据仅供查阅，不纳入提交：`/Users/devin/.devin-files/date-time-wheel-delta/final-state.json`、`before-sigkill-audit`、`recovered-width-provenance-audit`、`wheel-input-sequence`、`modal-no-commit-audit`、`integer-reverse-audit`、`future99-saved-preserved-audit`、`old-width-audit.json`；主视频 `/Users/devin/screencasts/date-time-wheel-delta/date-time-wheel-delta-edited.mp4`。较早 width 失败序列仍在 `/Users/devin/.devin-files/date-time-width-delta/final-state.json` 与 `small-wheel-input-sequence.json`。本次代码收尾没有访问或修改这些文件、真实文档库或保留进程。
- 自动化 window 回归 `pivot_modal_wheel_containment_is_window_scoped_for_seven_unit_pivots` 通过 640×480／1500×1000、Cancel／Escape 四种组合，先把背景滚离 row 1，证明正文 marker 实际移动、top/bottom 边界钳制、scrim 与 title/footer 分段隔离，并检查关闭后 workbook bytes／pivots／history 和普通背景 wheel。修前仅临时移除 overlay handler 的同一测试在 scrim 断言复现背景滚动；handler 已恢复。自动化与 native evidence 分开记录，不能互相替代。
- 最终源码 `scripts/check.sh`（`CARGO_INCREMENTAL=0`、临时 `PURE_OFFICE_HOME`）退出码 0：workspace **798 passed／0 failed／19 ignored**。目标计数：`pureoffice` 226/0/5、`pureoffice_core` 211/0/2、fidelity 0/0/3、templates 6/0/0、`pureoffice_opc` 21/0/0、`pureoffice_pdf` 13/0/0、merge 4/0/0、reorder 5/0/0、`pureoffice_sheet` 200/0/1、`pureoffice_slides` 112/0/8（各项为 passed／failed／ignored）。5 个 doctest targets 均 0 passed／0 failed；独立 round-trip 1 passed；Guide assets 匹配；IronCalc 2770 passed／0 failed／8 ignored。脚本内 normal／devtools all-target Clippy 均通过，分别在 `release` profile 用时 17.54s／13.86s。完整日志：`/Users/devin/.devin-files/pureoffice-final-native-wheel-check-1794667383.log`；日志仍含既有 `vendor/xattr` `libc::uint32_t` 弃用及依赖 future-incompatibility 警告，未改 vendor。
