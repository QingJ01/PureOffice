# 性能测试

这里的数字都由仓库里的脚本得出，可以在自己的机器上复现。提速的原因、做法和改动前的对比见 [性能方案](PERFORMANCE-PLAN.md)。

## 环境

| 项 | 值 |
|---|---|
| 日期 | 2026-12-26 |
| 源码 | `aeee4cc` 加上性能方案的全部改动，`cargo build --release --locked --features gpui/runtime_shaders,devtools` |
| 机器 | Apple M6（12 核，32 GB），macOS 27.3.1，使用电池 |
| 窗口 | 1280 × 800 pt，2× 缩放 |

单机实测，不代表所有设备，也没有和其他应用比较。只在 macOS 上测过。

安装了 Metal 工具链的机器可以去掉 `gpui/runtime_shaders`，它只是改为启动时编译着色器。

## 百万字文稿

`book.docx` 由程序生成：约 100 万字符、621 页，含标题、段落、列表、表格和代码。[harness](../tools/harness/README.md) 回放 [readme-performance.txt](../tools/harness/examples/readme-performance.txt)：在第一页正文里连续输入 100 个 `x`，退格 100 次，再向下滚动 100 次。

| 操作 | 帧处理 P50 | 帧处理 P95 | 最大 |
|---|---:|---:|---:|
| 连续输入 | 4.40 ms | 5.94 ms | 8.55 ms |
| 连续退格 | 4.36 ms | 5.83 ms | 6.36 ms |
| 连续滚动 | 4.51 ms | 6.18 ms | 9.91 ms |

跑了两次，这里是较慢的一次。原始输出（ms）：

```text
bench "type x" x100: step [p50 0.04 p95 0.08 max 0.33] frame [p50 4.40 p95 5.94 max 8.55] editor render [p50 0.00 p95 0.00 max 0.00] ms
bench "key backspace" x100: step [p50 0.48 p95 0.79 max 1.21] frame [p50 4.36 p95 5.83 max 6.36] editor render [p50 0.00 p95 0.00 max 0.00] ms
bench "wheel 640 500 40" x100: step [p50 0.02 p95 0.03 max 0.05] frame [p50 4.51 p95 6.18 max 9.91] editor render [p50 0.00 p95 0.00 max 0.00] ms
```

`step` 是处理按键的时间，`frame` 是随后画一帧的时间。两者相加是应用占用主线程的时间，不包含屏幕呈现延迟，不等同于键盘到屏幕的端到端延迟。`editor render` 只统计知识库编辑器，这里没有用到。

2026-11-03 发布的 5.06 / 4.99 / 2.08 ms 测的是知识库编辑器，机器、文档和界面都不同，不能与这张表直接比较。

复现，只使用临时文档库，不会碰 `~/Documents/PureOffice`：

```sh
cargo build --release --locked --features devtools
cargo run --release --locked -p pureoffice_perf -- samples /tmp/pureoffice-perf/docs
FDL_OPEN=/tmp/pureoffice-perf/docs/book.docx python3 tools/harness/run.py tools/harness/examples/readme-performance.txt tools/harness/lib_clean /tmp/pureoffice-perf/run
grep -a ^bench /tmp/pureoffice-perf/run/log
```

## 各组件的窗口

[tools/perf/run.py](../tools/perf/run.py) 用生成的样例测五个组件的输入、滚动、打开和保存：

```sh
python3 tools/perf/run.py                       # 全部
python3 tools/perf/run.py "writer w20000"       # 名字里含这段文字的
python3 tools/perf/run.py sheet --old <旧版程序>  # 新旧两版轮流测
```

打开和保存另有一行 `longest block after that`：之后 3.5 秒里窗口最长一次停住多久。

结果随机器状态变化。CPU 空闲降频时，同一个程序的一帧可能比忙碌时慢一倍，所以比较两版时要用 `--old` 在同一时段轮流测，不要和表里的旧数字比。

## 引擎

`crates/perf` 不开窗口，直接测打开、保存、改单元格、重算、撤销、查找和 PDF 搜索：

```sh
cargo run --release -p pureoffice_perf -- run          # 一种大小
cargo run --release -p pureoffice_perf -- run --full   # 几种大小
cargo run --release -p pureoffice_perf -- run sheet/   # 名字里含这段文字的
```

### 耗时预算

`scripts/check.sh` 最后运行 `pureoffice_perf -- check`，和 `crates/perf/baseline.json` 比较，任何一项超过 1.5 倍就报错。时间先按本机做一段固定计算的快慢换算，所以换机器也能用，报出来的毫秒数因此不等于实际时间。CI 机器的速度不稳定，那里不跑。

确实需要更多时间的改动，用下面的命令更新预算，并在提交说明里写明原因：

```sh
cargo run --release -p pureoffice_perf -- baseline
```
