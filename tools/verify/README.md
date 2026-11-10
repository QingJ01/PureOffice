# 真实格式验证工具（task-43）

对导出文件做「生成 → 独立读回 → 系统渲染」三方对拍。**只读验证**：不启动 Office /
WPS / 其它办公应用，不改产品代码，产物全部落在临时目录。

报告见 `docs/verification.md`。

## 一键跑

```sh
tools/verify/run.sh                 # 验证当前工作区，产物 /tmp/pureoffice-verify
SRC=/tmp/po-head tools/verify/run.sh /tmp/verify-run
```

- `SRC`：要验证的源码树。工作区有未提交改动、编不过时，先用只读快照：
  ```sh
  git archive HEAD | tar -x -C /tmp/po-head
  SRC=/tmp/po-head tools/verify/run.sh
  ```
- `PY`：需要带 openpyxl / python-docx / python-pptx / Pillow / lxml 的 Python。
  默认用本机 DSH 运行时的 Python（`/Users/qingj/.dsh/.../bin/python3`），不满足时设 `PY=`。
- `CARGO_TARGET_DIR`：默认复用仓库 `target/`，减少重复编译；生成器是独立
  workspace（`gen/Cargo.toml` 里的 `[workspace]`），不会进产品构建。

## 它检查什么

| 工具 | 检查 |
|---|---|
| `unzip -t` | ZIP 完整性（CRC） |
| `opc_check.py` | `[Content_Types].xml` 存在且可解析；Override 目标存在；每个部件有 Content-Type；所有 `.rels` 的内部 Target 可解析；从主部件经 rels 的可达性 |
| libxml2（lxml） | 每个 `.xml` / `.rels` 部件良构 |
| `qlmanage -t` | QuickLook 渲染缩略图；再用 Pillow 统计非白像素，空白图会暴露 |
| `textutil` | `.doc` 的独立读回（txt / html） |
| `readback.py` | python-docx（段落/表格/页眉页脚 + `w:ins`/`w:del`/脚注/批注/环绕/TOC 计数）、openpyxl（值/自动筛选/条件格式/样式）、python-pptx（形状/表格/组合/切换） |
| `gen/src/bin/xls-read.rs` | calamine 读 `.xls`（值 + BIFF8 公式） |
| `gen/src/bin/docx-roundtrip.rs` | 用本仓库读入器重新打开导出的 `.docx`（往返一致性；需要 `library_root` 才会导入图片） |
| `gen/src/bin/ppt-read.rs` | 读回 `.ppt`，定位「表格→文本」「组合摊平」「切换丢失」这类结构损失 |

## 夹具

`gen/src/main.rs` 用各引擎的公开 API 造一份有代表性的文档：

- 文字：标题、行内样式、修订（插入 + 删除）、脚注、公式、批注锚点、四周环绕图、
  合并单元格表格、分页符、页眉 + 页码页脚、真实 TOC 域 → `.docx` / `.doc`
- 表格：数据 + 公式 + `autoFilter` + 条件格式 + 边框/字体 → `.xlsx` / `.xls`
- 演示：封面、文本框、2×2 表格、组合、淡入切换 → `.pptx` / `.ppt`
- PDF：标题 + 正文 + 红框单元格 → `.pdf`（只到核心 PDF 后端，不含 UI 版式）

改夹具后请重跑 `run.sh`，把 `docs/verification.md` 的结论表同步更新。

## 注意

- 生成器直接调引擎 API，**不经过 UI**；`.docx`/`.doc`/`.xls` 等格式的 UI 保存路径
  （扩展名分流）未被覆盖。
- `qlmanage -t` 只验证系统渲染器；它宽松/严格的程度不代表 Word。
- 本任务不碰打印面板与快速查看窗口（仓库规则）。
