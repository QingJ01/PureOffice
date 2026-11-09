# PureOffice 复刻 v1 验收记录

日期：2026-11-08。基线：`docs/pureoffice-feature-map.md`（二进制逆向）+ `docs/parity-diff.md`（原生逐字段 diff）。

## 一、构建与测试

```
cargo build --release --locked    # 43s，0 错误
cargo test --release -p pureoffice_core  # 131 passed, 0 failed
cargo test --release --bin pureoffice # 56 passed, 0 failed
cargo clippy --bin pureoffice       # 本仓 0 警告
FDL_FUZZ_SEEDS=2000 随机编辑      # 通过
```

产物：`app/dist/PureOffice.app`（38MB，adhoc 签名，本机可跑；分发走 `scripts/package.sh` 需 Developer ID + 公证）。

## 二、功能验收矩阵（对照 feature-map 逐节）

| § | 功能 | 状态 | 验证 |
|---|---|---|---|
| 4.2 首页 | 导航5项/模板区/最近使用/恢复区 | ✅ | m3-home.png |
| 4.3 模板 | 6 套中文模板 | ✅ | templates_test.rs |
| 5 | 多标签/拖拽/关闭确认 | ✅ | m4-shell.md |
| 6.1-6.6 Ribbon | 6 页全部按钮实功能 | ✅ | m7（占位清零） |
| 6.7 状态栏 | 页码/字数/类型/保存态/语言/缩放/导航 | ✅ | 实测 |
| 7.1-7.12 对话框 | 页面设置/字体/段落/表格/公式/链接/查找/批注/页眉页脚/题注/字数统计 | ✅ | docs/dialogs.md |
| 8.1 分页 | Pages/Band/Chunk 引擎 + 分页符 + 缩放 | ✅ | m1/m7（长段折行修复） |
| 8.2 页眉页脚 | 对话框+原位编辑+PAGE 域+首页不同+奇偶 | ✅ | m5-hf-* |
| 8.3 目录 | 屏幕目录+目录窗格+真实 TOC 域导出 | ✅ | m2-toc/m6-nav |
| 8.4 表格 | 网格插入/增删行列/合并拆分/拖列宽/浮动条/标题行列/valign/边框底色/删除 | ✅ | m4-table/m7 |
| 8.5 图片 | 渲染/裁剪/插入/缩放/工具条/题注 | ✅ | m4-image |
| 8.6 公式 | LaTeX→屏上 KaTeX→OMML 双向 | ✅ | m4-equation |
| 8.7 批注 | 增删/前后导航/显隐/⌥⌘M/导出 comments.xml | ✅ | m2-comment |
| 9 DOCX | 全部件 round-trip | ✅ **原生 diff 0 实质差异** | parity-diff.md |
| PDF/打印 | Quartz 导出 + NSPrintOperation | ✅ | m2-docx2 |

## 三、v1.1 补齐（2026-11-08 晚）

| 取舍项 | 状态 |
|---|---|
| 单元格内公式 | ✅ task-24：cell 富文本化 + 块公式剥壳试缩 + 垂直居中（m8） |
| 列表多级 | ✅ task-26：嵌套 depth ↔ numPr ilvl round-trip（模型本就是嵌套 children） |
| 格式刷 | ✅ task-25：单击刷一次 / 双击锁定连刷 / Esc 解除（m9） |
| 页眉页脚多行 | ✅ task-25+26：\n 多行渲染/编辑/对话框 ↔ docx 多 w:p（m9/m3-docx） |
| 浮动对象 | ⚠️ Raw 保留导入，未建模渲染（Word 罕见特性，v2 视需求） |
| OMML 人工验证 | ⏳ 样例就绪 docs/artifacts/fidelity/omml-sample.docx，待 Word 双击验证 |
| `pureoffice` 名 | 📌 有意保留（AGENTS.md 数据安全） |

## 四、复现入口

```sh
cd app && export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_TARGET_DIR=/Users/qingj/Documents/PureOffice/target
cargo run --release            # 开发模式
open dist/PureOffice.app     # 打包产物
```

无头验收：`FDL_SCRIPT`/`FDL_SHOTS` devtools 通道（tools/harness README），截图证据在 docs/screenshots/m1…m7。
