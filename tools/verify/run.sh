#!/bin/bash
# 真实格式验证（task-43）：生成代表性文档 → 系统只读工具读回 → 汇总。
#
# 不碰 Office / WPS 进程，也不自动化其它应用；只用：
#   unzip -t / textutil / qlmanage -t / libxml2(lxml) / openpyxl /
#   python-docx / python-pptx / calamine（Rust 读 .xls）。
#
# 用法：
#   tools/verify/run.sh [工作目录]           # 默认 /tmp/pureoffice-verify
#   SRC=/path/to/checkout tools/verify/run.sh
#
# SRC 是要验证的源码树（默认本仓库）。工作区有未提交改动、当前编不过时，可先
#   git archive HEAD | tar -x -C /tmp/po-head
# 再 SRC=/tmp/po-head 跑。生成器会在工作目录里重写成指向 SRC 的 path 依赖。
set -u
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
SRC=${SRC:-$repo}
work=${1:-/tmp/pureoffice-verify}
PY=${PY:-/Users/qingj/.dsh/dsh-runtimes/dsh-primary-runtime/dependencies/python/bin/python3}
export PATH="$HOME/.cargo/bin:$PATH"
CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$repo/target}
export CARGO_TARGET_DIR

if [ ! -x "$PY" ]; then echo "缺少带 openpyxl/python-docx/python-pptx 的 python（设置 PY=...）" >&2; exit 2; fi
if [ ! -d "$SRC/crates/core" ]; then echo "SRC 不像源码树：$SRC" >&2; exit 2; fi

rm -rf "$work"; mkdir -p "$work"
report=$work/summary.txt
say() { echo "$@" | tee -a "$report"; }

say "== 0. 生成（SRC=$SRC，TARGET=$CARGO_TARGET_DIR）=="
cp -R "$here/gen" "$work/gen"
sed -i '' "s#\.\./\.\./\.\./crates/#$SRC/crates/#g" "$work/gen/Cargo.toml"
( cd "$work/gen" && cargo build --release --quiet ) || { echo "生成器编译失败（源码树能否编译？见 12.x 说明）" >&2; exit 3; }
gen="$CARGO_TARGET_DIR/release"
[ -x "$gen/verify-gen" ] || { echo "找不到 $gen/verify-gen" >&2; exit 3; }
"$gen/verify-gen" "$work" 2>&1 | tail -3 | tee -a "$report" || exit 4

cd "$work" || exit 4
mkdir -p ql

say
say "== 1. 文件类型 =="
for f in writer.docx writer.doc sheet.xlsx sheet.xls slides.pptx slides.ppt writer.pdf; do
  printf '%-12s %s\n' "$f" "$(file -b "$f" 2>/dev/null | cut -c1-90)" | tee -a "$report"
done

say
say "== 2. ZIP 完整性（unzip -t） =="
for f in writer.docx sheet.xlsx slides.pptx; do
  printf '%-12s %s\n' "$f" "$(unzip -t "$f" 2>&1 | tail -1)" | tee -a "$report"
done

say
say "== 3. OPC 结构（[Content_Types].xml / rels / 可达性） =="
for f in writer.docx sheet.xlsx slides.pptx; do
  "$PY" "$here/opc_check.py" "$f" | "$PY" -c "
import json,sys
d=json.load(sys.stdin)
print(f\"$f: ok={d['ok']} parts={d['parts']} errors={len(d['errors'])} warnings={len(d['warnings'])} unreachable={len(d['unreachable'])}\")
[print('   ERR', e) for e in d['errors']]
[print('   WARN', w) for w in d['warnings']]
" | tee -a "$report"
done

say
say "== 4. XML 良构（libxml2，所有 xml/rels 部件） =="
"$PY" - <<'PY' | tee -a "$report"
import zipfile
from lxml import etree
for f in ("writer.docx", "sheet.xlsx", "slides.pptx"):
    z = zipfile.ZipFile(f); bad = []
    for n in z.namelist():
        if n.endswith((".xml", ".rels")):
            try: etree.fromstring(z.read(n))
            except Exception as e: bad.append((n, str(e).split("\n")[0]))
    print(f"{f:<12} bad={bad}")
PY

say
say "== 5. QuickLook 缩略图（qlmanage -t） =="
for f in writer.docx writer.doc sheet.xlsx sheet.xls slides.pptx slides.ppt writer.pdf; do
  out=$(perl -e 'alarm 25; exec @ARGV' qlmanage -t -s 800 -o ql "$f" 2>&1)
  if echo "$out" | grep -q "produced one thumbnail"; then
    printf '%-12s OK\n' "$f" | tee -a "$report"
  else
    printf '%-12s FAIL  %s\n' "$f" "$(echo "$out" | head -3 | tr '\n' ' ' | cut -c1-160)" | tee -a "$report"
  fi
done
"$PY" - <<'PY' | tee -a "$report"
from PIL import Image
import os
for n in sorted(os.listdir("ql")):
    im = Image.open("ql/" + n).convert("RGB"); px = list(im.getdata()); k = len(px)
    nw = sum(1 for r, g, b in px if not (r > 245 and g > 245 and b > 245))
    print(f"   {n:<20} {im.size} nonwhite={nw * 100 // k}% colors={len(set(px))}")
PY

say
say "== 6. 第三方读回（python-docx / openpyxl / python-pptx） =="
"$PY" "$here/readback.py" writer.docx sheet.xlsx slides.pptx > readback.json 2>&1 || true
"$PY" - <<'PY' | tee -a "$report"
import json
try: d = json.load(open("readback.json"))
except Exception as e: print("readback.json 解析失败", e); d = []
for r in d:
    print(f"{r['file']:<12} ok={r['ok']} errs={r['errors']}")
    for k in ("paragraphs", "text_head", "tables", "table0", "header_text", "footer_text",
              "auto_filter", "filter_cols", "cf_count", "values", "slides", "shapes",
              "groups", "p_transition", "transition_fade", "a_tbl", "w_ins", "w_del",
              "wrap_square", "has_footnotes", "footnote_refs_in_body", "comments_part", "toc_field"):
        if k in r["info"]: print(f"    {k}: {r['info'][k]}")
PY

say
say "== 7. .doc（textutil 独立读回） =="
textutil -convert txt -stdout writer.doc 2>/dev/null | head -6 | tee -a "$report"
say "   脚注正文出现在 .doc: $(textutil -convert txt -stdout writer.doc 2>/dev/null | grep -c 脚注正文)"
say "   被删文字作为普通正文出现: $(textutil -convert txt -stdout writer.doc 2>/dev/null | grep -c 被删掉的话)"

say
say "== 8. .xls（calamine 独立读回） =="
"$gen/xls-read" sheet.xls 2>&1 | head -8 | tee -a "$report"

say
say "== 9. 自读回（同实现，只验往返一致性） =="
"$gen/docx-roundtrip" writer.docx "$work/lib" 2>&1 | head -4 | tee -a "$report"
"$gen/ppt-read" slides.ppt 2>&1 | head -6 | tee -a "$report"

say
say "== 10. PDF =="
file -b writer.pdf | tee -a "$report"
"$PY" -c "
d=open('writer.pdf','rb').read(); i=d.find(b'/Producer')
print('   header:', d[:8]); print('   producer:', d[i:i+70])
" | tee -a "$report"

say
say "完成。产物在 $work，汇总在 $report"
