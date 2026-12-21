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
                BlockKind::TextBox(_)=>r.add("writer.textboxes","文本框、形状和艺术字的布局、形状及效果会降级","Text box, shape and WordArt layout, shapes and effects are degraded",false),
                BlockKind::Chart(_)=>r.add("writer.charts","图表不能写入此格式，将丢失；请用 DOCX 保留","Charts cannot be written to this format and are lost; use DOCX to retain them",false),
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

/// Page-level losses (水印 / 页面边框 / 分栏) of the document setup and every
/// section, added to `r` for the legacy and text exports.
pub fn page_report(doc: &Document, page: &crate::page::PageSetup, kind: FileKind, r: &mut Report) {
    if !matches!(kind,FileKind::Doc|FileKind::Rtf|FileKind::Txt|FileKind::Markdown) {return;}
    let mut setups=vec![page];
    for b in &doc.blocks {if let BlockKind::Section {setup,..}=&b.kind {setups.push(setup);}}
    if page.watermark.is_some() {r.add("writer.watermark","水印不能写入此格式，将丢失；请用 DOCX 保留","Watermarks cannot be written to this format and are lost; use DOCX to retain them",false);}
    if setups.iter().any(|s|s.borders.is_some()) {r.add("writer.page-borders","页面边框不能写入此格式，将丢失；请用 DOCX 保留","Page borders cannot be written to this format and are lost; use DOCX to retain them",false);}
    if setups.iter().any(|s|s.columns.as_ref().is_some_and(|c|c.count>1)) {r.add("writer.columns","页面分栏不能写入此格式，正文将按单栏保存；请用 DOCX 保留","Page columns cannot be written to this format; text is saved in one column. Use DOCX to retain them",false);}
    // Paragraph / character extensions (样式, 段落边框, 制表位, 首字下沉, 字符间距…).
    let (mut style,mut border,mut tabs,mut drop)=(!doc.styles.is_empty(),false,false,false);
    doc.for_each_block(|b| if let Some(e)=b.ext.as_deref() {style|=e.style.is_some();border|=e.borders.is_some();tabs|=!e.tabs.is_empty();drop|=e.drop_cap.is_some();});
    if style {r.add("writer.styles","自定义样式的定义不能写入此格式；段落保留当前外观，但不再关联样式","Custom style definitions cannot be written to this format; paragraphs keep their look but lose the style link",false);}
    if border {r.add("writer.paragraph-borders","段落边框不能写入此格式，将丢失；请用 DOCX 保留","Paragraph borders cannot be written to this format and are lost; use DOCX to retain them",false);}
    if tabs {r.add("writer.tab-stops","制表位不能写入此格式，制表符将按默认间隔排列","Tab stops cannot be written to this format; tabs fall back to default intervals",false);}
    let (mut marks,mut fields)=(false,false);
    doc.for_each_block(|b| for (_,m) in b.text.spans() {if let Some(e)=m.ext.as_deref() {marks|=e.bookmark.is_some();fields|=e.field.is_some();}});
    if marks {r.add("writer.bookmarks","书签不能写入此格式，将丢失；请用 DOCX 保留","Bookmarks cannot be written to this format and are lost; use DOCX to retain them",false);}
    if fields {r.add("writer.fields","交叉引用、题注编号和合并域将保存为当前显示的文字，不能再更新","Cross-references, caption numbers and merge fields are saved as their current text and can no longer update",false);}
    let (mut table_style,mut vertical,mut spacing)=(false,false,false);doc.for_each_block(|b| {table_style|=matches!(b.kind,crate::model::BlockKind::Table(_))&&b.ext.as_deref().is_some_and(|e|e.table.is_some());
        vertical|=match &b.kind {crate::model::BlockKind::Table(t)=>t.rows.iter().flatten().any(|c|c.vertical),crate::model::BlockKind::TextBox(t)=>t.vertical,_=>false};
        spacing|=b.text.spans().any(|(_,m)|m.ext.as_deref().is_some_and(|e|e.spacing.is_some()));});
    if vertical {r.add("writer.vertical-text","竖排文字不能写入此格式，将按横排保存","Vertical text cannot be written to this format and is saved horizontally",false);}
    if !crate::index::entries(doc).is_empty() || doc.blocks.iter().any(crate::index::is_index) {r.add("writer.index","索引项和索引不能写入此格式，索引将按静态文字或丢失","Index entries and indexes cannot be written to this format; the index is lost",false);}
    let mut east=false;doc.for_each_block(|b| east|=b.text.spans().any(|(_,m)|m.ext.as_deref().is_some_and(|e|e.ruby.is_some()||e.enclose.is_some()||e.combine)));
    if east {r.add("writer.east-asian-layout","拼音指南、带圈字符和双行合一不能写入此格式，将按普通文字保存","Phonetic guides, enclosed characters and two-lines-in-one cannot be written to this format and are saved as plain text",false);}
    if spacing {r.add("writer.char-spacing","字符间距不能写入此格式，将按标准间距保存","Character spacing cannot be written to this format and is saved as normal spacing",false);}
    if table_style {r.add("writer.table-styles","表格样式不能写入此格式；表格保留内容和标题行，但填充色和带状行会丢失","Table styles cannot be written to this format; tables keep their content and header rows but lose style fills and banding",false);}
    if drop {r.add("writer.drop-cap","首字下沉不能写入此格式，将按普通段落保存","Drop caps cannot be written to this format; the paragraph is saved as plain text",false);}
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn page_decorations_are_reported_for_legacy_exports_only() {
        let mut page=crate::page::PageSetup {watermark:Some(crate::page::Watermark::text("草稿")),..Default::default()};
        let mut section=page.clone();section.watermark=None;section.columns=Some(crate::page::Columns {count:2,space:28.,widths:vec![],separator:false});
        let doc=Document {blocks:vec![Block::new(BlockKind::Section {setup:Box::new(section),raw:String::new(),source_hf_refs:None},RichText::default())],..Default::default()};
        page.borders=Some(crate::page::PageBorders {line:Default::default(),sides:[true;4],from_page:true,apply:Default::default()});
        for kind in [FileKind::Doc,FileKind::Rtf,FileKind::Txt,FileKind::Markdown] {
            let mut r=report(&doc,kind);page_report(&doc,&page,kind,&mut r);
            for id in ["writer.watermark","writer.page-borders","writer.columns"] {assert!(r.has(id),"{kind:?} {id}");}
        }
        let mut r=Report::default();page_report(&doc,&page,FileKind::Docx,&mut r);assert!(r.is_empty());
        let mut r=Report::default();page_report(&Document::default(),&crate::page::PageSetup::default(),FileKind::Doc,&mut r);assert!(r.is_empty());
        // Paragraph extensions.
        let mut b=Block::text("段");b.ext_mut(|e|{e.style=Some("S1".into());e.tabs=vec![TabStop {pos:96.,align:TabAlign::Right,leader:TabLeader::Dot}];e.borders=Some(ParaBorders {line:Default::default(),sides:[true;4]});e.drop_cap=Some(DropCap {lines:3,margin:false,font:None,distance:0.});});
        let doc=Document {blocks:vec![b],styles:vec![StyleDef {id:"S1".into(),name:"S1".into(),..Default::default()}],..Default::default()};
        let mut r=Report::default();page_report(&doc,&Default::default(),FileKind::Rtf,&mut r);
        for id in ["writer.styles","writer.paragraph-borders","writer.tab-stops","writer.drop-cap"] {assert!(r.has(id),"{id}");}
        let mut t=Block::new(BlockKind::Table(crate::model::Table {column_grid:None,column_revisions:vec![None],col_widths:vec![100.],col_aligns:vec![],header_rows:0,header_col:false,row_revisions:vec![None],rows:vec![vec![crate::model::TableCell::empty()]]}),RichText::default());
        t.ext_mut(|e|e.table=Some(crate::model::TableLook {style:"PlainTable1".into(),..Default::default()}));
        let mut r=Report::default();page_report(&Document {blocks:vec![t],..Default::default()},&Default::default(),FileKind::Rtf,&mut r);assert!(r.has("writer.table-styles"));
        let mut b=Block::new(BlockKind::TextBox(crate::model::TextBox {vertical:true,..Default::default()}),RichText::default());b.text.push("竖",{let mut m=Marks::default();m.ext_mut(|e|e.spacing=Some(1.));m});
        let mut r=Report::default();page_report(&Document {blocks:vec![b],..Default::default()},&Default::default(),FileKind::Doc,&mut r);assert!(r.has("writer.vertical-text")&&r.has("writer.char-spacing"));
        let mut t=RichText::default();let mut m=Marks::default();m.ext_mut(|e|{e.bookmark=Some("b".into());e.field=Some("SEQ 表".into());});t.push("1",m);
        let doc=Document {blocks:vec![Block::new(BlockKind::Text,t)],..Default::default()};
        let mut r=Report::default();page_report(&doc,&Default::default(),FileKind::Doc,&mut r);
        for id in ["writer.bookmarks","writer.fields"] {assert!(r.has(id),"{id}");}
    }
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
