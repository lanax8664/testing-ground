//! Dependency-free lexical repair pass for Fallout: New Vegas menu XML.
//! This is not a general XML parser; fragments and menu-specific syntax are preserved.

use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FixReport {
    pub implicit_closes: u32,
    pub quoted_attrs: u32,
    pub escaped_lt: u32,
    pub entities_replaced: u32,
    /// Unknown named references preserved as written. Intentional `&-s...;`
    /// game-string references are preserved but are not counted here.
    pub entities_unresolved: u32,
}

/// Collect simple `<!ENTITY name "value">` declarations across all menu files.
/// The first declaration wins; parameter entities (`<!ENTITY % ...>`) are ignored.
pub fn collect_entities(files: &[&str]) -> BTreeMap<String, String> {
    let mut entities = BTreeMap::new();
    for file in files {
        let c: Vec<char> = file.chars().collect();
        let mut i = 0;
        while i < c.len() {
            if let Some(end) = opaque_end(&c, i) { i = end; continue; }
            if has(&c, i, "<!ENTITY") && c.get(i + 8).is_some_and(|x| x.is_whitespace()) {
                if let Some((name, value, end)) = parse_entity_decl(&c, i) {
                    entities.entry(name).or_insert(value);
                    i = end;
                    continue;
                }
            }
            i += 1;
        }
    }
    entities
}

/// Repair a file using declarations collected from the complete menu-file set.
/// Unknown named references remain visible and are counted in the report.
pub fn sanitize(input: &str, entities: &BTreeMap<String, String>) -> (String, FixReport) {
    let (markup, mut report) = repair_markup(input);
    let (text, replaced, unresolved) = replace_entities(&markup, entities);
    report.entities_replaced = replaced;
    report.entities_unresolved = unresolved;
    (text, report)
}

fn repair_markup(input: &str) -> (String, FixReport) {
    let c: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len() + 32);
    let mut report = FixReport::default();
    let mut open: Vec<String> = Vec::new();
    let mut i = 0;
    while i < c.len() {
        if c[i] != '<' { out.push(c[i]); i += 1; continue; }
        if let Some(end) = opaque_end(&c, i) {
            push_range(&mut out, &c, i, end); i = end; continue;
        }
        // ENTITY declarations are gathered globally and removed from standalone files.
        if has(&c, i, "<!ENTITY") && c.get(i + 8).is_some_and(|x| x.is_whitespace()) {
            i = declaration_end(&c, i); continue;
        }
        if has(&c, i, "<!") {
            let end = declaration_end(&c, i);
            push_range(&mut out, &c, i, end); i = end; continue;
        }
        let closing = c.get(i + 1) == Some(&'/');
        let name_start = i + if closing { 2 } else { 1 };
        if !c.get(name_start).is_some_and(|x| is_name_start(*x)) {
            out.push_str("&lt;"); report.escaped_lt += 1; i += 1; continue;
        }
        let Some(end) = tag_end(&c, i) else {
            out.push_str("&lt;"); report.escaped_lt += 1; i += 1; continue;
        };
        let name_end = scan_name(&c, name_start);
        let name: String = c[name_start..name_end].iter().collect();
        if closing {
            // Close trailing custom traits immediately before their parent.
            if let Some(parent) = open.iter().rposition(|n| n == &name) {
                while open.len() > parent + 1 && open.last().is_some_and(|n| n.starts_with('_')) {
                    let n = open.pop().expect("non-empty stack");
                    out.push_str("</"); out.push_str(&n); out.push('>');
                    report.implicit_closes += 1;
                }
                open.truncate(parent);
            }
            push_range(&mut out, &c, i, end);
        } else {
            let raw: String = c[i..end].iter().collect();
            let (fixed, count) = quote_bare_attributes(&raw);
            let self_closing = fixed.strip_suffix('>').is_some_and(|s| s.trim_end().ends_with('/'));
            out.push_str(&fixed);
            report.quoted_attrs += count;
            if !self_closing { open.push(name); }
        }
        i = end;
    }
    // At EOF, close only trailing custom traits; do not invent ordinary end tags.
    while open.last().is_some_and(|n| n.starts_with('_')) {
        let n = open.pop().expect("non-empty stack");
        out.push_str("</"); out.push_str(&n); out.push('>');
        report.implicit_closes += 1;
    }
    (out, report)
}

fn quote_bare_attributes(tag: &str) -> (String, u32) {
    let c: Vec<char> = tag.chars().collect();
    if c.first() != Some(&'<') { return (tag.to_owned(), 0); }
    let mut out = String::with_capacity(tag.len() + 16);
    let (mut i, mut count) = (1, 0);
    out.push('<');
    while i < c.len() && !c[i].is_whitespace() && !matches!(c[i], '/' | '>') {
        out.push(c[i]); i += 1;
    }
    while i < c.len() {
        if c[i].is_whitespace() || matches!(c[i], '/' | '>') {
            out.push(c[i]); i += 1; continue;
        }
        let start = i;
        while i < c.len() && !c[i].is_whitespace() && !matches!(c[i], '=' | '/' | '>') { i += 1; }
        if i == start { out.push(c[i]); i += 1; continue; }
        out.extend(c[start..i].iter());
        while i < c.len() && c[i].is_whitespace() { out.push(c[i]); i += 1; }
        if i == c.len() || c[i] != '=' { continue; }
        out.push('='); i += 1;
        while i < c.len() && c[i].is_whitespace() { out.push(c[i]); i += 1; }
        if i < c.len() && matches!(c[i], '\'' | '"') {
            let q = c[i]; out.push(q); i += 1;
            while i < c.len() { let ch = c[i]; out.push(ch); i += 1; if ch == q { break; } }
        } else {
            let start = i;
            while i < c.len() && !c[i].is_whitespace() && !matches!(c[i], '/' | '>') { i += 1; }
            out.push('"');
            for ch in &c[start..i] { if *ch == '"' { out.push_str("&quot;"); } else { out.push(*ch); } }
            out.push('"'); count += 1;
        }
    }
    (out, count)
}

fn replace_entities(input: &str, entities: &BTreeMap<String, String>) -> (String, u32, u32) {
    let c: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let (mut i, mut replaced, mut unresolved) = (0, 0, 0);
    while i < c.len() {
        if let Some(end) = opaque_end(&c, i) { push_range(&mut out, &c, i, end); i = end; continue; }
        if c[i] == '<' && has(&c, i, "<!") {
            let end = declaration_end(&c, i); push_range(&mut out, &c, i, end); i = end; continue;
        }
        if c[i] != '&' { out.push(c[i]); i += 1; continue; }
        // Engine string-table references are symbolic tokens, not entity names.
        if has(&c, i, "&-s") {
            if let Some(p) = c[i + 3..].iter().position(|x| *x == ';') {
                let end = i + 4 + p; push_range(&mut out, &c, i, end); i = end; continue;
            }
        }
        let start = i + 1;
        if !c.get(start).is_some_and(|x| is_name_start(*x)) { out.push('&'); i += 1; continue; }
        let end_name = scan_name(&c, start);
        if c.get(end_name) != Some(&';') { out.push('&'); i += 1; continue; }
        let name: String = c[start..end_name].iter().collect();
        let end = end_name + 1;
        match name.as_str() {
            "amp" | "lt" | "gt" | "apos" | "quot" => push_range(&mut out, &c, i, end),
            _ => if let Some(value) = entities.get(&name) {
                out.push_str(value); replaced += 1;
            } else {
                push_range(&mut out, &c, i, end); unresolved += 1;
            },
        }
        i = end;
    }
    (out, replaced, unresolved)
}

fn parse_entity_decl(c: &[char], start: usize) -> Option<(String, String, usize)> {
    let mut i = start + 8;
    skip_ws(c, &mut i);
    if c.get(i) == Some(&'%') { return None; }
    let name_start = i;
    if !c.get(i).is_some_and(|x| is_name_start(*x)) { return None; }
    i = scan_name(c, i);
    let name: String = c[name_start..i].iter().collect();
    skip_ws(c, &mut i);
    let quote = *c.get(i)?;
    if !matches!(quote, '\'' | '"') { return None; }
    i += 1;
    let value_start = i;
    while i < c.len() && c[i] != quote { i += 1; }
    if i == c.len() { return None; }
    let value: String = c[value_start..i].iter().collect();
    Some((name, value, declaration_end(c, start).max(i + 1)))
}

fn opaque_end(c: &[char], i: usize) -> Option<usize> {
    let (from, marker) = if has(c, i, "<!--") { (i + 4, "-->") }
        else if has(c, i, "<![CDATA[") { (i + 9, "]]>") }
        else if has(c, i, "<?") { (i + 2, "?>") }
        else { return None; };
    Some(find_seq(c, from, marker).map_or(c.len(), |p| p + marker.chars().count()))
}

fn declaration_end(c: &[char], start: usize) -> usize {
    let (mut quote, mut depth, mut i) = (None, 0u32, start + 2);
    while i < c.len() {
        let ch = c[i];
        if let Some(q) = quote { if ch == q { quote = None; } }
        else { match ch {
            '\'' | '"' => quote = Some(ch), '[' => depth += 1,
            ']' => depth = depth.saturating_sub(1), '>' if depth == 0 => return i + 1,
            _ => {}
        }}
        i += 1;
    }
    c.len()
}

fn tag_end(c: &[char], start: usize) -> Option<usize> {
    let (mut quote, mut i) = (None, start + 1);
    while i < c.len() {
        let ch = c[i];
        if let Some(q) = quote { if ch == q { quote = None; } }
        else if matches!(ch, '\'' | '"') { quote = Some(ch); }
        else if ch == '>' { return Some(i + 1); }
        i += 1;
    }
    None
}

fn scan_name(c: &[char], mut i: usize) -> usize {
    while i < c.len() && is_name_char(c[i]) { i += 1; }
    i
}
fn is_name_start(ch: char) -> bool {
    ch == '_' || ch == ':' || ch.is_ascii_alphabetic() || (!ch.is_ascii() && ch.is_alphabetic())
}
fn is_name_char(ch: char) -> bool {
    is_name_start(ch) || ch.is_ascii_digit() || matches!(ch, '-' | '.') || (!ch.is_ascii() && ch.is_numeric())
}
fn skip_ws(c: &[char], i: &mut usize) { while *i < c.len() && c[*i].is_whitespace() { *i += 1; } }
fn has(c: &[char], i: usize, s: &str) -> bool {
    let n: Vec<char> = s.chars().collect(); i + n.len() <= c.len() && c[i..i + n.len()] == n[..]
}
fn find_seq(c: &[char], from: usize, s: &str) -> Option<usize> {
    let n: Vec<char> = s.chars().collect();
    if n.is_empty() { return Some(from); }
    (from..=c.len().saturating_sub(n.len())).find(|&i| c[i..i + n.len()] == n[..])
}
fn push_range(out: &mut String, c: &[char], start: usize, end: usize) { out.extend(c[start..end].iter()); }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closes_underscore_trait_before_parent_and_at_eof() {
        let (out, r) = sanitize("<menu><_IsLoadMenu>true</menu><_FileTrait>1", &BTreeMap::new());
        assert_eq!(out, "<menu><_IsLoadMenu>true</_IsLoadMenu></menu><_FileTrait>1</_FileTrait>");
        assert_eq!(r.implicit_closes, 2);
    }

    #[test]
    fn quotes_bare_attributes() {
        let (out, r) = sanitize("<menu visible=true count=12 name=Main/>", &BTreeMap::new());
        assert_eq!(out, "<menu visible=\"true\" count=\"12\" name=\"Main\"/>");
        assert_eq!(r.quoted_attrs, 3);
    }

    #[test]
    fn escapes_stray_less_than() {
        let (out, r) = sanitize("<menu>3 < 4 and <= 5; <2</menu>", &BTreeMap::new());
        assert_eq!(out, "<menu>3 &lt; 4 and &lt;= 5; &lt;2</menu>");
        assert_eq!(r.escaped_lt, 3);
    }

    #[test]
    fn collects_and_replaces_entities_but_keeps_game_strings() {
        let files = ["<!ENTITY yes \"ready\">", "<!ENTITY other 'value'>"];
        let map = collect_entities(&files);
        assert_eq!(map.get("yes").map(String::as_str), Some("ready"));
        assert_eq!(map.get("other").map(String::as_str), Some("value"));
        let (out, r) = sanitize("<text>&yes; &missing; &-sConfirm;</text>", &map);
        assert_eq!(out, "<text>ready &missing; &-sConfirm;</text>");
        assert_eq!((r.entities_replaced, r.entities_unresolved), (1, 1));
    }

    #[test]
    fn ignores_comments_and_cdata() {
        let input = "<!ENTITY x \"X\"><root><!-- <bad> &x; --><![CDATA[<raw>&x;]]><v>&x;</v></root>";
        let (out, r) = sanitize(input, &BTreeMap::from([("x".to_owned(), "ok".to_owned())]));
        assert_eq!(out, "<root><!-- <bad> &x; --><![CDATA[<raw>&x;]]><v>ok</v></root>");
        assert_eq!(r.entities_replaced, 1);
    }
}
