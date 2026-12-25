use std::path::Path;

use tree_sitter::{Node, Parser, Tree};

use crate::core::{short_hash, AkitError, ExitCode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Rust,
    Python,
    TypeScript,
    Tsx,
    JavaScript,
    Go,
    SExpr,
    Plain,
}

impl Lang {
    pub fn from_path(path: &Path) -> Self {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        match ext.as_str() {
            "rs" => Lang::Rust,
            "py" | "pyi" => Lang::Python,
            "ts" | "mts" | "cts" => Lang::TypeScript,
            "tsx" => Lang::Tsx,
            "js" | "mjs" | "cjs" | "jsx" => Lang::JavaScript,
            "go" => Lang::Go,
            "tane" | "scm" | "ss" | "rkt" | "lisp" | "lsp" | "cl" | "el" | "clj" | "cljs"
            | "cljc" | "edn" => Lang::SExpr,
            _ => Lang::Plain,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Lang::Rust => "rust",
            Lang::Python => "python",
            Lang::TypeScript => "typescript",
            Lang::Tsx => "tsx",
            Lang::JavaScript => "javascript",
            Lang::Go => "go",
            Lang::SExpr => "sexpr",
            Lang::Plain => "plain",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ItemSpan {
    pub idx: usize,
    pub kind: String,
    pub name: String,
    pub start_byte: usize,
    pub end_byte: usize,
    pub start_line: usize,
    pub end_line: usize,
    pub hash: String,
}

fn new_parser(lang: Lang) -> Option<Parser> {
    let mut parser = Parser::new();
    let res = match lang {
        Lang::Rust => parser.set_language(&tree_sitter_rust::LANGUAGE.into()),
        Lang::Python => parser.set_language(&tree_sitter_python::LANGUAGE.into()),
        Lang::TypeScript => {
            parser.set_language(&tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into())
        }
        Lang::Tsx => parser.set_language(&tree_sitter_typescript::LANGUAGE_TSX.into()),
        Lang::JavaScript => parser.set_language(&tree_sitter_javascript::LANGUAGE.into()),
        Lang::Go => parser.set_language(&tree_sitter_go::LANGUAGE.into()),
        Lang::SExpr | Lang::Plain => return None,
    };
    res.expect("failed to load tree-sitter grammar");
    Some(parser)
}

fn parse_lang(lang: Lang, src: &str) -> Result<Option<Tree>, AkitError> {
    let Some(mut parser) = new_parser(lang) else {
        return Ok(None);
    };
    let tree = parser
        .parse(src, None)
        .ok_or_else(|| AkitError::new(ExitCode::General, "tree-sitter failed to parse input"))?;
    Ok(Some(tree))
}

fn find_first_error(node: Node, src: &str) -> Option<(usize, usize, String)> {
    if node.is_error() || node.is_missing() {
        let pos = node.start_position();
        let line = pos.row + 1;
        let col = pos.column + 1;
        let snippet = src
            .lines()
            .nth(pos.row)
            .unwrap_or("")
            .trim()
            .chars()
            .take(80)
            .collect::<String>();
        let kind = if node.is_missing() {
            format!("missing '{}'", node.kind())
        } else {
            "syntax error".to_string()
        };
        return Some((line, col, format!("{} near `{}`", kind, snippet)));
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.has_error() {
            if let Some(found) = find_first_error(child, src) {
                return Some(found);
            }
        }
    }
    None
}

pub fn check_syntax(lang: Lang, src: &str) -> Result<(), AkitError> {
    if lang == Lang::SExpr {
        return check_sexpr(src);
    }
    let Some(tree) = parse_lang(lang, src)? else {
        return Ok(()); // Plain text has no AST syntax gate
    };
    if tree.root_node().has_error() {
        if let Some((line, col, msg)) = find_first_error(tree.root_node(), src) {
            return Err(AkitError::new(
                ExitCode::InvalidArgs,
                format!("{} syntax error at L{}:C{}: {}", lang.as_str(), line, col, msg),
            ));
        }
        return Err(AkitError::new(
            ExitCode::InvalidArgs,
            format!("{} syntax error detected by tree-sitter", lang.as_str()),
        ));
    }
    Ok(())
}

fn node_field_text(node: Node, field: &str, src: &str) -> Option<String> {
    node.child_by_field_name(field)
        .and_then(|n| n.utf8_text(src.as_bytes()).ok())
        .map(|s| s.to_string())
}

fn node_text(node: Node, src: &str) -> Option<String> {
    node.utf8_text(src.as_bytes()).ok().map(|s| s.to_string())
}

fn push_item_span(
    items: &mut Vec<ItemSpan>,
    kind: &str,
    name: String,
    start_byte: usize,
    end_byte: usize,
    start_line: usize,
    end_line: usize,
    src: &str,
) {
    // Extend start_byte left to include leading indentation on the same line,
    // so `ed show` line hashes always match `akit read` line hashes 1:1.
    let bytes = src.as_bytes();
    let mut adj_start = start_byte;
    let mut scan = start_byte;
    while scan > 0 && (bytes[scan - 1] == b' ' || bytes[scan - 1] == b'\t') {
        scan -= 1;
    }
    if scan == 0 || bytes[scan - 1] == b'\n' {
        adj_start = scan;
    }
    let start_byte = adj_start;
    let text = &src[start_byte..end_byte];
    items.push(ItemSpan {
        idx: items.len(),
        kind: kind.to_string(),
        name,
        start_byte,
        end_byte,
        start_line,
        end_line,
        hash: short_hash(text),
    });
}

fn push_node(
    items: &mut Vec<ItemSpan>,
    kind: &str,
    name: String,
    node: Node,
    attr_start: Option<(usize, usize)>,
    src: &str,
) {
    let (start_byte, start_line) =
        attr_start.unwrap_or_else(|| (node.start_byte(), node.start_position().row + 1));
    push_item_span(
        items,
        kind,
        name,
        start_byte,
        node.end_byte(),
        start_line,
        node.end_position().row + 1,
        src,
    );
}

fn flush_group(
    items: &mut Vec<ItemSpan>,
    group: &mut Option<(usize, usize, usize, usize)>,
    count: &mut usize,
    kind: &str,
    src: &str,
) {
    if let Some((sb, eb, sl, el)) = group.take() {
        *count += 1;
        let name = if *count == 1 {
            "imports".to_string()
        } else {
            format!("imports#{}", *count)
        };
        push_item_span(items, kind, name, sb, eb, sl, el, src);
    }
}

pub fn extract_items(lang: Lang, src: &str, file_label: &str) -> Vec<ItemSpan> {
    match lang {
        Lang::Rust => extract_rust(src),
        Lang::Python => extract_python(src),
        Lang::TypeScript | Lang::Tsx | Lang::JavaScript => extract_js_ts(lang, src),
        Lang::Go => extract_go(src),
        Lang::SExpr => extract_sexpr(src),
        Lang::Plain => {
            if src.is_empty() {
                Vec::new()
            } else {
                let total_lines = src.lines().count().max(1);
                vec![ItemSpan {
                    idx: 0,
                    kind: "file".to_string(),
                    name: file_label.to_string(),
                    start_byte: 0,
                    end_byte: src.len(),
                    start_line: 1,
                    end_line: total_lines,
                    hash: short_hash(src),
                }]
            }
        }
    }
}

fn extract_rust(src: &str) -> Vec<ItemSpan> {
    let Ok(Some(tree)) = parse_lang(Lang::Rust, src) else {
        return Vec::new();
    };
    let root = tree.root_node();
    let mut items = Vec::new();
    let mut cursor = root.walk();

    let mut use_group: Option<(usize, usize, usize, usize)> = None;
    let mut use_group_count: usize = 0;
    let mut pending_attr: Option<(usize, usize)> = None;

    for child in root.children(&mut cursor) {
        match child.kind() {
            "line_comment" | "block_comment" => {}
            "attribute_item" => {
                if pending_attr.is_none() {
                    pending_attr = Some((child.start_byte(), child.start_position().row + 1));
                }
            }
            "use_declaration" | "extern_crate_declaration" | "inner_attribute_item" => {
                let (sb, sl) = pending_attr
                    .take()
                    .unwrap_or_else(|| (child.start_byte(), child.start_position().row + 1));
                let eb = child.end_byte();
                let el = child.end_position().row + 1;
                match &mut use_group {
                    Some((_, cur_eb, _, cur_el)) => {
                        *cur_eb = eb;
                        *cur_el = el;
                    }
                    None => use_group = Some((sb, eb, sl, el)),
                }
            }
            "function_item" => {
                flush_group(&mut items, &mut use_group, &mut use_group_count, "use", src);
                let name = node_field_text(child, "name", src).unwrap_or_else(|| "fn".into());
                push_node(&mut items, "fn", name, child, pending_attr.take(), src);
            }
            "struct_item" => {
                flush_group(&mut items, &mut use_group, &mut use_group_count, "use", src);
                let name = node_field_text(child, "name", src).unwrap_or_else(|| "struct".into());
                push_node(&mut items, "struct", name, child, pending_attr.take(), src);
            }
            "enum_item" => {
                flush_group(&mut items, &mut use_group, &mut use_group_count, "use", src);
                let name = node_field_text(child, "name", src).unwrap_or_else(|| "enum".into());
                push_node(&mut items, "enum", name, child, pending_attr.take(), src);
            }
            "trait_item" => {
                flush_group(&mut items, &mut use_group, &mut use_group_count, "use", src);
                let name = node_field_text(child, "name", src).unwrap_or_else(|| "trait".into());
                push_node(&mut items, "trait", name, child, pending_attr.take(), src);
            }
            "type_item" => {
                flush_group(&mut items, &mut use_group, &mut use_group_count, "use", src);
                let name = node_field_text(child, "name", src).unwrap_or_else(|| "type".into());
                push_node(&mut items, "type", name, child, pending_attr.take(), src);
            }
            "const_item" => {
                flush_group(&mut items, &mut use_group, &mut use_group_count, "use", src);
                let name = node_field_text(child, "name", src).unwrap_or_else(|| "const".into());
                push_node(&mut items, "const", name, child, pending_attr.take(), src);
            }
            "static_item" => {
                flush_group(&mut items, &mut use_group, &mut use_group_count, "use", src);
                let name = node_field_text(child, "name", src).unwrap_or_else(|| "static".into());
                push_node(&mut items, "static", name, child, pending_attr.take(), src);
            }
            "mod_item" => {
                flush_group(&mut items, &mut use_group, &mut use_group_count, "use", src);
                let name = node_field_text(child, "name", src).unwrap_or_else(|| "mod".into());
                push_node(&mut items, "mod", name, child, pending_attr.take(), src);
            }
            "macro_definition" => {
                flush_group(&mut items, &mut use_group, &mut use_group_count, "use", src);
                let name = node_field_text(child, "name", src).unwrap_or_else(|| "macro".into());
                push_node(&mut items, "macro", name, child, pending_attr.take(), src);
            }
            "impl_item" => {
                flush_group(&mut items, &mut use_group, &mut use_group_count, "use", src);
                let ty = node_field_text(child, "type", src).unwrap_or_else(|| "impl".into());
                let label = if let Some(tr) = node_field_text(child, "trait", src) {
                    format!("{} for {}", tr, ty)
                } else {
                    ty.clone()
                };
                push_node(&mut items, "impl", label, child, pending_attr.take(), src);
                if let Some(body) = child.child_by_field_name("body") {
                    let mut mcur = body.walk();
                    let mut member_attr: Option<(usize, usize)> = None;
                    for member in body.children(&mut mcur) {
                        match member.kind() {
                            "line_comment" | "block_comment" => {}
                            "attribute_item" => {
                                if member_attr.is_none() {
                                    member_attr = Some((
                                        member.start_byte(),
                                        member.start_position().row + 1,
                                    ));
                                }
                            }
                            "function_item" => {
                                if let Some(mname) = node_field_text(member, "name", src) {
                                    push_node(
                                        &mut items,
                                        "method",
                                        format!("{}::{}", ty, mname),
                                        member,
                                        member_attr.take(),
                                        src,
                                    );
                                } else {
                                    member_attr = None;
                                }
                            }
                            _ => member_attr = None,
                        }
                    }
                }
            }
            _ => {
                flush_group(&mut items, &mut use_group, &mut use_group_count, "use", src);
                pending_attr = None;
            }
        }
    }
    flush_group(&mut items, &mut use_group, &mut use_group_count, "use", src);
    items
}

fn extract_python(src: &str) -> Vec<ItemSpan> {
    let Ok(Some(tree)) = parse_lang(Lang::Python, src) else {
        return Vec::new();
    };
    let root = tree.root_node();
    let mut items = Vec::new();
    let mut cursor = root.walk();

    let mut imp_group: Option<(usize, usize, usize, usize)> = None;
    let mut imp_count: usize = 0;

    for child in root.children(&mut cursor) {
        match child.kind() {
            "comment" => {}
            "import_statement" | "import_from_statement" => {
                let sb = child.start_byte();
                let sl = child.start_position().row + 1;
                let eb = child.end_byte();
                let el = child.end_position().row + 1;
                match &mut imp_group {
                    Some((_, cur_eb, _, cur_el)) => {
                        *cur_eb = eb;
                        *cur_el = el;
                    }
                    None => imp_group = Some((sb, eb, sl, el)),
                }
            }
            "function_definition" => {
                flush_group(&mut items, &mut imp_group, &mut imp_count, "import", src);
                let name = node_field_text(child, "name", src).unwrap_or_else(|| "def".into());
                push_node(&mut items, "fn", name, child, None, src);
            }
            "class_definition" => {
                flush_group(&mut items, &mut imp_group, &mut imp_count, "import", src);
                push_python_class(&mut items, child, child, src);
            }
            "decorated_definition" => {
                flush_group(&mut items, &mut imp_group, &mut imp_count, "import", src);
                if let Some(def) = child.child_by_field_name("definition") {
                    match def.kind() {
                        "function_definition" => {
                            let name =
                                node_field_text(def, "name", src).unwrap_or_else(|| "def".into());
                            push_node(&mut items, "fn", name, child, None, src);
                        }
                        "class_definition" => {
                            push_python_class(&mut items, child, def, src);
                        }
                        _ => {}
                    }
                }
            }
            _ => {
                flush_group(&mut items, &mut imp_group, &mut imp_count, "import", src);
            }
        }
    }
    flush_group(&mut items, &mut imp_group, &mut imp_count, "import", src);
    items
}

fn push_python_class(items: &mut Vec<ItemSpan>, span_node: Node, class_node: Node, src: &str) {
    let cname = node_field_text(class_node, "name", src).unwrap_or_else(|| "class".into());
    push_node(items, "class", cname.clone(), span_node, None, src);
    if let Some(body) = class_node.child_by_field_name("body") {
        let mut cur = body.walk();
        for m in body.children(&mut cur) {
            match m.kind() {
                "function_definition" => {
                    if let Some(mname) = node_field_text(m, "name", src) {
                        push_node(items, "method", format!("{}::{}", cname, mname), m, None, src);
                    }
                }
                "decorated_definition" => {
                    if let Some(def) = m.child_by_field_name("definition") {
                        if def.kind() == "function_definition" {
                            if let Some(mname) = node_field_text(def, "name", src) {
                                push_node(
                                    items,
                                    "method",
                                    format!("{}::{}", cname, mname),
                                    m,
                                    None,
                                    src,
                                );
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

fn extract_js_ts(lang: Lang, src: &str) -> Vec<ItemSpan> {
    let Ok(Some(tree)) = parse_lang(lang, src) else {
        return Vec::new();
    };
    let root = tree.root_node();
    let mut items = Vec::new();
    let mut cursor = root.walk();

    let mut imp_group: Option<(usize, usize, usize, usize)> = None;
    let mut imp_count: usize = 0;

    for child in root.children(&mut cursor) {
        match child.kind() {
            "comment" => {}
            "import_statement" => {
                let sb = child.start_byte();
                let sl = child.start_position().row + 1;
                let eb = child.end_byte();
                let el = child.end_position().row + 1;
                match &mut imp_group {
                    Some((_, cur_eb, _, cur_el)) => {
                        *cur_eb = eb;
                        *cur_el = el;
                    }
                    None => imp_group = Some((sb, eb, sl, el)),
                }
            }
            "export_statement" => {
                flush_group(&mut items, &mut imp_group, &mut imp_count, "import", src);
                if let Some(decl) = child.child_by_field_name("declaration") {
                    push_js_ts_decl(&mut items, child, decl, src);
                }
            }
            _ => {
                flush_group(&mut items, &mut imp_group, &mut imp_count, "import", src);
                push_js_ts_decl(&mut items, child, child, src);
            }
        }
    }
    flush_group(&mut items, &mut imp_group, &mut imp_count, "import", src);
    items
}

fn push_js_ts_decl(items: &mut Vec<ItemSpan>, span_node: Node, decl: Node, src: &str) {
    match decl.kind() {
        "function_declaration" | "generator_function_declaration" => {
            let name = node_field_text(decl, "name", src).unwrap_or_else(|| "function".into());
            push_node(items, "fn", name, span_node, None, src);
        }
        "class_declaration" | "abstract_class_declaration" => {
            let cname = node_field_text(decl, "name", src).unwrap_or_else(|| "class".into());
            push_node(items, "class", cname.clone(), span_node, None, src);
            if let Some(body) = decl.child_by_field_name("body") {
                let mut cur = body.walk();
                for m in body.children(&mut cur) {
                    if m.kind() == "method_definition" {
                        if let Some(mname) = node_field_text(m, "name", src) {
                            push_node(
                                items,
                                "method",
                                format!("{}::{}", cname, mname),
                                m,
                                None,
                                src,
                            );
                        }
                    }
                }
            }
        }
        "interface_declaration" => {
            let name = node_field_text(decl, "name", src).unwrap_or_else(|| "interface".into());
            push_node(items, "interface", name, span_node, None, src);
        }
        "type_alias_declaration" => {
            let name = node_field_text(decl, "name", src).unwrap_or_else(|| "type".into());
            push_node(items, "type", name, span_node, None, src);
        }
        "enum_declaration" => {
            let name = node_field_text(decl, "name", src).unwrap_or_else(|| "enum".into());
            push_node(items, "enum", name, span_node, None, src);
        }
        "lexical_declaration" | "variable_declaration" => {
            let mut cur = decl.walk();
            for ch in decl.children(&mut cur) {
                if ch.kind() == "variable_declarator" {
                    if let Some(name) = node_field_text(ch, "name", src) {
                        push_node(items, "const", name, span_node, None, src);
                        break;
                    }
                }
            }
        }
        _ => {}
    }
}

fn extract_go(src: &str) -> Vec<ItemSpan> {
    let Ok(Some(tree)) = parse_lang(Lang::Go, src) else {
        return Vec::new();
    };
    let root = tree.root_node();
    let mut items = Vec::new();
    let mut cursor = root.walk();

    let mut imp_group: Option<(usize, usize, usize, usize)> = None;
    let mut imp_count: usize = 0;

    for child in root.children(&mut cursor) {
        match child.kind() {
            "comment" => {}
            "package_clause" | "import_declaration" => {
                let sb = child.start_byte();
                let sl = child.start_position().row + 1;
                let eb = child.end_byte();
                let el = child.end_position().row + 1;
                match &mut imp_group {
                    Some((_, cur_eb, _, cur_el)) => {
                        *cur_eb = eb;
                        *cur_el = el;
                    }
                    None => imp_group = Some((sb, eb, sl, el)),
                }
            }
            "function_declaration" => {
                flush_group(&mut items, &mut imp_group, &mut imp_count, "import", src);
                let name = node_field_text(child, "name", src).unwrap_or_else(|| "func".into());
                push_node(&mut items, "fn", name, child, None, src);
            }
            "method_declaration" => {
                flush_group(&mut items, &mut imp_group, &mut imp_count, "import", src);
                let mname = node_field_text(child, "name", src).unwrap_or_else(|| "method".into());
                let recv = go_receiver_type(child, src).unwrap_or_else(|| "Recv".into());
                push_node(&mut items, "method", format!("{}::{}", recv, mname), child, None, src);
            }
            "type_declaration" => {
                flush_group(&mut items, &mut imp_group, &mut imp_count, "import", src);
                let mut cur = child.walk();
                let mut found = None;
                for ch in child.children(&mut cur) {
                    if ch.kind() == "type_spec" {
                        found = node_field_text(ch, "name", src);
                        break;
                    }
                }
                let name = found.unwrap_or_else(|| "type".into());
                push_node(&mut items, "type", name, child, None, src);
            }
            "const_declaration" | "var_declaration" => {
                flush_group(&mut items, &mut imp_group, &mut imp_count, "import", src);
                let kind = if child.kind() == "const_declaration" {
                    "const"
                } else {
                    "var"
                };
                let mut cur = child.walk();
                let mut found = None;
                for ch in child.children(&mut cur) {
                    if ch.kind() == "const_spec" || ch.kind() == "var_spec" {
                        found = node_field_text(ch, "name", src);
                        break;
                    }
                }
                let name = found.unwrap_or_else(|| kind.into());
                push_node(&mut items, kind, name, child, None, src);
            }
            _ => {
                flush_group(&mut items, &mut imp_group, &mut imp_count, "import", src);
            }
        }
    }
    flush_group(&mut items, &mut imp_group, &mut imp_count, "import", src);
    items
}

fn go_receiver_type(method_node: Node, src: &str) -> Option<String> {
    let recv = method_node.child_by_field_name("receiver")?;
    let mut cur = recv.walk();
    for ch in recv.children(&mut cur) {
        if ch.kind() == "parameter_declaration" {
            if let Some(ty) = ch.child_by_field_name("type") {
                if let Some(txt) = node_text(ty, src) {
                    return Some(txt.trim_start_matches('*').to_string());
                }
            }
        }
    }
    None
}

fn check_sexpr(src: &str) -> Result<(), AkitError> {
    let bytes = src.as_bytes();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut col = 1usize;
    let mut stack: Vec<(u8, usize, usize)> = Vec::new();

    while i < bytes.len() {
        let b = bytes[i];
        if b == b';' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'"' {
            let (sl, sc) = (line, col);
            i += 1;
            col += 1;
            let mut closed = false;
            while i < bytes.len() {
                let c = bytes[i];
                if c == b'\\' && i + 1 < bytes.len() {
                    if bytes[i + 1] == b'\n' {
                        line += 1;
                        col = 1;
                    } else {
                        col += 2;
                    }
                    i += 2;
                    continue;
                }
                if c == b'"' {
                    i += 1;
                    col += 1;
                    closed = true;
                    break;
                }
                if c == b'\n' {
                    line += 1;
                    col = 1;
                } else {
                    col += 1;
                }
                i += 1;
            }
            if !closed {
                return Err(AkitError::new(
                    ExitCode::InvalidArgs,
                    format!("sexpr syntax error at L{}:C{}: unterminated string", sl, sc),
                ));
            }
            continue;
        }
        match b {
            b'(' | b'[' | b'{' => stack.push((b, line, col)),
            b')' | b']' | b'}' => {
                let expected_open = match b {
                    b')' => b'(',
                    b']' => b'[',
                    _ => b'{',
                };
                match stack.pop() {
                    Some((open, _, _)) if open == expected_open => {}
                    Some((open, ol, oc)) => {
                        return Err(AkitError::new(
                            ExitCode::InvalidArgs,
                            format!(
                                "sexpr syntax error at L{}:C{}: mismatched '{}' for '{}' opened at L{}:C{}",
                                line, col, b as char, open as char, ol, oc
                            ),
                        ));
                    }
                    None => {
                        return Err(AkitError::new(
                            ExitCode::InvalidArgs,
                            format!("sexpr syntax error at L{}:C{}: unexpected '{}'", line, col, b as char),
                        ));
                    }
                }
            }
            b'\n' => {
                line += 1;
                col = 0;
            }
            _ => {}
        }
        i += 1;
        col += 1;
    }

    if let Some((open, ol, oc)) = stack.last() {
        return Err(AkitError::new(
            ExitCode::InvalidArgs,
            format!(
                "sexpr syntax error at L{}:C{}: unclosed '{}'",
                ol, oc, *open as char
            ),
        ));
    }
    Ok(())
}

fn next_sexpr_token(bytes: &[u8], mut i: usize) -> Option<(String, usize)> {
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
        } else if b == b';' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else {
            break;
        }
    }
    if i >= bytes.len() {
        return None;
    }
    if bytes[i] == b'(' || bytes[i] == b')' || bytes[i] == b'[' || bytes[i] == b']' {
        return Some(((bytes[i] as char).to_string(), i + 1));
    }
    if bytes[i] == b'"' {
        let start = i;
        i += 1;
        while i < bytes.len() {
            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                i += 2;
            } else if bytes[i] == b'"' {
                i += 1;
                break;
            } else {
                i += 1;
            }
        }
        return Some((
            String::from_utf8_lossy(&bytes[start..i]).to_string(),
            i,
        ));
    }
    let start = i;
    while i < bytes.len()
        && !bytes[i].is_ascii_whitespace()
        && !matches!(bytes[i], b'(' | b')' | b'[' | b']' | b'{' | b'}' | b';' | b'"')
    {
        i += 1;
    }
    Some((String::from_utf8_lossy(&bytes[start..i]).to_string(), i))
}

fn extract_sexpr(src: &str) -> Vec<ItemSpan> {
    let bytes = src.as_bytes();
    let mut items = Vec::new();
    let mut imp_group: Option<(usize, usize, usize, usize)> = None;
    let mut imp_count: usize = 0;

    let mut i = 0usize;
    let mut line = 1usize;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b';' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'\n' {
            line += 1;
            i += 1;
            continue;
        }
        if b != b'(' {
            i += 1;
            continue;
        }

        let start_byte = i;
        let start_line = line;
        let mut depth = 0usize;
        let mut end_byte = i;
        let mut end_line = line;

        while i < bytes.len() {
            let c = bytes[i];
            if c == b';' {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            if c == b'"' {
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        if bytes[i + 1] == b'\n' {
                            line += 1;
                        }
                        i += 2;
                    } else if bytes[i] == b'"' {
                        i += 1;
                        break;
                    } else {
                        if bytes[i] == b'\n' {
                            line += 1;
                        }
                        i += 1;
                    }
                }
                continue;
            }
            if c == b'\n' {
                line += 1;
            } else if c == b'(' {
                depth += 1;
            } else if c == b')' {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    i += 1;
                    end_byte = i;
                    end_line = line;
                    break;
                }
            }
            i += 1;
        }
        if depth != 0 {
            break;
        }

        let Some((head, pos1)) = next_sexpr_token(bytes, start_byte + 1) else {
            continue;
        };
        if matches!(head.as_str(), "import" | "require" | "use" | "ns") {
            match &mut imp_group {
                Some((_, cur_eb, _, cur_el)) => {
                    *cur_eb = end_byte;
                    *cur_el = end_line;
                }
                None => imp_group = Some((start_byte, end_byte, start_line, end_line)),
            }
            continue;
        }

        flush_group(&mut items, &mut imp_group, &mut imp_count, "import", src);

        let name = match next_sexpr_token(bytes, pos1) {
            Some((t, pos2)) if t == "(" => {
                // Scheme style: (define (foo x y) ...)
                next_sexpr_token(bytes, pos2)
                    .map(|(inner, _)| inner)
                    .unwrap_or_else(|| head.clone())
            }
            Some((t, _)) if t != ")" => t,
            _ => head.clone(),
        };

        let kind = match head.as_str() {
            "fn" | "export-fn" | "defn" | "defn-" | "defun" | "define" => "fn",
            "struct" | "defstruct" | "defrecord" | "record" => "struct",
            "enum" | "deftype" => "enum",
            "global" | "def" | "defvar" | "defparameter" | "defconstant" | "const" => "global",
            "defmacro" | "macro" => "macro",
            _ => head.as_str(),
        };
        push_item_span(&mut items, kind, name, start_byte, end_byte, start_line, end_line, src);
    }

    flush_group(&mut items, &mut imp_group, &mut imp_count, "import", src);
    items
}
