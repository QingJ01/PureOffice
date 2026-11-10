#!/usr/bin/env python3
"""独立读回：用 python-docx / openpyxl / python-pptx 打开导出的文件。

这些库与导出实现无关，属于「第三方读者」；读不到或内容对不上都记为问题。
用法：python3 readback.py <writer.docx> <sheet.xlsx> <slides.pptx>
输出 JSON。
"""
import json
import sys
import zipfile


def docx(path):
    r = {"file": path, "ok": False, "errors": [], "info": {}}
    try:
        import docx as pydocx  # python-docx

        d = pydocx.Document(path)
        paras = [p.text for p in d.paragraphs]
        r["info"]["paragraphs"] = len(paras)
        r["info"]["text_head"] = paras[:8]
        r["info"]["tables"] = len(d.tables)
        if d.tables:
            t = d.tables[0]
            r["info"]["table0"] = {"rows": len(t.rows), "cols": len(t.columns)}
            r["info"]["table0_text"] = [c.text for row in t.rows for c in row.cells][:10]
        sec = d.sections[0]
        r["info"]["header_text"] = " | ".join(p.text for p in sec.header.paragraphs)
        r["info"]["footer_text"] = " | ".join(p.text for p in sec.footer.paragraphs)
        r["info"]["page"] = {"w": sec.page_width, "h": sec.page_height}
        r["ok"] = True
    except Exception as e:  # noqa: BLE001
        r["errors"].append(f"python-docx: {type(e).__name__}: {e}")
    # 脚注/修订/环绕图：python-docx 不建模，直接看 XML
    try:
        z = zipfile.ZipFile(path)
        names = z.namelist()
        r["info"]["has_footnotes"] = "word/footnotes.xml" in names
        if r["info"]["has_footnotes"]:
            fx = z.read("word/footnotes.xml").decode("utf-8", "replace")
            r["info"]["footnote_refs_in_body"] = z.read("word/document.xml").decode("utf-8", "replace").count("footnoteReference")
            r["info"]["footnote_text_found"] = "脚注正文" in fx
        doc = z.read("word/document.xml").decode("utf-8", "replace")
        r["info"]["w_ins"] = doc.count("<w:ins ")
        r["info"]["w_del"] = doc.count("<w:del ")
        r["info"]["wrap_square"] = "wrapSquare" in doc
        r["info"]["anchor"] = "wp:anchor" in doc
        r["info"]["drawing"] = doc.count("<w:drawing>")
        r["info"]["comment_refs"] = doc.count("commentReference")
        r["info"]["comments_part"] = "word/comments.xml" in names
        r["info"]["toc_field"] = "TOC \\o" in doc or "TOC \\\\o" in doc
    except Exception as e:  # noqa: BLE001
        r["errors"].append(f"docx xml: {type(e).__name__}: {e}")
    return r


def xlsx(path):
    r = {"file": path, "ok": False, "errors": [], "info": {}}
    try:
        import openpyxl

        wb = openpyxl.load_workbook(path)
        ws = wb[wb.sheetnames[0]]
        r["info"]["sheets"] = wb.sheetnames
        r["info"]["dims"] = ws.dimensions
        vals = []
        for row in ws.iter_rows(min_row=1, max_row=min(ws.max_row, 8), max_col=min(ws.max_column, 4), values_only=True):
            vals.append([v for v in row])
        r["info"]["values"] = vals
        r["info"]["auto_filter"] = ws.auto_filter.ref if ws.auto_filter else None
        r["info"]["filter_cols"] = len(ws.auto_filter.filterColumn) if ws.auto_filter else 0
        r["info"]["cf_rules"] = [str(cf.sqref) for cf in ws.conditional_formatting]
        r["info"]["cf_count"] = sum(len(cf.rules) for cf in ws.conditional_formatting)
        b2 = ws["B2"]
        r["info"]["b2_fill"] = b2.fill.fgColor.rgb if b2.fill and b2.fill.fgColor else None
        r["ok"] = True
    except Exception as e:  # noqa: BLE001
        r["errors"].append(f"openpyxl: {type(e).__name__}: {e}")
    try:
        z = zipfile.ZipFile(path)
        names = z.namelist()
        r["info"]["has_shared_strings"] = "xl/sharedStrings.xml" in names
        sheet = z.read("xl/worksheets/sheet1.xml").decode("utf-8", "replace")
        r["info"]["autoFilter_xml"] = "autoFilter" in sheet
        r["info"]["cf_xml"] = "conditionalFormatting" in sheet
        r["info"]["formula_xml"] = "<f>" in sheet
    except Exception as e:  # noqa: BLE001
        r["errors"].append(f"xlsx xml: {type(e).__name__}: {e}")
    return r


def pptx(path):
    r = {"file": path, "ok": False, "errors": [], "info": {}}
    try:
        from pptx import Presentation

        p = Presentation(path)
        r["info"]["slides"] = len(p.slides)
        kinds = []
        for i, s in enumerate(p.slides):
            ks = []
            for sh in s.shapes:
                ks.append(str(sh.shape_type))
            kinds.append(ks)
        r["info"]["shapes"] = kinds
        tables = [[sh for sh in s.shapes if sh.has_table] for s in p.slides]
        r["info"]["tables"] = [len(t) for t in tables]
        if any(tables):
            for s in p.slides:
                for sh in s.shapes:
                    if sh.has_table:
                        r["info"]["table0"] = [[c.text for c in row.cells] for row in sh.table.rows]
                        break
        groups = [[sh for sh in s.shapes if str(sh.shape_type) == "GROUP (6)"] for s in p.slides]
        r["info"]["groups"] = [len(g) for g in groups]
        r["ok"] = True
    except Exception as e:  # noqa: BLE001
        r["errors"].append(f"python-pptx: {type(e).__name__}: {e}")
    try:
        z = zipfile.ZipFile(path)
        names = z.namelist()
        text = "".join(z.read(n).decode("utf-8", "replace") for n in names if n.startswith("ppt/slides/slide"))
        r["info"]["p_transition"] = text.count("<p:transition")
        r["info"]["transition_fade"] = "fade" in text
        r["info"]["grpSp"] = text.count("<p:grpSp>")
        r["info"]["a_tbl"] = text.count("<a:tbl>")
    except Exception as e:  # noqa: BLE001
        r["errors"].append(f"pptx xml: {type(e).__name__}: {e}")
    return r


if __name__ == "__main__":
    out = []
    if len(sys.argv) > 1:
        out.append(docx(sys.argv[1]))
    if len(sys.argv) > 2:
        out.append(xlsx(sys.argv[2]))
    if len(sys.argv) > 3:
        out.append(pptx(sys.argv[3]))
    print(json.dumps(out, ensure_ascii=False, indent=2, default=str))
