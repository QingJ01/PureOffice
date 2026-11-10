# 演示：多选与组合 + 幻灯片表格 + 切换动画 + .ppt 备注

> 任务 task-29（v1.1 演示组件补强）。范围 `crates/slides/`、`src/slides/`。
> 状态：**完成**。引擎读写 + 界面交互均已实现；`cargo build --release --features devtools` 通过、`pureoffice_slides` 13 个测试全绿，
> harness 截图 7 张（deck / 单元格编辑 / 框选 / 组合 / fade / wipe / push）在 `docs/screenshots/slides/`。

## 1. 模型与格式（`crates/slides`）

### 1.1 切换效果

- 新模型：`TransitionKind { None, Fade, Wipe, Push }` + `Transition { kind, speed }`（秒），`Slide.transition`。
- 读：`<p:transition spd="slow|med|fast"><p:fade/>` / `<p:wipe dir="l"/>` / `<p:push dir="u"/>`。
- 写：`apply_transition` 在 `<p:cld>` 之后、`p:timing` 之前替换或插入；`None` 时删除元素（不留空壳）。
- 测试：`transition_round_trips`（Fade → Wipe → 清除三次往返）。

### 1.2 组合（`grpSp`）写出

- 之前 `shape_xml` 对 dirty 的 `Kind::Group` 会退化成 `<p:sp>`，**保存即丢组结构**；现在写出完整 `<p:grpSp>`：
  `nvGrpSpPr` + `grpSpPr/xfrm`（`off`/`ext` + `chOff=(组原点)`/`chExt=(组尺寸)`）+ 子形状。
- 选定 chOff = 组原点、chExt = 组尺寸，读入时的映射 `child = off + (child - chOff) * (ext/chExt)` 退化为恒等，
  因此模型里"子形状用绝对坐标"的惯例与读写完全自洽。
- 测试：`group_round_trips`（组 + roundRect/ellipse 子形状，往返后 kind/位置/几何保持）。

### 1.3 幻灯片表格（`graphicFrame`/`a:tbl`）写出

- 读已有（`Kind::Table` + `Shape.table: Vec<Vec<TextBody>>`）；本轮补写出：
  `<p:graphicFrame>` + `a:tbl`（`tblPr firstRow`、`a:tblGrid` 均分列宽、`a:tr h`、`a:tc/a:txBody/a:tcPr`）。
- 测试：`table_round_trips`（2×2，位置尺寸与单元格文本保持不变）。

### 1.4 .ppt 演讲者备注（读）

- `ppt::import` 现在读 notes 的 `SlideListWithText`（instance 6）：按顺序取 `TextHeaderAtom` 分组、
  `TextCharsAtom`/`CString` 合并为文本，按幻灯片顺序写入 `Slide.notes`。
- **写出仍是差距**：.ppt 备注要重建备注页的 OfficeArt 与 notes 列表，本轮未做（见 §5）。

## 2. 界面（`src/slides`）

### 2.1 多选与框选

- 状态：`selected`（主选）+ `extra_sel: BTreeSet<usize>`；`sel_ixs()` 给出全部选中（主选在前）。
- **⇧ 点击**切换单个形状选中；**空白处拖拽**出现橡皮筋（画布 px），松开选中与矩形相交的形状。
- `⌘A` 全选当前页；`Esc` 清除选择；选择框对每个选中形状都画（主选 1px，其余 1.5px）。

### 2.2 组合 / 取消组合

- `⌘G`：`group_selected` —— 取选中形状的外接矩形建 `Kind::Group`（子形状保持绝对坐标），
  从页面上按索引倒序删除后插到最小索引处，选中新组。
- `⇧⌘G`：`ungroup_selected` —— 把选中的组替换为其子形状并全部选中；空组跳过。
- Ribbon：「形状格式 › 排列」组新增「组合 / 取消组合」两个小按钮（有选择时可用）。
- 删除（⌫）现在删掉**全部**选中形状（倒序删除）。

### 2.3 表格编辑

- 双击表格形状 → 按点击位置换算行列，弹出与该单元格重叠的输入框；回车/点空白提交，
  写回 `Shape.table[r][c]`（保留原单元格段落/字符格式），`end_edit` 走统一路径。
- Ribbon 插入页新增「表格行与列」组：插入行、插入列、删除行、删除列
  （仅在主选是表格时可用；以最后点击的单元格为基准，行/列各保留至少一条）。
- 单元格内容随表格整体渲染（`draw.rs` 已有网格 + 单元格文本），保存走 `a:tbl` 写出。

### 2.4 放映切换动画

- 进入放映、下一页/上一页、Home/End 都会读取目标幻灯片的 `Transition` 并启动 `show_anim`
  （kind + 起始时间 + 时长，`spd` 映射 0.25/0.45/1.0 秒）。
- 渲染三种：
  - **淡入（Fade）**：幻灯片整体 `opacity = p`；
  - **擦除（Wipe）**：容器按 `p·W` 宽度裁剪，右侧用黑块补满，从左侧扫入；
  - **推进（Push）**：内层从底部 `(1−p)·H` 位移推入，容器裁剪。
- 动画由 16ms 定时任务驱动（`Instant::elapsed / duration`）；结束后清空 `show_anim`，静态渲染。

## 3. 验证

| 检查 | 结果 |
|---|---|
| `cargo test --release -p pureoffice_slides` | ✅ **13 passed**（新增 transition / group / table 三个往返测试） |
| `cargo test --release -p pureoffice_slides write_demo_deck -- --ignored` + `SLIDES_DEMO_DECK` | ✅ 生成 `/tmp/slides-demo.pptx`（组 + 表格 + 三种切换） |
| `cargo build --release --features devtools` | ✅（本仓 slides 源码 0 warning） |
| `cargo clippy -p pureoffice_slides --all-targets -- -D warnings` | ✅ 0 warning |
| `scripts/check.sh` | ⚠️ 测试部分通过；clippy 阶段因**其它组件**的 2 个 clippy 错误失败：`crates/core/src/docx.rs:203`（needless_borrow）、`crates/core/src/editor/core.rs:1149`（boxed_local）——都不在 `crates/slides` / `src/slides` 内 |
| harness 截图 | ✅ `docs/screenshots/slides/`：`slides-deck`（组 + 表格）、`slides-cell-edit`（双击单元格改文字）、`slides-marquee`（框选两形状）、`slides-group`（⌘G 后单一组合框）、`slides-fade` / `slides-wipe` / `slides-push`（三种切换的中间帧） |

harness 脚本（`docs/screenshots/slides/harness.txt`，用 `FDL_BIN` 指向本次构建）：

```
move 40 700
wait 2500
pick /tmp/slides-demo.pptx      # 演示 deck（含组 / 表格 / 三种切换）
click 58 141                     # 打开
wait 2500
shot slides-deck
dclick 485 489                   # 双击表格单元格
type 预算
shot slides-cell-edit
click 1160 720                   # 点空白提交
drag 390 280 800 590             # 框选组 + 表格
shot slides-marquee
key cmd-g                         # 组合
shot slides-group
key f5                            # 放映（fade）
shot slides-fade
key right                         # wipe
shot slides-wipe
key right                         # push
shot slides-push
```
> 注意：harness 默认用 `target/release/pureoffice`；共享 `CARGO_TARGET_DIR` 时要设 `FDL_BIN=/Users/qingj/Documents/PureOffice/target/release/pureoffice`，
> 否则跑的是旧二进制（第一轮截图曾因此看不到新功能）。

## 4. 已知差距 / 本轮取舍

1. **.ppt 备注只读不写**（pptx 备注已有往返测试）。
2. 组合只做**顶层**组合，不支持组内再组合的嵌套编辑（读入的嵌套 `grpSp` 会保留为子组并正常渲染）。
3. 框选按形状外接矩形相交判定，没有按轮廓精确命中。
4. 表格编辑没有单元格选区/拖宽列，列宽按整体宽度均分；插入/删除以最后点击的单元格为基准。
5. 切换动画只作用于放映，不覆盖"平滑/推入变体"等 `p:transition` 子类型；Wipe/Push 方向固定（左入、下入）。
6. 文字仍水平绘制（旋转已知坑，未在本任务范围）。

## 5. 后续

- .ppt 备注写出：需要给每张幻灯片重建备注页 OfficeArt 容器和 notes `SlideListWithText`（含 persist id 分配）。
- 组合嵌套编辑（双击进入组内）、按轮廓命中、表格列宽拖动、切换效果面板（Ribbon 放映页选择效果）。
