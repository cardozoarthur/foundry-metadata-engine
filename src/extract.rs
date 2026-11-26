use super::*;
use serde_json::json;
use tree_sitter::{Language, Node, Parser};

const MAX_PARSE_BYTES: usize = 2 * 1024 * 1024;
const EXTRACTOR_VERSION: &str = "tree-sitter/1";

impl Repository {
    pub fn symbol(
        &self,
        path: &str,
        name: &str,
        revision: Revision<'_>,
        snippet: bool,
    ) -> Result<Vec<Value>, Error> {
        let record = self.get(path, revision)?;
        match record.status.as_str() {
            "fresh" => {}
            "missing" => return Err(Error::Unavailable("Metadata unavailable".into())),
            _ => {
                return Err(Error::Conflict(
                    "Metadata does not match the selected source".into(),
                ));
            }
        }
        let mut symbols: Vec<_> = record
            .symbols
            .into_iter()
            .filter(|symbol| symbol["name"].as_str() == Some(name))
            .collect();
        if !symbols.is_empty() && snippet {
            let size = self.git(&["cat-file", "-s", &record.git_blob_oid])?;
            let size = git_line(&size)?
                .parse::<usize>()
                .map_err(|_| Error::Unavailable("Invalid Git blob size".into()))?;
            if size > MAX_PARSE_BYTES {
                return Err(Error::Unavailable(
                    "Source exceeds the 2 MiB snippet lookup limit".into(),
                ));
            }
            let blob = self.git(&["cat-file", "blob", &record.git_blob_oid])?;
            let text = std::str::from_utf8(&blob)
                .map_err(|_| Error::Unavailable("Snippet lookup requires UTF-8 text".into()))?;
            let line_offsets: Vec<_> = std::iter::once(0)
                .chain(text.match_indices('\n').map(|(index, _)| index + 1))
                .collect();
            for symbol in &mut symbols {
                let start = symbol_offset(
                    symbol,
                    "start_line",
                    "start_column",
                    &line_offsets,
                    text.len(),
                )?;
                let end =
                    symbol_offset(symbol, "end_line", "end_column", &line_offsets, text.len())?;
                if end.saturating_sub(start) > 4096 {
                    return Err(Error::Unavailable(
                        "Requested symbol exceeds the 4 KiB snippet limit".into(),
                    ));
                }
                let excerpt = text
                    .get(start..end)
                    .ok_or_else(|| Error::Conflict("Invalid recorded symbol range".into()))?;
                symbol["snippet"] = json!(excerpt);
            }
            check_size(serde_json::to_vec(&symbols)?.len() as u64)?;
        }
        Ok(symbols)
    }
    pub fn refresh(&self, path: &str) -> Result<Record, Error> {
        let _lock = self.write_lock()?;
        let mut record = self.get(path, Revision::Index)?;
        let oid = self
            .entry(path, Revision::Index)?
            .ok_or_else(|| Error::Unavailable("Source is absent from the Git index".into()))?;
        if record.git_blob_oid != oid
            && (record.description.is_some() || !record.contracts.is_empty())
        {
            return Err(Error::Conflict(
                "Refresh would rebind an existing description or contract".into(),
            ));
        }
        record.git_blob_oid = oid;
        record.content_sha256 = self.hash_blob(&record.git_blob_oid)?;
        record.status = "fresh".into();
        record.symbols.clear();
        record.imports.clear();
        record.exports.clear();
        record.language = None;
        record.extractor_version = EXTRACTOR_VERSION.into();
        for key in ["language", "symbols", "imports", "exports"] {
            record.provenance.remove(key);
        }
        if let Some((name, grammar)) = grammar(path) {
            record.language = Some(name.into());
            let size = self.git(&["cat-file", "-s", &record.git_blob_oid])?;
            let size: usize = git_line(&size)?
                .parse()
                .map_err(|_| Error::Unavailable("Invalid Git blob size".into()))?;
            if size > MAX_PARSE_BYTES {
                return Err(Error::Unavailable(
                    "Source exceeds the 2 MiB parser limit".into(),
                ));
            }
            let source = self.git(&["cat-file", "blob", &record.git_blob_oid])?;
            if lfs::lfs_pointer(&source).is_some() {
                self.persist_record(&record)?;
                return Ok(record);
            }
            if source.contains(&0) || std::str::from_utf8(&source).is_err() {
                return Err(Error::Unavailable(
                    "Syntax extraction requires UTF-8 text".into(),
                ));
            }
            let mut parser = Parser::new();
            parser
                .set_language(&grammar)
                .map_err(|error| Error::Unavailable(error.to_string()))?;
            let tree = parser
                .parse(&source, None)
                .ok_or_else(|| Error::Unavailable("Parser yielded no tree".into()))?;
            if tree.root_node().has_error() {
                return Err(Error::Conflict(
                    "Staged source contains syntax errors".into(),
                ));
            }
            extract(tree.root_node(), &source, name, &mut record);
            for key in ["language", "symbols", "imports", "exports"] {
                record.provenance.insert(
                    key.into(),
                    json!({
                        "source": "deterministic",
                        "content_sha256": record.content_sha256,
                        "extractor_version": EXTRACTOR_VERSION,
                        "confidence": 1.0
                    }),
                );
            }
        }
        self.persist_record(&record)?;
        Ok(record)
    }
}

fn symbol_offset(
    symbol: &Value,
    line: &str,
    column: &str,
    offsets: &[usize],
    byte_len: usize,
) -> Result<usize, Error> {
    let index = |key: &str| {
        symbol[key]
            .as_u64()
            .and_then(|value| usize::try_from(value).ok())
            .and_then(|value| value.checked_sub(1))
            .ok_or_else(|| Error::Conflict("Invalid recorded symbol position".into()))
    };
    let row = index(line)?;
    let column = index(column)?;
    offsets
        .get(row)
        .and_then(|start| start.checked_add(column))
        .filter(|byte| {
            offsets
                .get(row + 1)
                .map_or(*byte <= byte_len, |next| *byte < *next)
        })
        .ok_or_else(|| Error::Conflict("Invalid recorded symbol position".into()))
}
fn grammar(path: &str) -> Option<(&'static str, Language)> {
    match path.rsplit_once('.')?.1 {
        "py" | "pyi" => Some(("python", tree_sitter_python::LANGUAGE.into())),
        "rs" => Some(("rust", tree_sitter_rust::LANGUAGE.into())),
        "ts" | "mts" | "cts" => Some((
            "typescript",
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        )),
        "tsx" => Some(("typescript", tree_sitter_typescript::LANGUAGE_TSX.into())),
        "js" | "jsx" | "mjs" | "cjs" => {
            Some(("javascript", tree_sitter_javascript::LANGUAGE.into()))
        }
        _ => None,
    }
}

fn extract(root: Node<'_>, source: &[u8], language: &str, record: &mut Record) {
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        if language == "python" {
            python_imports(node, source, &mut record.imports);
        } else if matches!(node.kind(), "import_statement" | "use_declaration")
            && let Some(item) = node
                .child_by_field_name("source")
                .or_else(|| node.child_by_field_name("argument"))
            && let Ok(text) = item.utf8_text(source)
        {
            record.imports.push(json!(text.trim_matches(['\'', '"'])));
        }
        if matches!(
            node.kind(),
            "function_item"
                | "function_signature_item"
                | "struct_item"
                | "enum_item"
                | "trait_item"
                | "const_item"
                | "type_item"
                | "mod_item"
                | "function_declaration"
                | "class_declaration"
                | "interface_declaration"
                | "type_alias_declaration"
                | "variable_declarator"
                | "method_definition"
                | "function_definition"
                | "class_definition"
        ) && let Some(name) = node
            .child_by_field_name("name")
            .filter(|child| {
                matches!(
                    child.kind(),
                    "identifier" | "type_identifier" | "property_identifier"
                )
            })
            .and_then(|child| child.utf8_text(source).ok())
        {
            let declaration = node
                .parent()
                .filter(|parent| language == "python" && parent.kind() == "decorated_definition")
                .unwrap_or(node);
            let start = declaration.start_position();
            let end = declaration.end_position();
            record.symbols.push(json!({
                "name": name, "kind": node.kind(),
                "start_line": start.row + 1, "start_column": start.column + 1,
                "end_line": end.row + 1, "end_column": end.column + 1
            }));
            let mut children = node.walk();
            let exported = if language == "rust" {
                node.parent() == Some(root)
                    && node.named_children(&mut children).any(|child| {
                        child.kind() == "visibility_modifier"
                            && child.utf8_text(source) == Ok("pub")
                    })
            } else if language == "python" {
                declaration.parent() == Some(root) && !name.starts_with('_')
            } else {
                let declaration = node
                    .parent()
                    .filter(|_| node.kind() == "variable_declarator")
                    .unwrap_or(node);
                declaration
                    .parent()
                    .is_some_and(|parent| parent.kind() == "export_statement")
            };
            if exported {
                record.exports.push(json!(name));
            }
        }
        if cursor.goto_first_child() {
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return;
            }
        }
    }
}

fn python_imports(node: Node<'_>, source: &[u8], imports: &mut Vec<Value>) {
    match node.kind() {
        "future_import_statement" => imports.push(json!("__future__")),
        "import_from_statement" => {
            if let Some(module) = node.child_by_field_name("module_name")
                && let Ok(text) = module.utf8_text(source)
            {
                imports.push(json!(text));
            }
        }
        "import_statement" => {
            let mut cursor = node.walk();
            for item in node.children_by_field_name("name", &mut cursor) {
                let module = item.child_by_field_name("name").unwrap_or(item);
                if let Ok(text) = module.utf8_text(source) {
                    imports.push(json!(text));
                }
            }
        }
        _ => {}
    }
}
