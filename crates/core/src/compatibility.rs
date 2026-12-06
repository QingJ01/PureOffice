use crate::model::*;
use pureoffice_opc::{FileKind, compatibility::Report};

pub fn report(doc: &Document, kind: FileKind) -> Report {
    let mut r=Report::default();
    if !matches!(kind,FileKind::Doc|FileKind::Rtf|FileKind::Txt|FileKind::Markdown) {return r;}
    if crate::move_revision::present(doc) {r.add("writer.move-revisions","此导出会展开移动修订并丢失配对关系；请用 DOCX 保留修订","This export flattens move revisions and loses their pairing; use DOCX to retain revisions",false);}
    r.add("writer.layout","此导出仅支持有限模型；页面设置、页眉页脚及未知格式信息不能完整保留","This export uses a limited model; page settings, headers/footers and unknown formatting are not fully preserved",false);
    if kind==FileKind::Txt {
        r.add("writer.text","纯文本仅导出顶层段落文字；嵌套内容、表格、对象和格式会丢失","Plain text exports only top-level paragraph text; nested content, tables, objects and formatting are lost",false);
    }
    if kind==FileKind::Markdown {
        r.add("writer.markdown","Markdown 转换不能保留全部文字文档格式、修订和对象语义","Markdown conversion cannot retain all document formatting, revisions and object semantics",false);
    }
    if !doc.comments.is_empty() {
        if kind==FileKind::Doc {
            r.add("writer.comments","DOC 保留批注正文、作者及连续范围；时间仅到分钟且不含时区，已解决状态、重叠范围、精确点定位和讨论树不能完整保留","DOC retains comment text, authors and continuous ranges; time is limited to minutes without a timezone, while resolved state, overlapping ranges, exact point anchors and discussion trees are not fully preserved",false);
            if doc.comments.len()>0x3ffb||doc.comments.iter().any(|c|c.author.encode_utf16().count()>55) {
                r.add("writer.comment-limits","DOC 批注数量或作者名称超出格式限制；请另存为 DOCX","DOC comment count or author name exceeds format limits; save as DOCX instead",true);
            }
            if doc.comments.iter().any(|c|crate::doc_comments::encode_date(&c.date).is_none()) {
                r.add("writer.comment-date","部分批注日期无法表示为 DOC 日期，将丢失；请用 DOCX 保留原值","Some comment dates cannot be represented in DOC and will be lost; use DOCX to retain the original values",false);
            }
        } else {r.add("writer.comments","此导出不保留原生批注及其元数据","This export does not preserve native comments or their metadata",false);}
    }
    fn blocks(bs: &[Block], kind: FileKind, r: &mut Report) {
        for b in bs {
            if b.section_revision.is_some() {r.add("writer.revisions","分节修订及其元数据会丢失；请用 DOCX 保留修订","Section revisions and their metadata are lost; use DOCX to retain revisions",false);}
            match &b.kind {
                BlockKind::Table(t)=> {
                    if t.has_row_revisions() {r.add("writer.revisions","表格行修订及其元数据会丢失；请用 DOCX 保留修订","Table row revisions and their metadata are lost; use DOCX to retain revisions",false);}
                    if t.has_column_revisions() {r.add("writer.revisions","表格列修订及其元数据会丢失；请用 DOCX 保留修订","Table column revisions and their metadata are lost; use DOCX to retain revisions",false);}
                    r.add("writer.tables","表格的嵌套内容、单元格格式、合并及列宽会降级或丢失","Nested table content, cell formatting, merges and column widths are degraded or lost",false);
                    for row in &t.rows {for cell in row {blocks(&cell.blocks,kind,r);}}
                }
                BlockKind::TextBox(_)=>r.add("writer.textboxes","文本框和艺术字的布局、形状及效果会降级","Text box and WordArt layout, shapes and effects are degraded",false),
                BlockKind::Image {crop,wrap,caption,..}=> {
                    if kind!=FileKind::Doc {r.add("writer.images","此导出不能完整保留嵌入图片；RTF 和纯文本不会写出图片","This export cannot fully preserve embedded images; RTF and plain text omit them",false);}
                    else if crop.is_some()||wrap.is_some()||caption.is_some() {r.add("writer.image-layout","DOC 图片仅保留基础嵌入；裁剪、环绕和题注不保留","DOC keeps basic inline pictures but not crop, wrapping or captions",false);}
                }
                BlockKind::Raw {..}|BlockKind::File(_)|BlockKind::Countdown(_)|BlockKind::SubPageList=>r.add("writer.objects","不支持的对象可能遗漏或仅保留文字","Unsupported objects may be omitted or reduced to text",false),
                BlockKind::Section {..}|BlockKind::Grid|BlockKind::Column {..}|BlockKind::Quote|BlockKind::Callout {..}=>r.add("writer.structure","分节、分栏和容器布局不能完整保留","Sections, columns and container layout are not fully preserved",false),
                _=>{}
            }
            if !b.para.is_default()||b.bg.is_some() {r.add("writer.paragraph","段落缩进、间距或背景不能完整保留","Paragraph indents, spacing or backgrounds are not fully preserved",false);}
            for (_,m) in b.text.spans() {
                if m.font.is_some()||m.color_hex.is_some()||m.text_color.is_some()||m.bg_color.is_some()||m.vert.is_some()||m.link.is_some() {
                    r.add("writer.styles","字体、颜色、上下标和超链接等高级文字格式不能完整保留","Advanced font, color, vertical alignment and hyperlink formatting is not fully preserved",false);
                }
                if m.tracked.is_some() {r.add("writer.revisions","修订元数据不能保留；除 DOC 的基础标记外修订将转为普通内容","Revision metadata is lost; only DOC retains basic revision marks",false);}
                if let Some(i)=&m.inline {
                    let note=matches!(&i.kind,InlineKind::Note(_))||matches!(&i.kind,InlineKind::Other {tag} if tag=="footnote"||tag=="endnote");
                    if kind!=FileKind::Doc||!note {r.add("writer.inline","公式及其他行内对象不能完整保留","Equations and other inline objects are not fully preserved",false);}
                    else {r.add("writer.notes","DOC 脚注／尾注保留文字与类型，注释正文的格式、对象和自定义编号会丢失","DOC footnotes/endnotes retain text and type; body formatting, objects and custom numbering are lost",false);}
                }
            }
            blocks(&b.children,kind,r);
        }
    }
    blocks(&doc.blocks,kind,&mut r);r
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn section_revision_loss_is_explicit_in_legacy_exports() {
        let setup = crate::page::PageSetup::default();
        let mut block = Block::new(BlockKind::Section { setup: Box::new(setup.clone()), raw: String::new(), source_hf_refs: None }, RichText::default());
        block.section_revision = Some(SectionRevision { metadata: RevisionMetadata { id: "1".into(), author: "Ada".into(), date: String::new() }, previous: Box::new(setup), raw: String::new() });
        let mut doc = Document { blocks: vec![block], ..Default::default() }; let before = doc.clone();
        for kind in [FileKind::Doc, FileKind::Rtf] { assert!(report(&doc, kind).has("writer.revisions")); }
        assert_eq!(doc, before); assert!(report(&doc, FileKind::Docx).is_empty());
        doc.blocks[0].section_revision = None; assert!(!report(&doc, FileKind::Rtf).has("writer.revisions"));
    }
    #[test]
    fn doc_comment_metadata_limits_are_explicit() {
        let mut d=Document {comments:vec![Comment::new("a",format!("{}😀","x".repeat(53)),"2024-02-29","")],..Default::default()};
        assert!(!report(&d,FileKind::Doc).blocked());
        d.comments[0].author.insert(0,'x');assert!(report(&d,FileKind::Doc).blocked());
        d.comments[0].author="作者".into();d.comments[0].date="2023-02-29".into();assert!(report(&d,FileKind::Doc).has("writer.comment-date"));
        assert!(report(&d,FileKind::Docx).is_empty());
    }
    #[test]
    fn compatibility_report_finds_nested_losses_without_changing_document() {
        let mut d=Document::default();
        let raw=Block::new(BlockKind::Raw {tag:"foreign".into(),xml:"<foreign/>".into()},RichText::default());
        d.blocks=vec![Block::new(BlockKind::Quote,RichText::default()).with_children(vec![raw])];
        let before=crate::docxml::serialize(&d);
        let r=report(&d,FileKind::Doc);
        assert!(r.has("writer.objects")&&r.has("writer.structure"));
        assert!(!r.blocked());assert!(report(&d,FileKind::Docx).is_empty());
        assert_eq!(crate::docxml::serialize(&d),before);
    }
}
