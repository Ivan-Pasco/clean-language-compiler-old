/*
 * Clean Language Server - Completion Provider
 *
 * Provides intelligent autocompletion for Clean Language including:
 * - Keywords and syntax patterns
 * - Built-in functions and namespaces (read from the compiler's symbol table)
 * - Methods of built-in types and type names
 * - Apply-block completions
 * - Language constructs
 * - Plugin-provided completions (dynamic)
 */

use crate::language::{
    builtin_description, builtins, is_identifier_char, type_info, BuiltinFunction,
    BuiltinNamespace, Method, TypeInfo, TYPES,
};
use clean_language_compiler::plugins::{
    LanguageRegistry, PluginCompletionItem, PluginCompletionKind, PluginLspContext, PluginRegistry,
};
use ropey::Rope;
use std::sync::Arc;
use tower_lsp::lsp_types::*;

pub struct CompletionProvider {
    /// Plugin registry for dynamic completions (WASM plugins)
    plugin_registry: Option<Arc<PluginRegistry>>,
    /// Language registry for static completions (plugin.toml definitions)
    language_registry: Option<Arc<LanguageRegistry>>,
}

impl CompletionProvider {
    pub fn new() -> Self {
        Self {
            plugin_registry: None,
            language_registry: None,
        }
    }

    /// Create a completion provider with both plugin and language registries
    pub fn with_language_registry(
        plugin_registry: Arc<PluginRegistry>,
        language_registry: Arc<LanguageRegistry>,
    ) -> Self {
        Self {
            plugin_registry: Some(plugin_registry),
            language_registry: Some(language_registry),
        }
    }

    pub async fn provide_completions(
        &self,
        text: &Rope,
        position: Position,
    ) -> Vec<CompletionItem> {
        let mut completions = Vec::new();

        // Get the current line and character context
        let line_idx = position.line as usize;
        let char_idx = position.character as usize;

        if line_idx >= text.len_lines() {
            return completions;
        }

        let line = text.line(line_idx);
        let line_str = line.to_string();
        let prefix = if char_idx <= line_str.len() {
            &line_str[..char_idx]
        } else {
            &line_str
        };

        // Check if we're inside a plugin block
        let text_str = text.to_string();
        if let Some(block_name) = self.detect_plugin_block_context(&text_str, line_idx) {
            // Get plugin-specific completions from WASM plugins
            completions.extend(self.get_plugin_completions(
                &block_name,
                &text_str,
                line_idx,
                char_idx,
                prefix,
            ));
            // Get completions from static language definitions
            completions.extend(self.get_language_registry_completions(&block_name, prefix));
        }

        // Get completions from language registry based on context
        completions.extend(self.get_context_aware_completions(prefix));

        // Check for different completion contexts
        if self.is_after_dot(prefix) {
            // Namespace functions or methods after a dot (e.g., "math.", "name.")
            let text_before: String = text_str
                .lines()
                .take(line_idx + 1)
                .collect::<Vec<_>>()
                .join("\n");
            completions.extend(self.get_method_completions(prefix, &text_before));
        } else if self.is_inside_tests_block(&text_str, line_idx) {
            completions.extend(self.get_tests_block_completions(prefix));
        } else if self.is_apply_block_context(prefix) {
            // Apply-block completions (e.g., after "identifier:")
            completions.extend(self.get_apply_block_completions(prefix));
            // Also add plugin block completions
            completions.extend(self.get_plugin_block_completions());
        } else if self.is_type_context(prefix) {
            // Type completions (e.g., function parameters, variable declarations)
            completions.extend(self.get_type_completions());
        } else {
            // General keyword and language construct completions
            if prefix.trim().is_empty() {
                completions.extend(self.get_function_completions());
            }
            completions.extend(self.get_keyword_completions(prefix));
            completions.extend(self.get_builtin_function_completions());
            // Add plugin block completions at top level too
            completions.extend(self.get_plugin_block_completions());
        }

        completions
    }

    /// Detect if we're inside a plugin block and return the block name
    fn detect_plugin_block_context(&self, text: &str, current_line: usize) -> Option<String> {
        let registry = self.plugin_registry.as_ref()?;
        let lines: Vec<&str> = text.lines().collect();

        // Search backwards from current line to find a block declaration
        for i in (0..=current_line).rev() {
            if i >= lines.len() {
                continue;
            }
            let line = lines[i].trim();

            // Check if this line starts a block
            if line.ends_with(':') && !line.starts_with('#') {
                let block_name = line.trim_end_matches(':');
                if registry.handles(block_name) {
                    return Some(block_name.to_string());
                }
            }

            // If we hit an unindented non-empty line that isn't a block, we're not in a block
            if !lines[i].starts_with('\t') && !lines[i].starts_with("    ") && !line.is_empty() {
                // Unless this is the block declaration itself
                if !line.ends_with(':') {
                    return None;
                }
            }
        }

        None
    }

    /// Get completions from plugins for the current block context
    fn get_plugin_completions(
        &self,
        block_name: &str,
        text: &str,
        line: usize,
        column: usize,
        prefix: &str,
    ) -> Vec<CompletionItem> {
        let registry = match &self.plugin_registry {
            Some(r) => r,
            None => return Vec::new(),
        };

        let ctx = PluginLspContext::new(block_name, text, prefix).at_position(line, column);

        let plugin_completions = registry.get_completions(block_name, &ctx);
        plugin_completions
            .into_iter()
            .map(|item| self.convert_plugin_completion(item))
            .collect()
    }

    /// Get block-level completions from all plugins
    fn get_plugin_block_completions(&self) -> Vec<CompletionItem> {
        let registry = match &self.plugin_registry {
            Some(r) => r,
            None => return Vec::new(),
        };

        registry
            .get_block_completions()
            .into_iter()
            .map(|item| self.convert_plugin_completion(item))
            .collect()
    }

    /// Convert a plugin completion item to an LSP completion item
    /// Plugin items use MODULE icon (purple) to differentiate from built-in FUNCTION (blue)
    fn convert_plugin_completion(&self, item: PluginCompletionItem) -> CompletionItem {
        CompletionItem {
            label: item.label,
            // Use MODULE for plugin functions (purple icon) vs FUNCTION for built-ins (blue icon)
            kind: Some(match item.kind {
                PluginCompletionKind::Keyword => CompletionItemKind::KEYWORD,
                PluginCompletionKind::Function => CompletionItemKind::MODULE, // Purple icon for plugin functions
                PluginCompletionKind::Snippet => CompletionItemKind::SNIPPET,
                PluginCompletionKind::Type => CompletionItemKind::TYPE_PARAMETER,
                PluginCompletionKind::Property => CompletionItemKind::PROPERTY,
                PluginCompletionKind::Variable => CompletionItemKind::VARIABLE,
                PluginCompletionKind::Operator => CompletionItemKind::OPERATOR,
            }),
            detail: item.detail,
            documentation: item.documentation.map(Documentation::String),
            insert_text: item.insert_text,
            insert_text_format: if item.is_snippet {
                Some(InsertTextFormat::SNIPPET)
            } else {
                Some(InsertTextFormat::PLAIN_TEXT)
            },
            ..Default::default()
        }
    }

    /// Get completions from static language registry definitions for a specific block
    fn get_language_registry_completions(
        &self,
        _block_name: &str,
        prefix: &str,
    ) -> Vec<CompletionItem> {
        let registry = match &self.language_registry {
            Some(r) => r,
            None => return Vec::new(),
        };

        let mut completions = Vec::new();

        // Get keywords for this block context
        for keyword in registry.keywords_for_context("block") {
            if keyword
                .name
                .to_lowercase()
                .starts_with(&prefix.to_lowercase())
            {
                completions.push(CompletionItem {
                    label: keyword.name.clone(),
                    kind: Some(CompletionItemKind::KEYWORD),
                    detail: Some(format!("Keyword ({})", keyword.plugin_name)),
                    documentation: Some(Documentation::String(keyword.description.clone())),
                    insert_text: Some(keyword.name.clone()),
                    ..Default::default()
                });
            }
        }

        // Get types from the registry
        for type_name in registry.all_types() {
            if type_name.to_lowercase().starts_with(&prefix.to_lowercase()) {
                if let Some(type_info) = registry.get_type(type_name) {
                    completions.push(CompletionItem {
                        label: type_name.to_string(),
                        kind: Some(CompletionItemKind::TYPE_PARAMETER),
                        detail: Some(format!("Type ({})", type_info.plugin_name)),
                        documentation: Some(Documentation::String(type_info.description.clone())),
                        insert_text: Some(type_name.to_string()),
                        ..Default::default()
                    });
                }
            }
        }

        // Get functions from the registry (plugin functions use MODULE icon - purple)
        for func_name in registry.all_functions() {
            if func_name.to_lowercase().starts_with(&prefix.to_lowercase()) {
                if let Some(func_info) = registry.get_function(func_name) {
                    completions.push(CompletionItem {
                        label: func_name.to_string(),
                        kind: Some(CompletionItemKind::MODULE), // Purple icon for plugin functions
                        detail: Some(func_info.signature.clone()),
                        documentation: Some(Documentation::String(format!(
                            "{}\n\n📦 Plugin: {}",
                            func_info.description, func_info.plugin_name
                        ))),
                        insert_text: Some(format!("{}()", func_name)),
                        ..Default::default()
                    });
                }
            }
        }

        // Get snippet completions
        for snippet in registry.get_completions(prefix) {
            completions.push(CompletionItem {
                label: snippet.trigger.clone(),
                kind: Some(CompletionItemKind::SNIPPET),
                detail: snippet.description.clone(),
                documentation: Some(Documentation::String(format!(
                    "Plugin: {}",
                    snippet.plugin_name
                ))),
                insert_text: Some(snippet.insert.clone()),
                insert_text_format: Some(InsertTextFormat::SNIPPET),
                ..Default::default()
            });
        }

        completions
    }

    /// Get context-aware completions from language registry
    fn get_context_aware_completions(&self, prefix: &str) -> Vec<CompletionItem> {
        let registry = match &self.language_registry {
            Some(r) => r,
            None => return Vec::new(),
        };

        let mut completions = Vec::new();

        // Add block-level completions (e.g., "data:", "endpoints:") - plugin blocks use MODULE icon
        for block_name in registry.all_blocks() {
            if block_name
                .to_lowercase()
                .starts_with(&prefix.to_lowercase())
            {
                if let Some(block_info) = registry.get_block(block_name) {
                    completions.push(CompletionItem {
                        label: format!("{}:", block_name),
                        kind: Some(CompletionItemKind::MODULE), // Purple icon for plugin blocks
                        detail: Some(format!("📦 {}", block_info.plugin_name)),
                        documentation: block_info.description.as_ref().map(|d| {
                            Documentation::String(format!(
                                "{}\n\n📦 Plugin: {}",
                                d, block_info.plugin_name
                            ))
                        }),
                        insert_text: Some(format!("{}:\n\t${{1:content}}", block_name)),
                        insert_text_format: Some(InsertTextFormat::SNIPPET),
                        ..Default::default()
                    });
                }
            }
        }

        // Add expression-context keywords
        for keyword in registry.keywords_for_context("expression") {
            if keyword
                .name
                .to_lowercase()
                .starts_with(&prefix.to_lowercase())
            {
                completions.push(CompletionItem {
                    label: keyword.name.clone(),
                    kind: Some(CompletionItemKind::KEYWORD),
                    detail: Some(format!("Keyword ({})", keyword.plugin_name)),
                    documentation: Some(Documentation::String(keyword.description.clone())),
                    insert_text: Some(keyword.name.clone()),
                    ..Default::default()
                });
            }
        }

        completions
    }

    fn is_after_dot(&self, prefix: &str) -> bool {
        prefix.trim_end().ends_with('.')
    }

    /// Returns true when the cursor is inside a `tests:` block.
    fn is_inside_tests_block(&self, text: &str, current_line: usize) -> bool {
        let lines: Vec<&str> = text.lines().collect();
        for i in (0..=current_line.min(lines.len().saturating_sub(1))).rev() {
            let trimmed = lines[i].trim();
            if trimmed == "tests:" {
                return true;
            }
            // A top-level non-indented, non-empty line that isn't tests: ends the search
            if !lines[i].starts_with('\t') && !lines[i].starts_with("    ") && !trimmed.is_empty() {
                return false;
            }
        }
        false
    }

    /// Completions offered when the cursor is inside a `tests:` block.
    fn get_tests_block_completions(&self, prefix: &str) -> Vec<CompletionItem> {
        let trimmed = prefix.trim();

        let mut items: Vec<CompletionItem> = TEST_SNIPPETS
            .iter()
            .enumerate()
            .map(
                |(order, (label, detail, documentation, snippet))| CompletionItem {
                    label: label.to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some(detail.to_string()),
                    documentation: Some(Documentation::String(documentation.to_string())),
                    insert_text: Some(snippet.to_string()),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    sort_text: Some(format!("{order}_test")),
                    ..Default::default()
                },
            )
            .collect();

        if !trimmed.is_empty() {
            items.retain(|item| item.label.to_lowercase().contains(&trimmed.to_lowercase()));
        }

        items
    }

    fn is_apply_block_context(&self, prefix: &str) -> bool {
        prefix.trim_end().ends_with(':')
    }

    fn is_type_context(&self, prefix: &str) -> bool {
        // Check if we're in a position where type annotation is expected
        prefix.contains("(") || prefix.contains(":")
    }

    /// Completions after `receiver.`: the functions of a built-in namespace,
    /// or the methods of the receiver's type. When the type cannot be told
    /// from the text, the methods of every built-in type are offered, each
    /// naming the types that have it.
    fn get_method_completions(&self, prefix: &str, text_before: &str) -> Vec<CompletionItem> {
        match receiver_before_dot(prefix, text_before) {
            Receiver::Namespace(namespace) => namespace
                .functions
                .iter()
                .map(|function| self.create_builtin_completion(function))
                .collect(),
            Receiver::Value(info) => info
                .methods
                .iter()
                .map(|method| self.create_method_completion(method, info.name))
                .collect(),
            Receiver::Unknown => {
                // One item per distinct call; `length()` names every type
                // that has it.
                let mut merged: Vec<(&Method, Vec<&str>)> = Vec::new();
                for info in TYPES {
                    for method in info.methods {
                        match merged
                            .iter_mut()
                            .find(|(known, _)| known.snippet == method.snippet)
                        {
                            Some((_, types)) => types.push(info.name),
                            None => merged.push((method, vec![info.name])),
                        }
                    }
                }
                merged
                    .into_iter()
                    .map(|(method, types)| self.create_method_completion(method, &types.join(", ")))
                    .collect()
            }
        }
    }

    /// Completions for the indented lines of an apply-block, after
    /// `identifier:` (apply-blocks.md). A type heads a block of declarations;
    /// a method or `print` heads a block of one value per line.
    fn get_apply_block_completions(&self, prefix: &str) -> Vec<CompletionItem> {
        let head = prefix.trim().trim_end_matches(':');
        if is_type_text(head) {
            vec![self.create_snippet_completion(
                "declarations",
                "One variable of this type per line",
                APPLY_DECLARATIONS_SNIPPET,
            )]
        } else if head == "print" || is_method_path(head) {
            vec![self.create_snippet_completion(
                "items",
                "One call per line, each with one value",
                APPLY_ITEMS_SNIPPET,
            )]
        } else {
            Vec::new()
        }
    }

    fn get_type_completions(&self) -> Vec<CompletionItem> {
        TYPES
            .iter()
            .map(|info| CompletionItem {
                label: info.name.to_string(),
                kind: Some(CompletionItemKind::TYPE_PARAMETER),
                detail: Some(info.description.to_string()),
                documentation: Some(Documentation::String(format!(
                    "Clean Language type: {}",
                    info.description
                ))),
                insert_text: Some(info.snippet.to_string()),
                insert_text_format: Some(InsertTextFormat::SNIPPET),
                ..Default::default()
            })
            .collect()
    }

    fn get_function_completions(&self) -> Vec<CompletionItem> {
        FUNCTION_SNIPPETS
            .iter()
            .map(|(label, description, snippet)| {
                self.create_snippet_completion(label, description, snippet)
            })
            .collect()
    }

    fn get_keyword_completions(&self, prefix: &str) -> Vec<CompletionItem> {
        let word = current_word(prefix).to_lowercase();

        KEYWORDS
            .iter()
            .filter(|(keyword, _, _)| keyword.to_lowercase().starts_with(&word))
            .map(|(keyword, description, snippet)| CompletionItem {
                label: keyword.to_string(),
                kind: Some(CompletionItemKind::KEYWORD),
                detail: Some(description.to_string()),
                documentation: Some(Documentation::String(format!(
                    "Clean Language keyword: {description}"
                ))),
                insert_text: Some(snippet.to_string()),
                insert_text_format: Some(InsertTextFormat::SNIPPET),
                ..Default::default()
            })
            .collect()
    }

    /// The built-in functions and namespaces of the compiler's symbol table.
    fn get_builtin_function_completions(&self) -> Vec<CompletionItem> {
        let builtins = builtins();
        let functions = builtins
            .functions
            .iter()
            .map(|function| self.create_builtin_completion(function));
        let namespaces = builtins.namespaces.iter().map(|namespace| {
            let members: Vec<&str> = namespace
                .functions
                .iter()
                .map(|function| function.name.as_str())
                .collect();
            CompletionItem {
                label: namespace.name.clone(),
                kind: Some(CompletionItemKind::MODULE),
                detail: Some("Built-in namespace".to_string()),
                documentation: Some(Documentation::String(format!(
                    "{}: {}",
                    namespace.name,
                    members.join(", ")
                ))),
                insert_text: Some(namespace.name.clone()),
                ..Default::default()
            }
        });
        functions.chain(namespaces).collect()
    }

    fn create_builtin_completion(&self, function: &BuiltinFunction) -> CompletionItem {
        let signature = function.signature();
        let documentation = match builtin_description(&function.qualified) {
            Some(description) => format!("{signature}\n\n{description}"),
            None => signature.clone(),
        };
        CompletionItem {
            label: function.name.clone(),
            kind: Some(if function.is_value {
                CompletionItemKind::CONSTANT
            } else {
                CompletionItemKind::FUNCTION
            }),
            detail: Some(signature),
            documentation: Some(Documentation::String(documentation)),
            insert_text: Some(function.snippet()),
            insert_text_format: Some(InsertTextFormat::SNIPPET),
            ..Default::default()
        }
    }

    /// `types` names the type (or types) whose values have the method.
    fn create_method_completion(&self, method: &Method, types: &str) -> CompletionItem {
        CompletionItem {
            label: method.name.to_string(),
            kind: Some(CompletionItemKind::METHOD),
            detail: Some(format!("{} ({types})", method.returns)),
            documentation: Some(Documentation::String(format!(
                "Method of {types}, returns {}\n\n{}",
                method.returns, method.description
            ))),
            insert_text: Some(method.snippet.to_string()),
            insert_text_format: Some(InsertTextFormat::SNIPPET),
            ..Default::default()
        }
    }

    fn create_snippet_completion(
        &self,
        name: &str,
        description: &str,
        insert_text: &str,
    ) -> CompletionItem {
        CompletionItem {
            label: name.to_string(),
            kind: Some(CompletionItemKind::SNIPPET),
            detail: Some(description.to_string()),
            documentation: Some(Documentation::String(format!(
                "Code snippet: {description}"
            ))),
            insert_text: Some(insert_text.to_string()),
            insert_text_format: Some(InsertTextFormat::SNIPPET),
            ..Default::default()
        }
    }
}

/// Keywords as (label, description, snippet). The compiler has no public
/// keyword table with snippets; the test `every_keyword_snippet_compiles`
/// compiles each one.
pub(crate) const KEYWORDS: &[(&str, &str, &str)] = &[
    (
        "libraries",
        "Libraries this file uses (first line of the file)",
        "libraries: ${1:server}",
    ),
    (
        "import",
        "Other .cln files this file uses, one path per line",
        "import:\n\t${1:path}",
    ),
    ("start", "Entry point block", "start:\n\t${1:body}"),
    (
        "state",
        "State block: file-level variables, each with a starting value",
        "state:\n\t${1:integer} ${2:name} = ${3:0}",
    ),
    (
        "constant",
        "Constant block: values fixed at build time",
        "constant:\n\t${1:integer} ${2:NAME} = ${3:0}",
    ),
    (
        "functions",
        "Functions block",
        "functions:\n\t${1:void} ${2:name}(${3:parameters})\n\t\t${4:body}",
    ),
    (
        "class",
        "Class declaration",
        "class ${1:ClassName}\n\tpublic:\n\t\t${2:string} ${3:name}",
    ),
    (
        "public",
        "Public section of a class, `functions:` or `state:`",
        "public:\n\t${1:string} ${2:name}",
    ),
    (
        "constructor",
        "Class constructor",
        "constructor(${1:parameters})\n\t${2:body}",
    ),
    ("is", "Class inheritance", "is ${1:ParentClass}"),
    (
        "can",
        "Capability: declared as `can Name:`, claimed in a class header",
        "can ${1:Name}",
    ),
    ("base", "Parent constructor call", "base(${1:arguments})"),
    ("if", "If statement", "if ${1:condition}\n\t${2:body}"),
    (
        "else if",
        "Else-if branch",
        "else if ${1:condition}\n\t${2:body}",
    ),
    ("else", "Else branch", "else\n\t${1:body}"),
    (
        "iterate",
        "Iterate over a range, a list or a string",
        "iterate ${1:i} in ${2:1} to ${3:10}\n\t${4:body}",
    ),
    ("while", "While loop", "while ${1:condition}\n\t${2:body}"),
    ("break", "Leave the loop", "break"),
    ("continue", "Go to the next turn of the loop", "continue"),
    ("return", "Return statement", "return ${1:value}"),
    (
        "onError",
        "Fallback when the expression before it fails",
        "onError ${1:fallback}",
    ),
    (
        "watch",
        "Watch block: runs after a state variable changes",
        "watch ${1:name}:\n\t${2:body}",
    ),
    (
        "computed",
        "Computed block inside `state:`: read-only derived values",
        "computed:\n\t${1:string} ${2:name}\n\t\treturn ${3:expression}",
    ),
    (
        "always",
        "Conditions checked after every change (last in `state:`, first in a class)",
        "always:\n\t${1:condition}",
    ),
    (
        "tests",
        "Tests block",
        "tests:\n\t\"${1:description}\": ${2:expression} == ${3:expected}",
    ),
];

/// Snippets offered on an empty line, as (label, description, snippet).
const FUNCTION_SNIPPETS: &[(&str, &str, &str)] = &[
    (
        "function",
        "Function declaration (inside `functions:`)",
        "${1:void} ${2:name}(${3:parameters})\n\t${4:body}",
    ),
    ("start_block", "Entry point block", "start:\n\t${1:body}"),
];

/// Snippets inside a `tests:` block, as (label, detail, documentation,
/// snippet).
const TEST_SNIPPETS: &[(&str, &str, &str, &str)] = &[
    (
        "\"name\": expression == expected",
        "One-line test",
        "Passes when the expression equals the expected value. Run with `cln test`.",
        "\"${1:description}\": ${2:expression} == ${3:expected}",
    ),
    (
        "\"name\": body with assert",
        "Body test",
        "Runs the statements; every `assert` line must hold. Run with `cln test`.",
        "\"${1:description}\":\n\tassert ${2:condition}",
    ),
];

/// Inserted after `type:`: one declaration per indented line.
const APPLY_DECLARATIONS_SNIPPET: &str = "\n\t${1:name} = ${2:value}";

/// Inserted after `target:`: one argument per indented line.
const APPLY_ITEMS_SNIPPET: &str = "\n\t${1:value}\n\t${2:value}";

/// What stands before the dot the cursor follows.
enum Receiver {
    Namespace(&'static BuiltinNamespace),
    Value(&'static TypeInfo),
    Unknown,
}

/// The longest end of `text` made only of characters `keep` accepts.
fn trailing(text: &str, keep: impl Fn(char) -> bool) -> &str {
    let start = text
        .char_indices()
        .rev()
        .take_while(|(_, c)| keep(*c))
        .last()
        .map_or(text.len(), |(index, _)| index);
    &text[start..]
}

/// The identifier the cursor is in (empty between words).
fn current_word(prefix: &str) -> &str {
    trailing(prefix, is_identifier_char)
}

/// Classify the receiver of `prefix`, which ends with a dot. `text_before`
/// is the document up to and including the cursor's line.
fn receiver_before_dot(prefix: &str, text_before: &str) -> Receiver {
    let Some(before) = prefix.trim_end().strip_suffix('.') else {
        return Receiver::Unknown;
    };
    if before.ends_with('"') {
        return type_info("string").map_or(Receiver::Unknown, Receiver::Value);
    }
    let name = current_word(before);
    let qualifier = before[..before.len() - name.len()].chars().next_back();
    if name.is_empty() || qualifier == Some('.') {
        // The result of a call, an element, or a field of something else.
        return Receiver::Unknown;
    }
    // A namespace name is reserved, so no variable hides it.
    if let Some(namespace) = builtins().namespace(name) {
        return Receiver::Namespace(namespace);
    }
    declared_type(text_before, name).map_or(Receiver::Unknown, Receiver::Value)
}

/// The built-in type `name` is declared with (`string name`, as a variable,
/// a field or a parameter), looking at the nearest declaration first. `None`
/// for a class, an optional (`string?` must be narrowed first) and a name
/// that is not declared with a type in front of it.
fn declared_type(text: &str, name: &str) -> Option<&'static TypeInfo> {
    for line in text.lines().rev() {
        let mut search_from = 0;
        while let Some(found) = line[search_from..].find(name) {
            let start = search_from + found;
            let end = start + name.len();
            search_from = end;
            let whole_word = !line[end..].starts_with(is_identifier_char)
                && !line[..start].ends_with(is_identifier_char);
            if !whole_word {
                continue;
            }
            if let Some(type_text) = line[..start].strip_suffix(' ') {
                if let Some(info) = trailing_type(type_text) {
                    return Some(info);
                }
            }
        }
    }
    None
}

/// The built-in type `text` ends with (`\tlist<string>.line`, `(integer:8`).
fn trailing_type(text: &str) -> Option<&'static TypeInfo> {
    let mut text = text;
    while let Some(stripped) = [".line", ".pile", ".unique"]
        .iter()
        .find_map(|behavior| text.strip_suffix(behavior))
    {
        text = stripped;
    }
    let (head, base) = if text.ends_with('>') {
        let mut depth = 0usize;
        let mut open = None;
        for (index, c) in text.char_indices().rev() {
            match c {
                '>' => depth += 1,
                '<' => {
                    depth -= 1;
                    if depth == 0 {
                        open = Some(index);
                        break;
                    }
                }
                _ => {}
            }
        }
        let generic = &text[..open?];
        let base = current_word(generic);
        (&generic[..generic.len() - base.len()], base)
    } else {
        let sized = trailing(text, |c| is_identifier_char(c) || c == ':');
        (
            &text[..text.len() - sized.len()],
            sized.split(':').next().unwrap_or(sized),
        )
    };
    if head.ends_with('.') {
        return None;
    }
    type_info(base).filter(|info| !info.methods.is_empty())
}

/// `text` is a type as written at the head of a typed apply-block: a
/// built-in type (with its arguments, size or `?`) or a class name.
fn is_type_text(text: &str) -> bool {
    let base_end = text
        .find(|c: char| !is_identifier_char(c))
        .unwrap_or(text.len());
    let base = &text[..base_end];
    let is_class = base.chars().next().is_some_and(char::is_uppercase) && base_end == text.len();
    is_class || type_info(base).is_some_and(|info| info.name != "void")
}

/// `text` is `receiver.method`, as at the head of an apply-block of calls.
fn is_method_path(text: &str) -> bool {
    text.contains('.')
        && text
            .split('.')
            .all(|part| !part.is_empty() && part.chars().all(is_identifier_char))
}

impl Default for CompletionProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::language::{compile_errors, expand_snippet};

    /// Sample text for the placeholders that are not valid code as written.
    fn fill(placeholder: &str) -> String {
        match placeholder {
            "condition" => "true",
            "body" => "print(1)",
            "value" => "1",
            "parameters" | "arguments" => "",
            "expression" | "expected" => "\"x\"",
            "fallback" => "0",
            other => other,
        }
        .to_string()
    }

    /// `template` with its `@` replaced by the expanded snippet; the lines
    /// the snippet adds are indented like the line of the `@`, as an editor
    /// inserts them.
    fn place(template: &str, snippet: &str) -> String {
        let line = template
            .lines()
            .find(|line| line.contains('@'))
            .unwrap_or_else(|| panic!("no `@` in template {template:?}"));
        let indentation: String = line.chars().take_while(|c| *c == '\t').collect();
        let expanded = expand_snippet(snippet, &fill).replace('\n', &format!("\n{indentation}"));
        template.replacen('@', &expanded, 1)
    }

    /// Compile `snippet` inside `template`; errors with a `tolerated` code
    /// depend on the machine (an installed library, a file on disk), not on
    /// the snippet.
    fn snippet_errors(template: &str, snippet: &str, tolerated: &[&str]) -> Vec<String> {
        compile_errors(&place(template, snippet))
            .into_iter()
            .filter(|error| !tolerated.iter().any(|code| error.starts_with(code)))
            .collect()
    }

    const TOP_LEVEL_AFTER_START: &str = "start:\n\tprint(1)\n\n@\n";
    const STATEMENT: &str = "start:\n\t@\n";
    const INSIDE_STATE: &str = "start:\n\tprint(1)\n\nstate:\n\tinteger count = 0\n\n\t@\n";

    /// Where each keyword snippet is valid, and the codes tolerated there.
    fn keyword_context(keyword: &str) -> (&'static str, &'static [&'static str]) {
        match keyword {
            "libraries" => ("@\n\nstart:\n\tprint(1)\n", &["PLUGIN001"]),
            "import" => ("@\n\nstart:\n\tprint(1)\n", &["IMPORT002"]),
            "start" => ("@\n", &[]),
            "state" | "constant" | "functions" | "class" | "tests" => (TOP_LEVEL_AFTER_START, &[]),
            "public" => ("start:\n\tprint(1)\n\nclass Probe\n\t@\n", &[]),
            "constructor" => (
                "start:\n\tprint(1)\n\nclass Probe\n\tinteger count = 0\n\n\t@\n",
                &[],
            ),
            "is" => (
                "start:\n\tprint(1)\n\nclass ParentClass\n\tinteger count = 0\n\nclass Probe @\n\tinteger size = 0\n",
                &[],
            ),
            "can" => (
                "start:\n\tprint(1)\n\ncan Name:\n\tvoid act()\n\nclass Probe @\n\tfunctions:\n\t\tpublic:\n\t\t\tvoid act()\n\t\t\t\tprint(1)\n",
                &[],
            ),
            "base" => (
                "start:\n\tprint(1)\n\nclass ParentClass\n\tinteger count = 0\n\n\tconstructor()\n\t\tcount = 1\n\nclass Probe is ParentClass\n\tconstructor()\n\t\t@\n",
                &[],
            ),
            "if" | "iterate" | "while" => (STATEMENT, &[]),
            "else if" | "else" => ("start:\n\tif false\n\t\tprint(0)\n\t@\n", &[]),
            "break" | "continue" => ("start:\n\titerate i in 1 to 3\n\t\t@\n", &[]),
            "return" => (
                "start:\n\tprint(probe())\n\nfunctions:\n\tinteger probe()\n\t\t@\n",
                &[],
            ),
            "onError" => (
                "start:\n\tinteger count = \"7\".toInteger() @\n\tprint(count)\n",
                &[],
            ),
            "watch" => (
                "start:\n\tprint(1)\n\nstate:\n\tinteger name = 0\n\n@\n",
                &[],
            ),
            "computed" | "always" => (INSIDE_STATE, &[]),
            other => panic!("keyword `{other}` has no context: add one to this test"),
        }
    }

    #[test]
    fn every_keyword_snippet_compiles() {
        assert!(KEYWORDS.len() >= 20);
        for (keyword, _, snippet) in KEYWORDS {
            let (template, tolerated) = keyword_context(keyword);
            let errors = snippet_errors(template, snippet, tolerated);
            assert!(
                errors.is_empty(),
                "the `{keyword}` snippet does not compile:\n{}\n{errors:?}",
                place(template, snippet)
            );
        }
    }

    /// The check above fails for the snippets this file used to offer.
    #[test]
    fn the_snippet_check_rejects_removed_syntax() {
        for (template, snippet) in [
            (STATEMENT, "repeat\n\t${1:body}"),
            (TOP_LEVEL_AFTER_START, "constants:\n\tPI = 3.14"),
            (TOP_LEVEL_AFTER_START, "types:\n\tUserId = integer"),
            (TOP_LEVEL_AFTER_START, "rules:\n\t${1:condition}"),
            ("@\n\nstart:\n\tprint(1)\n", "plugins:\n\tframe.server"),
            (
                TOP_LEVEL_AFTER_START,
                "tests:\n\t\"${1:description}\": ${2:expression} = ${3:expected}",
            ),
            (STATEMENT, "print(${1:value}) +"),
        ] {
            assert!(
                !snippet_errors(template, snippet, &[]).is_empty(),
                "removed syntax compiles:\n{}",
                place(template, snippet)
            );
        }
    }

    #[test]
    fn keyword_labels_are_unique_and_start_their_snippet() {
        for (index, (keyword, _, snippet)) in KEYWORDS.iter().enumerate() {
            assert!(
                snippet.starts_with(keyword),
                "`{keyword}` inserts {snippet:?}"
            );
            assert!(
                !KEYWORDS[..index]
                    .iter()
                    .any(|(other, _, _)| other == keyword),
                "`{keyword}` is listed twice"
            );
        }
    }

    #[test]
    fn function_snippets_compile() {
        for (label, _, snippet) in FUNCTION_SNIPPETS {
            let template = match *label {
                "function" => "start:\n\tprint(1)\n\nfunctions:\n\t@\n",
                "start_block" => "@\n",
                other => panic!("snippet `{other}` has no context: add one to this test"),
            };
            let errors = snippet_errors(template, snippet, &[]);
            assert!(
                errors.is_empty(),
                "the `{label}` snippet does not compile:\n{}\n{errors:?}",
                place(template, snippet)
            );
        }
    }

    #[test]
    fn test_block_snippets_compile() {
        assert!(!TEST_SNIPPETS.is_empty());
        for (label, _, _, snippet) in TEST_SNIPPETS {
            let template = "start:\n\tprint(1)\n\ntests:\n\t@\n";
            let errors = snippet_errors(template, snippet, &[]);
            assert!(
                errors.is_empty(),
                "the test snippet {label:?} does not compile:\n{}\n{errors:?}",
                place(template, snippet)
            );
        }
    }

    #[test]
    fn apply_block_snippets_compile() {
        for (template, snippet) in [
            ("start:\n\tinteger:@\n", APPLY_DECLARATIONS_SNIPPET),
            (
                "start:\n\tlist<integer> items = []\n\titems.add:@\n",
                APPLY_ITEMS_SNIPPET,
            ),
            ("start:\n\tprint:@\n", APPLY_ITEMS_SNIPPET),
        ] {
            let errors = snippet_errors(template, snippet, &[]);
            assert!(
                errors.is_empty(),
                "the apply-block does not compile:\n{}\n{errors:?}",
                place(template, snippet)
            );
        }
    }

    fn labels(items: &[CompletionItem]) -> Vec<&str> {
        items.iter().map(|item| item.label.as_str()).collect()
    }

    #[test]
    fn apply_block_completions_depend_on_the_head() {
        let provider = CompletionProvider::new();
        let after = |prefix: &str| {
            let items = provider.get_apply_block_completions(prefix);
            items.into_iter().map(|item| item.label).collect::<Vec<_>>()
        };
        assert_eq!(after("\tinteger:"), ["declarations"]);
        assert_eq!(after("\tlist<string>:"), ["declarations"]);
        assert_eq!(after("\tPoint:"), ["declarations"]);
        assert_eq!(after("\titems.add:"), ["items"]);
        assert_eq!(after("\tprint:"), ["items"]);
        assert!(after("start:").is_empty());
        assert!(after("\tpublic:").is_empty());
    }

    #[test]
    fn builtin_completions_are_the_compiler_table() {
        let provider = CompletionProvider::new();
        let items = provider.get_builtin_function_completions();
        let offered = labels(&items);
        let builtins = builtins();
        let expected: Vec<&str> = builtins
            .functions
            .iter()
            .map(|function| function.name.as_str())
            .chain(
                builtins
                    .namespaces
                    .iter()
                    .map(|namespace| namespace.name.as_str()),
            )
            .collect();
        assert_eq!(offered, expected);
        for name in ["print", "error", "math", "json"] {
            assert!(offered.contains(&name), "`{name}` is not offered");
        }
        for removed in ["println", "printl", "abs", "sqrt"] {
            assert!(!offered.contains(&removed), "`{removed}` is offered");
        }
        // `input(prompt)` was removed; `input` is only the namespace of
        // `input.text(prompt)`.
        let input: Vec<&CompletionItem> =
            items.iter().filter(|item| item.label == "input").collect();
        assert_eq!(input.len(), 1);
        assert_eq!(input[0].kind, Some(CompletionItemKind::MODULE));
    }

    #[test]
    fn after_a_namespace_dot_its_functions_are_offered() {
        let provider = CompletionProvider::new();
        let items = provider.get_method_completions("\tnumber root = math.", "");
        let offered = labels(&items);
        let math = builtins().namespace("math").expect("math namespace");
        let expected: Vec<&str> = math
            .functions
            .iter()
            .map(|function| function.name.as_str())
            .collect();
        assert_eq!(offered, expected);
        assert!(offered.contains(&"sqrt"));
        assert!(!offered.contains(&"pow"), "`math.pow` was removed");

        let pi = items.iter().find(|item| item.label == "pi").expect("pi");
        assert_eq!(pi.insert_text.as_deref(), Some("pi"));
        let sqrt = items
            .iter()
            .find(|item| item.label == "sqrt")
            .expect("sqrt");
        assert_eq!(sqrt.insert_text.as_deref(), Some("sqrt(${1:number})"));
    }

    #[test]
    fn after_a_value_dot_the_methods_of_its_type_are_offered() {
        let provider = CompletionProvider::new();
        let text = "start:\n\tstring name = \"a\"\n\tlist<string>.line queue = []\n\tinteger:8 small = 1\n\tstring? maybe = none";
        let methods_of = |type_name: &str| -> Vec<&str> {
            type_info(type_name)
                .expect("type")
                .methods
                .iter()
                .map(|method| method.name)
                .collect()
        };

        let items = provider.get_method_completions("\tprint(name.", text);
        assert_eq!(labels(&items), methods_of("string"));
        let items = provider.get_method_completions("\tprint(\"text\".", text);
        assert_eq!(labels(&items), methods_of("string"));
        let items = provider.get_method_completions("\tqueue.", text);
        assert_eq!(labels(&items), methods_of("list"));
        let items = provider.get_method_completions("\tsmall.", text);
        assert_eq!(labels(&items), methods_of("integer"));

        // An optional, a field of something else and an undeclared name have
        // no known type: every method is offered once, naming its types.
        for prefix in ["\tmaybe.", "\tuser.name.", "\tother."] {
            let items = provider.get_method_completions(prefix, text);
            let offered = labels(&items);
            assert!(offered.contains(&"toUpperCase") && offered.contains(&"add"));
            let length = items
                .iter()
                .find(|item| item.label == "length")
                .expect("length");
            assert_eq!(
                length.detail.as_deref(),
                Some("integer (string, bytes, list, pairs)")
            );
            assert_eq!(
                offered.iter().filter(|label| **label == "length").count(),
                1
            );
        }
    }

    #[test]
    fn no_method_that_the_language_lacks_is_offered() {
        let provider = CompletionProvider::new();
        let items = provider.get_method_completions("\tother.", "");
        let offered = labels(&items);
        for missing in [
            "equals",
            "hashCode",
            "abs",
            "round",
            "floor",
            "ceil",
            "size",
            "push",
            "pop",
            "get",
            "set",
            "concat",
            "repeat",
            "replaceAll",
            "isNotEmpty",
        ] {
            assert!(!offered.contains(&missing), "`{missing}()` is offered");
        }
    }

    #[test]
    fn type_completions_are_the_type_table() {
        let provider = CompletionProvider::new();
        let items = provider.get_type_completions();
        let expected: Vec<&str> = TYPES.iter().map(|info| info.name).collect();
        assert_eq!(labels(&items), expected);
    }

    #[tokio::test]
    async fn completions_reach_the_editor() {
        let provider = CompletionProvider::new();
        let text = Rope::from_str("start:\n\tstring name = \"a\"\n\tname.\n\twh\n");

        let after_dot = provider
            .provide_completions(&text, Position::new(2, 6))
            .await;
        assert!(labels(&after_dot).contains(&"toUpperCase"));
        assert!(!labels(&after_dot).contains(&"while"));

        let in_word = provider
            .provide_completions(&text, Position::new(3, 3))
            .await;
        let offered = labels(&in_word);
        assert!(offered.contains(&"while"));
        assert!(
            !offered.contains(&"if"),
            "keywords are filtered by the word"
        );
        assert!(offered.contains(&"print") && offered.contains(&"math"));
    }
}
