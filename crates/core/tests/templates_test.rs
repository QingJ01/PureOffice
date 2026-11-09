//! The six built-in templates in `assets/templates`: every DocxXML body must
//! parse, serialize and re-parse without losing structure, and every template
//! must ship a JSON sidecar the home screen can deserialize.

use pureoffice_core::model::{Block, BlockKind, Document};
use pureoffice_core::{docxml, page::PageSetup};

/// (file stem, expected card name, expected card description).
const TEMPLATES: &[(&str, &str, &str)] = &[
    ("blank", "空白文档", "A4 · 宋体五号 · 标准页边距"),
    ("report", "工作报告", "标题、目录、分章节正文与数据表"),
    ("minutes", "会议纪要", "会议信息表、议题与决议、待办事项"),
    ("notice", "公文通知", "红头标题、仿宋正文、落款"),
    ("resume", "个人简历", "基本信息、教育与工作经历"),
    ("paper", "学术论文", "摘要、关键词、章节与公式"),
];

const XML: &[&str] = &[
    include_str!("../../../assets/templates/blank.xml"),
    include_str!("../../../assets/templates/report.xml"),
    include_str!("../../../assets/templates/minutes.xml"),
    include_str!("../../../assets/templates/notice.xml"),
    include_str!("../../../assets/templates/resume.xml"),
    include_str!("../../../assets/templates/paper.xml"),
];

const JSON: &[&str] = &[
    include_str!("../../../assets/templates/blank.json"),
    include_str!("../../../assets/templates/report.json"),
    include_str!("../../../assets/templates/minutes.json"),
    include_str!("../../../assets/templates/notice.json"),
    include_str!("../../../assets/templates/resume.json"),
    include_str!("../../../assets/templates/paper.json"),
];

fn parse(stem: &str, xml: &str) -> Document {
    docxml::parse(xml).unwrap_or_else(|e| panic!("{stem}.xml does not parse: {e}"))
}

/// Re-serialization is stable and keeps every block and character.
#[test]
fn templates_round_trip() {
    for (i, (stem, _, _)) in TEMPLATES.iter().enumerate() {
        let doc = parse(stem, XML[i]);
        let xml = docxml::serialize(&doc);
        let again = parse(stem, &xml);
        let xml2 = docxml::serialize(&again);
        assert_eq!(xml, xml2, "{stem}.xml is not stable");
        assert_eq!(doc.plain_text(), again.plain_text(), "{stem}.xml lost text");
    }
}

/// Headings feed the TOC pane: check the hierarchy the pane will show.
#[test]
fn report_heading_hierarchy() {
    let doc = parse("report", XML[1]);
    let headings: Vec<(u8, String)> = headings_of(&doc.blocks);
    assert_eq!(
        headings,
        vec![
            (1, "一、总体情况".to_string()),
            (2, "（一）主要经营指标".to_string()),
            (2, "（二）重点项目进展".to_string()),
            (1, "二、存在的问题".to_string()),
            (1, "三、下一年度工作计划".to_string()),
        ]
    );
    // The template carries a real TOC marker for the writer to expand.
    assert!(doc.blocks.iter().any(|b| matches!(&b.kind, BlockKind::Raw { tag, .. } if tag == "toc")));
    let table = doc.blocks.iter().find_map(|b| match &b.kind {
        BlockKind::Table(t) => Some(t),
        _ => None,
    });
    let t = table.expect("report must have the KPI table");
    assert_eq!((t.header_rows, t.ncols()), (1, 4));
}

fn headings_of(blocks: &[Block]) -> Vec<(u8, String)> {
    let mut out = vec![];
    for b in blocks {
        if let BlockKind::Heading { level, .. } = b.kind {
            out.push((level, b.text.text.clone()));
        }
        out.extend(headings_of(&b.children));
    }
    out
}

#[test]
fn minutes_has_info_and_todo_tables() {
    let doc = parse("minutes", XML[2]);
    let tables: Vec<_> = doc.blocks.iter().filter_map(|b| match &b.kind {
        BlockKind::Table(t) => Some(t),
        _ => None,
    }).collect();
    assert_eq!(tables.len(), 2, "info table and todo table");
    assert_eq!(tables[0].rows.len(), 6, "会议名称/时间/地点/主持人/参会人员/记录人");
    assert!(tables[0].header_col, "row labels stay bold");
    assert_eq!((tables[1].header_rows, tables[1].ncols()), (1, 4));
    let h: Vec<_> = headings_of(&doc.blocks);
    assert_eq!(h.len(), 4, "议题/讨论/决议/待办 are headings");
}

#[test]
fn notice_keeps_red_head_and_signature() {
    let doc = parse("notice", XML[3]);
    let head = &doc.blocks[0];
    let (_, marks) = head.text.spans().next().unwrap();
    assert_eq!(marks.text_color.as_ref().map(|c| c.0.as_str()), Some("red"));
    assert!(head.text.text.contains("××单位文件"));
    assert!(doc.plain_text().contains("××发〔2026〕1号"));
    assert!(doc.plain_text().contains("特此通知。"));
    let last = doc.blocks.last().unwrap();
    assert!(last.text.text.contains("2026年×月×日"));
}

#[test]
fn resume_and_paper_structure() {
    let doc = parse("resume", XML[4]);
    let h: Vec<_> = headings_of(&doc.blocks);
    assert_eq!(h.iter().map(|(_, s)| s.as_str()).collect::<Vec<_>>(), vec!["基本信息", "教育背景", "工作经历", "专业技能", "自我评价"]);
    assert!(doc.plain_text().contains("2018.09-2022.06"));

    let doc = parse("paper", XML[5]);
    let h: Vec<_> = headings_of(&doc.blocks);
    assert_eq!(h.iter().map(|(_, s)| s.as_str()).collect::<Vec<_>>(), vec!["1 引言", "2 方法", "3 实验结果", "4 结论", "参考文献"]);
    let has_latex = doc.blocks.iter().any(|b| b.text.spans().any(|(_, m)| m.inline.as_ref().is_some_and(|i| i.equation().is_some())));
    assert!(has_latex, "the energy formula must be a real equation object");
    assert!(doc.plain_text().contains("[1] 作者. 题名[J]. 刊名, 年, 卷(期): 起止页码."));
}

/// Every card's sidecar parses, names the right file, and (when present) is a
/// valid `PageSetup` the writer can apply verbatim.
#[test]
fn metadata_pairs_and_deserializes() {
    for (i, (stem, name, desc)) in TEMPLATES.iter().enumerate() {
        let meta: serde_json::Value = serde_json::from_str(JSON[i]).unwrap_or_else(|e| panic!("{stem}.json: {e}"));
        assert_eq!(meta["name"], *name, "{stem}.json name");
        assert_eq!(meta["desc"], *desc, "{stem}.json desc");
        assert!(meta["thumb"].is_array(), "{stem}.json thumb");
        if let Some(setup) = meta.get("page_setup") {
            serde_json::from_value::<PageSetup>(setup.clone()).unwrap_or_else(|e| panic!("{stem}.json page_setup: {e}"));
        }
    }
    // 公文通知 uses the GB/T 9704 margins, everything else the Word default.
    let notice: serde_json::Value = serde_json::from_str(JSON[3]).unwrap();
    let setup: PageSetup = serde_json::from_value(notice["page_setup"].clone()).unwrap();
    assert!(!setup.is_word_default());
    for i in [0, 1, 2, 4, 5] {
        let v: serde_json::Value = serde_json::from_str(JSON[i]).unwrap();
        let setup: PageSetup = serde_json::from_value(v["page_setup"].clone()).unwrap();
        assert!(setup.is_word_default(), "{}.json", TEMPLATES[i].0);
    }
}
