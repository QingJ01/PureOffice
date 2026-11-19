use pureoffice_opc::{
    chart::{Chart, ChartKind, global_series_order, has_opaque_combo_styles, preserve_combo_properties, supported_chart},
    xml::{self, Node},
};
use std::collections::BTreeMap;

const PROTECTED_NAME_ERROR: &str = "引用的系列名称不能更改系列名称、系列数量或图表类型 / Referenced series names cannot be changed, resized, or converted to another chart type";

fn physical_series(root: &Node) -> Option<Vec<&Node>> {
    let plot_area=root.find("plotArea")?;
    Some(plot_area.children.iter().filter(|node|node.name.ends_with("Chart")).flat_map(|group|group.children.iter().filter(|node|node.name=="ser")).collect())
}

fn namespace_scope(node:&Node,target:(usize,usize),inherited:&BTreeMap<String,String>)->Option<BTreeMap<String,String>> {
    let mut scope=inherited.clone();
    for (name,value) in &node.attrs {
        if name=="xmlns" {scope.insert(String::new(),value.clone());}
        else if let Some(prefix)=name.strip_prefix("xmlns:") {scope.insert(prefix.to_string(),value.clone());}
    }
    if node.span==target {return Some(scope);}
    node.children.iter().find_map(|child|if child.span.0<=target.0&&child.span.1>=target.1 {namespace_scope(child,target,&scope)}else{None})
}

fn opening_tag_end(raw:&str)->Option<usize> {
    let mut quote=None;
    for (index,byte) in raw.bytes().enumerate() {
        if let Some(current)=quote {if byte==current {quote=None;}}
        else if matches!(byte,b'\''|b'"') {quote=Some(byte);}
        else if byte==b'>' {return Some(index+1);}
    }
    None
}

fn reference_fragment(source:&str,root:&Node,node:&Node)->Option<String> {
    let scope=namespace_scope(root,node.span,&BTreeMap::new())?;
    let raw=source.get(node.span.0..node.span.1)?;
    let end=opening_tag_end(raw)?;
    let mut declarations=String::new();
    for (prefix,uri) in scope {
        if prefix=="xml"||node.attrs.iter().any(|(name,_)|if prefix.is_empty(){name=="xmlns"}else{name==&format!("xmlns:{prefix}")}) {continue;}
        declarations.push_str(" xmlns");if !prefix.is_empty(){declarations.push(':');declarations.push_str(&prefix);}
        declarations.push_str("=\"");declarations.push_str(&xml::esc(&uri).replace('"',"&quot;"));declarations.push('"');
    }
    if declarations.is_empty(){return Some(raw.to_string());}
    let insert_at=if raw.as_bytes().get(end.saturating_sub(2))==Some(&b'/'){end-2}else{end-1};
    let mut fragment=String::with_capacity(raw.len()+declarations.len());fragment.push_str(&raw[..insert_at]);fragment.push_str(&declarations);fragment.push_str(&raw[insert_at..]);Some(fragment)
}

fn validate_output(xml:String)->Result<String,String> {
    if supported_chart(&xml).is_none(){return Err("修改后的图表 XML 不符合可编辑图表格式 / The updated chart XML is not a supported editable chart".into());}
    Ok(xml)
}

pub(crate) fn prepare_changed_chart(source:&str,target:&Chart)->Result<String,String> {
    if has_opaque_combo_styles(source) {
        return preserve_combo_properties(source,target).ok_or_else(||"外来图表结构或图型修改无法安全保留原始样式 / This imported chart edit would change its series structure or plot assignment and cannot safely preserve the original styles".into());
    }
    let canonical=target.to_xml();
    let Some(source_chart)=supported_chart(source) else {return validate_output(canonical)};
    if source_chart.kind!=ChartKind::Combo {return validate_output(canonical);}
    let source_root=xml::parse(source).ok_or_else(||"组合图 XML 无法解析 / The Combo chart XML could not be parsed".to_string())?;
    let source_physical=physical_series(&source_root).ok_or_else(||"组合图系列无法解析 / The Combo chart series could not be parsed".to_string())?;
    let source_order=global_series_order(source).ok_or_else(||"组合图系列顺序无法解析 / The Combo chart series order could not be parsed".to_string())?;
    if source_order.len()!=source_chart.series.len(){return Err("组合图系列顺序与模型不一致 / The Combo chart series order does not match its model".into());}

    let mut referenced=Vec::new();
    for (canonical_index,physical_index) in source_order.iter().copied().enumerate() {
        let source_series=source_physical.get(physical_index).ok_or_else(||"组合图系列顺序无效 / The Combo chart series order is invalid".to_string())?;
        if let Some(tx)=source_series.child("tx")&&tx.find("strRef").is_some(){
            referenced.push((canonical_index,reference_fragment(source,&source_root,tx).ok_or_else(||"引用的系列名称 XML 无法保留 / The referenced series-name XML could not be preserved".to_string())?));
        }
    }
    if referenced.is_empty(){return validate_output(canonical);}
    if target.kind!=ChartKind::Combo||target.series.len()!=source_chart.series.len(){return Err(PROTECTED_NAME_ERROR.into());}
    if referenced.iter().any(|(index,_)|target.series.get(*index).map(|series|series.name.as_str())!=source_chart.series.get(*index).map(|series|series.name.as_str())) {return Err(PROTECTED_NAME_ERROR.into());}

    let target_root=xml::parse(&canonical).ok_or_else(||"生成的组合图 XML 无法解析 / The generated Combo chart XML could not be parsed".to_string())?;
    let target_physical=physical_series(&target_root).ok_or_else(||"生成的组合图系列无法解析 / The generated Combo chart series could not be parsed".to_string())?;
    let target_order=global_series_order(&canonical).ok_or_else(||"生成的组合图系列顺序无法解析 / The generated Combo chart series order could not be parsed".to_string())?;
    if target_order.len()!=target.series.len(){return Err("生成的组合图系列顺序与模型不一致 / The generated Combo chart series order does not match its model".into());}
    let mut edits=Vec::with_capacity(referenced.len());
    for (canonical_index,fragment) in referenced {
        let physical_index=*target_order.get(canonical_index).ok_or_else(||"生成的组合图系列顺序无效 / The generated Combo chart series order is invalid".to_string())?;
        let series=target_physical.get(physical_index).ok_or_else(||"生成的组合图系列索引无效 / The generated Combo chart series index is invalid".to_string())?;
        let tx=series.child("tx").ok_or_else(||"生成的组合图名称缺失 / The generated Combo chart name is missing".to_string())?;
        edits.push((tx.span,fragment));
    }
    let mut output=canonical;
    edits.sort_by_key(|(span,_)|std::cmp::Reverse(span.0));
    for ((start,end),fragment) in edits {output.replace_range(start..end,&fragment);}
    validate_output(output)
}
