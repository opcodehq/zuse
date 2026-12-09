use std::collections::{HashMap, HashSet};

pub(super) fn needs_vertical(diagram_width: f32, column_width: Option<f32>) -> bool {
    column_width.is_some_and(|width| diagram_width > width * 1.2)
}

pub(super) fn vertical_source(source: &str) -> Option<String> {
    if source.len() > crate::markdown::mermaid::MAX_SOURCE_BYTES {
        return None;
    }
    let header_end = source.find('\n')?;
    let header = &source[..header_end];
    let mut words = header.split_whitespace();
    if !matches!(words.next(), Some("flowchart" | "graph"))
        || words.next() != Some("LR")
        || words.next().is_some()
    {
        return None;
    }

    let mut outgoing = HashMap::new();
    let mut incoming = HashSet::new();
    let mut nodes = HashSet::new();
    for statement in source[header_end + 1..].split(['\n', ';']) {
        let statement = statement.trim();
        if statement.is_empty() {
            continue;
        }
        let chain = statement
            .split("-->")
            .map(node_id)
            .collect::<Option<Vec<_>>>()?;
        if chain.len() < 2 {
            return None;
        }
        for pair in chain.windows(2) {
            if pair[0] == pair[1]
                || outgoing.insert(pair[0], pair[1]).is_some()
                || !incoming.insert(pair[1])
            {
                return None;
            }
            nodes.extend(pair.iter().copied());
        }
    }
    if nodes.len() < 5 || outgoing.len() + 1 != nodes.len() {
        return None;
    }
    let mut current = *nodes.iter().find(|node| !incoming.contains(**node))?;
    let mut visited = 1;
    while let Some(next) = outgoing.get(current) {
        current = next;
        visited += 1;
        if visited > nodes.len() {
            return None;
        }
    }
    if visited != nodes.len() {
        return None;
    }
    let direction = header.rfind("LR")?;
    let mut result = source.to_owned();
    result.replace_range(direction..direction + 2, "TD");
    Some(result)
}

fn node_id(token: &str) -> Option<&str> {
    let token = token.trim();
    let end = token
        .find(|character: char| !character.is_ascii_alphanumeric() && character != '_')
        .unwrap_or(token.len());
    let id = &token[..end];
    if id.is_empty() {
        return None;
    }
    let label = token[end..].trim();
    if !label.is_empty() {
        let content = label.strip_prefix('[')?.strip_suffix(']')?;
        if content.contains(['[', ']', '\n', ';']) {
            return None;
        }
    }
    Some(id)
}
