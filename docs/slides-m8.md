# 演示遗留 3（task-39）：切换方向 + 旋转手柄 + .ppt 表格文本

> 任务 task-39。范围 `crates/slides/`、`src/slides/`。
> 状态：**切换方向参数化**与**旋转手柄**已实现；**.ppt 表格**保持"行列文本"降级并加测试；
> **.ppt 图片/母版读入**未做（结构与所需步骤记录在 §4）。

## 1. 切换方向参数化（p:wipe/@dir、p:push/@dir）

- 模型：`Transition { kind, speed, dir: Direction }`，`Direction { Left, Right, Up, Down }`（默认 Left）。
- 读：`a:wipe/@dir` / `a:push/@dir` → Direction（未知值按 Left）。
- 写：按 `dir.as_str()` 写 `l/r/u/d`。
- 放映渲染四种方向：
  - **Wipe**：黑幕随进度收缩露出新页——Left 右往左收、Right 左往右、Up 下往上、Down 上往下；
  - **Push**：新页从方向对侧推入（Left 从右侧进、Right 从左、Up 从下、Down 从上）。
- 测试：`transition_round_trips` 增加 `Wipe/Right` 方向往返断言。
- 截图：`slides-wipe-down`（向下擦除中间帧）、`slides-push-left`（自右向左推进中间帧）。

## 2. 旋转手柄

- 选中形状后在**选择框上边中点外侧**（沿旋转角跟随）画一个圆形手柄；
- 按下手柄拖动：以形状中心为圆心计算角度差，实时改 `Shape.rot`（按住 ⇧ 吸附 15°），置 dirty；
- 选择框本身保持轴对齐（GPUI 的 div 不支持任意旋转），但手柄位置随 rot 旋转；形状渲染本来就按 rot 旋转
  （预设几何走 `geom::transform`，`slides-rotate-handle` 中 20° 的椭圆即模型旋转）。
- 截图：`slides-rotate-handle`（选中旋转椭圆：选择框 + 圆形旋转手柄）、`slides-rotated`（拖动手柄后）。

## 3. .ppt 表格写出：保持行列文本（降级）

- PPT 的表格是 OfficeArt `OPT` 的 Table 属性 + 行列几何，重建成本很高；本轮维持
  `ppt::export` 现有的**文本框降级**：每行单元格用制表符分隔、行间换行，写入一个文本框。
- 新增测试 `ppt_keeps_table_cell_text`：2×2 表格 export→import 后，四个单元格文本全部保留。
- 已知差距：.ppt 里不再有"表格结构"（行宽、合并、边框），见 §5。

## 4. .ppt 图片/母版读入（未做，结构记录）

需要：
1. 读 `PowerPoint Document` 里 shape 的 `OPT` 属性，取 `pib`（属性 id 0x0104）作为图片索引；
2. 读 CFB 的 **Pictures** 流：`OfficeArtBStoreContainer(0xF001)` → `OfficeArtFBSE(0xF007)`，按 pib 索引取
   对应 BLIP（`0xF018..0xF117`，JPEG/PNG/EMF 等）；FBSE 的 `foDelay` 非 0 时图片数据在流内偏移处；
3. 图片字节写入 `p.pkg`（新增 media part + rel）并挂到 `Shape.image`/`embed`（与 pptx 的 `add_image` 一致）；
4. 母版样式：`SlideMaster` 的 `ClrMap`/`TextStyles` 读入 `Presentation.theme`/`ph`。

本轮未实现（无法在本机生成带图片的 .ppt 做往返验证）。

## 5. 验证

| 检查 | 结果 |
|---|---|
| `cargo test --release -p pureoffice_slides` | ✅ **19 passed**（新增 `ppt_keeps_table_cell_text`；transition 测试覆盖方向） |
| `cargo build --release --features devtools` | ✅ |
| harness 截图 | `docs/screenshots/slides-r4/`：rotate-handle / rotated / wipe-down / push-left |
| `scripts/check.sh` | ✅ **exit 0**（整树测试 + clippy -D warnings 全绿） |

## 6. 已知差距

1. `.ppt` 图片/母版读入未做（§4）。
2. `.ppt` 表格只有文本降级（无结构）。
3. 旋转手柄只改 rot；文本框/选择框不跟着旋转（GPUI 限制），文本框编辑态仍是水平覆盖。
4. Wipe/Push 只有四种基本方向，没有 `p:transition` 的其它效果（cover/uncover/cut 等）。

## 7. task-45：.ppt 切换写出 + 组合容器保留（V-04/05/06）

- **V-06 切换**：`ppt.rs` 写 `SlideShowSlideInfoAtom(0x03F9)`（效果 Fade=1/Wipe=2/Push=3、
  速度、方向），读入同名 atom 还原 `Transition`；测试 `ppt_keeps_transitions_and_groups`。
- **V-05 组合**：写出 `msofbtSpgrContainer(0xF003)` 嵌套结构（叶子 `F004` 容器递归写入），
  读入 `read_tree`/`read_level` 还原 `Kind::Group`（frame 取子形状并集）；测试断言 `groups=1`、
  子形状 2 个、子形状 offset 保持。
- **V-04 表格**：仍按行列文本写出（OfficeArt 表格不写）；保存 .ppt 时状态栏提示
  「表格已按行列文本保存（.ppt 不支持表格结构）」；测试 `ppt_keeps_table_cell_text` 断言文本保留。
- 验证：`cargo test -p pureoffice_slides` 20 passed；`.ppt` 打开截图 `docs/screenshots/slides-r5/`
  （`slides-ppt-open`：组合的两子形状 + 表格文本行；`slides-ppt-save-note`：组选中/保存后）。
- `docs/verification.md` 的 V-04/05/06 状态已更新；`docs/RESTRUCTURE.md` 差距行已改。
