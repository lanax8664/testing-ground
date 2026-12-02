//! Dependency-free reader and inventory report for Fallout: New Vegas menu XML.
//!
//! This is a baker-side parser only. It preserves the XML tree and identifies
//! tile/object elements, traits, operators, includes, and named entities. It
//! does not evaluate traits/operators, expand templates, or splice includes.
//!
//! The parser accepts the menu-file dialect used by the game rather than
//! requiring well-formed single-root XML: top-level fragments are wrapped in
//! an implicit `#fragment` node when needed, mismatched end tags close through
//! the nearest matching ancestor, stray end tags are ignored, and malformed
//! `<` / `&` characters are retained as text with diagnostics.
//!
//! Integration from `fnv-bake`'s `menus` subcommand:
//!
//! ```ignore
//! let archive_menu_paths = /* collect `menus\\*.xml` paths from each
//!     `bsa::Archive` using that crate's public entry iterator */;
//! let report = menus::build_report(
//!     data_dir,
//!     archive_menu_paths,
//!     |path| archives.read(path),
//!     Some("menus\\main\\hud_main_menu.xml"),
//! )?;
//! print!("{report}");
//! ```
//!
//! The archive-path iterator is an explicit input because the `ArchiveSet`
//! contract exposes `read()` and its archive collection, but the exact public
//! entry-iteration method of the project's `bsa::Archive` is not part of this
//! module's interface. The caller should feed paths from that API rather than
//! hard-code a list of vanilla menu filenames. `ArchiveSet::read` remains the
//! source of bytes and applies the project's loose/mod overlay precedence.
//!
//! XML dialect references used while defining the recognizers:
//! GECK Wiki, “Tutorial: Understanding XML”, “Mathematical UI directives”,
//! “Condition UI directives”, “Src”, and “Hardcoded UI Shortcuts”. The
//! recognizers are deliberately permissive: unknown element names are retained
//! as traits/unknown nodes rather than discarded.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as FmtWrite;
use std::fs;
use std::path::Path;

const MAX_XML_DEPTH: usize = 256;

/// The XML nodes which create a Gamebryo/Bethesda UI tile/object.
const TILE_TAGS: &[&str] = &[
    "rect", "image", "text", "nif", "menu", "hotrect", "window", "radial", "template",
];

/// Vanilla UI operator tags documented by GECK, plus operators documented by UIO.
const OPERATOR_TAGS: &[&str] = &[
    "copy", "add", "sub", "mul", "mult", "div", "min", "max", "abs", "ceil",
    "floor", "round", "mod", "rand", "and", "or", "not", "eq", "neq", "lt",
    "gt", "lte", "gte", "onlyif", "onlyifnot", "sqrt", "pow", "sin", "cos",
    "tan", "asin", "acos", "atan", "log", "land", "lor", "shl", "shr", "bt",
    "recipr", "neg",
];

/// A parsed element. `text` concatenates direct character-data segments in
/// source order; child element order and attribute order are preserved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlNode {
    pub name: String,
    pub attributes: Vec<(String, String)>,
    pub text: String,
    pub children: Vec<XmlNode>,
}

impl XmlNode {
    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
    }

    pub fn name_attribute(&self) -> Option<&str> { self.attribute("name") }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlWarning {
    pub offset: usize,
    pub kind: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlDocument {
    /// A single top-level element remains the root for backward compatibility.
    /// Multiple top-level elements are held by an implicit `#fragment` node.
    pub root: XmlNode,
    pub comment_count: usize,
    pub unresolved_entities: BTreeSet<String>,
    pub warnings: Vec<XmlWarning>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlError {
    pub offset: usize,
    pub message: String,
}

impl std::fmt::Display for XmlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "XML error at byte {}: {}", self.offset, self.message)
    }
}
impl std::error::Error for XmlError {}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MenuStats {
    pub tile_count: usize,
    pub trait_count: usize,
    pub operator_kinds: BTreeSet<String>,
    pub includes: Vec<String>,
    pub unresolved_includes: Vec<String>,
    pub unresolved_entities: BTreeSet<String>,
    pub comment_count: usize,
    pub unknown_element_kinds: BTreeSet<String>,
    /// Number of tolerant-parser diagnostics, grouped by stable warning kind.
    pub warnings_by_kind: BTreeMap<String, usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuFileReport {
    pub path: String,
    pub source: String,
    pub stats: MenuStats,
    pub parse_error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MenusReport {
    pub files: Vec<MenuFileReport>,
    pub dump_path: Option<String>,
    pub dump_tree: Option<String>,
}

/// Parse a menu file using the game's permissive XML-fragment dialect.
///
/// If the file contains exactly one top-level element, that element is returned
/// directly, preserving the original parser API used by `menu_eval.rs`. If it
/// contains multiple top-level elements, they are wrapped in `#fragment`.
pub fn parse_document(input: &str) -> Result<XmlDocument, XmlError> {
    let mut parser = Parser::new(input);
    parser.skip_bom();
    let mut roots = Vec::new();
    let mut root_text = String::new();

    loop {
        parser.skip_ws();
        if parser.eof() { break; }

        if parser.starts(b"<!--") {
            parser.skip_comment()?;
        } else if parser.starts(b"<?") {
            parser.skip_processing_instruction()?;
        } else if parser.starts_case_insensitive(b"<!DOCTYPE") {
            parser.skip_doctype()?;
        } else if parser.starts(b"</") {
            parser.skip_stray_end_tag()?;
        } else if parser.starts(b"<![CDATA[") {
            parser.pos += 9;
            let start = parser.pos;
            let Some(rel) = find_bytes(&parser.bytes[start..], b"]]>") else {
                return Err(parser.error("unterminated CDATA section"));
            };
            root_text.push_str(&parser.input[start..start + rel]);
            parser.pos = start + rel + 3;
        } else if parser.starts(b"<") {
            if parser.next_is_name_byte() {
                let mut stack = Vec::new();
                let (node, unmatched_ancestor_close) = parser.parse_element(0, &mut stack)?;
                debug_assert!(unmatched_ancestor_close.is_none());
                roots.push(node);
            } else {
                let offset = parser.pos;
                root_text.push('<');
                parser.pos += 1;
                parser.warn(offset, "literal_lt", "'<' not followed by a menu element-name character was retained as text");
            }
        } else {
            let start = parser.pos;
            while !parser.eof() && !parser.starts(b"<") { parser.pos += 1; }
            let raw = parser.input[start..parser.pos].to_owned();
            root_text.push_str(&parser.decode_entities(&raw, start));
        }
    }

    let root = if roots.len() == 1 && root_text.trim().is_empty() {
        roots.pop().unwrap()
    } else {
        XmlNode { name: "#fragment".to_owned(), attributes: Vec::new(), text: root_text, children: roots }
    };

    Ok(XmlDocument {
        root,
        comment_count: parser.comment_count,
        unresolved_entities: parser.unresolved_entities,
        warnings: parser.warnings,
    })
}

struct Parser<'a> {
    input: &'a str,
    bytes: &'a [u8],
    pos: usize,
    comment_count: usize,
    unresolved_entities: BTreeSet<String>,
    declared_entities: BTreeMap<String, String>,
    warnings: Vec<XmlWarning>,
}

impl<'a> Parser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            input,
            bytes: input.as_bytes(),
            pos: 0,
            comment_count: 0,
            unresolved_entities: BTreeSet::new(),
            declared_entities: BTreeMap::new(),
            warnings: Vec::new(),
        }
    }

    fn eof(&self) -> bool { self.pos >= self.bytes.len() }

    fn error(&self, message: impl Into<String>) -> XmlError {
        XmlError { offset: self.pos, message: message.into() }
    }

    fn warn(&mut self, offset: usize, kind: &str, message: impl Into<String>) {
        self.warnings.push(XmlWarning { offset, kind: kind.to_owned(), message: message.into() });
    }

    fn starts(&self, value: &[u8]) -> bool {
        self.bytes.get(self.pos..self.pos.saturating_add(value.len())) == Some(value)
    }

    fn starts_case_insensitive(&self, value: &[u8]) -> bool {
        self.bytes.get(self.pos..self.pos.saturating_add(value.len()))
            .is_some_and(|got| got.eq_ignore_ascii_case(value))
    }

    fn next_is_name_byte(&self) -> bool {
        self.bytes.get(self.pos + 1).copied().is_some_and(is_name_byte)
    }

    fn skip_bom(&mut self) {
        if self.bytes.starts_with(&[0xef, 0xbb, 0xbf]) { self.pos = 3; }
    }

    fn skip_ws(&mut self) {
        while self.bytes.get(self.pos).is_some_and(|b| b.is_ascii_whitespace()) { self.pos += 1; }
    }

    fn skip_comment(&mut self) -> Result<(), XmlError> {
        if !self.starts(b"<!--") { return Err(self.error("expected comment")); }
        self.pos += 4;
        let Some(rel) = find_bytes(&self.bytes[self.pos..], b"-->") else {
            return Err(self.error("unterminated comment"));
        };
        self.pos += rel + 3;
        self.comment_count += 1;
        Ok(())
    }

    fn skip_processing_instruction(&mut self) -> Result<(), XmlError> {
        self.pos += 2;
        let Some(rel) = find_bytes(&self.bytes[self.pos..], b"?>") else {
            return Err(self.error("unterminated processing instruction"));
        };
        self.pos += rel + 2;
        Ok(())
    }

    fn skip_doctype(&mut self) -> Result<(), XmlError> {
        self.pos += 9; // <!DOCTYPE
        let mut quote = None;
        let mut subset_depth = 0usize;
        let start = self.pos;
        while let Some(&b) = self.bytes.get(self.pos) {
            if let Some(q) = quote {
                if b == q { quote = None; }
            } else {
                match b {
                    b'\'' | b'"' => quote = Some(b),
                    b'[' => subset_depth += 1,
                    b']' => subset_depth = subset_depth.saturating_sub(1),
                    b'>' if subset_depth == 0 => {
                        let dtd = &self.input[start..self.pos];
                        self.collect_internal_entities(dtd);
                        self.pos += 1;
                        return Ok(());
                    }
                    _ => {}
                }
            }
            self.pos += 1;
        }
        Err(self.error("unterminated DOCTYPE"))
    }

    fn collect_internal_entities(&mut self, dtd: &str) {
        let bytes = dtd.as_bytes();
        let mut p = 0usize;
        while p < bytes.len() {
            let Some(rel) = find_bytes(&bytes[p..], b"<!ENTITY") else { break; };
            p += rel + 8;
            while bytes.get(p).is_some_and(|b| b.is_ascii_whitespace()) { p += 1; }
            if bytes.get(p) == Some(&b'%') {
                if let Some(end) = bytes[p..].iter().position(|b| *b == b'>') { p += end + 1; }
                continue;
            }
            let name_start = p;
            while bytes.get(p).is_some_and(|b| is_name_byte(*b)) { p += 1; }
            if name_start == p { continue; }
            let name = String::from_utf8_lossy(&bytes[name_start..p]).into_owned();
            while bytes.get(p).is_some_and(|b| b.is_ascii_whitespace()) { p += 1; }
            let q = match bytes.get(p).copied() {
                Some(q @ (b'\'' | b'"')) => q,
                _ => {
                    if let Some(end) = bytes[p..].iter().position(|b| *b == b'>') { p += end + 1; }
                    continue;
                }
            };
            p += 1;
            let value_start = p;
            while bytes.get(p).is_some_and(|b| *b != q) { p += 1; }
            if p < bytes.len() {
                self.declared_entities.insert(name, String::from_utf8_lossy(&bytes[value_start..p]).into_owned());
                p += 1;
            }
        }
    }

    /// Consume an unexpected end tag at fragment level. It has no matching
    /// open element, so it is ignored with a diagnostic rather than fatal.
    fn skip_stray_end_tag(&mut self) -> Result<(), XmlError> {
        let start = self.pos;
        self.pos += 2;
        let name_start = self.pos;
        while self.bytes.get(self.pos).is_some_and(|b| is_name_byte(*b)) { self.pos += 1; }
        if name_start == self.pos {
            while !self.eof() && !self.starts(b">") { self.pos += 1; }
        } else {
            self.skip_ws();
            if !self.starts(b">") {
                while !self.eof() && !self.starts(b">") { self.pos += 1; }
            }
        }
        if self.starts(b">") { self.pos += 1; }
        else { return Err(self.error("unterminated stray end tag")); }
        let name = String::from_utf8_lossy(&self.bytes[name_start..self.pos.saturating_sub(1)]).trim().to_owned();
        self.warn(start, "stray_end_tag", format!("ignored end tag </{}> with no matching open element", name));
        Ok(())
    }

    /// Parse one element. If a closing tag names an ancestor, the current
    /// element is implicitly closed and that closing tag is propagated upward
    /// until its matching open element consumes it.
    fn parse_element(
        &mut self,
        depth: usize,
        stack: &mut Vec<String>,
    ) -> Result<(XmlNode, Option<String>), XmlError> {
        if depth >= MAX_XML_DEPTH { return Err(self.error("XML nesting limit exceeded")); }
        if !self.starts(b"<") || self.starts(b"</") || !self.next_is_name_byte() {
            return Err(self.error("expected start element"));
        }
        let element_offset = self.pos;
        self.pos += 1;
        let name = self.parse_name()?;
        let mut attributes = Vec::new();
        loop {
            self.skip_ws();
            if self.starts(b"/>") {
                self.pos += 2;
                return Ok((XmlNode { name, attributes, text: String::new(), children: Vec::new() }, None));
            }
            if self.starts(b">") { self.pos += 1; break; }
            let key = self.parse_name()?;
            self.skip_ws();
            if !self.starts(b"=") { return Err(self.error("expected '=' after attribute name")); }
            self.pos += 1;
            self.skip_ws();
            let quote = *self.bytes.get(self.pos).ok_or_else(|| self.error("missing attribute value"))?;
            if quote != b'\'' && quote != b'"' { return Err(self.error("attribute value must be quoted")); }
            self.pos += 1;
            let start = self.pos;
            while self.bytes.get(self.pos).is_some_and(|b| *b != quote) { self.pos += 1; }
            if self.pos >= self.bytes.len() { return Err(self.error("unterminated attribute value")); }
            let raw = self.input[start..self.pos].to_owned();
            let value = self.decode_entities(&raw, start);
            self.pos += 1;
            attributes.push((key, value));
        }

        stack.push(name.clone());
        let mut text = String::new();
        let mut children = Vec::new();
        loop {
            if self.eof() { return Err(self.error(format!("unterminated <{name}> element"))); }

            if self.starts(b"</") {
                let close_offset = self.pos;
                self.pos += 2;
                let close = self.parse_name()?;
                self.skip_ws();
                if !self.starts(b">") { return Err(self.error("expected '>' at end tag")); }
                self.pos += 1;
                if close == name {
                    stack.pop();
                    break;
                }
                if stack.len() >= 2 && stack[..stack.len() - 1].iter().any(|open| open == &close) {
                    self.warn(close_offset, "mismatched_end_tag", format!("</{close}> implicitly closed <{name}> and intervening elements"));
                    stack.pop();
                    return Ok((XmlNode { name, attributes, text, children }, Some(close)));
                }
                self.warn(close_offset, "stray_end_tag", format!("ignored end tag </{close}> inside <{name}>"));
                continue;
            }

            if self.starts(b"<!--") {
                self.skip_comment()?;
            } else if self.starts(b"<![CDATA[") {
                self.pos += 9;
                let start = self.pos;
                let Some(rel) = find_bytes(&self.bytes[start..], b"]]>") else {
                    return Err(self.error("unterminated CDATA section"));
                };
                text.push_str(&self.input[start..start + rel]);
                self.pos = start + rel + 3;
            } else if self.starts(b"<?") {
                self.skip_processing_instruction()?;
            } else if self.starts(b"<") {
                if self.next_is_name_byte() {
                    let (child, close_ancestor) = self.parse_element(depth + 1, stack)?;
                    children.push(child);
                    if let Some(close) = close_ancestor {
                        if close == name {
                            stack.pop();
                            return Ok((XmlNode { name, attributes, text, children }, None));
                        }
                        stack.pop();
                        return Ok((XmlNode { name, attributes, text, children }, Some(close)));
                    }
                } else {
                    let offset = self.pos;
                    text.push('<');
                    self.pos += 1;
                    self.warn(offset, "literal_lt", "'<' not followed by a menu element-name character was retained as text");
                }
            } else {
                let start = self.pos;
                while !self.eof() && !self.starts(b"<") { self.pos += 1; }
                let raw = self.input[start..self.pos].to_owned();
                text.push_str(&self.decode_entities(&raw, start));
            }
        }

        let _ = element_offset;
        Ok((XmlNode { name, attributes, text, children }, None))
    }

    fn parse_name(&mut self) -> Result<String, XmlError> {
        let start = self.pos;
        while self.bytes.get(self.pos).is_some_and(|b| is_name_byte(*b)) { self.pos += 1; }
        if start == self.pos { return Err(self.error("expected XML name")); }
        Ok(self.input[start..self.pos].to_owned())
    }

    fn decode_entities(&mut self, raw: &str, base_offset: usize) -> String {
        let mut out = String::with_capacity(raw.len());
        let bytes = raw.as_bytes();
        let mut p = 0usize;
        while p < bytes.len() {
            if bytes[p] != b'&' {
                let start = p;
                while p < bytes.len() && bytes[p] != b'&' { p += 1; }
                out.push_str(&raw[start..p]);
                continue;
            }

            let amp = p;
            let token_start = p + 1;
            let mut end = token_start;
            if bytes.get(token_start) == Some(&b'#') {
                end += 1;
                if matches!(bytes.get(end), Some(b'x' | b'X')) {
                    end += 1;
                    while bytes.get(end).is_some_and(|b| b.is_ascii_hexdigit()) { end += 1; }
                } else {
                    while bytes.get(end).is_some_and(|b| b.is_ascii_digit()) { end += 1; }
                }
            } else {
                while bytes.get(end).is_some_and(|b| is_name_byte(*b)) { end += 1; }
            }

            let syntactically_named = end > token_start
                && (bytes.get(token_start) != Some(&b'#') || {
                    let digits_start = if matches!(bytes.get(token_start + 1), Some(b'x' | b'X')) { token_start + 2 } else { token_start + 1 };
                    end > digits_start
                });
            if !syntactically_named || bytes.get(end) != Some(&b';') {
                out.push('&');
                p += 1;
                self.warn(base_offset + amp, "literal_ampersand", "'&' not forming a complete entity reference was retained as text");
                continue;
            }

            let name = &raw[token_start..end];
            p = end + 1;
            match decode_entity(name, &self.declared_entities) {
                Some(value) => out.push_str(&value),
                None => {
                    self.unresolved_entities.insert(name.to_owned());
                    self.warn(base_offset + amp, "unresolved_entity", format!("unresolved entity '&{name};' was retained as text"));
                    out.push_str(&raw[amp..p]);
                }
            }
        }
        out
    }
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

/// The engine's tag-name dialect accepts ASCII alphanumerics plus `_ : - .`
/// and UTF-8 bytes. Digits are intentionally accepted at the first position.
fn is_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b':' | b'-' | b'.' | 0x80..=0xff)
}

fn decode_entity(name: &str, declared: &BTreeMap<String, String>) -> Option<String> {
    let known = match name {
        "amp" => Some("&"), "lt" => Some("<"), "gt" => Some(">"),
        "quot" => Some("\""), "apos" => Some("'"), _ => None,
    };
    if let Some(value) = known { return Some(value.to_owned()); }
    if let Some(hex) = name.strip_prefix("#x").or_else(|| name.strip_prefix("#X")) {
        return u32::from_str_radix(hex, 16).ok().and_then(char::from_u32).map(|c| c.to_string());
    }
    if let Some(decimal) = name.strip_prefix('#') {
        return decimal.parse::<u32>().ok().and_then(char::from_u32).map(|c| c.to_string());
    }
    if let Some(value) = known_fnv_entity(name) { return Some(value.to_owned()); }
    declared.get(name).cloned()
}

/// Values from GECK's documented hardcoded UI shortcut table. The `0/1`
/// shortcuts are represented as `"0/1"` because their value depends on runtime
/// controller/screen state; this parser never evaluates them.
fn known_fnv_entity(name: &str) -> Option<&'static str> {
    let n = name.to_ascii_lowercase();
    Some(match n.as_str() {
        "nosound" | "scale" | "uselocalcolor" | "generic" => "-1",
        "false" | "console" | "nosystemcolor" => "0",
        "xbox" | "xenon" | "widescreen" => "0/1",
        "left" | "hudmain" | "true" | "highdef" => "1",
        "hudalt" | "center" => "2", "terminal" => "3", "right" | "pipboy" => "4",
        "up" | "mainmenu" => "5", "down" | "system" => "6",
        "default_accept" | "xbuttona" => "9", "xbuttonb" => "10", "xbuttonx" => "11",
        "xbuttony" => "12", "xbuttonlt" => "13", "xbuttonrt" => "14",
        "xbuttonlb" => "15", "xbuttonrb" => "16", "xbuttonl" | "xbuttonls" => "17",
        "xbuttonr" | "xbuttonrs" => "18", "click_past" => "101", "no_click_past" => "102",
        "mixed_menu" => "103", "glow_branch" => "110", "noglow_branch" => "111",
        "pipboymenu" => "112", "messagemenu" => "1001", "inventorymenu" => "1002",
        "statsmenu" => "1003", "hudmainmenu" => "1004", "loadingmenu" => "1007",
        "containermenu" => "1008", "dialogmenu" => "1009", "sleepwaitmenu" => "1012",
        "startmenu" => "1013", "lockpickmenu" => "1014", "quantitymenu" => "1016",
        "audiomenu" => "1017", "videomenu" => "1018", "gameplaymenu" => "1020",
        "mapmenu" => "1023", "bookmenu" => "1026", "levelupmenu" => "1027",
        "repairmenu" => "1035", "racesexmenu" => "1036", "creditsmenu" => "1047",
        "chargenmenu" => "1048", "texteditmenu" => "1051", "bartermenu" => "1053",
        "surgerymenu" => "1054", "hackingmenu" => "1055", "vatsmenu" => "1056",
        "computersmenu" => "1057", "repairservicesmenu" => "1058", "tutorialmenu" => "1059",
        "specialbookmenu" => "1060", "itemmodmenu" => "1061", "lovetestermenu" => "1074",
        "companionwheelmenu" => "1075", "traitselectmenu" => "1076", "recipemenu" => "1077",
        "slotmachinemenu" => "1080", "blackjackmenu" => "1081", "roulettemenu" => "1082",
        "caravanmenu" => "1083", "traitmenu" => "1084", "does_not_stack" => "6008",
        _ => return None,
    })
}

fn is_tile(name: &str) -> bool { TILE_TAGS.contains(&name.to_ascii_lowercase().as_str()) }
fn is_operator(name: &str) -> bool { OPERATOR_TAGS.contains(&name.to_ascii_lowercase().as_str()) }

fn collect_stats(node: &XmlNode, stats: &mut MenuStats, is_root: bool) {
    let lower = node.name.to_ascii_lowercase();
    if is_tile(&lower) {
        stats.tile_count += 1;
    } else if lower == "include" {
        if let Some(src) = node.attribute("src") { stats.includes.push(src.to_owned()); }
    } else if is_operator(&lower) {
        stats.operator_kinds.insert(lower);
    } else if !is_root && lower != "#fragment" {
        stats.trait_count += 1;
        if !is_known_trait_or_xml_tag(&lower) { stats.unknown_element_kinds.insert(lower); }
    }
    for child in &node.children { collect_stats(child, stats, false); }
}

fn is_known_trait_or_xml_tag(name: &str) -> bool {
    const TRAITS: &[&str] = &[
        "x", "y", "width", "height", "visible", "alpha", "depth", "filename", "string",
        "font", "justify", "id", "class", "stackingtype", "menufade", "locus", "target",
        "tile", "clips", "clipwindow", "systemcolor", "cropx", "cropy", "texatlas",
        "red", "green", "blue", "wrapwidth", "wraplines", "wraplimit", "animation",
        "clicksound", "mouseoversound", "mouseover", "clicked", "actionclicked",
        "actionclickedright", "actionhover", "shiftclicked", "wheelable", "wheelmoved",
        "dragx", "dragy", "dragoffsetx", "dragoffsety", "dragstartx", "dragstarty",
        "draggable", "disablefade", "explorefade", "filewidth", "fileheight", "rotation",
        "zoom", "resolutionconverter", "repeatvertical", "repeathorizontal", "linecount",
        "linegap", "pagenum", "pagecount", "childcount", "listindex", "input", "ref",
        "trait", "user1", "user2", "user3", "user4", "user5", "user6", "user7",
        "user8", "user9", "user10", "user11", "user12", "user13", "user14", "user15",
        "user16", "user17", "user18", "user19", "user20", "user21", "user22", "user23",
        "user24", "user25", "user26", "user27", "user28", "user29", "user30", "user31",
        "user32", "user33", "user34", "user35", "user36", "user37", "user38", "user39",
        "user40", "user41", "user42", "user43", "user44", "user45", "user46", "user47",
        "user48", "user49", "user50",
    ];
    TRAITS.contains(&name) || name.starts_with('_')
}

fn collect_entity_refs(node: &XmlNode, out: &mut BTreeSet<String>) {
    for value in node.attributes.iter().map(|(_, v)| v).chain(std::iter::once(&node.text)) {
        collect_entity_names(value, out);
    }
    for child in &node.children { collect_entity_refs(child, out); }
}

fn collect_entity_names(text: &str, out: &mut BTreeSet<String>) {
    let bytes = text.as_bytes();
    let mut p = 0usize;
    while p < bytes.len() {
        if bytes[p] != b'&' { p += 1; continue; }
        let Some(rel) = bytes[p + 1..].iter().position(|b| *b == b';') else { p += 1; continue; };
        let end = p + 1 + rel;
        let name = &text[p + 1..end];
        if !name.starts_with('#') && decode_entity(name, &BTreeMap::new()).is_none() {
            out.insert(name.to_owned());
        }
        p = end + 1;
    }
}

/// Summarise a parsed document's tiles, traits, operators, includes and entities.
pub fn document_stats(document: &XmlDocument) -> MenuStats {
    let mut stats = MenuStats::default();
    stats.comment_count = document.comment_count;
    collect_stats(&document.root, &mut stats, true);
    stats.unresolved_entities = document.unresolved_entities.clone();
    collect_entity_refs(&document.root, &mut stats.unresolved_entities);
    for warning in &document.warnings {
        *stats.warnings_by_kind.entry(warning.kind.clone()).or_insert(0) += 1;
    }
    stats
}

/// Normalize a menu path to the lower-case, backslash-separated form expected
/// by `ArchiveSet::read`.
pub fn normalize_menu_path(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let path = path.replace('/', "\\");
    for component in path.split('\\') {
        match component { "" | "." => {}, ".." => { parts.pop(); }, p => parts.push(p) }
    }
    let joined = parts.join("\\").to_ascii_lowercase();
    if joined.starts_with("data\\") { joined[5..].to_owned() } else { joined }
}

fn is_menu_xml_path(path: &str) -> bool {
    let p = normalize_menu_path(path);
    p.starts_with("menus\\") && p.ends_with(".xml")
}

fn collect_loose_menu_paths(data_dir: &Path, out: &mut BTreeSet<String>) -> Result<(), String> {
    let menu_root = data_dir.join("menus");
    if !menu_root.exists() { return Ok(()); }
    let mut pending = vec![menu_root.clone()];
    while let Some(dir) = pending.pop() {
        let entries = fs::read_dir(&dir).map_err(|e| format!("reading {}: {e}", dir.display()))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("reading menu directory entry: {e}"))?;
            let path = entry.path();
            let ty = entry.file_type().map_err(|e| format!("stat {}: {e}", path.display()))?;
            if ty.is_dir() {
                pending.push(path);
            } else if ty.is_file() && path.extension().is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case("xml")) {
                let rel = path.strip_prefix(data_dir).map_err(|_| format!("{} is outside Data", path.display()))?;
                out.insert(normalize_menu_path(&rel.to_string_lossy()));
            }
        }
    }
    Ok(())
}

/// Build the inventory report. `archive_menu_paths` is supplied by the BSA
/// reader's archive-listing API; loose files under `<data_dir>/menus` are added
/// automatically and `read_file` chooses overlay precedence.
pub fn build_report<I, P, F>(
    data_dir: &Path,
    archive_menu_paths: I,
    mut read_file: F,
    dump_request: Option<&str>,
) -> Result<MenusReport, String>
where
    I: IntoIterator<Item = P>,
    P: AsRef<str>,
    F: FnMut(&str) -> Option<(Vec<u8>, String)>,
{
    let mut paths = BTreeSet::new();
    collect_loose_menu_paths(data_dir, &mut paths)?;
    for path in archive_menu_paths {
        let path = normalize_menu_path(path.as_ref());
        if is_menu_xml_path(&path) { paths.insert(path); }
    }

    let mut docs: BTreeMap<String, (XmlDocument, String)> = BTreeMap::new();
    let mut files = Vec::new();
    // c-094: lenient pre-pass (GPT 33-C menus_fix.rs): entities from every menu file, then sanitize each file before parsing
    let all_texts: Vec<String> = paths.iter().filter_map(|p| read_file(p).and_then(|(b, _)| String::from_utf8(b).ok())).collect();
    let all_refs: Vec<&str> = all_texts.iter().map(|s| s.as_str()).collect();
    let menu_entities = crate::menus_fix::collect_entities(&all_refs);
    for path in &paths {
        let Some((bytes, source)) = read_file(path) else {
            files.push(MenuFileReport {
                path: path.clone(), source: "unreadable".to_owned(), stats: MenuStats::default(),
                parse_error: Some("path was listed but ArchiveSet::read returned None".to_owned()),
            });
            continue;
        };
        match std::str::from_utf8(&bytes) {
            Ok(text) => match parse_document(&crate::menus_fix::sanitize(text, &menu_entities).0) {
                Ok(document) => {
                    let stats = document_stats(&document);
                    files.push(MenuFileReport { path: path.clone(), source: source.clone(), stats, parse_error: None });
                    docs.insert(path.clone(), (document, source));
                }
                Err(error) => files.push(MenuFileReport {
                    path: path.clone(), source, stats: MenuStats::default(), parse_error: Some(error.to_string()),
                }),
            },
            Err(error) => files.push(MenuFileReport {
                path: path.clone(), source, stats: MenuStats::default(),
                parse_error: Some(format!("menu XML is not UTF-8: {error}")),
            }),
        }
    }

    let known_paths: BTreeSet<String> = paths;
    for file in &mut files {
        let mut unresolved = Vec::new();
        for include in &file.stats.includes {
            let candidates = include_candidates(&file.path, include);
            let mut found = false;
            for candidate in candidates {
                if known_paths.contains(&candidate) || read_file(&candidate).is_some() {
                    found = true;
                    break;
                }
            }
            if !found { unresolved.push(include.clone()); }
        }
        file.stats.unresolved_includes = unresolved;
    }

    files.sort_by(|a, b| a.path.cmp(&b.path));
    let dump_path = select_dump_path(&files, dump_request);
    let dump_tree = dump_path.as_ref().and_then(|path| docs.get(path).map(|(doc, _)| dump_document(doc)));
    Ok(MenusReport { files, dump_path, dump_tree })
}

fn include_candidates(current_file: &str, include_src: &str) -> Vec<String> {
    let raw = normalize_menu_path(include_src);
    if raw.starts_with("menus\\") { return vec![raw]; }
    let parent = current_file.rsplit_once('\\').map(|(p, _)| p).unwrap_or("menus");
    let mut candidates = Vec::new();
    for joined in [format!("{parent}\\{raw}"), format!("menus\\{raw}"), format!("menus\\prefabs\\{raw}")] {
        let normalized = normalize_menu_path(&joined);
        if !candidates.contains(&normalized) { candidates.push(normalized); }
    }
    candidates
}

fn select_dump_path(files: &[MenuFileReport], requested: Option<&str>) -> Option<String> {
    if let Some(requested) = requested {
        let req = normalize_menu_path(requested);
        if files.iter().any(|f| f.path == req && f.parse_error.is_none()) { return Some(req); }
    }
    let preferred = [
        "menus\\main\\hud_main_menu.xml",
        "menus\\dialog\\dialog_menu.xml",
        "menus\\main\\dialog_menu.xml",
    ];
    preferred.iter().find_map(|p| files.iter().find(|f| f.path == *p && f.parse_error.is_none()).map(|f| f.path.clone()))
        .or_else(|| files.iter().find(|f| f.parse_error.is_none()).map(|f| f.path.clone()))
}

fn dump_document(document: &XmlDocument) -> String {
    let mut out = String::new();
    dump_node(&document.root, 0, true, &mut out);
    out
}

fn dump_node(node: &XmlNode, depth: usize, root: bool, out: &mut String) {
    let indent = "  ".repeat(depth);
    let name = node.name.to_ascii_lowercase();
    let kind = if is_tile(&name) { "tile" }
        else if name == "include" { "include" }
        else if is_operator(&name) { "operator" }
        else if root || name == "#fragment" { "root" }
        else if is_known_trait_or_xml_tag(&name) { "trait" }
        else { "element" };
    let _ = write!(out, "{indent}<{name}> [{kind}]");
    for (key, value) in &node.attributes { let _ = write!(out, " {key}=\"{}\"", escape_report_text(value)); }
    let text = node.text.trim();
    if !text.is_empty() { let _ = write!(out, " = \"{}\"", escape_report_text(text)); }
    out.push('\n');
    for child in &node.children { dump_node(child, depth + 1, false, out); }
}

fn escape_report_text(value: &str) -> String {
    value.replace('\\', "\\\\").replace('\n', "\\n").replace('\r', "\\r").replace('"', "\\\"")
}

/// Render a text report suitable for the `menus` subcommand. The last line
/// always gives the successful parse ratio and aggregate tolerant-parser
/// warnings by kind.
pub fn format_report(report: &MenusReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "Menu XML files: {}", report.files.len());
    let _ = writeln!(out, "PATH | SOURCE | TILES | TRAITS | OPERATORS | UNRESOLVED INCLUDES | UNRESOLVED ENTITIES");
    for file in &report.files {
        let ops = if file.stats.operator_kinds.is_empty() { "-".to_owned() }
            else { file.stats.operator_kinds.iter().cloned().collect::<Vec<_>>().join(",") };
        let includes = if file.stats.unresolved_includes.is_empty() { "-".to_owned() }
            else { file.stats.unresolved_includes.join(",") };
        let entities = if file.stats.unresolved_entities.is_empty() { "-".to_owned() }
            else { file.stats.unresolved_entities.iter().cloned().collect::<Vec<_>>().join(",") };
        let _ = writeln!(out, "{} | {} | {} | {} | {} | {} | {}", file.path, file.source,
            file.stats.tile_count, file.stats.trait_count, ops, includes, entities);
        if let Some(error) = &file.parse_error { let _ = writeln!(out, "  PARSE ERROR: {error}"); }
    }
    if let Some(path) = &report.dump_path {
        let _ = writeln!(out, "\nTile tree: {path}");
        if let Some(tree) = &report.dump_tree { out.push_str(tree); }
    }

    let parsed = report.files.iter().filter(|file| file.parse_error.is_none()).count();
    let mut warnings = BTreeMap::<String, usize>::new();
    for file in &report.files {
        for (kind, count) in &file.stats.warnings_by_kind {
            *warnings.entry(kind.clone()).or_insert(0) += count;
        }
    }
    let warning_text = if warnings.is_empty() { "none".to_owned() }
        else { warnings.iter().map(|(kind, count)| format!("{kind}={count}")).collect::<Vec<_>>().join(", ") };
    let _ = writeln!(out, "parsed {parsed} / {}, warnings by kind: {warning_text}", report.files.len());
    out
}

/// Convenience wrapper for the CLI: inventory, then return a printable report.
pub fn run_menus<I, P, F>(
    data_dir: &Path,
    archive_menu_paths: I,
    read_file: F,
    dump_request: Option<&str>,
) -> Result<String, String>
where
    I: IntoIterator<Item = P>,
    P: AsRef<str>,
    F: FnMut(&str) -> Option<(Vec<u8>, String)>,
{
    let report = build_report(data_dir, archive_menu_paths, read_file, dump_request)?;
    Ok(format_report(&report))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nested_tiles_traits_and_comments() {
        let xml = r#"<?xml version="1.0"?>
            <!-- outer -->
            <menu name="HUDMainMenu">
              <visible>&false;</visible>
              <rect name="root">
                <x>10</x>
                <!-- nested -->
                <image name="icon"><filename>Interface\\test.dds</filename></image>
              </rect>
            </menu>"#;
        let doc = parse_document(xml).unwrap();
        assert_eq!(doc.root.name, "menu");
        assert_eq!(doc.comment_count, 2);
        let stats = document_stats(&doc);
        assert_eq!(stats.tile_count, 3);
        assert_eq!(stats.trait_count, 3);
        assert!(stats.unresolved_entities.is_empty());
    }

    #[test]
    fn recognizes_operator_kinds_and_src_trait_references() {
        let xml = r#"<menu><rect name="r"><x><copy src="screen()" trait="width"/><add>4</add><mul>2</mul><onlyif><eq>1</eq></onlyif></x></rect></menu>"#;
        let doc = parse_document(xml).unwrap();
        let stats = document_stats(&doc);
        assert_eq!(stats.operator_kinds, ["add", "copy", "eq", "mul", "onlyif"].into_iter().map(str::to_owned).collect());
    }

    #[test]
    fn recognizes_builtin_entities_and_tracks_unknown_ones() {
        let xml = r#"<menu><visible>&true;</visible><justify>&center;</justify><string>&xbuttonA; &futureButton;</string></menu>"#;
        let doc = parse_document(xml).unwrap();
        assert!(doc.unresolved_entities.contains("futureButton"));
        let stats = document_stats(&doc);
        assert!(stats.unresolved_entities.contains("futureButton"));
        assert!(!stats.unresolved_entities.contains("true"));
        assert!(!stats.unresolved_entities.contains("xbuttonA"));
        assert_eq!(stats.warnings_by_kind.get("unresolved_entity"), Some(&1));
    }

    #[test]
    fn resolves_internal_dtd_entity_without_marking_it_unknown() {
        let xml = r#"<!DOCTYPE menu [<!ENTITY local_name "Hello">]><menu><string>&local_name;</string></menu>"#;
        let doc = parse_document(xml).unwrap();
        assert!(doc.unresolved_entities.is_empty());
        assert_eq!(doc.root.children[0].text, "Hello");
    }

    #[test]
    fn fragment_with_three_top_level_elements_is_wrapped() {
        let doc = parse_document("<rect/><image/><text>hello</text>").unwrap();
        assert_eq!(doc.root.name, "#fragment");
        assert_eq!(doc.root.children.len(), 3);
        assert_eq!(document_stats(&doc).tile_count, 3);
    }

    #[test]
    fn mismatched_end_tag_closes_to_matching_ancestor_and_warns() {
        let doc = parse_document("<menu><rect><image/></menu><text/>").unwrap();
        assert_eq!(doc.root.name, "#fragment");
        assert_eq!(doc.root.children.len(), 2);
        assert_eq!(doc.root.children[0].name, "menu");
        assert_eq!(doc.root.children[0].children[0].name, "rect");
        assert_eq!(doc.warnings.iter().filter(|w| w.kind == "mismatched_end_tag").count(), 1);
    }

    #[test]
    fn bare_less_than_and_ampersand_are_retained_as_text_with_warnings() {
        let doc = parse_document("<menu><string>1 < 2 & 3 &amp; 4</string></menu>").unwrap();
        assert_eq!(doc.root.children[0].text, "1 < 2 & 3 & 4");
        let stats = document_stats(&doc);
        assert_eq!(stats.warnings_by_kind.get("literal_lt"), Some(&1));
        assert_eq!(stats.warnings_by_kind.get("literal_ampersand"), Some(&1));
    }

    #[test]
    fn ignores_stray_end_tags_and_accepts_digit_led_element_names() {
        let doc = parse_document("</orphan><menu><1st/></menu>").unwrap();
        assert_eq!(doc.root.name, "menu");
        assert_eq!(doc.root.children[0].name, "1st");
        assert_eq!(doc.warnings.iter().filter(|w| w.kind == "stray_end_tag").count(), 1);
    }

    #[test]
    fn rejects_unclosed_comments_and_unterminated_elements() {
        assert!(parse_document("<menu><!-- missing close</menu>").is_err());
        assert!(parse_document("<menu><rect>").unwrap_err().message.contains("unterminated"));
    }

    #[test]
    fn normalizes_paths_and_builds_reports_from_archive_inputs() {
        assert_eq!(normalize_menu_path("Data/Menus/Main/HUD_Main_Menu.XML"), "menus\\main\\hud_main_menu.xml");
        let input = r#"<menu name="HUDMainMenu"><rect><x><copy>20</copy></x></rect></menu>"#;
        let report = build_report(
            Path::new("/a/nonexistent/data"),
            ["menus\\main\\hud_main_menu.xml"],
            |_| Some((input.as_bytes().to_vec(), "Fallout - Misc.bsa".to_owned())),
            None,
        ).unwrap();
        assert_eq!(report.files.len(), 1);
        assert_eq!(report.files[0].stats.tile_count, 2);
        assert_eq!(report.dump_path.as_deref(), Some("menus\\main\\hud_main_menu.xml"));
        assert!(report.dump_tree.as_ref().unwrap().contains("operator"));
        assert!(format_report(&report).contains("parsed 1 / 1, warnings by kind: none"));
    }

    #[test]
    fn reports_unresolved_include_candidates() {
        let input = r#"<menu><rect><include src="missing_prefab.xml"/></rect></menu>"#;
        let report = build_report(
            Path::new("/a/nonexistent/data"),
            ["menus\\main\\hud_main_menu.xml"],
            |path| {
                if path == "menus\\main\\hud_main_menu.xml" {
                    Some((input.as_bytes().to_vec(), "test.bsa".to_owned()))
                } else {
                    None
                }
            },
            None,
        ).unwrap();
        assert_eq!(report.files[0].stats.includes, vec!["missing_prefab.xml".to_owned()]);
        assert_eq!(report.files[0].stats.unresolved_includes, vec!["missing_prefab.xml".to_owned()]);
    }
}
