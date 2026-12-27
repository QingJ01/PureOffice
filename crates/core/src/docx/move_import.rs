use super::*;

fn elements(element: &El) -> Option<Vec<&El>> {
    if element.children.iter().any(|node| matches!(node, Node::Text(text) if !text.trim().is_empty())) { return None; }
    Some(element.children.iter().filter_map(Node::el).collect())
}

fn attrs(element: &El, allowed: &[&str]) -> bool {
    element.namespace_uri == WORD_NS && element.attrs.iter().all(|(key, _)| key == "xmlns" || key.starts_with("xmlns:") || allowed.contains(&key.as_str()))
        && allowed.iter().all(|key| element.attrs.iter().filter(|(name, _)| name == key).count() == 1)
}

struct Half { source: bool, name: String, range: String, author: String, date: String, paragraphs: Vec<(usize, String, String, String)> }

fn paragraph(element: &El, half: &Half) -> Option<(El, String, String)> {
    if !attrs(element, &[]) { return None; }
    let content = elements(element)?;
    let kind = if half.source { "w:moveFrom" } else { "w:moveTo" };
    if content.len() != 2 || content[0].name != "w:pPr" || content[1].name != kind || !attrs(content[0], &[]) { return None; }
    let properties = elements(content[0])?;
    if properties.len() != 1 || properties[0].name != "w:rPr" || !attrs(properties[0], &[]) { return None; }
    let marks = elements(properties[0])?;
    let wrapper = content[1];
    if marks.len() != 1 || marks[0].name != kind || !marks[0].children.is_empty() || !attrs(marks[0], &["w:id", "w:author", "w:date"]) || !attrs(wrapper, &["w:id", "w:author", "w:date"]) { return None; }
    for key in ["w:author", "w:date"] { if marks[0].attr(key) != wrapper.attr(key) { return None; } }
    if wrapper.attr("w:author") != Some(&half.author) || wrapper.attr("w:date") != Some(&half.date) { return None; }
    for run in elements(wrapper)? {
        if run.name != "w:r" || !attrs(run, &[]) { return None; }
        let mut seen_properties = false;
        for (index, child) in elements(run)?.into_iter().enumerate() {
            if child.name == "w:rPr" {
                if index != 0 || seen_properties || !attrs(child, &[]) { return None; } seen_properties = true;
                let mut seen = HashSet::new();
                for property in elements(child)? {
                    let valid = match property.name.as_str() { "w:b" | "w:bCs" | "w:i" | "w:iCs" | "w:strike" => attrs(property, &[]), "w:u" => attrs(property, &["w:val"]) && property.val() == "single", _ => false };
                    if !valid || !property.children.is_empty() || !seen.insert(&property.name) { return None; }
                }
            } else if matches!(child.name.as_str(), "w:tab" | "w:br") {
                if !attrs(child, &[]) || !child.children.is_empty() { return None; }
            } else if child.name != "w:t" || child.namespace_uri != WORD_NS || child.attrs.iter().any(|(key, value)| key != "xml:space" || value != "preserve") || child.children.iter().any(|node| node.el().is_some()) { return None; }
        }
    }
    let mut paragraph = element.clone(); paragraph.children = wrapper.children.clone();
    Some((paragraph, wrapper.attr("w:id")?.into(), marks[0].attr("w:id")?.into()))
}

pub(super) fn normalize(xml: &str, part: &str) -> Result<(String, Vec<Option<MoveRevision>>), ImportError> {
    let fail = || revision_unsupported(part, "moves require fully paired whole plain top-level paragraphs, including paragraph marks");
    if !xml.contains("moveFrom") && !xml.contains("moveTo") { return Ok((xml.into(), vec![])); }
    if xml.len() > REVISION_PART_MAX_BYTES { return Err(fail()); }
    let mut reader = NsReader::from_str(xml);
    let (mut depth, mut count, mut roots, mut found) = (0usize, 0usize, 0usize, false);
    loop {
        let event = reader.read_event().map_err(|_| fail())?;
        let start = matches!(&event, Event::Start(_));
        match event {
            Event::Start(element) | Event::Empty(element) => {
                count += 1;
                if depth == 0 { roots += 1; if roots > 1 { return Err(fail()); } }
                if depth + 1 > REVISION_MAX_DEPTH || count > REVISION_MAX_ELEMENTS { return Err(fail()); }
                depth += usize::from(start);
                let (raw, local, namespace) = revision_name(&reader, element.name().as_ref(), part)?;
                found |= matches!(local.as_str(), "moveFrom" | "moveTo" | "moveFromRangeStart" | "moveFromRangeEnd" | "moveToRangeStart" | "moveToRangeEnd") && (is_wordprocessing_namespace(&namespace) || raw.starts_with("w:"));
            }
            Event::End(_) => depth = depth.checked_sub(1).ok_or_else(fail)?,
            Event::Text(text) if depth == 0 => { if !text.unescape().map_err(|_| fail())?.trim().is_empty() { return Err(fail()); } }
            Event::CData(_) if depth == 0 => return Err(fail()),
            Event::Eof => break,
            _ => {}
        }
    }
    if depth != 0 || roots != 1 { return Err(fail()); }
    if !found { return Ok((xml.into(), vec![])); }
    let mut document = parse_dom(xml).map_err(|_| fail())?;
    let Some(Node::El(root)) = document.iter_mut().find(|node| matches!(node, Node::El(_))) else { return Err(fail()) };
    if root.name != "w:document" || root.namespace_uri != WORD_NS { return Err(fail()); }
    let Some(Node::El(body)) = root.children.iter_mut().find(|node| node.el().is_some_and(|element| element.name == "w:body")) else { return Err(fail()) };
    let mut active: Option<Half> = None;
    let mut halves = vec![];
    let mut markers = vec![];
    let mut retained = vec![];
    for mut node in std::mem::take(&mut body.children) {
        let Some(element) = node.el() else {
            if active.is_some() && matches!(&node, Node::Text(text) if !text.trim().is_empty()) { return Err(fail()); }
            retained.push(node); continue;
        };
        if matches!(element.name.as_str(), "w:moveFromRangeStart" | "w:moveToRangeStart") {
            if active.is_some() || !attrs(element, &["w:id", "w:name", "w:author", "w:date"]) || !element.children.is_empty() { return Err(fail()); }
            active = Some(Half { source: element.name == "w:moveFromRangeStart", name: element.attr("w:name").unwrap().into(), range: element.attr("w:id").unwrap().into(), author: element.attr("w:author").unwrap().into(), date: element.attr("w:date").unwrap().into(), paragraphs: vec![] }); continue;
        }
        if matches!(element.name.as_str(), "w:moveFromRangeEnd" | "w:moveToRangeEnd") {
            let Some(half) = active.take() else { return Err(fail()) };
            if !attrs(element, &["w:id"]) || !element.children.is_empty() || element.attr("w:id") != Some(&half.range) || (element.name == "w:moveFromRangeEnd") != half.source || half.paragraphs.is_empty() { return Err(fail()); }
            halves.push(half); continue;
        }
        if element.name == "w:p" {
            let index = markers.len(); markers.push(None);
            if let Some(half) = &mut active {
                let (cleaned, run_id, paragraph_id) = paragraph(element, half).ok_or_else(fail)?;
                half.paragraphs.push((index, serialize_el(&cleaned), run_id, paragraph_id)); node = Node::El(cleaned);
            }
        } else if active.is_some() { return Err(fail()); }
        retained.push(node);
    }
    if active.is_some() { return Err(fail()); } body.children = retained;
    let mut names = HashSet::new(); let mut identifiers = HashSet::new();
    for source in halves.iter().filter(|half| half.source) {
        if source.name.is_empty() || !names.insert(&source.name) { return Err(fail()); }
        let destinations: Vec<_> = halves.iter().filter(|half| !half.source && half.name == source.name).collect();
        if destinations.len() != 1 { return Err(fail()); } let destination = destinations[0];
        if source.paragraphs.len() != destination.paragraphs.len() || source.author != destination.author || source.date != destination.date { return Err(fail()); }
        for id in [&source.range, &destination.range] { if id.parse::<u64>().ok().is_none_or(|number| number.to_string() != *id) || !identifiers.insert(id) { return Err(fail()); } }
        for (index, (from, to)) in source.paragraphs.iter().zip(&destination.paragraphs).enumerate() {
            if from.1 != to.1 { return Err(fail()); }
            for id in [&from.2, &from.3, &to.2, &to.3] { if id.parse::<u64>().ok().is_none_or(|number| number.to_string() != *id) || !identifiers.insert(id) { return Err(fail()); } }
            let mut revision = MoveRevision { metadata: RevisionMetadata { id: source.paragraphs[0].2.clone(), author: source.author.clone(), date: source.date.clone() }, name: source.name.clone(), from_range: source.range.clone(), to_range: destination.range.clone(), run_id: from.2.clone(), paragraph_id: from.3.clone(), source: true, index, count: source.paragraphs.len() };
            markers[from.0] = Some(revision.clone()); revision.source = false; revision.run_id = to.2.clone(); revision.paragraph_id = to.3.clone(); markers[to.0] = Some(revision);
        }
    }
    if halves.len() != names.len() * 2 { return Err(fail()); }
    fn no_revisions(element: &El) -> bool {
        let local = element.name.rsplit(':').next().unwrap_or(&element.name);
        !(matches!(local, "moveFrom" | "moveTo" | "moveFromRangeStart" | "moveFromRangeEnd" | "moveToRangeStart" | "moveToRangeEnd") && (is_wordprocessing_namespace(&element.namespace_uri) || element.name.starts_with("w:"))) && element.children.iter().filter_map(Node::el).all(no_revisions)
    }
    if !no_revisions(root) { return Err(fail()); }
    let mut reader = NsReader::from_str(xml);
    let mut depth = 0usize;
    let mut start = None;
    let mut spans = vec![];
    loop {
        let position = reader.buffer_position() as usize;
        match reader.read_event().map_err(|_| fail())? {
            Event::Start(element) => {
                if depth == 2 && matches!(element.name().as_ref(), b"w:moveFromRangeStart" | b"w:moveToRangeStart") { start = Some(position); }
                depth += 1;
            }
            Event::Empty(element) if depth == 2 => match element.name().as_ref() {
                b"w:moveFromRangeStart" | b"w:moveToRangeStart" => start = Some(position),
                b"w:moveFromRangeEnd" | b"w:moveToRangeEnd" => spans.push((start.take().ok_or_else(fail)?, reader.buffer_position() as usize)),
                _ => {}
            },
            Event::End(element) => {
                depth = depth.checked_sub(1).ok_or_else(fail)?;
                if depth == 2 && matches!(element.name().as_ref(), b"w:moveFromRangeEnd" | b"w:moveToRangeEnd") { spans.push((start.take().ok_or_else(fail)?, reader.buffer_position() as usize)); }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if spans.len() != halves.len() || start.is_some() { return Err(fail()); }
    let mut normalized = String::with_capacity(xml.len());
    let mut previous = 0;
    for ((start, end), half) in spans.into_iter().zip(&halves) {
        normalized.push_str(&xml[previous..start]);
        for (_, paragraph, _, _) in &half.paragraphs { normalized.push_str(paragraph); }
        previous = end;
    }
    normalized.push_str(&xml[previous..]);
    Ok((normalized, markers))
}
