#!/usr/bin/env python3
"""OPC 包结构检查（task-43）：只看 ZIP + XML，不依赖任何 Office 组件。

检查项：
  * ZIP 完整性（CRC）
  * [Content_Types].xml 存在、可解析
  * 每个 Override 指向的部件真实存在
  * 每个部件都有 Content-Type（Default 扩展名或 Override）
  * 每个 *.rels 的内部 Target 都能解析到真实部件
  * 每个部件都能从包根经 .rels 可达（孤立部件单独列出，不算失败）

用法：python3 opc_check.py <file...>
退出码非 0 表示至少一个文件有 hard error。
"""
import io
import json
import posixpath
import sys
import zipfile
import xml.etree.ElementTree as ET

CT = "{http://schemas.openxmlformats.org/package/2006/content-types}"
REL = "{http://schemas.openxmlformats.org/package/2006/relationships}"


def check(path: str) -> dict:
    r = {"file": path, "ok": True, "errors": [], "warnings": [], "parts": 0, "unreachable": []}
    try:
        zf = zipfile.ZipFile(path)
    except Exception as e:  # noqa: BLE001
        r["ok"] = False
        r["errors"].append(f"not a zip: {e}")
        return r
    with zf:
        bad = zf.testzip()
        if bad:
            r["ok"] = False
            r["errors"].append(f"CRC error in part {bad}")
        names = [n for n in zf.namelist() if not n.endswith("/")]
        r["parts"] = len(names)
        name_set = set(names)

        if "[Content_Types].xml" not in name_set:
            r["ok"] = False
            r["errors"].append("missing [Content_Types].xml")
            return r
        try:
            ct = ET.fromstring(zf.read("[Content_Types].xml"))
        except Exception as e:  # noqa: BLE001
            r["ok"] = False
            r["errors"].append(f"[Content_Types].xml unparsable: {e}")
            return r

        defaults, overrides = {}, {}
        for el in ct:
            tag = el.tag.split("}")[-1]
            if tag == "Default":
                defaults[el.get("Extension", "").lower()] = el.get("ContentType")
            elif tag == "Override":
                pn = (el.get("PartName") or "").lstrip("/")
                overrides[pn] = el.get("ContentType")

        for pn, _ctype in overrides.items():
            if pn not in name_set:
                r["ok"] = False
                r["errors"].append(f"Override target missing: /{pn}")

        for n in names:
            if n == "[Content_Types].xml" or n.endswith(".rels"):
                continue
            ext = n.rsplit(".", 1)[-1].lower() if "." in n else ""
            if n not in overrides and ext not in defaults:
                r["warnings"].append(f"part without content type: {n}")

        # 关系图
        edges = {}
        root_rels = []
        for n in names:
            if not n.endswith(".rels"):
                continue
            # <dir>/_rels/<name>.rels 描述的是 <dir>/<name>；包根是 _rels/.rels
            if n == "_rels/.rels":
                src_dir, src_name = "", ""
            else:
                base = posixpath.basename(n)[: -len(".rels")]
                rels_dir = posixpath.dirname(n)
                src_dir = posixpath.dirname(rels_dir)
                src_name = base
            try:
                rels = ET.fromstring(zf.read(n))
            except Exception as e:  # noqa: BLE001
                r["ok"] = False
                r["errors"].append(f"{n} unparsable: {e}")
                continue
            key = posixpath.join(src_dir, src_name) if src_name else "/"
            edges.setdefault(key, [])
            for rel in rels:
                target = rel.get("Target") or ""
                if (rel.get("TargetMode") or "") == "External":
                    continue
                if target.startswith("/"):
                    resolved = target.lstrip("/")
                else:
                    resolved = posixpath.normpath(posixpath.join(src_dir, target))
                edges[key].append(resolved)
                if key == "/":
                    root_rels.append((resolved, rel.get("Type") or ""))
                if resolved not in name_set:
                    r["ok"] = False
                    r["errors"].append(f"{n}: relationship target missing: {resolved}")

        main = None
        for t, typ in root_rels:
            if typ.endswith("/officeDocument"):
                main = t
                break
        if main is None:
            for t in edges.get("/", []):
                if t and t != "[Content_Types].xml":
                    main = main or t
        if main is None:
            r["warnings"].append("no package-root relationship (main part unknown)")

        # 可达性（从主部件沿 rels 走）
        seen, stack = set(), list(edges.get("/", [])) + ([main] if main else [])
        while stack:
            cur = stack.pop()
            if cur in seen or cur not in name_set:
                continue
            seen.add(cur)
            stack.extend(edges.get(cur, []))
        r["unreachable"] = sorted(n for n in names if n not in seen and n != "[Content_Types].xml" and not n.endswith(".rels"))
        r["main"] = main
        if r["unreachable"]:
            r["warnings"].append(f"{len(r['unreachable'])} part(s) unreachable from the main part")
    return r


def main() -> int:
    failed = 0
    for p in sys.argv[1:]:
        r = check(p)
        print(json.dumps(r, ensure_ascii=False, indent=2))
        failed += 0 if r["ok"] else 1
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
