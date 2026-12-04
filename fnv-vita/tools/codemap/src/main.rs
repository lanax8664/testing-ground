use protobuf::Message;
use scip::types::occurrence::{Typed_enclosing_range, Typed_range};
use scip::types::{Document, Index, Occurrence, SymbolInformation};
use std::collections::{HashMap, HashSet, VecDeque};
use std::env;
use std::fs;

const ROLE_DEFINITION: i32 = 1; // SCIP SymbolRole::Definition
const ROLE_TEST: i32 = 32; // SCIP SymbolRole::Test
const MAX_CALL_DEPTH: usize = 8;
const MAX_OUTPUT_LINES: usize = 400;
const MAX_LINK_LINES_PER_FUNCTION: usize = 40;
const MAX_TEST_CALLERS: usize = 3;
fn main() {
    if let Err(error) = run() {
        eprintln!("codemap: {error}");
        std::process::exit(2);
    }
}

fn run() -> Result<(), String> {
    let mut args = env::args().skip(1);
    let command = args.next().ok_or_else(usage)?;
    let index_path = args.next().ok_or_else(usage)?;
    let index = read_index(&index_path)?;

    let output = match command.as_str() {
        "repo" => {
            if args.next().is_some() {
                return Err(usage());
            }
            render_repo(&index)
        }
        "focus" => {
            let files: Vec<String> = args.collect();
            if files.is_empty() {
                return Err(usage());
            }
            render_focus(&index, &files)?
        }
        "where" => {
            let name = args.next().ok_or_else(usage)?;
            if args.next().is_some() {
                return Err(usage());
            }
            render_where(&index, &name)
        }
        other => return Err(format!("unknown command `{other}`\n{}", usage())),
    };
    print!("{output}");
    Ok(())
}

fn usage() -> String {
    "usage:\n  codemap repo <index.scip>\n  codemap focus <index.scip> <file>...\n  codemap where <index.scip> <name>".to_owned()
}

fn read_index(path: &str) -> Result<Index, String> {
    let bytes = fs::read(path).map_err(|error| format!("cannot read {path}: {error}"))?;
    Index::parse_from_bytes(&bytes).map_err(|error| format!("invalid SCIP index {path}: {error}"))
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Hash)]
struct Position {
    line: i32,
    character: i32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Span {
    start: Position,
    end: Position,
}

impl Span {
    fn contains(self, position: Position) -> bool {
        self.start <= position && position < self.end
    }

    fn width_key(self) -> i64 {
        let line_delta = i64::from(self.end.line - self.start.line);
        line_delta * 1_000_000 + i64::from(self.end.character - self.start.character)
    }
}

fn packed_span(values: &[i32]) -> Option<Span> {
    match values {
        [line, start, end] => Some(Span {
            start: Position { line: *line, character: *start },
            end: Position { line: *line, character: *end },
        }),
        [start_line, start, end_line, end] => Some(Span {
            start: Position { line: *start_line, character: *start },
            end: Position { line: *end_line, character: *end },
        }),
        _ => None,
    }
}

fn occurrence_span(occurrence: &Occurrence) -> Option<Span> {
    if let Some(typed) = occurrence.typed_range.as_ref() {
        match typed {
            Typed_range::SingleLineRange(range) => Some(Span {
                start: Position { line: range.line, character: range.start_character },
                end: Position { line: range.line, character: range.end_character },
            }),
            Typed_range::MultiLineRange(range) => Some(Span {
                start: Position { line: range.start_line, character: range.start_character },
                end: Position { line: range.end_line, character: range.end_character },
            }),
            _ => None,
        }
    } else {
        packed_span(&occurrence.range)
    }
}

fn enclosing_span(occurrence: &Occurrence) -> Option<Span> {
    if let Some(typed) = occurrence.typed_enclosing_range.as_ref() {
        match typed {
            Typed_enclosing_range::SingleLineEnclosingRange(range) => Some(Span {
                start: Position { line: range.line, character: range.start_character },
                end: Position { line: range.line, character: range.end_character },
            }),
            Typed_enclosing_range::MultiLineEnclosingRange(range) => Some(Span {
                start: Position { line: range.start_line, character: range.start_character },
                end: Position { line: range.end_line, character: range.end_character },
            }),
            _ => None,
        }
    } else {
        packed_span(&occurrence.enclosing_range)
    }
}

fn kind_value(info: &SymbolInformation) -> i32 {
    info.kind.value()
}

// Values below are SCIP SymbolInformation.Kind discriminants.
fn is_function_kind(kind: i32) -> bool {
    matches!(kind, 17 | 26 | 66 | 70 | 71 | 80)
}

fn is_item_boundary_kind(info: &SymbolInformation) -> bool {
    let kind = kind_value(info);
    is_function_kind(kind)
        || kind == 49 // SCIP Struct.
        // SCIP has no Impl kind; rust-analyzer encodes impl items as `impl#...` Type symbols.
        || (kind == 54 && info.symbol.contains("impl#"))
}

fn is_public_api_kind(kind: i32) -> bool {
    matches!(kind, 17 | 26 | 66 | 70 | 71 | 49 | 11 | 21 | 53 | 8)
}

fn signature_text(info: &SymbolInformation) -> Option<String> {
    let signature = info.signature_documentation.as_ref()?;
    let text = signature.text.trim();
    if text.is_empty() {
        return None;
    }
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty()).peekable();
    let first = lines.next()?;
    if first.starts_with("```") {
        let signature_lines: Vec<&str> = lines.take_while(|line| !line.starts_with("```")).collect();
        if signature_lines.is_empty() {
            None
        } else {
            Some(signature_lines.join(" "))
        }
    } else {
        Some(first.to_owned())
    }
}

fn is_public(info: &SymbolInformation) -> bool {
    signature_text(info)
        .map(|signature| signature.trim_start().starts_with("pub "))
        .unwrap_or(false)
}

fn symbol_name(info: &SymbolInformation) -> String {
    if !info.display_name.is_empty() {
        return info.display_name.clone();
    }
    let tail = info.symbol.rsplit("::").next().unwrap_or(&info.symbol);
    let end = tail
        .char_indices()
        .find_map(|(index, ch)| matches!(ch, '(' | '.' | '#' | '/' | '!' | ':').then_some(index))
        .unwrap_or(tail.len());
    tail[..end].to_owned()
}

fn first_doc_line(info: &SymbolInformation) -> Option<&str> {
    info.documentation
        .iter()
        .flat_map(|doc| doc.lines())
        .map(str::trim)
        .find(|line| !line.is_empty())
}

fn line_of(span: Span) -> u32 {
    span.start.line.max(0) as u32 + 1
}

fn render_repo(index: &Index) -> String {
    let mut documents: Vec<&Document> = index.documents.iter().collect();
    documents.sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
    let mut output = String::from("# Codemap — public API\n\n");

    for document in documents {
        output.push_str(&format!("## `{}`\n", document.relative_path));
        let mut entries = Vec::new();
        let by_symbol: HashMap<&str, &SymbolInformation> = document
            .symbols
            .iter()
            .map(|info| (info.symbol.as_str(), info))
            .collect();
        let mut seen = HashSet::new();
        for occurrence in &document.occurrences {
            if occurrence.symbol_roles & ROLE_DEFINITION == 0 {
                continue;
            }
            let Some(info) = by_symbol.get(occurrence.symbol.as_str()).copied() else {
                continue;
            };
            if !is_public_api_kind(kind_value(info)) {
                continue;
            }
            let Some(definition_range) = occurrence_span(occurrence) else {
                continue;
            };
            let line = line_of(definition_range);
            if !is_public(info) || !seen.insert((info.symbol.as_str(), line)) {
                continue;
            }
            let name = symbol_name(info);
            let signature = signature_text(info).unwrap_or_else(|| name.clone());
            let doc = first_doc_line(info).unwrap_or("(no documentation)");
            entries.push(format!(
                "- `{name}` — `{}` — {} (`{}:{line}`)",
                signature.replace('`', "'"),
                doc.replace('\n', " "),
                document.relative_path
            ));
        }
        entries.sort();
        if entries.is_empty() {
            output.push_str("- (no indexed public items)\n");
        } else {
            for entry in entries {
                output.push_str(&entry);
                output.push('\n');
            }
        }
        output.push('\n');
    }
    output
}
fn render_where(index: &Index, requested_name: &str) -> String {
    let mut definitions: Vec<(String, u32, String)> = Vec::new();
    let mut seen = HashSet::new();
    for document in &index.documents {
        let by_symbol: HashMap<&str, &SymbolInformation> = document
            .symbols
            .iter()
            .map(|info| (info.symbol.as_str(), info))
            .collect();
        for occurrence in &document.occurrences {
            if occurrence.symbol_roles & ROLE_DEFINITION == 0 {
                continue;
            }
            let Some(info) = by_symbol.get(occurrence.symbol.as_str()).copied() else {
                continue;
            };
            if symbol_name(info) != requested_name {
                continue;
            }
            let Some(definition_range) = occurrence_span(occurrence) else {
                continue;
            };
            let line = line_of(definition_range);
            let key = (document.relative_path.clone(), line, info.symbol.clone());
            if seen.insert(key.clone()) {
                definitions.push(key);
            }
        }
    }
    definitions.sort();
    let mut output = format!("# Codemap — where `{requested_name}`\n\n");
    if definitions.is_empty() {
        output.push_str("- (no matching definitions)\n");
    } else {
        for (path, line, symbol) in definitions {
            output.push_str(&format!("- `{path}:{line}` — `{symbol}`\n"));
        }
    }
    output
}

#[derive(Clone, Debug)]
struct FunctionDef {
    symbol: String,
    name: String,
    path: String,
    line: u32,
    signature: String,
    body: Span,
    definition_start: Position,
    has_enclosing_range: bool,
    is_test: bool,
    is_main: bool,
    is_fnv_bake_dispatch: bool,
}

#[derive(Clone, Copy, Debug)]
struct Link {
    other: usize,
    call_line: u32,
}

#[derive(Debug)]
struct Graph {
    functions: Vec<FunctionDef>,
    callers: Vec<Vec<Link>>,
    callees: Vec<Vec<Link>>,
}

fn build_graph(index: &Index) -> Graph {
    let mut symbol_info: HashMap<String, SymbolInformation> = HashMap::new();
    for document in &index.documents {
        for info in &document.symbols {
            symbol_info.insert(info.symbol.clone(), info.clone());
        }
    }
    for info in &index.external_symbols {
        symbol_info.entry(info.symbol.clone()).or_insert_with(|| info.clone());
    }

    let mut functions = Vec::new();
    let mut function_symbols = HashMap::new();
    let mut seen_definitions = HashSet::new();
    for document in &index.documents {
        for occurrence in &document.occurrences {
            if occurrence.symbol_roles & ROLE_DEFINITION == 0 {
                continue;
            }
            let Some(info) = symbol_info.get(&occurrence.symbol) else {
                continue;
            };
            if !is_function_kind(kind_value(info)) {
                continue;
            }
            let Some(definition_range) = occurrence_span(occurrence) else {
                continue;
            };
            if !seen_definitions.insert((occurrence.symbol.clone(), document.relative_path.clone(), definition_range.start)) {
                continue;
            }
            let enclosing = enclosing_span(occurrence);
            let body = enclosing.unwrap_or(definition_range);
            let name = symbol_name(info);
            let is_main = name == "main";
            let is_fnv_bake_dispatch = is_main
                && document.relative_path.replace('\\', "/").ends_with("tools/fnv-bake/src/main.rs");
            let id = functions.len();
            let is_test = occurrence.symbol_roles & ROLE_TEST != 0;
            functions.push(FunctionDef {
                symbol: occurrence.symbol.clone(),
                name,
                path: document.relative_path.clone(),
                line: line_of(definition_range),
                signature: signature_text(info).unwrap_or_else(|| "(signature not included in SCIP)".to_owned()),
                body,
                definition_start: definition_range.start,
                has_enclosing_range: enclosing.is_some(),
                is_test,
                is_main,
                is_fnv_bake_dispatch,
            });
            function_symbols.entry(occurrence.symbol.clone()).or_insert(id);
        }
    }

    let mut functions_by_path: HashMap<String, Vec<usize>> = HashMap::new();
    for (id, function) in functions.iter().enumerate() {
        functions_by_path.entry(function.path.clone()).or_default().push(id);
    }
    // Build lexical boundaries from all item definitions, not only callables.
    let mut item_starts_by_path: HashMap<String, Vec<Position>> = HashMap::new();
    for document in &index.documents {
        let mut starts = Vec::new();
        for occurrence in &document.occurrences {
            if occurrence.symbol_roles & ROLE_DEFINITION == 0 {
                continue;
            }
            let Some(info) = symbol_info.get(&occurrence.symbol) else {
                continue;
            };
            if !is_item_boundary_kind(info) {
                continue;
            }
            if let Some(span) = occurrence_span(occurrence) {
                starts.push(span.start);
            }
        }
        starts.sort();
        starts.dedup();
        item_starts_by_path.insert(document.relative_path.clone(), starts);
    }
    let document_ends: HashMap<String, Position> = index.documents.iter().map(|document| {
        let text_end = document.text.split('\n').count() as i32;
        let occurrence_end = document.occurrences.iter()
            .filter_map(occurrence_span)
            .map(|span| span.end.line.saturating_add(1))
            .max()
            .unwrap_or(1);
        (
            document.relative_path.clone(),
            Position {
                line: text_end.max(occurrence_end),
                character: 0,
            },
        )
    }).collect();
    for (path, ids) in functions_by_path.iter_mut() {
        ids.sort_by_key(|id| functions[*id].definition_start);
        let file_end = document_ends.get(path).copied().unwrap_or_else(|| {
            let line = ids.last()
                .map(|id| functions[*id].definition_start.line + 1)
                .unwrap_or(0);
            Position { line, character: 0 }
        });
        let item_starts = item_starts_by_path.get(path)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        for id in ids.iter().copied() {
            if functions[id].has_enclosing_range {
                continue;
            }
            let start = Position {
                line: functions[id].definition_start.line,
                character: 0,
            };
            let end = item_starts.iter()
                .find(|next| next.line > start.line)
                .map(|next| Position { line: next.line, character: 0 })
                .unwrap_or(file_end);
            if end > start {
                functions[id].body = Span { start, end };
            }
        }
    }
    let mut callers = vec![Vec::new(); functions.len()];
    let mut callees = vec![Vec::new(); functions.len()];
    let mut seen_links = HashSet::new();
    for document in &index.documents {
        for occurrence in &document.occurrences {
            if occurrence.symbol_roles & ROLE_DEFINITION != 0 || occurrence.symbol.is_empty() {
                continue;
            }
            let Some(&callee) = function_symbols.get(&occurrence.symbol) else {
                continue;
            };
            let Some(reference_range) = occurrence_span(occurrence) else {
                continue;
            };
            let position = reference_range.start;
            let caller = functions_by_path
                .get(&document.relative_path)
                .into_iter()
                .flatten()
                .copied()
                .filter(|id| functions[*id].body.contains(position))
                .min_by_key(|id| functions[*id].body.width_key());
            let Some(caller) = caller else {
                continue;
            };
            let call_line = line_of(reference_range);
            if !seen_links.insert((caller, callee, call_line)) {
                continue;
            }
            callees[caller].push(Link { other: callee, call_line });
            callers[callee].push(Link { other: caller, call_line });
        }
    }

    for links in callers.iter_mut().chain(callees.iter_mut()) {
        links.sort_by(|left, right| {
            function_sort_key(&functions[left.other])
                .cmp(&function_sort_key(&functions[right.other]))
                .then(left.call_line.cmp(&right.call_line))
        });
    }
    Graph { functions, callers, callees }
}

fn function_sort_key(function: &FunctionDef) -> (String, u32, String) {
    (function.path.clone(), function.line, function.name.clone())
}

fn normalize_path(path: &str) -> String {
    let path = path.replace('\\', "/");
    path.strip_prefix("./").unwrap_or(&path).to_owned()
}

fn path_matches(index_path: &str, requested_path: &str) -> bool {
    let indexed = normalize_path(index_path);
    let requested = normalize_path(requested_path);
    indexed == requested
        || indexed.ends_with(&format!("/{requested}"))
        || requested.ends_with(&format!("/{indexed}"))
}

fn is_entry(function: &FunctionDef) -> bool {
    function.is_main || function.is_test || function.is_fnv_bake_dispatch
}

fn shortest_upward_chain(graph: &Graph, target: usize) -> Option<Vec<usize>> {
    let mut queue = VecDeque::new();
    let mut visited = HashSet::new();
    queue.push_back(vec![target]);
    visited.insert(target);

    while let Some(reverse_path) = queue.pop_front() {
        let current = *reverse_path.last()?;
        if is_entry(&graph.functions[current]) {
            return Some(reverse_path.into_iter().rev().collect());
        }
        if reverse_path.len().saturating_sub(1) >= MAX_CALL_DEPTH {
            continue;
        }
        let mut parents: Vec<usize> = graph.callers[current].iter().map(|link| link.other).collect();
        parents.sort_by_key(|parent| function_sort_key(&graph.functions[*parent]));
        parents.dedup();
        for parent in parents {
            if visited.insert(parent) {
                let mut next = reverse_path.clone();
                next.push(parent);
                queue.push_back(next);
            }
        }
    }
    None
}

fn chain_depth(graph: &Graph, target: usize) -> usize {
    shortest_upward_chain(graph, target)
        .map(|chain| chain.len().saturating_sub(1))
        .unwrap_or(MAX_CALL_DEPTH + 1)
}

fn render_focus(index: &Index, requested_files: &[String]) -> Result<String, String> {
    let graph = build_graph(index);
    let mut targets: Vec<usize> = graph
        .functions
        .iter()
        .enumerate()
        .filter(|(_, function)| requested_files.iter().any(|path| path_matches(&function.path, path)))
        .map(|(id, _)| id)
        .collect();
    if targets.is_empty() {
        return Err(format!("no indexed functions found for: {}", requested_files.join(", ")));
    }
    targets.sort_by_key(|id| {
        let function = &graph.functions[*id];
        (chain_depth(&graph, *id), function_sort_key(function))
    });

    let mut lines = vec!["# Codemap — focus".to_owned(), String::new()];
    let mut previous_path = String::new();
    let mut truncated = false;

    for id in targets {
        let function = &graph.functions[id];
        if function.path != previous_path {
            if !previous_path.is_empty() {
                lines.push(String::new());
            }
            lines.push(format!("## `{}`", function.path));
            previous_path = function.path.clone();
        }
        let mut block = Vec::new();
        block.push(String::new());
        block.push(format!("### `{}` — `{}` — `{}:{}`", function.name, function.signature.replace('`', "'"), function.path, function.line));
        block.push(format!("Symbol: `{}`", function.symbol.replace('`', "'")));

        block.push(String::new());
        block.push("**Callers**".to_owned());
        if graph.callers[id].is_empty() {
            block.push("- (none indexed)".to_owned());
        } else {
            let mut caller_links = graph.callers[id].clone();
            caller_links.sort_by_key(|link| (
                graph.functions[link.other].is_test,
                chain_depth(&graph, link.other),
                function_sort_key(&graph.functions[link.other]),
                link.call_line,
            ));
            let non_test_count = caller_links.iter()
                .filter(|link| !graph.functions[link.other].is_test)
                .count();
            let mut seen_test_callers = HashSet::new();
            let test_links: Vec<Link> = caller_links.iter().copied()
                .filter(|link| graph.functions[link.other].is_test)
                .filter(|link| seen_test_callers.insert(link.other))
                .collect();
            let test_count = test_links.len();
            for link in caller_links.iter()
                .filter(|link| !graph.functions[link.other].is_test)
                .take(MAX_LINK_LINES_PER_FUNCTION)
            {
                let caller = &graph.functions[link.other];
                block.push(format!(
                    "- `{}` — `{}:{}` (call at line {})",
                    caller.name, caller.path, caller.line, link.call_line
                ));
            }
            if non_test_count > MAX_LINK_LINES_PER_FUNCTION {
                block.push(format!("- [{} additional callers omitted]", non_test_count - MAX_LINK_LINES_PER_FUNCTION));
            }
            for link in test_links.iter().take(MAX_TEST_CALLERS) {
                let caller = &graph.functions[link.other];
                block.push(format!(
                    "- `{}` — `{}:{}` (call at line {})",
                    caller.name, caller.path, caller.line, link.call_line
                ));
            }
            if test_count > MAX_TEST_CALLERS {
                block.push(format!("- ({} more tests)", test_count - MAX_TEST_CALLERS));
            }
        }
        block.push(String::new());
        block.push("**Callees**".to_owned());
        if graph.callees[id].is_empty() {
            block.push("- (none indexed)".to_owned());
        } else {
            let mut callee_links = graph.callees[id].clone();
            callee_links.sort_by_key(|link| (chain_depth(&graph, link.other), function_sort_key(&graph.functions[link.other]), link.call_line));
            for link in callee_links.iter().take(MAX_LINK_LINES_PER_FUNCTION) {
                let callee = &graph.functions[link.other];
                block.push(format!(
                    "- `{}` — `{}:{}` (reference at line {})",
                    callee.name, callee.path, callee.line, link.call_line
                ));
            }
            if callee_links.len() > MAX_LINK_LINES_PER_FUNCTION {
                block.push(format!("- [{} additional callees omitted]", callee_links.len() - MAX_LINK_LINES_PER_FUNCTION));
            }
        }

        block.push(String::new());
        block.push("**Shortest upward call chain**".to_owned());
        if let Some(chain) = shortest_upward_chain(&graph, id) {
            let rendered = chain
                .iter()
                .map(|node| {
                    let function = &graph.functions[*node];
                    let label = if function.is_fnv_bake_dispatch {
                        " [fnv-bake dispatch]"
                    } else if function.is_test {
                        " [test]"
                    } else if function.is_main {
                        " [main]"
                    } else {
                        ""
                    };
                    format!("`{} ({}:{}){label}`", function.name, function.path, function.line)
                })
                .collect::<Vec<_>>()
                .join(" → ");
            block.push(format!("- {rendered}"));
        } else {
            block.push(format!("- (no entry point found within {MAX_CALL_DEPTH} edges)"));
        }

        if lines.len() + block.len() > MAX_OUTPUT_LINES {
            truncated = true;
            break;
        }
        lines.extend(block);
    }

    if truncated {
        if lines.len() >= MAX_OUTPUT_LINES {
            lines.truncate(MAX_OUTPUT_LINES - 1);
        }
        lines.push(format!(
            "> Output capped at {MAX_OUTPUT_LINES} lines; deeper call-chain targets were omitted first."
        ));
    }
    let mut output = lines.join("\n");
    output.push('\n');
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use protobuf::EnumOrUnknown;
    use scip::types::symbol_information;

    fn make_info(symbol: &str, name: &str) -> SymbolInformation {
        let mut info = SymbolInformation::new();
        info.symbol = symbol.to_owned();
        info.display_name = name.to_owned();
        info.kind = EnumOrUnknown::new(symbol_information::Kind::Function);
        info
    }

    fn add_definition(document: &mut Document, symbol: &str, line: i32, end_line: i32, end_col: i32) {
        let mut occurrence = Occurrence::new();
        occurrence.symbol = symbol.to_owned();
        occurrence.symbol_roles = ROLE_DEFINITION;
        occurrence.range = vec![line, 3, line, 4];
        occurrence.enclosing_range = vec![line, 0, end_line, end_col];
        document.occurrences.push(occurrence);
    }

    fn add_reference(document: &mut Document, symbol: &str, line: i32, start: i32, end: i32) {
        let mut occurrence = Occurrence::new();
        occurrence.symbol = symbol.to_owned();
        occurrence.symbol_roles = 0;
        occurrence.range = vec![line, start, end];
        document.occurrences.push(occurrence);
    }

    #[test]
    fn focus_resolves_two_file_callers_and_shortest_entry_chain() {
        let mut first = Document::new();
        first.relative_path = "src/a.rs".to_owned();
        first.text = "fn a() { b(); }".to_owned();
        first.symbols.push(make_info("rust-analyzer test 0 a().", "a"));
        first.symbols.push(make_info("rust-analyzer test 0 b().", "b"));
        add_definition(&mut first, "rust-analyzer test 0 a().", 0, 0, 15);
        first.occurrences[0].symbol_roles |= ROLE_TEST;
        add_reference(&mut first, "rust-analyzer test 0 b().", 0, 9, 10);

        let mut second = Document::new();
        second.relative_path = "src/b.rs".to_owned();
        second.text = "fn b() { c(); }\nfn c() {}".to_owned();
        second.symbols.push(make_info("rust-analyzer test 0 b().", "b"));
        second.symbols.push(make_info("rust-analyzer test 0 c().", "c"));
        add_definition(&mut second, "rust-analyzer test 0 b().", 0, 0, 15);
        add_reference(&mut second, "rust-analyzer test 0 c().", 0, 9, 10);
        add_definition(&mut second, "rust-analyzer test 0 c().", 1, 1, 9);

        let mut index = Index::new();
        index.documents.push(second);
        index.documents.push(first);
        let graph = build_graph(&index);
        let c = graph.functions.iter().position(|function| function.name == "c").unwrap();

        assert_eq!(graph.callers[c].len(), 1);
        assert_eq!(graph.functions[graph.callers[c][0].other].name, "b");
        let chain = shortest_upward_chain(&graph, c).unwrap();
        let names: Vec<&str> = chain.iter().map(|id| graph.functions[*id].name.as_str()).collect();
        assert_eq!(names, vec!["a", "b", "c"]);

        let report = render_focus(&index, &["src/b.rs".to_owned()]).unwrap();
        assert!(report.contains("**Callers**\n- `b` — `src/b.rs:1`"));
        assert!(report.contains("`a (src/a.rs:1) [test]`"));
        assert!(report.contains("`a (src/a.rs:1) [test]` → `b (src/b.rs:1)` → `c (src/b.rs:2)`"));
    }

    #[test]
    fn repo_report_uses_definition_occurrences_and_requires_public_signature() {
        let mut document = Document::new();
        document.relative_path = "src/lib.rs".to_owned();
        let mut info = make_info("rust-analyzer test 0 visible().", "visible");
        let mut signature = scip::types::Signature::new();
        signature.text = "pub fn visible()".to_owned();
        info.signature_documentation = protobuf::MessageField::some(signature);
        info.documentation.push("Visible API item.".to_owned());
        document.symbols.push(info);
        let mut definition = Occurrence::new();
        definition.symbol = "rust-analyzer test 0 visible().".to_owned();
        definition.symbol_roles = ROLE_DEFINITION;
        definition.range = vec![4, 3, 10];
        document.occurrences.push(definition);

        let mut hidden = make_info("rust-analyzer test 0 hidden().", "hidden");
        let mut hidden_signature = scip::types::Signature::new();
        hidden_signature.text = "fn hidden()".to_owned();
        hidden.signature_documentation = protobuf::MessageField::some(hidden_signature);
        document.symbols.push(hidden);
        let mut hidden_definition = Occurrence::new();
        hidden_definition.symbol = "rust-analyzer test 0 hidden().".to_owned();
        hidden_definition.symbol_roles = ROLE_DEFINITION;
        hidden_definition.range = vec![8, 3, 9];
        document.occurrences.push(hidden_definition);

        let mut index = Index::new();
        index.documents.push(document);

        let report = render_repo(&index);
        assert!(report.contains("`visible` — `pub fn visible()`"));
        assert!(report.contains("pub fn visible()"));
        assert!(report.contains("src/lib.rs:5"));
        assert!(report.contains("Visible API item."));
        assert!(!report.contains("`hidden`"));
    }

    #[test]
    fn missing_enclosing_ranges_cover_definitions_until_the_next_definition() {
        let mut document = Document::new();
        document.relative_path = "src/fallback.rs".to_owned();
        document.text = "fn first() {\n    second();\n}\nfn second() {\n    leaf();\n}\nfn leaf() {}\n".to_owned();
        for (symbol, name) in [
            ("rust-analyzer test 0 first().", "first"),
            ("rust-analyzer test 0 second().", "second"),
            ("rust-analyzer test 0 leaf().", "leaf"),
        ] {
            document.symbols.push(make_info(symbol, name));
        }
        add_definition(&mut document, "rust-analyzer test 0 first().", 0, 0, 12);
        document.occurrences.last_mut().unwrap().enclosing_range.clear();
        add_reference(&mut document, "rust-analyzer test 0 second().", 1, 4, 10);
        add_definition(&mut document, "rust-analyzer test 0 second().", 3, 3, 13);
        document.occurrences.last_mut().unwrap().enclosing_range.clear();
        add_reference(&mut document, "rust-analyzer test 0 leaf().", 4, 4, 8);
        add_definition(&mut document, "rust-analyzer test 0 leaf().", 6, 6, 11);
        document.occurrences.last_mut().unwrap().enclosing_range.clear();

        let mut index = Index::new();
        index.documents.push(document);
        let graph = build_graph(&index);
        let first = graph.functions.iter().position(|function| function.name == "first").unwrap();
        let second = graph.functions.iter().position(|function| function.name == "second").unwrap();
        assert!(graph.callees[first].iter().any(|link| link.other == second));
        assert!(graph.callees[second].iter().any(|link| graph.functions[link.other].name == "leaf"));
    }
    #[test]
    fn missing_enclosing_ranges_stop_at_struct_and_impl_items() {
        let mut document = Document::new();
        document.relative_path = "src/item_boundaries.rs".to_owned();
        document.text = "fn first() {\n    second();\n}\nstruct Marker;\nfn after_struct() {}\nimpl Marker {\n    fn method() { leaf(); }\n    fn create() { second(); }\n}\nfn second() {}\nfn leaf() {}\n".to_owned();
        let first = "rust-analyzer test 0 first().";
        let after_struct = "rust-analyzer test 0 after_struct().";
        let method = "rust-analyzer test 0 method().";
        let create = "rust-analyzer test 0 Marker#create().";
        let second = "rust-analyzer test 0 second().";
        let leaf = "rust-analyzer test 0 leaf().";
        let marker = "rust-analyzer test 0 Marker#.";
        let impl_symbol = "rust-analyzer test 0 impl#[Marker].";

        document.symbols.push(make_info(first, "first"));
        document.symbols.push(make_info(after_struct, "after_struct"));
        let mut method_info = make_info(method, "method");
        method_info.kind = EnumOrUnknown::new(symbol_information::Kind::Method);
        document.symbols.push(method_info);
        let mut create_info = make_info(create, "create");
        create_info.kind = EnumOrUnknown::new(symbol_information::Kind::StaticMethod);
        document.symbols.push(create_info);
        document.symbols.push(make_info(second, "second"));
        document.symbols.push(make_info(leaf, "leaf"));
        let mut marker_info = make_info(marker, "Marker");
        marker_info.kind = EnumOrUnknown::new(symbol_information::Kind::Struct);
        document.symbols.push(marker_info);
        let mut impl_info = make_info(impl_symbol, "impl");
        impl_info.kind = EnumOrUnknown::new(symbol_information::Kind::Type);
        document.symbols.push(impl_info);

        add_definition(&mut document, first, 0, 0, 12);
        document.occurrences.last_mut().unwrap().enclosing_range.clear();
        add_reference(&mut document, second, 1, 4, 10);
        add_definition(&mut document, marker, 3, 3, 13);
        document.occurrences.last_mut().unwrap().enclosing_range.clear();
        add_definition(&mut document, after_struct, 4, 4, 20);
        document.occurrences.last_mut().unwrap().enclosing_range.clear();
        add_definition(&mut document, impl_symbol, 5, 5, 18);
        document.occurrences.last_mut().unwrap().enclosing_range.clear();
        add_definition(&mut document, method, 6, 6, 18);
        document.occurrences.last_mut().unwrap().enclosing_range.clear();
        add_reference(&mut document, leaf, 6, 18, 22);
        add_definition(&mut document, create, 7, 7, 19);
        document.occurrences.last_mut().unwrap().enclosing_range.clear();
        add_reference(&mut document, second, 7, 18, 24);
        add_definition(&mut document, second, 9, 9, 13);
        document.occurrences.last_mut().unwrap().enclosing_range.clear();
        add_definition(&mut document, leaf, 10, 10, 11);
        document.occurrences.last_mut().unwrap().enclosing_range.clear();

        let mut index = Index::new();
        index.documents.push(document);
        let graph = build_graph(&index);
        let first_id = graph.functions.iter().position(|f| f.name == "first").unwrap();
        let after_struct_id = graph.functions.iter().position(|f| f.name == "after_struct").unwrap();
        let method_id = graph.functions.iter().position(|f| f.name == "method").unwrap();
        let create_id = graph.functions.iter().position(|f| f.name == "create").unwrap();
        let second_id = graph.functions.iter().position(|f| f.name == "second").unwrap();
        let leaf_id = graph.functions.iter().position(|f| f.name == "leaf").unwrap();

        assert_eq!(graph.functions[first_id].body.end.line, 3);
        assert_eq!(graph.functions[after_struct_id].body.end.line, 5);
        assert_eq!(graph.functions[method_id].body.end.line, 7);
        assert_eq!(graph.functions[create_id].body.end.line, 9);
        assert!(graph.callees[first_id].iter().any(|link| link.other == second_id));
        assert!(graph.callees[method_id].iter().any(|link| link.other == leaf_id));
        assert!(graph.callees[create_id].iter().any(|link| link.other == second_id));
        assert!(!graph.callees[after_struct_id].iter().any(|link| link.other == leaf_id));
    }
    #[test]
    fn callers_prioritize_production_and_limit_test_callers_to_three() {
        let mut document = Document::new();
        document.relative_path = "src/calls.rs".to_owned();
        let target_symbol = "rust-analyzer test 0 target().";
        let callers = [
            ("production", false, 0),
            ("test_one", true, 4),
            ("test_two", true, 8),
            ("test_three", true, 12),
            ("test_four", true, 16),
            ("test_five", true, 20),
        ];
        for (name, is_test, line) in callers {
            let symbol = format!("rust-analyzer test 0 {name}().");
            document.symbols.push(make_info(&symbol, name));
            add_definition(&mut document, &symbol, line, line + 3, 0);
            let definition = document.occurrences.last_mut().unwrap();
            definition.enclosing_range = vec![line, 0, line + 3, 0];
            if is_test {
                definition.symbol_roles |= ROLE_TEST;
            }
            add_reference(&mut document, target_symbol, line + 1, 4, 10);
            if is_test {
                add_reference(&mut document, target_symbol, line + 2, 4, 10);
            }
        }
        document.symbols.push(make_info(target_symbol, "target"));
        add_definition(&mut document, target_symbol, 26, 28, 0);
        let mut index = Index::new();
        index.documents.push(document);

        let report = render_focus(&index, &["src/calls.rs".to_owned()]).unwrap();
        let start = report.find("### `target`").unwrap();
        let tail = &report[start..];
        let end = tail.find("\n### `").unwrap_or(tail.len());
        let target_block = &tail[..end];
        let production_at = target_block.find("- `production`").unwrap();
        let test_one_at = target_block.find("- `test_one`").unwrap();
        let test_two_at = target_block.find("- `test_two`").unwrap();
        let test_three_at = target_block.find("- `test_three`").unwrap();
        assert!(production_at < test_one_at);
        assert!(test_one_at < test_two_at && test_two_at < test_three_at);
        assert!(!target_block.contains("- `test_four`"));
        assert!(target_block.contains("- (2 more tests)"));
    }

    #[test]
    fn where_lists_all_exact_name_definitions_across_documents() {
        let mut first = Document::new();
        first.relative_path = "src/one.rs".to_owned();
        first.symbols.push(make_info("rust-analyzer test 0 one::tick().", "tick"));
        add_definition(&mut first, "rust-analyzer test 0 one::tick().", 1, 1, 12);
        let mut second = Document::new();
        second.relative_path = "src/two.rs".to_owned();
        second.symbols.push(make_info("rust-analyzer test 0 two::tick().", "tick"));
        second.symbols.push(make_info("rust-analyzer test 0 tick_extra().", "tick_extra"));
        add_definition(&mut second, "rust-analyzer test 0 two::tick().", 4, 4, 12);
        add_definition(&mut second, "rust-analyzer test 0 tick_extra().", 8, 8, 18);
        let mut index = Index::new();
        index.documents.push(second);
        index.documents.push(first);

        let report = render_where(&index, "tick");
        assert!(report.contains("`src/one.rs:2`"));
        assert!(report.contains("`src/two.rs:5`"));
        assert!(!report.contains("tick_extra"));
    }
}
