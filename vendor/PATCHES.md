# vendor 补丁

## IronCalc 0.9.1 1900 日期序列

来源：crates.io `ironcalc_base 0.9.1`，原始归档 SHA-256：`ecf55ea346dcda5e0f0034d8300dc2d40ffbcb64e7c4db23bfa1d8a0cf11c738`。包声明 `MIT OR Apache-2.0`，两份许可证均随源码保留；将完整源码、测试和必要资源复制到 `vendor/ironcalc_base`，仅排除 Cargo registry 缓存元文件 `.cargo-ok` 与 `.cargo-checksum.json`。根 `Cargo.toml` 的 `[patch.crates-io]` 指向该目录，包版本仍为 0.9.1。

修改集中于：`src/formatter/dates.rs` 增加有界 `ExcelDate`／组件分解、Excel weekday、虚构日拒绝的 `NaiveDate` adapter、统一正向 serial 转换和有界 DATE 规范化；`src/formatter/format.rs`、`src/functions/date_and_time.rs` 迁移日期格式、DAY/MONTH/YEAR、WEEKDAY、DAYS360、DATE／DATEVALUE、EDATE/EOMONTH 与工作日序列路径；`src/functions/financial/financial_bonds.rs` 和 `src/tz/{os_tz,browser_tz}.rs` 改用统一正向转换；`src/constants.rs` 移除仅供旧 epoch 算术使用的 `EXCEL_DATE_BASE`，保留用于公历消费者的最小 serial 常量。测试覆盖序列边界、正反向转换、DATE 极值无 panic、格式与时间分数、日期字符串／DATEVALUE、基础公式；与选定 serial 语义直接冲突的上游期望逐项更新。

规则证据：Microsoft 官方说明确认 Excel 为兼容性保留 1900 闰年行为及 WEEKDAY 的已知早期缺陷（[说明](https://learn.microsoft.com/en-us/troubleshoot/microsoft-365-apps/excel/wrongly-assumes-1900-is-leap-year)）；serial 0=`1900-Jan-0`、MONTH(0)=1、YEAR(0)=1900 依据查证的 Pearson 第三方兼容参考（[Excel date/time](http://www.cpearson.com/excel/datetime.htm)）。本项目未直接运行或实测 Excel。独立期望表约束 serial 0、1、31、32、59、60、61、1462、2020 闰日及最大 serial，并拒绝负数和 MAX+1。

边界：`from_excel_date` 仍返回 `NaiveDate`，对 serial 0 和 60 明确报错；WEEKNUM 非 ISO 类型基于共享 serial weekday 计算，serial 0 明确拒绝；ISO WEEKNUM 类型 21 与 ISOWEEKNUM 对 serial<61 明确拒绝。DATEDIF/YEARFRAC 与金融算法不声称具备完整早期 serial 兼容，工作日只对已覆盖场景验证。bitcode 错误文本受 `cfg(debug_assertions)` 控制，测试分别精确断言 debug/release 文案，不更改 decoder 行为。引擎测试与 native 验收分别记录；当前 macOS 原生日期/WEEKNUM 主链范围见 `docs/RESTRUCTURE.md`，不代表 Office/WPS 外部互操作通过。

## IronCalc 规则公式按单元格求值

`src/model.rs` 增加公开的 `Model::evaluate_formula_at`，`src/user_model/common.rs` 增加同名转发：把为锚点单元格书写的英文公式放到另一个单元格的上下文里求值，相对引用随单元格偏移，ROW()/COLUMN() 返回该单元格，不写入任何单元格（复用条件格式已有的 `parse_internal_formula` 与 `evaluate_node_in_context`）。单格区域取其值，多格区域为 #VALUE!，数组取左上角，错误以文本返回。数据验证用它在被验证单元格的上下文里计算自定义公式、界限和文本长度。测试：`src/test/test_evaluate_formula_at.rs`，以及 `crates/sheet/src/data_validation.rs` 的验证测试。

## IronCalc 精确查找用索引

新文件 `src/functions/exact_lookup.rs`：VLOOKUP、HLOOKUP 的精确模式、`MATCH(…,0)`、XLOOKUP 和 XMATCH 的精确模式在同一轮求值里第二次查同一个区域时，给这一行或一列建一份索引（数字排序、文字哈希），之后的公式只查索引。上游每个公式都重新读一遍整列再逐个比较，2000 行查 2000 行要比 400 万次。

- 三类函数判断「相等」的规则不同（数字是否取 15 位、空单元格算不算 0、文字按大写还是小写比较），由 `Equality` 区分，结果与逐个比较完全一致。带 `*`、`?`、`~` 的文字和近似匹配仍逐个比较。
- 索引只在一轮求值内有效（`src/evaluation.rs` 的 `run_pass` 前后清空）。区域里有公式还在计算时不建（`is_settled`），循环引用照旧由每个公式各自发现。求值之外（条件格式、手动计算时只算新公式）不用索引。
- 只查一次的区域、不足 32 格的区域不建，没有锚定的相对区域因此不会多花时间。
- `Model::clip_to_used_area` 在一轮求值里记住每张表的已用范围，数组公式写入单元格时作废。上游每个引用整列的公式都要遍历整张表求一次。

测试：`src/functions/exact_lookup.rs` 里索引与逐个比较的随机对比，`src/test/test_exact_lookup.rs` 里含循环引用和溢出数组的随机工作表对比（`IRONCALC_LOOKUP_SEEDS` 可以加大次数）。

## IronCalc 累计求和与条件统计用索引

新文件 `src/functions/running_totals.rs`：同一轮求值里，从同一格开始、一行行变长的区域（`SUM(A$1:A5)`、`SUM(A$1:A6)`……）共用一份逐行累计；`COUNTIF`、`SUMIF`、`AVERAGEIF` 和各个 `…IFS` 的第一个条件是「等于某个值」时，条件区域按值建索引，只看匹配的格。上游每个公式都从头读一遍区域，8000 行的累计 SUM 加 COUNTIF 要读 9600 万次。

- 用累计的函数：SUM、AVERAGE、COUNT、COUNTA、MIN、MAX，以及 `…IF(S)` 的求和区域。累计按从左到右、从上到下逐格相加，与原来的顺序相同，因此结果逐位相同；SUM 和 AVERAGE 只在自己还没有加过任何数时才用（累加器是 +0.0），否则顺序会变。区域里第一个错误的位置也记下，只影响读到它的公式。
- 「等于」的规则（数字、像数字的文字、布尔、错误、空单元格、大小写）在 `src/functions/util.rs` 的 `equality_criterion`，与 `build_criteria` 放在一起；带通配符、比较符号的条件，以及不带索引的第二个条件，仍逐格判断。
- 与精确查找的索引一样：第一次只留记号，第二次才建；不足 32 行的区域不建；只读已经算完的格（`is_settled`），循环引用仍由每个公式自己发现；只在一轮求值内有效，数组写入新格时作废。
- `src/functions/statistical/if_ifs.rs` 的 COUNTIFS 和 `…IFS` 合并成一条路（`Model::totals_if`）。整行整列的区域里，已用范围以外的格一次计入；上游用 i32 相乘，整张表的区域会溢出。
- 整列、整行的 AVERAGE、COUNT、COUNTA、MIN、MAX 和查找函数的精确模式也只走到已用范围（`Model::last_used_cell`、`exact_lookup.rs` 的 `vector_end`），上游走完一百万行。

测试：`src/test/test_running_totals.rs`，含随机工作表的逐位对比（`IRONCALC_TOTALS_SEEDS` 可以加大次数）。

## IronCalc 分位数函数总能算完

新文件 `src/functions/statistical/quantile.rs`：T.INV、T.INV.2T、CONFIDENCE.T、F.INV(.RT)、CHISQ.INV(.RT)、GAMMA.INV、BETA.INV 和对应的旧名函数（TINV、FINV、CHIINV……）不再直接调用 `statrs` 的 `inverse_cdf`。上游的问题：

- t、F、beta：迭代途中密度小到 e^-709 以下时步长变成无穷大，循环不再结束。自由度从 1 亿起就会这样，应用卡死；1000 万时 `T.INV(0.975,…)` 给出 1.83（应为 1.96）；概率小到 1E-300 时直接 panic。
- gamma、卡方：结果不会小于 9.3E-10，更小的分位数都是错的；GAMMA.INV 的 alpha 从约 1E17 起、beta 小到 1E-310 时不结束。

现在的做法：

- 普通参数（两侧尾部概率都不小于 1E-6；t、F、beta 的形状参数即自由度的一半在 0.5～500，gamma、卡方的在 0.5～1E5）仍用 `statrs`，结果逐位不变。这个范围内随机抽 4500 万组，密度最小 e^-56，离卡死的条件很远。算完用累积分布核对一次，相对误差超过 1E-6 的改用下面的解法。
- 其他参数用自己的解法：这几种分布都换算成 beta 分布胜率的对数，密度光滑且对数是凹的，用高斯-勒让德积分算尾部概率，牛顿法求解。积分最多 1000 段，迭代最多 100 步，任何参数都在几毫秒内算完。与 50 位精度的参考值（不完全 beta、gamma 函数的连分式和级数）相比，形状参数在 1E-3～1E10 时相对误差不超过 2E-12；再大时与正态、卡方等极限分布核对。
- 右尾函数和双尾函数直接用给出的尾部概率，不先算 1-p，`T.INV.2T(1E-300,1000)` 这类以前是 `#NUM!` 的现在有结果。

NORM.INV、LOGNORM.INV、CONFIDENCE.NORM 用闭式公式，BINOM.INV 是有界的二分，都不会卡住，没有改（BINOM.INV 用的累积概率见下一节）。测试：`quantile.rs` 里的参考值、与 `statrs` 逐位对比和极端参数的单调性检查，`src/test/statistical/test_fn_distribution_limits.rs` 里每个函数的极端参数限时测试（每个公式 10 秒）。

## IronCalc 分布函数总能算完

新文件 `src/functions/statistical/tails.rs`：T.DIST(.RT/.2T)、F.DIST(.RT)、CHISQ.DIST(.RT)、GAMMA.DIST、BETA.DIST、POISSON.DIST、BINOM.DIST(.RANGE)、BINOM.INV、NEGBINOM.DIST、HYPGEOM.DIST、T.TEST、F.TEST、CHISQ.TEST 和对应的旧名函数不再直接调用 `statrs` 的 `cdf`、`sf`、`pdf`、`pmf`。上游的问题：

- gamma、泊松：级数的项数随形状参数的平方根增长，没有上限，`GAMMA.DIST(1E20,1E20,1,TRUE)`、`POISSON.DIST(1E18,1E18,TRUE)` 不结束。超几何从 0 逐项累加到 sample_s，10 亿项以上同样卡死。
- t、F、beta、二项、负二项：连分式固定只算 140 步，形状参数约 10 万以上就没有收敛，`F.DIST(1,1E10,1E10,TRUE)` 给出 −13.9。
- 密度：先算几个很大的数再相乘除，F.DIST 从自由度几十到一百起就溢出成 `#NUM!` 或 0，GAMMA.DIST、CHISQ.DIST 的形状参数超过 100 时也会；HYPGEOM.DIST 总体 1000 以上可能是 `#NUM!`。
- 右尾按 1-P 计算，小于 1E-16 的都是 0，`T.DIST.2T(20,30)` 就是这样。

现在的做法：

- 普通参数仍用 `statrs`，结果逐位不变：形状参数在 0.1～10000（二项、超几何是试验次数、总体不超过 10000），右尾不小于 1E-10。密度两种方法都算，相对误差不超过 1E-9 就保留 `statrs` 的结果。例外：CHISQ.TEST 直接算右尾，最后一位可能不同。
- 其他参数用 `quantile.rs` 的 `Curve` 积分。超几何最多逐项加 2 万项，还没加完就说明曲线足够平滑，改用积分加欧拉-麦克劳林修正。与 40 位精度的参考值相比（形状参数到 1E10），相对误差通常在 1E-13 以下，最大约 1E-9；仍按 1-P 算的右尾在 1E-10 附近约 1E-7，与以前相同。
- HYPGEOM.DIST 的总体超过 u64 时返回 `#NUM!`，与 BINOM.DIST 一致；以前会截断后给出大于 1 的概率。

测试：`tails.rs` 里与 `statrs` 逐位对比、两种方法衔接处、超几何积分与逐项相加对比、极端参数的概率范围检查；公式级的参考值和限时测试也在 `test_fn_distribution_limits.rs`。

## IronCalc 阶乘、组合数和贝塞尔函数总能算完

上游按参数的大小逐个循环，`FACT(1E15)`、`COMBIN(1E15,5E14)`、`MULTINOMIAL(1E10,1E10)`、`BESSELJ(1,1E9)` 这类公式会卡死。改动都标了 `pureoffice:`：

- FACT、FACTDOUBLE、PERMUT：乘到无穷大就停，最多约 300 步，结果仍是 `#NUM!`。PERMUT、PERMUTATIONA 的参数不再转成 i64，1E19 以上不会都变成同一个数。
- COMBIN（`mathematical.rs` 的 `choose`）：n 从 1030 起改用 k 和 n-k 中较小的一个，最多 1030 步。以前 `COMBIN(1030,1028)` 中途溢出，给出 `#NUM!`。n 小于 1030 时算法不变。
- COMBINA：k 从 1030 起按 C(n+k-1, k) 用 `choose` 算，更小的 k 算法不变。
- MULTINOMIAL：改成 `choose` 连乘，不再把对数阶乘逐项相加。大结果的末几位因此有变化，误差从约 1E-12 降到 1E-14 以下。
- 贝塞尔函数（`engineering/transcendental/`）：递推的步数等于阶数，阶数上限定为 1000 万（`MAX_ORDER`，约 0.1 秒）。超过时，BESSELJ、BESSELI 用上界判断，结果小于最小的浮点数就给 0，否则返回 `#NUM!`；BESSELY 返回 `#NUM!`；BESSELK 到无穷大就停，没有上限。
- BESSELK 在 x 大于约 705 时，递推的起点 K0、K1 小于最小的浮点数，任何阶数都得 0，`BESSELK(800,1000)` 就是这样。这时改用大阶数的一致渐近展开（DLMF 10.41.4），约 12 位准确。
- BESSELJ 在 x 小于 1E-9 时用 i32 算 n!，13 阶起溢出，`BESSELJ(1E-10,20)` 是负数。改成 f64。

测试在 `src/test/test_argument_limits.rs`，限时计算的 `evaluate_in_time`、`assert_values_in_time` 在 `src/test/util.rs`。

## IronCalc 财务函数总能算完，参数不对时不再崩溃

逐期循环的财务函数在期数极大时卡死，例如 `VDB(10000,1,1E12,0,1E11)`。期数不超过 10 万（`LONG_SCHEDULE`）仍逐期算，结果逐位不变；更长的：

- CUMIPMT、CUMPRINC（`compute_paid`）：用等比数列的求和公式。期数不再转成 i32，2^31 以上不会被截断。
- VDB（`vdb_depr_after`）：余额按 (1-r)^n 算，用二分法找到改用直线法的那一期。
- AMORLINC、AMORDEGRC：最后几期之前的一次算完，最后几期仍逐期算。
- DB：不设期数界限，余额不再变化就停。折旧率保留三位小数，不是 0 就至少是 0.001，最多约一百万步。

以下参数以前会让引擎 panic：

- XNPV 漏写日期（`XNPV(0.1,1)`）：参数个数必须是 3，否则 `#ERROR!`。
- FIXED、DOLLAR 的小数位数超过 65535：超过 127 位返回 `#VALUE!`，与 Excel 一致。数字超过 u64 时以前给出 18446744073709551615，`FIXED(1E20)`、`FIXED(0.5,20)` 都是这样，现在按 15 位有效数字补 0，与 TEXT 相同。
- BASE 的最小长度没有上限，会耗尽内存：超过 255 返回 `#NUM!`，与 Excel 一致。
- CHOOSECOLS、CHOOSEROWS 的序号为 i64 最小值；TEXT 的第一个参数是 LAMBDA。都返回 `#VALUE!`。

测试也在 `src/test/test_argument_limits.rs`。

## IronCalc 只算受影响的公式

`Model::evaluate()` 在改动单元格之后只计算受影响的公式，结果与全部重算相同；`Model::evaluate_all()`（`src/user_model/common.rs` 有同名转发）总是全部重算，F9 用它。

- `src/sheet_data/changes.rs`：`SheetData` 记下上次求值之后写过哪些格、原来是什么。所有写入都经过 `chunks.rs` 的几个方法，所以不会漏。列表不存盘（`#[bitcode(skip)]`），一张表超过 20 万处改动就放弃。
- `src/dependencies.rs`：依赖从公式文字里的引用得出，不在求值时记录：`IF` 只读一个分支，下次可能读另一个。同一列里相对写法相同的公式是一组，一组只记几条矩形，向下填充的十万个公式与一个公式占用一样多。按位置分块查找谁读了某一格，再传递下去。第一次改动时才建，不影响打开文件；之后随改动更新。
- `src/incremental.rs`：把受影响的公式标为未计算，再算一轮；其余公式给出已有的结果。条件格式仍全部重算。
- 每次都算的函数：NOW、TODAY、RAND、RANDBETWEEN、RANDARRAY、OFFSET、INDIRECT、CELL、INFO、SHEET、SHEETS、SUBTOTAL（它看哪些行隐藏了），以及 `A1#`、端点由函数算出的区域、条件区域比求和区域小的 `…IF(S)`。
- 退回全部重算的情形：第一次求值和 `evaluate_pending` 之后；增删、移动、重命名、复制工作表，插入、删除、移动行列，定义名称、表格、语言、区域设置、时区变化；改动或受影响的公式涉及多于一格的数组，或有数组因为没有空间显示 `#SPILL!`；存在循环引用；固定区域的数组公式在上一轮里补建了缺少的格（`Evaluation::made_cells`，之前的公式可能把它当成空格读过）；`watch_computed_ranges` 打开时；受影响的公式超过一半（且超过 1000 个）。
- `src/evaluation.rs` 的 `run_pass` 拆成 `start_pass` 和 `end_pass` 供两边使用；`src/model.rs` 的 `set_cells_with_result` 在结果逐位相同时不写入。
- 条件格式和数据验证的公式里的 `HYPERLINK` 不再给单元格加链接（`Evaluation::is_rule`）：没有公式会再把它去掉。

测试：`src/test/test_incremental.rs`，随机编辑（输入、公式、清除、填充、剪切粘贴、撤销、结构操作、多张表、循环引用、溢出数组、固定区域数组、手动计算、条件格式）之后与全部重算逐格比较（`IRONCALC_INCREMENTAL_SEEDS` 可以加大次数）。另外在引擎自己的测试里，每次部分求值都自动与全部重算比较，每次读取都检查是否在依赖里（`check_read`），只求值一次的测试则在副本里改几个数再比较，所以全部引擎测试也都在检查它。`test_unwind_replay.rs` 有一处改用 `evaluate_all()`：它数的是完整求值重来的次数。

## IronCalc 共享未变部分的快照

新文件 `src/snapshot.rs`，公开 `Snapshot` 和 `UserModel::restore`：把工作簿分成部分保存，每 1024 行单元格、每 1024 条文字和公式、其他每个字段各一份；与上一份快照相同的部分直接共用。内容与 `to_bytes()` 相同，只是表格和链接按键排序，因此两份快照相等当且仅当工作簿相等。`to_bytes()` 的格式不变。

- `src/sheet_data/stamp.rs`：每块行有一个印记，写入时清掉，下次保存时换新的；印记相同则内容相同，不必再编码。没有印记的重新编码，再与上一份逐字节比较。
- `shared_strings` 只会往后添加，`Evaluation::lineage` 标明是哪一个模型的列表，同一个模型里已保存过的整块不再编码。
- `UserModel::restore` 在只有单元格和文字不同时只换回不同的块，公式、依赖和其余单元格留在原处，下一次编辑仍只算受影响的公式；其他情形重建整个模型。先读完所有数据再写入，失败时什么都不变。

`crates/sheet/src/history.rs` 用它保存撤销历史。测试：`src/test/test_snapshot.rs`（`IRONCALC_SNAPSHOT_SEEDS` 可以加大次数）和 `crates/sheet/src/history_tests.rs`（`PUREOFFICE_HISTORY_SEEDS`）。

## IronCalc 工作表内容的版本号

`src/worksheet.rs` 增加公开的 `Worksheet::content_version()`：单元格（输入的内容、计算结果、样式）或隐藏的行列有变化时，返回的数也变（64 位散列，巧合相同的可能可以忽略）；数相同时，由它们算出的东西仍然有效。它把每块行的印记（`src/sheet_data/chunks.rs` 的 `hash_stamps`）和隐藏的行号、列号合成一个数，不读单元格，可以每帧调用。撤销之后可能回到编辑前的数。别的工作表改名只改变公式的文字而不改变结果，不算变化；行高、列宽、选区也不算。测试：`src/test/test_content_version.rs`，含随机编辑、撤销之后「数相同则内容相同」的检查。

## IronCalc 单表重算

`src/model.rs` 增加公开的 `Model::evaluate_sheet(sheet)`，`src/user_model/common.rs` 增加同名转发：先整体求值，再把其他工作表的 `sheet_data` 换回求值前的副本，只有指定工作表显示新结果。表格「手动计算」模式下的「计算工作表」（Shift+F9）用它。与 Excel 的差别：被计算的工作表引用其他表时用的是这些表的新结果，而不是它们屏幕上未更新的旧值。测试：`src/test/test_evaluate_sheet.rs`，以及 `crates/sheet/src/calcmode.rs` 的手动计算测试。

## IronCalc 记录运行时才知道的引用

`src/model.rs` 增加公开的 `Model::watch_computed_ranges(on)`，`src/user_model/common.rs` 增加同名转发：打开后，求值时记下公式文字里看不出的引用区域，即 INDIRECT、OFFSET 的结果，以及一端由它们算出的 `A1:OFFSET(…)`，连同读它的单元格；每次调用返回上次以来记下的内容。`src/functions/lookup_and_reference/mod.rs` 的 `fn_indirect`、`fn_offset` 和 `src/model.rs` 的 `get_range` 各记一次，条件格式的公式不记。默认关闭，不影响求值结果。`crates/sheet/src/whatif.rs` 用它决定模拟运算表的刷新顺序。测试：`src/test/test_computed_ranges.rs`。

## IronCalc 手动计算保留结果

`src/evaluation.rs` 增加公开的 `Model::evaluate_pending()` 和 `Model::has_pending_formulas()`，`src/user_model/common.rs` 增加同名转发：只计算还没有结果的公式（暂停计算时输入的），它们读取其他公式当前显示的结果；已有结果的公式保持原样，HYPERLINK 公式的链接和条件格式按显示的结果重新得出。上游在暂停期间输入的公式显示 `#ERROR!`，此时导出 xlsx 会直接 panic。

- `Model::from_workbook` 计算条件格式前先把已有结果的公式记为已计算（`keep_results`），上游会顺带重算规则涉及的单元格。
- `Evaluation` 增加 `paused`，由 `pause_evaluation` / `resume_evaluation` 设置：暂停时，新建、重命名、移动工作表和改定义名称（`src/new_empty.rs` 的 `reset_parsed_structures`）不再整体求值；删除工作表仍整体求值，让引用它的公式显示 `#REF!`。
- `src/user_model/autofill.rs` 的填充改用 `evaluate_if_not_paused`。

`crates/sheet/src/calcmode.rs` 用它实现「手动计算」：打开文件、撤销和输入公式都保留尚未更新的旧结果。测试：`src/test/user_model/test_evaluate_pending.rs`，以及 `crates/sheet/src/calcmode.rs` 的手动计算测试。

## IronCalc 粘贴文字的大小

`src/user_model/clipboard.rs` 把 `paste_csv_string` 的解析移到 `csv_records`，并公开 `csv_size(csv)`：返回粘贴会写入的行数和列数。受保护的工作表用它在写入前检查整个目标区域（`crates/sheet/src/lib.rs` 的 `Workbook::paste`）。测试：`test_evaluate_pending.rs` 的 `csv_size_is_what_a_paste_writes`，以及 `crates/sheet/src/protection.rs` 的测试。

## IronCalc 表格同步

`src/expressions/parser/mod.rs` 增加 `Parser::set_tables`，`src/model.rs` 增加公开的 `Model::set_tables(tables)`，`src/user_model/common.rs` 增加 `get_tables` 和 `set_tables` 转发：替换 `workbook.tables` 并交给解析器。上游的解析器只在创建时拿一份表格列表，表格「套用表格格式」新建、调整大小、自动扩展、改标题名或删除表后，`Table1[列]` 仍按旧的列表解析（新表直接报错）。`crates/sheet/src/tables.rs` 的 `sync_calc_tables` 在每次表结构变化后调用它。`crates/sheet/src/tables.rs` 的测试是 `structured_references_follow_new_grown_and_removed_tables` 和 `structured_references_survive_structure_edits_copies_and_files`，引擎侧是 `src/test/test_set_tables.rs`。

上游在解析时就把 `Table1[列]` 换成固定区域，丢掉了引用本身，已经输入的公式不随表扩展。现在 `Node::ReferenceKind` 和 `Node::RangeKind` 多一个字段 `table`（新文件 `src/expressions/parser/table_ref.rs`），记下这块区域当初写成的结构化引用：

- 求值仍用区域；公式栏、复制和填充显示 `Table1[列]`。手写的 `$B$2:$B$4` 没有这个标记，永远不跟着表变。
- 内部存的 R1C1 文本是区域加后缀：`R2C2:R4C2{"Table1[列]"}`，解析器认这个后缀。插入或删除行列使区域移动时，临时文本也带后缀；CF 规则里的公式不带。
- `Model::set_tables` 按新的表重新解析所有带标记的引用：表扩展、缩小、移动后跟着走，表或列改名后换成新名字（列先按 id 对应，别的列改成同名时不会错指；旧表里没有这一列或 id 有重复时才按名字），工作表副本里的指向副本自己的表；表或列已经没有时去掉标记，留下区域。返回是否有公式变化，由调用方重算。
- `#This Row` 随单元格变化，而公式是共享存储的，所以不记标记，行为同上游。
- 导出 xlsx 时写 `Table1[列]`；列名含字母、数字、空格、下划线以外的字符时仍写区域。
- `Model::get_cell_formula_ranges` 返回把结构化引用换成区域的公式，供追踪引用单元格和 XLS 导出使用。

## IronCalc 删除行列时缩小引用区域

`src/expressions/parser/stringify.rs`：删除的行或列只包含区域的首端或尾端时，这一端移到剩下的第一个或最后一个单元格，与 Excel 一致，例如 `SUM(C2:C4)` 删掉第 4 行后是 `SUM(C2:C3)`；上游写成 `SUM(C2:#REF!)`，公式报错。整块区域都被删除时仍是 `#REF!`。普通区域和结构化引用走同一条路，表格原来单独的处理去掉了。测试：`src/test/test_actions.rs` 的 `test_delete_the_ends_of_a_range`，以及 `crates/sheet/src/tables.rs` 的 `totals_and_sums_follow_when_the_first_or_last_record_goes`；上游 `test_delete_columns` 里注明与 Excel 不符的断言改成了 Excel 的结果。

## IronCalc 构建脚本不再每次重编

`build.rs` 不再调用 git，也不再监视 `.git/HEAD`、`.git/refs`：`INFO("release")` 固定返回引擎自己的版本（`v0.9.1`）。上游用 `git describe` 取版本号，放进本仓库后取到的是 PureOffice 的提交号；它监视的 `.git/HEAD` 在 `vendor/ironcalc_base` 里不存在，cargo 因此认为引擎每次都有改动，每条 cargo 命令都要重编引擎、`ironcalc`、`pureoffice_sheet` 和主程序。测试：`src/test/test_cell_info_n_sheets.rs`。

## IronCalc 条件格式跟随工作表

`src/new_empty.rs` 的 `duplicate_sheet` 和 `rename_sheet_by_index` 同时改写条件格式公式里的工作表名：副本里指向原表自己的引用改为指向副本，重命名后所有工作表的规则都用新名字；指向其他工作表的引用、文字里的表名和没有涉及的公式保持原样。上游只处理单元格公式和定义名称，规则仍指向原表，或在重命名后失效。`src/actions.rs` 增加 `Model::rename_sheet_in_cf`，并把逐项改写规则公式的函数改成接收一个改写函数（`map_cf_rule_formulas`），与插入删除行列共用。测试：`src/new_empty.rs` 的 `test_conditional_formatting_names_the_copied_or_renamed_sheet`，以及 `crates/sheet/src/sheets.rs` 的 `a_copys_rules_read_the_copy`。

## IronCalc 视图位置

`src/user_model/ui.rs` 增加公开的 `UserModel::get_top_left_visible_cell(sheet)`：返回任一工作表视图的首个可见行、列，不必先选中该表。上游只能通过 `get_selected_view` 读当前工作表。保存拆分窗口时用它写出主窗格的滚动位置（`crates/sheet/src/panes.rs`）。测试在 `src/test/user_model/test_view.rs`。

## IronCalc 函数目录

`src/lib.rs` 增加公开的 `function_names(language_id)`：按 IronCalc 函数目录顺序返回所有内建函数在该语言下的名称（复用私有 `Function::into_iter` 与 `to_localized_name`），供表格「插入函数」对话框搜索。只读，不改变解析或求值。测试 `test::test_function_names` 校验名称唯一且包含常用函数。

## ironcalc 0.9.1 xlsx 读写

来源：crates.io `ironcalc 0.9.1`（读写 xlsx 的包，引擎是上面的 `ironcalc_base`），原始归档 SHA-256：`aabf0987c9f8e941476a7bfd2564496ca9f97bbf25a7165f7d499895b35fff0c`。包声明 `MIT OR Apache-2.0`，两份许可证均随源码保留；完整源码、示例和测试（含约 4.4 MB 的 xlsx 测试文件）复制到 `vendor/ironcalc`，仅排除 Cargo registry 缓存元文件 `.cargo-ok`。根 `Cargo.toml` 的 `[patch.crates-io]` 指向该目录，包版本仍为 0.9.1。改动处用 `pureoffice:` 注明，都是为了打开和保存大表格更快，读出的工作簿和写出的部件与上游逐字节相同（保存时间除外）。

| 文件 | 改动 | 用途 |
|---|---|---|
| `src/import/formula_key.rs`（新） | 把公式里的引用换成相对单元格的位置，得到一个键 | 往下填充的一列公式键相同，只解析第一个。拿不准的写法（整行整列、结构化引用、数组、像引用的名称、引号外的非 ASCII 字符等）没有键，照旧解析 |
| `src/import/sheet_data.rs` | 普通公式先查键；`context` 字符串只在要解析时才拼；记下文字进过共享字符串表的单元格 | 同上，以及下一行 |
| `src/import/side_by_side.rs`（新）、`src/import/worksheets.rs`、`src/import/shared_strings.rs` | 几张工作表的单元格同时在多个线程上读，每张表先记自己新增的字符串，再按工作表顺序并入共享字符串表；其余步骤仍逐表进行。线程栈为 16 MB（公式按递归解析） | 字符串和公式的编号、以及报哪个错误，都与逐表读取相同 |
| `src/import/mod.rs` | 公开 `load_from_xlsx_parts`：调用方给出已经解压的工作表 | 不再解压第二遍；带模拟运算表的工作簿不用先重新打包 |
| `src/export/mod.rs`、`src/export/worksheets.rs` | 公开 `save_xlsx_to_parts` 和 `Part`：返回各部件，不打包，工作表的行单独放；`save_xlsx_to_writer` 改为写这些部件，条目和顺序不变。行数多时分段在多个线程上写 | 保存时不必先压缩再解压，合并原文件内容时不必反复扫描单元格 |
| `Cargo.toml` | 末尾加 `[patch.crates-io.ironcalc_base]`，指向 `../ironcalc_base` | 单独运行这个包的测试时用本仓库的引擎 |
| `Cargo.lock` | 换成按根 `Cargo.lock` 的版本生成的 | 单独测试时不需要另外下载依赖 |

测试：`formula_key.rs`（随机公式：键相同则解析结果相同）、`side_by_side.rs`（`tests/` 里的全部 xlsx、内联字符串和有错误的工作表：同时读与逐表读相同）、`export/worksheets.rs` 和 `export/test/test_export.rs`。`scripts/check.py` 运行 `--lib` 部分。集成测试 `generated_tests` 有 9 项在未改动的 0.9.1 上配合本仓库的引擎就不通过（`NOW_TODAY`、`WEEKDAY_WEEKNUM_ISOWEEKNUM`、`WORKDAY_WORKDAY_INTL` 和 6 个模板，与 1900 日期补丁和当天日期有关），改动后仍是这 9 项，所以没有放进检查脚本。

## XLS 日期格式与 WEEKNUM 子集

`crates/sheet/src/xls.rs` 不再把 `m/d/yyyy`、`m/d/yy` 折叠到 built-in 14，而以自定义 FORMAT/XF 保留原串；`yyyy-mm-dd` 同样经自定义格式写出。回归审计原始 FORMAT ID 与 XF 引用，并覆盖 XLS 重开及再存 XLSX。此处只记录这些明确格式，不外推为所有格式保真。

WEEKNUM 的写出／读回仅支持一或两个参数的单元格公式，经 BIFF add-in `PtgNameX`／`PtgFuncVar` 记录表达；来源校验只接受已验证 add-in SupBook/XTI。未知函数仍提示损失，条件格式与定义名称公式不支持。正常 add-in 来源正例已在所述 macOS 原生链覆盖；伪装来源 negative 和重复 metadata 排列只经自动化测试。真实 Office/WPS、跨平台、断电／损坏，以及早期 ISO<61 或虚构日金融语义仍未验证；详细 native 场景见 `docs/RESTRUCTURE.md`。

## calamine BIFF8 定义名称

NAME 读入保留局部工作表作用域及 hidden 元数据，提供 `defined_names_with_scope`；在全局链接就绪后使用现有完整公式解码器解析名称公式，跨表 PtgName 显式加作用域。Print_Titles 的整行／整列保持轴引用，而非转成 XLS 边界的有限区域。名称长度决定公式起点，避免菜单／帮助尾串误作 token；BIFF2–5 引用解释不变。Sheet crate 的原始 BIFF、作用域、公式及重算往返覆盖该补丁。IronCalc 无 hidden 名称字段，PureOffice 目前不能往返 visibility。

`vendor/gpui` 是 crates.io 的 gpui 0.2.2，`vendor/taffy` 是 taffy 0.9.0，`vendor/xattr` 是 xattr 0.2.3，`vendor/calamine` 是 calamine 0.38.0，都打了本地补丁。项目通过 `Cargo.toml` 的 `[patch.crates-io]` 使用这些目录。补丁处都带 `pureoffice:` 注释；完整列表以下表和 diff 为准。

和上游对比：

```sh
R=~/.cargo/registry/src/index.crates.io-*/
diff -ru $R/gpui-0.2.2/src vendor/gpui/src
diff -ru $R/taffy-0.9.0/src vendor/taffy/src
diff -ru $R/calamine-0.38.0/src vendor/calamine/src
```

升级上游时，按下表逐条重新打补丁，并在补丁处保留注释。

## GPUI 0.2.2

- `platform/windows/events.rs`: `VK_PROCESSKEY` 始终交给 IME，不在组合结束后重新派发成编辑快捷键，避免小狼毫退格、回车被处理两次。

| # | 文件 | 改动 | 用途 |
|---|---|---|---|
| 1 | `platform/mac/text_system.rs` | 光栅化时显式打开字体平滑（`set_allows_font_smoothing(true)`、`set_should_smooth_fonts(true)`） | 与原生 AppKit / Catalyst 文字一致（笔画墨量 5.73 vs 5.74 / 像素宽）；关闭时少约 15% |
| 2 | `platform/mac/text_system.rs` | 字形边界改用和光栅化相同字号的 CTFont 来量 | 系统字体会随字号切换光学尺寸（SF Text → SF Display），原来大标题字形左侧会被切掉一条 |
| 3 | `platform/mac/text_system.rs` | 名字以 `KaTeX_` 开头的字体，即使没有 `m` 字形也允许加载 | KaTeX 的符号字体（Size1–4、AMS、Caligraphic、Script）没有小写字母，原来会被拒绝加载 |
| 4 | `text_system/line_wrapper.rs`、`line_layout.rs` | 中文避头尾：`is_no_break_before`（闭合标点不在行首）、`is_no_break_after`（开标点不在行尾），两处换行算法都使用 | 正文、搜索摘要的中文换行符合中文避头尾规则 |
| 5 | `text_system/line.rs` | `paint_rows` / `paint_background_rows`：按显式给出的每行顶部位置绘制 | 行内含公式或按钮时各行高度不同 |
| 6 | `style.rs`、`styled.rs`、`taffy.rs` | `grid_col_widths(Vec<f32>)`：以像素给出网格列宽，覆盖 `grid_cols`；`repeat` 的字面量补上类型 | 表格列宽 |
| 7 | `elements/list.rs` | `ListState::estimated_scroll_metrics` / `scroll_to_estimated_offset`：未量过的行按平均行高估算 | 长文档的滚动条和拖动滚动条 |
| 8 | `platform.rs`、`platform/mac/platform.rs` | `PathPromptOptions.extensions`：限制 NSOpenPanel 可选的文件类型 | 导入对话框只列出 Markdown / 文本和 .xml 文件 |
| 9 | `platform/mac/window.rs` | `mouseDownCanMoveWindow` 返回 NO，新增 `start_window_move`（延后执行 `performWindowDragWithEvent`） | 透明标题栏不再自己拖动窗口，也不再盖住应用按钮；应用自己标出可拖动区域 |
| 10 | `platform/mac/metal_renderer.rs`、`window.rs`、`platform.rs` | `render_to_bgra` / `Window::render_offscreen`：把场景渲染到离屏纹理再读回；`Window::needs_draw` | 脚本截图和录屏，窗口被遮挡或锁屏时也能用（devtools） |
| 11 | `window.rs` | `DispatchEventResult` 改为 `pub`（`Window::dispatch_event` 的返回类型） | devtools 回放事件时调用 `dispatch_event` |
| 12 | `platform/mac/text_system.rs` | 合成斜体：要斜体而字体没有斜体字面时（含 CoreText 回退到的字体），换成一个「倾斜孪生」FontId，光栅化时错切 14°（WebKit 的合成倾斜角），字形边界相应加宽 | 中文斜体像浏览器一样倾斜；原来苹方没有斜体，中文斜体显示为正体 |
| 13 | `text_system/line.rs` | 文字与背景装饰的场景排序边界包含居中、右对齐后的字形位置及超宽文字 | 图片描述不再穿透浮动工具栏，避免工具栏看起来透明 |
| 14 | `platform/mac/text_system.rs`、`platform/mac.rs`、`platform.rs` | `font_ids_by_postscript_name` 一个名字对应多个 FontId，CoreText 回退来的字体按字形数挑出同一份字体；新增 `check_fallback_glyphs` 供测试调用（`editor::text::tests`） | 系统回退用的苹方（PingFangUI.ttc）和下载的 PingFang.ttc 都叫 `PingFangSC-Regular`，字形表不同；原来按名字查到另一份，编辑器里的中文画成错字 |
| 15 | `platform/windows/directx_renderer.rs` | 调试构建编译着色器时，路径按宽字符串传给 `D3DCompileFromFile`（原来 `to_str().unwrap()`） | 仓库放在含中文等非 ASCII 字符的目录下也能跑调试构建 |
| 16 | `platform/windows/clipboard.rs` | 读剪贴板时文字、图片、复制的文件一起读（原来只取第一个认得的格式）；新增位图（`CF_DIB`，转成 PNG）；复制的图片文件读成图片，其他文件的路径按行分开（原来连成一串） | 截图工具放进剪贴板的位图能粘贴，不再贴出截图文件的路径；从资源管理器复制的图片能粘贴 |
| 17 | `elements/div.rs` | `paint_scroll_listener`：只在一个方向上可滚动的容器，只接收偏向这个方向的滚动（横向量大于竖向量才横滚，反之才竖滚）。原来竖向滚轮在只能横滚的容器上会被转成横滚，触控板竖滑带的少量横向分量也会照单全收；原有的方向锁只在两个方向都有量时才生效，单向容器另一方向恒为 0，所以从不触发 | 竖着滚动经过宽表格时，表格不再跟着左右滑动；在表格上横向滑动仍然能横滚 |

| 18 | `platform/linux/wayland/client.rs`、`platform/linux/x11/client.rs` | 外观变化时先复制窗口句柄，释放 client 的 RefCell 借用后再触发窗口回调 | 避免回调重新访问平台、更新菜单时触发重复借用 panic |
| 19 | `platform/mac/metal_renderer.rs`、`platform/windows/directx_renderer.rs` | 画路径用的两张整窗纹理（中间纹理和 4× MSAA 纹理）改为某一帧有路径时才创建，后续无路径帧距最后使用超过 1 秒时释放；窗口尺寸变化时丢掉，下次用到再按新尺寸建。Apple GPU 上 MSAA 纹理用 `Memoryless`（采样只在片上 tile 内存里，渲染过程里清空、只存 resolve 结果） | 原来每个窗口常驻这两张纹理，2560×1600 时约 80MB；路径只用于连续圆角、进度波浪和提示箭头，编辑器里平时一条都不画。抗锯齿不变 |
| 20 | `elements/img.rs`、`elements/image_cache.rs` | 图片缓存增加不触发加载的 `peek`；显式尺寸图片可选择延迟到可见区域绘制时才解码 | 卡片裁剪范围之外的图片不再预先解码；原始像素、尺寸和动图播放保持不变 |
| 21 | `platform/mac/metal_atlas.rs` | 删除图片时立即移除 tile 索引，再递减所属纹理的引用计数 | 避免共享纹理仍被使用时残留旧索引，导致重复删除或复用失效 tile |
| 22 | `platform/mac/window.rs`、`window.rs` | 窗口释放时退役输入和异步激活回调；回调运行后不再回填已关闭窗口；关闭后忽略排队事件并停止合成拖动计时器；输入／激活错误附带回调上下文 | 避免放映窗口按 Esc／末页点击退出后，迟到的事件再访问已移除窗口（`window not found`） |
| 23 | `window.rs`、`window/prompts.rs` | 按 GPUI 实际字体与换行布局测量 prompt 详情，并以保守 glyph-width 上界保护缺少真实字体度量的平台；超过窗口预算时使用回退卡片，标题和操作区固定，正文在有界视口内滚动；遮罩在正文完成内部滚动后截断滚轮冒泡，阻断背景鼠标按下及左／右键抬起、点击和快捷键传播，Escape 仍取消 | 长兼容性警告不再把标题、取消和保存操作挤出屏幕 |
| 24 | `window/prompts.rs` | 短版和可滚动的回退提示共用阻挡鼠标命中背景的全窗遮罩 | 点击提示按钮或遮罩不再误操作表格等背景内容 |
| 25 | `window.rs`、`elements/div.rs` | 提示请求记下所属元素本帧的 hitbox（`set_tooltip_source`）；`prepaint_tooltip` 先对本帧全部 hitbox 做一次命中测试，所属 hitbox 不再处于悬停（被之后绘制的遮挡层盖住）时，可见性检查按未悬停处理并清掉提示。上游原来只比较鼠标位置和元素的旧边界（源码里的 TODO） | 打开打印预览、全屏放映或模态对话框时，正在显示的功能区提示立即消失，不再留在覆盖层上面 |
| 26 | `platform/test/window.rs` | 测试窗口的 `start_window_move` 改为空操作（原来 `unimplemented!()`） | GPUI 测试可以点击标题栏拖动区域（模态对话框打开时盖在标题栏上的遮挡层） |
| 27 | `view.rs`、`window.rs` | `AnyView::cached_for(样式, 状态数)`：同 `cached`，另带一个调用方给的数，数变了就重画，不靠 `notify`。重用上一帧的画面时一并重放窗口控制区（拖动标题栏用的 `window_control_hitboxes`）；测试里 `debug_bounds` 在重用的那帧也查得到 | 标题栏、Ribbon、状态栏内容没变时重用上一帧（`src/office/strip.rs`）；它们显示的东西来自窗口和文档，不会通知这几个 view |
| 28 | `text_system.rs`、`text_system/line.rs`、`text_system/line_layout.rs` | `WrappedLine::rewrap(宽度)`：不重新 shape，只按新宽度重算换行；`WrappedLine::decoration_runs` 的行内容量从 32 段改为 1 段（每行少约 3 KB） | 多行输入框（Markdown 源码等）逐行保存排版结果（`src/editor/field.rs`）：几万行时内存和移动的开销可以接受，改窗口宽度不用重新 shape |
| 29 | `text_system.rs`、`platform/mac/text_system.rs`、`platform/mac.rs`、`platform.rs` | `WindowTextSystem::layout_line`（`shape_line`）按每一段自己的字体判断能不能和前一段合并；原来比的是前一段自己，颜色和下划线相同的段一律并进第一段的字体。新增 `mac_text_system()`：带本机字体的文字系统，供测试用（测试窗口里没有字体） | 一行里只有几个字加粗、倾斜或换了字体时照样显示（文字组件的正文、单元格、页眉页脚都用 `shape_line`） |
| 30 | `platform/mac/open_type.rs` | 粗体字的后备字体也取粗体（CoreText 只给系统字体自己选粗细，而且不是每个 macOS 版本都会） | Arial、Times New Roman 等西文字体里加粗的中文照样是粗体 |
| 31 | `text_system/line.rs` | `ShapedLine::scaled(倍数)`：整行按比例放大缩小，不重新 shape | 系统字体的小字号字距更宽，文字组件按显示字号重新 shape 时，缩小显示的西文行会超出右边距 |


## taffy 0.9.0

| 文件 | 改动 | 用途 |
|---|---|---|
| `compute/grid/track_sizing.rs` | 「超出限制」阶段只对受影响的轨道分配空间，增长上限只看 `fit-content()` 参数。这是从 taffy 0.13 移植的修复 | 跨多个 auto 行的合并单元格在 min-content 约束下原来不会撑高这些行 |

## xattr 0.2.3

| 文件 | 改动 | 用途 |
|---|---|---|
| `src/sys/mod.rs` | Linux/Android 下 `ENOATTR` 映射为 `::libc::ENODATA` | 解决现代 libc crate 在 Linux GNU 下没有 `ENOATTR` 常量导致的编译错误 |

## calamine 0.38.0

`src/xls.rs` 的 `PtgStr` 解码将字符串内容中的双引号转义为公式的双双引号，避免 CF 字符串常量在 XLS 重开时被前缀解析器截短。覆盖 BIFF5、BIFF8 压缩／UTF-16 字符串及 Sheet CF 常量往返。

`src/xls.rs` 另保留工作簿公式解码上下文和各表作用域名称标签，公开 `decode_formula_tokens` 供表格适配层解码已校验的 CF token；复用实际 XTI、编码和局部名称，避免另造一个不识别外部表索引的公式 reader。`worksheet_rule_records` 提供筛选／CF／CF12 原始记录（排除嵌入图表等子流），`palette_record` 提供差分颜色表；记录解释及 RefN／AreaN 偏移在仓库适配层处理。

| 文件 | 改动 | 用途 |
|---|---|---|
| `src/xls.rs` | 修正 BIFF8 `PtgRef`/`PtgArea` 的 `ColRelU` 绝对标志；同一工作簿、单一工作表的 BIFF8 `PtgRef3d`/`PtgArea3d` 按 `RgceLoc` 解码行列并经 XTI 的 `itab_first` 找工作表，按需引用/转义工作表名；为 BIFF8 这四种操作数增加最小长度检查。BIFF2–5 解码路径保持上游实现 | 保留 XLS 混合绝对引用、整行/整列引用、中文及含空格/撇号工作表名和单表 3D 引用；不扩展跨工作表范围或外部工作簿引用 |

`src/datatype.rs` 为 `ExcelDateTime` 增加公开的 `is_1904()`：旧格式读入层需要知道序列号的纪元，才能把 1904 日期系统的日期换算到 1900 系统（时长不换算）。

`src/xls.rs` 仅当 PtgNameX 的 XTI 指向 add-in SupBook 且 XTI 的两个 sheet 标记均为 -2 时，解析 AddinUdf 名称；SupBook 需为 ctab=1/cch=0x3A01。ShortXLUnicodeString 只接受合法 compressed ASCII 或 UTF-16 编码，AddinUdf 只恢复带已验证 add-in 来源的 WEEKNUM 名称；PtgName、普通外部工作簿名称和未知 UDF 不按名称文本重解释。来源标记仅保留直接的 PtgNameX operand；该 operand 参与二元或百分号等运算时会清除标记。覆盖 PtgNameX 的 ref/value/array class token，截断 token/非法长度或 flag 不解析。写出端使用 PtgNameX、PtgFuncVar 和最小 add-in SupBook／ExternName／XTI 记录；范围仅为单／双参数单元格公式，CF 与定义名称公式编译仍不支持 WEEKNUM。依据 [AddinUdf](https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-xls/3adbcd79-0922-41cd-9778-ee8f8ce031a4)、[ShortXLUnicodeString](https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-xls/05162858-0ca9-44cb-bb07-a720928f63f8)、[PtgNameX](https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-xls/f9eba5de-1ff6-4d52-9753-f9c1e446c774) 及 SupBook、ExternSheet/XTI、PtgFuncVar、Ftab 规范。此为本仓库内部的有限 XLS 读回路径，未测 Office/WPS 外部互操作。

## 删掉的上游文件

`gpui/examples/image/black-cat-typing.gif`（4.3 MB）只在 `examples/gif_viewer.rs` 和 `examples/opacity.rs` 里用到，这两个示例不参与本项目的构建；为了减小仓库体积删掉了。
