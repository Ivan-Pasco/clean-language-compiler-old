/*
 * Clean Language Server - Hover Provider
 *
 * Provides hover information and documentation for Clean Language elements
 * including plugin-provided documentation for DSL blocks.
 */

use crate::language::{
    builtin_description, builtins, expand_snippet, is_identifier_char, type_info, BuiltinFunction,
    TYPES,
};
use clean_language_compiler::plugins::{LanguageRegistry, PluginRegistry};
use ropey::Rope;
use std::sync::Arc;
use tower_lsp::lsp_types::*;

pub struct HoverProvider {
    /// Plugin registry for dynamic hover information (WASM plugins)
    plugin_registry: Option<Arc<PluginRegistry>>,
    /// Language registry for static hover information (plugin.toml definitions)
    language_registry: Option<Arc<LanguageRegistry>>,
}

impl HoverProvider {
    pub fn new() -> Self {
        Self {
            plugin_registry: None,
            language_registry: None,
        }
    }

    /// Create a hover provider with both plugin and language registries
    pub fn with_language_registry(
        plugin_registry: Arc<PluginRegistry>,
        language_registry: Arc<LanguageRegistry>,
    ) -> Self {
        Self {
            plugin_registry: Some(plugin_registry),
            language_registry: Some(language_registry),
        }
    }

    pub async fn provide_hover(&self, text: &Rope, position: Position) -> Option<Hover> {
        let line_idx = position.line as usize;

        if line_idx >= text.len_lines() {
            return None;
        }

        let line = text.line(line_idx);
        let line_str = line.to_string();

        // Extract word at position
        let char_idx = position.character as usize;
        let word = self.extract_word_at_position(&line_str, char_idx)?;

        // Provide hover information for different language elements
        self.get_hover_info(&word, &line_str, text)
    }

    fn extract_word_at_position(&self, line: &str, char_idx: usize) -> Option<String> {
        if char_idx >= line.len() {
            return None;
        }

        let chars: Vec<char> = line.chars().collect();
        let mut start = char_idx;
        let mut end = char_idx;

        // Find the start of the word
        while start > 0 && (chars[start - 1].is_alphanumeric() || chars[start - 1] == '_') {
            start -= 1;
        }

        // Find the end of the word
        while end < chars.len() && (chars[end].is_alphanumeric() || chars[end] == '_') {
            end += 1;
        }

        if start < end {
            Some(chars[start..end].iter().collect())
        } else {
            None
        }
    }

    fn get_hover_info(&self, word: &str, line: &str, text: &Rope) -> Option<Hover> {
        // Check different categories of language elements

        // First check WASM plugins - they may provide hover for their keywords
        if let Some(plugin_info) = self.get_plugin_hover_info(word, text) {
            return Some(self.create_hover(plugin_info));
        }

        // Check static language registry definitions
        if let Some(registry_info) = self.get_registry_hover(word) {
            return Some(self.create_hover(registry_info));
        }

        // After a dot the word is a namespace function or a method, never a
        // keyword or a type.
        if written_after_dot(word, line) {
            return self
                .get_member_info(word, line)
                .map(|member_info| self.create_hover(member_info));
        }

        // Keywords
        if let Some(keyword_info) = self.get_keyword_info(word) {
            return Some(self.create_hover(keyword_info));
        }

        // Types
        if let Some(type_info) = self.get_type_info(word) {
            return Some(self.create_hover(type_info));
        }

        // Built-in functions
        if let Some(builtin_info) = self.get_builtin_function_info(word) {
            return Some(self.create_hover(builtin_info));
        }

        // Language constructs
        if let Some(construct_info) = self.get_construct_info(word, line, text) {
            return Some(self.create_hover(construct_info));
        }

        None
    }

    /// Get hover information from static language registry definitions
    fn get_registry_hover(&self, word: &str) -> Option<String> {
        let registry = self.language_registry.as_ref()?;

        // Check if it's a block name
        if let Some(block_info) = registry.get_block(word) {
            return Some(format!(
                "**📦 {}:** Block\n\n{}\n\n---\n📦 *Plugin: {}*",
                word,
                block_info
                    .description
                    .as_deref()
                    .unwrap_or("Plugin-defined block"),
                block_info.plugin_name
            ));
        }

        // Check if it's a keyword
        if let Some(keyword_info) = registry.get_keyword(word) {
            return Some(format!(
                "**📦 {}** Keyword\n\n{}\n\n*Context: {}*\n\n---\n📦 *Plugin: {}*",
                word, keyword_info.description, keyword_info.context, keyword_info.plugin_name
            ));
        }

        // Check if it's a type
        if let Some(type_info) = registry.get_type(word) {
            return Some(format!(
                "**📦 {}** Type\n\n{}\n\n---\n📦 *Plugin: {}*",
                word, type_info.description, type_info.plugin_name
            ));
        }

        // Check if it's a function
        if let Some(func_info) = registry.get_function(word) {
            return Some(format!(
                "**📦 {}** Function\n\n```clean\n{}\n```\n\n{}\n\n---\n📦 *Plugin: {}*",
                word, func_info.signature, func_info.description, func_info.plugin_name
            ));
        }

        None
    }

    /// Get hover information from plugins
    fn get_plugin_hover_info(&self, word: &str, text: &Rope) -> Option<String> {
        let registry = self.plugin_registry.as_ref()?;

        // Detect if we're inside a plugin block
        let text_str = text.to_string();
        let block_name = self.detect_plugin_block_context(&text_str);

        // Get hover info from the registry
        if let Some(info) = registry.get_hover_info(word, block_name.as_deref()) {
            return Some(info.content);
        }

        None
    }

    /// Detect if we're inside a plugin block and return the block name
    fn detect_plugin_block_context(&self, text: &str) -> Option<String> {
        let registry = self.plugin_registry.as_ref()?;
        let lines: Vec<&str> = text.lines().collect();

        // Look for a plugin block in the document
        for line in &lines {
            let trimmed = line.trim();
            if trimmed.ends_with(':') && !trimmed.starts_with('#') {
                let block_name = trimmed.trim_end_matches(':');
                if registry.handles(block_name) {
                    return Some(block_name.to_string());
                }
            }
        }

        None
    }

    fn get_keyword_info(&self, word: &str) -> Option<String> {
        KEYWORD_DOCS
            .iter()
            .find(|(keyword, _)| *keyword == word)
            .map(|(_, documentation)| format!("{documentation}\n\n---\n⚡ *Built-in*"))
    }

    /// A built-in type: its description, an example, the methods of its
    /// values and, when a namespace has the same name (`list.range`), the
    /// functions of that namespace.
    fn get_type_info(&self, word: &str) -> Option<String> {
        let info = type_info(word)?;
        let mut content = format!(
            "**{}** Type\n\n{}\n\n```clean\n{}\n```",
            info.name, info.description, info.example
        );
        if !info.methods.is_empty() {
            content.push_str("\n\n**Methods:**");
            for method in info.methods {
                content.push_str(&format!(
                    "\n- `{}` → `{}`: {}",
                    expand_snippet(method.snippet, &|text| text.to_string()),
                    method.returns,
                    method.description
                ));
            }
        }
        if let Some(namespace) = builtins().namespace(word) {
            content.push_str("\n\n**Functions:**");
            for function in &namespace.functions {
                content.push_str(&format!("\n- `{}`", function.signature()));
            }
        }
        content.push_str("\n\n---\n⚡ *Built-in*");
        Some(content)
    }

    /// A built-in function (`print`) or namespace (`math`) of the compiler's
    /// symbol table.
    fn get_builtin_function_info(&self, word: &str) -> Option<String> {
        let builtins = builtins();
        if let Some(function) = builtins.function(word) {
            return Some(self.describe_builtin(function));
        }
        let namespace = builtins.namespace(word)?;
        let mut content = format!("**{}** Namespace\n\n**Functions:**", namespace.name);
        for function in &namespace.functions {
            content.push_str(&format!("\n- `{}`", function.signature()));
        }
        content.push_str("\n\n---\n⚡ *Built-in*");
        Some(content)
    }

    fn describe_builtin(&self, function: &BuiltinFunction) -> String {
        let kind = if function.is_value {
            "Value"
        } else {
            "Function"
        };
        let mut content = format!(
            "**{}** {kind}\n\n`{}`",
            function.qualified,
            function.signature()
        );
        if let Some(description) = builtin_description(&function.qualified) {
            content.push_str(&format!("\n\n{description}"));
        }
        content.push_str("\n\n---\n⚡ *Built-in*");
        content
    }

    /// `word` written after a dot: a function of a built-in namespace
    /// (`math.sqrt`), or a method of the built-in types that have one of
    /// that name.
    fn get_member_info(&self, word: &str, line: &str) -> Option<String> {
        let namespace_function = member_receivers(word, line).find_map(|receiver| {
            builtins()
                .namespace(receiver)
                .and_then(|namespace| namespace.function(word))
        });
        if let Some(function) = namespace_function {
            return Some(self.describe_builtin(function));
        }

        let sections: Vec<String> = TYPES
            .iter()
            .filter_map(|info| info.method(word).map(|method| (info, method)))
            .map(|(info, method)| {
                format!(
                    "**{}.{}** Method\n\n{}\n\n**Returns:** `{}`",
                    info.name,
                    expand_snippet(method.snippet, &|text| text.to_string()),
                    method.description,
                    method.returns
                )
            })
            .collect();
        if sections.is_empty() {
            None
        } else {
            Some(sections.join("\n\n---\n\n"))
        }
    }

    /// The head of an apply-block (apply-blocks.md): a class name heads a
    /// block of declarations, a function of the document a block of calls.
    fn get_construct_info(&self, word: &str, line: &str, text: &Rope) -> Option<String> {
        if line.trim() != format!("{word}:") {
            return None;
        }
        if word.starts_with(char::is_uppercase) {
            Some(format!("**{word}:** Typed apply-block\n\nEach indented line declares one variable of type `{word}`, written `name = value`."))
        } else if declares_function(&text.to_string(), word) {
            Some(format!("**{word}:** Apply-block\n\nEach indented line is one call of `{word}` with that value as its argument."))
        } else {
            None
        }
    }

    fn create_hover(&self, content: String) -> Hover {
        Hover {
            contents: HoverContents::Markup(MarkupContent {
                kind: MarkupKind::Markdown,
                value: content,
            }),
            range: None,
        }
    }
}

impl Default for HoverProvider {
    fn default() -> Self {
        Self::new()
    }
}

/// The identifier before each `.word` of `line` (empty when the dot follows
/// something else, such as a call or a literal).
fn member_receivers<'a>(word: &'a str, line: &'a str) -> impl Iterator<Item = &'a str> {
    line.match_indices(word).filter_map(move |(start, _)| {
        let before = line[..start].strip_suffix('.')?;
        if line[start + word.len()..].starts_with(is_identifier_char) {
            return None;
        }
        let receiver_start = before
            .char_indices()
            .rev()
            .take_while(|(_, c)| is_identifier_char(*c))
            .last()
            .map_or(before.len(), |(index, _)| index);
        Some(&before[receiver_start..])
    })
}

fn written_after_dot(word: &str, line: &str) -> bool {
    member_receivers(word, line).next().is_some()
}

/// `text` declares a function named `name` (`void show(string v)`): a type,
/// the name and an opening parenthesis.
fn declares_function(text: &str, name: &str) -> bool {
    let call = format!(" {name}(");
    text.lines().any(|line| {
        line.trim().split_once(&call).is_some_and(|(before, _)| {
            let base: String = before
                .chars()
                .take_while(|c| is_identifier_char(*c))
                .collect();
            let rest_is_type = before[base.len()..]
                .chars()
                .all(|c| is_identifier_char(c) || "<>,?:. ".contains(c));
            let is_type_word = type_info(&base).is_some() || base.starts_with(char::is_uppercase);
            is_type_word && rest_is_type
        })
    })
}

/// Hover text for keywords, as (keyword, markdown). Every ```clean block is
/// compiled by the test `every_hover_example_compiles`: a block without a
/// `start:` line is the body of one.
const KEYWORD_DOCS: &[(&str, &str)] = &[
    (
        "libraries",
        "**libraries:** Section\n\nNames the libraries (plugins) a file uses, by their short names, on the first line of the file.\n\n```clean\nlibraries: server\n\nstart:\n\tprint(\"ready\")\n```",
    ),
    (
        "import",
        "**import:** Section\n\nLists the other `.cln` files this file uses, one path per line, without the extension. Their public functions and state are reached through the file name (`tasks.add()`); classes keep their own name.\n\n```clean\nimport:\n\tapp/logic/tasks\n\nstart:\n\tprint(\"ready\")\n```",
    ),
    (
        "start",
        "**start:** Block\n\nEntry point of a program.\n\n```clean\nstart:\n\tprint(\"Hello, World!\")\n```",
    ),
    (
        "functions",
        "**functions:** Block\n\nDeclares functions, return type first. A function that returns nothing is `void`. Functions are private to their file unless under `public:`.\n\n```clean\nstart:\n\tprint(add(2, 3))\n\nfunctions:\n\tinteger add(integer a, integer b)\n\t\treturn a + b\n```",
    ),
    (
        "class",
        "**class** Keyword\n\nDefines a class. Fields and methods are private unless in a `public:` section.\n\n```clean\nstart:\n\tPerson p = Person(\"Alice\", 30)\n\tprint(p.greet())\n\nclass Person\n\tinteger age\n\n\tpublic:\n\t\tstring name\n\n\tconstructor(string nameParam, integer ageParam)\n\t\tname = nameParam\n\t\tage = ageParam\n\n\tfunctions:\n\t\tpublic:\n\t\t\tstring greet()\n\t\t\t\treturn \"I'm {name}\"\n```\n\nHeader order: `class Name is Parent can Capability`.",
    ),
    (
        "public",
        "**public:** Section\n\nMakes the members below it visible outside: fields of a class, methods inside a class's `functions:`, functions of a file's `functions:`, variables of `state:`. Everything else is private.\n\n```clean\nstart:\n\tPoint p = Point(x: 1, y: 2)\n\tprint(p.x)\n\nclass Point\n\tpublic:\n\t\tinteger x = 0\n\t\tinteger y = 0\n```",
    ),
    (
        "constructor",
        "**constructor** Keyword\n\nSets up a new object. It sets every field that has no starting value. A class without one gets an automatic constructor taking its fields in order.\n\n```clean\nstart:\n\tCounter c = Counter(5)\n\tprint(c.count)\n\nclass Counter\n\tpublic:\n\t\tinteger count\n\n\tconstructor(integer first)\n\t\tcount = first\n```",
    ),
    (
        "is",
        "**is** Keyword\n\nIn a class header, names the parent class. In a condition, `is none` / `isnt none` test an optional value.\n\n```clean\nstart:\n\tDog d = Dog(\"Rex\", \"lab\")\n\tprint(d.speak())\n\nclass Animal\n\tpublic:\n\t\tstring name\n\n\tconstructor(string nameParam)\n\t\tname = nameParam\n\nclass Dog is Animal\n\tpublic:\n\t\tstring breed\n\n\tconstructor(string nameParam, string breedParam)\n\t\tbase(nameParam)\n\t\tbreed = breedParam\n\n\tfunctions:\n\t\tpublic:\n\t\t\tstring speak()\n\t\t\t\treturn name + \" barks\"\n```",
    ),
    (
        "base",
        "**base()** Call\n\nCalls the parent class constructor from a child constructor. `base.method()` calls the parent's version of an overridden method.\n\n```clean\nstart:\n\tDog d = Dog(\"Rex\")\n\tprint(d.name)\n\nclass Animal\n\tpublic:\n\t\tstring name\n\n\tconstructor(string nameParam)\n\t\tname = nameParam\n\nclass Dog is Animal\n\tconstructor(string nameParam)\n\t\tbase(nameParam)\n```",
    ),
    (
        "can",
        "**can** Keyword\n\nDeclares a capability (a named list of method signatures) or claims one in a class header. Capabilities are nominal: a class must claim the capability and define its methods as public methods.\n\n```clean\nstart:\n\tlist<Draw> things = [Circle(), Square()]\n\titerate item in things\n\t\titem.draw()\n\ncan Draw:\n\tvoid draw()\n\nclass Circle can Draw\n\tfunctions:\n\t\tpublic:\n\t\t\tvoid draw()\n\t\t\t\tprint(\"circle\")\n\nclass Square can Draw\n\tfunctions:\n\t\tpublic:\n\t\t\tvoid draw()\n\t\t\t\tprint(\"square\")\n```",
    ),
    (
        "if",
        "**if** Statement\n\nConditional execution. The condition is a `boolean`, written without parentheses.\n\n```clean\ninteger x = 5\nif x > 0\n\tprint(\"positive\")\nelse if x == 0\n\tprint(\"zero\")\nelse\n\tprint(\"negative\")\n```",
    ),
    (
        "else",
        "**else** Branch\n\nRuns when the `if` condition (and every `else if` before it) is false.\n\n```clean\ninteger x = 5\nif x > 0\n\tprint(\"positive\")\nelse\n\tprint(\"not positive\")\n```",
    ),
    (
        "iterate",
        "**iterate** Loop\n\nIterates over a list, the characters of a string, or an integer range. A range includes its end.\n\n```clean\nlist<string> names = [\"Ana\", \"Bo\"]\niterate name in names\n\tprint(name)\n\niterate i in 1 to 10\n\tprint(i)\n\niterate k in 10 to 1 step -2\n\tprint(k)\n```",
    ),
    (
        "while",
        "**while** Loop\n\nRepeats while the condition is true.\n\n```clean\ninteger n = 0\nwhile n < 3\n\tn = n + 1\n\tprint(n)\n```",
    ),
    (
        "break",
        "**break** Statement\n\nLeaves the nearest `iterate` or `while` loop.\n\n```clean\niterate i in 1 to 10\n\tif i == 3\n\t\tbreak\n\tprint(i)\n```",
    ),
    (
        "continue",
        "**continue** Statement\n\nGoes to the next turn of the nearest `iterate` or `while` loop.\n\n```clean\niterate i in 1 to 5\n\tif i == 3\n\t\tcontinue\n\tprint(i)\n```",
    ),
    (
        "return",
        "**return** Statement\n\nReturns a value from a function. A function with a result always writes `return`.\n\n```clean\nstart:\n\tprint(double(21))\n\nfunctions:\n\tinteger double(integer n)\n\t\treturn n * 2\n```",
    ),
    (
        "constant",
        "**constant:** Section\n\nNamed values fixed at build time, each with its type. Only `integer`, `number`, `string` and `boolean`.\n\n```clean\nstart:\n\tprint(MAX_SIZE)\n\nconstant:\n\tinteger MAX_SIZE = 100\n\tnumber PI = 3.14159\n```",
    ),
    (
        "onError",
        "**onError** Operator\n\nHandles the failure of the expression before it: with a fallback value, or with a block that leaves (`return`, `break`, `continue` or `error(...)`).\n\n```clean\ninteger count = \"12\".toInteger() onError 0\nprint(count)\ninteger size = \"abc\".toInteger() onError:\n\tprint(\"not a number: \" + error.message)\n\treturn\nprint(size)\n```",
    ),
    (
        "state",
        "**state:** Section\n\nFile-level variables that live for the whole run, each with a starting value. Changed by plain assignment.\n\n```clean\nstart:\n\tcounter = counter + 1\n\tprint(counter)\n\nstate:\n\tinteger counter = 0\n\tstring label = \"default\"\n```",
    ),
    (
        "watch",
        "**watch** Block\n\nRuns after a state variable changes.\n\n```clean\nstart:\n\tcounter = 1\n\nstate:\n\tinteger counter = 0\n\nwatch counter:\n\tprint(\"counter is now {counter}\")\n```",
    ),
    (
        "computed",
        "**computed:** Section\n\nRead-only values derived from state, inside `state:`. Each one has a body that uses `return`.\n\n```clean\nstart:\n\tprint(display)\n\nstate:\n\tinteger count = 0\n\n\tcomputed:\n\t\tstring display\n\t\t\treturn \"Count: \" + count.toString()\n```",
    ),
    (
        "always",
        "**always:** Section\n\nConditions that must hold after every change: the last section of `state:`, or the first of a class body. A broken condition stops the program.\n\n```clean\nstart:\n\tage = 30\n\tprint(age)\n\nstate:\n\tinteger age = 0\n\n\talways:\n\t\tage >= 0\n```",
    ),
    (
        "tests",
        "**tests:** Section\n\nTests of the file they are in. A one-line test is one `==` comparison, optionally named; a body test runs statements with `assert` lines. `error(\"message\")` on the right side expects that failure.\n\n```clean\nstart:\n\tprint(add(2, 3))\n\nfunctions:\n\tinteger add(integer a, integer b)\n\t\treturn a + b\n\ntests:\n\t\"adds numbers\": add(2, 3) == 5\n\tadd(0, 0) == 0\n\t\"keeps order\":\n\t\tlist<integer> queue = [1, 2]\n\t\tqueue.add(3)\n\t\tassert queue.length() == 3\n```\n\nRun with `cln test <file.cln>`.",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::completion::KEYWORDS;
    use crate::language::{compile_errors, in_start};

    fn hover_text(word: &str, line: &str, text: &str) -> Option<String> {
        HoverProvider::new()
            .get_hover_info(word, line, &Rope::from_str(text))
            .map(|hover| match hover.contents {
                HoverContents::Markup(markup) => markup.value,
                other => panic!("unexpected hover contents: {other:?}"),
            })
    }

    /// The ```clean blocks of a hover text.
    fn clean_blocks(markdown: &str) -> Vec<String> {
        let mut blocks = Vec::new();
        let mut rest = markdown;
        while let Some(start) = rest.find("```clean\n") {
            let body = &rest[start + "```clean\n".len()..];
            let end = body
                .find("\n```")
                .unwrap_or_else(|| panic!("unclosed code block in {markdown:?}"));
            blocks.push(body[..end].to_string());
            rest = &body[end + 4..];
        }
        blocks
    }

    /// The codes a block may fail with for a reason outside its text: a
    /// library that is not installed, an imported file that is not there.
    fn tolerated_code(block: &str) -> Option<&'static str> {
        if block.starts_with("libraries:") {
            Some("PLUGIN001")
        } else if block.starts_with("import:") {
            Some("IMPORT002")
        } else {
            None
        }
    }

    fn assert_blocks_compile(subject: &str, markdown: &str) -> usize {
        let blocks = clean_blocks(markdown);
        for block in &blocks {
            let program = if block.lines().any(|line| line == "start:") {
                format!("{block}\n")
            } else {
                in_start(block)
            };
            let tolerated = tolerated_code(block);
            let errors: Vec<String> = compile_errors(&program)
                .into_iter()
                .filter(|error| !tolerated.is_some_and(|code| error.starts_with(code)))
                .collect();
            assert!(
                errors.is_empty(),
                "the hover example of `{subject}` does not compile:\n{program}\n{errors:?}"
            );
        }
        blocks.len()
    }

    #[test]
    fn every_hover_example_compiles() {
        let mut blocks = 0;
        for (keyword, documentation) in KEYWORD_DOCS {
            let found = assert_blocks_compile(keyword, documentation);
            assert!(found > 0, "the hover of `{keyword}` has no example");
            blocks += found;
        }
        for info in TYPES {
            let text = hover_text(info.name, info.name, "").expect("type hover");
            blocks += assert_blocks_compile(info.name, &text);
        }
        assert!(blocks >= KEYWORD_DOCS.len() + TYPES.len());
    }

    #[test]
    fn the_example_check_rejects_removed_syntax() {
        let removed = "**print** old form\n\n```clean\nprint(\"Hello\") +\n```";
        let result = std::panic::catch_unwind(|| assert_blocks_compile("print", removed));
        assert!(
            result.is_err(),
            "`print(x) +` was removed and must not pass"
        );
    }

    #[test]
    fn every_completion_keyword_has_hover_text() {
        for (label, _, _) in KEYWORDS {
            for word in label.split(' ') {
                assert!(
                    hover_text(word, word, "").is_some(),
                    "keyword `{word}` is completed but has no hover text"
                );
            }
        }
    }

    #[test]
    fn removed_names_have_no_hover_text() {
        for word in [
            "repeat",
            "constants",
            "types",
            "rules",
            "plugins",
            "println",
            "printl",
        ] {
            assert_eq!(hover_text(word, word, ""), None, "`{word}` was removed");
        }
        for (method, line) in [
            ("hashCode", "integer h = name.hashCode()"),
            ("equals", "boolean same = name.equals(other)"),
            ("round", "integer r = price.round()"),
            ("replaceAll", "string t = name.replaceAll(\"a\", \"b\")"),
        ] {
            assert_eq!(
                hover_text(method, line, ""),
                None,
                "`{method}()` is no method"
            );
        }
    }

    #[test]
    fn builtin_hover_comes_from_the_compiler_table() {
        let print = hover_text("print", "print(name)", "").expect("print hover");
        assert!(print.contains("`void print(string)`"), "{print}");
        assert!(!print.contains(") +"), "{print}");

        let sqrt = hover_text("sqrt", "number r = math.sqrt(x)", "").expect("sqrt hover");
        assert!(sqrt.contains("`number math.sqrt(number)`"), "{sqrt}");

        let pi = hover_text("pi", "number p = math.pi", "").expect("pi hover");
        assert!(pi.contains("**math.pi** Value"), "{pi}");

        let math = hover_text("math", "number r = math.sqrt(x)", "").expect("math hover");
        for function in &builtins().namespace("math").expect("math").functions {
            assert!(math.contains(&function.signature()), "{math}");
        }
        assert_eq!(hover_text("pow", "number r = math.pow(x, 2.0)", ""), None);
    }

    #[test]
    fn method_hover_names_every_type_that_has_the_method() {
        let length = hover_text("length", "integer n = name.length()", "").expect("length");
        for type_name in ["string", "bytes", "list", "pairs"] {
            assert!(
                length.contains(&format!("**{type_name}.length()** Method")),
                "{length}"
            );
        }
        // A keyword that is also a member name is read as the member.
        let start = hover_text("start", "\tsession.start()", "");
        assert!(
            !start.is_some_and(|text| text.contains("Entry point")),
            "`.start` after a dot is not the `start:` block"
        );
    }

    #[test]
    fn type_hover_lists_the_methods_of_the_type() {
        let text = hover_text("string", "string name = \"a\"", "").expect("string hover");
        for method in type_info("string").expect("string").methods {
            assert!(text.contains(&format!("`{}", method.name)), "{text}");
        }
        let list = hover_text("list", "list<integer> xs = []", "").expect("list hover");
        assert!(list.contains("list.range"), "{list}");
    }

    #[test]
    fn apply_block_hover_needs_a_type_or_a_declared_function() {
        let program =
            "start:\n\tshow:\n\t\t\"a\"\n\nfunctions:\n\tvoid show(string v)\n\t\tprint(v)\n";
        let shown = hover_text("show", "\tshow:", program).expect("apply-block hover");
        assert!(shown.contains("one call of `show`"), "{shown}");
        assert!(hover_text("Point", "\tPoint:", program)
            .is_some_and(|text| text.contains("Typed apply-block")));
        assert_eq!(hover_text("before", "\t\tbefore:", program), None);
    }
}
