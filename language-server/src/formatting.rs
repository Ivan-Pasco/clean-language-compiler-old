/*
 * Clean Language Server - Formatting Provider
 *
 * Document formatting for Clean Language files. The rules live in the
 * compiler (`format_clean_source`), so the editor and the `format` tool
 * always produce the same text.
 */

use clean_language_compiler::mcp::server::format_clean_source;
use ropey::Rope;
use tower_lsp::lsp_types::*;

pub struct FormattingProvider;

impl FormattingProvider {
    pub fn new() -> Self {
        Self
    }

    pub async fn format_document(
        &self,
        text: &Rope,
        _options: &FormattingOptions,
    ) -> Option<Vec<TextEdit>> {
        let source = text.to_string();
        let formatted = format_clean_source(&source);
        if formatted == source {
            return None;
        }

        // Replace the whole document: from the start to past its last line.
        let full_range = Range {
            start: Position {
                line: 0,
                character: 0,
            },
            end: Position {
                line: text.len_lines() as u32,
                character: 0,
            },
        };
        Some(vec![TextEdit {
            range: full_range,
            new_text: formatted,
        }])
    }
}

impl Default for FormattingProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn format(source: &str) -> String {
        let provider = FormattingProvider::new();
        let options = FormattingOptions::default();
        let edits =
            tokio_test::block_on(provider.format_document(&Rope::from_str(source), &options));
        match edits {
            Some(edits) => edits[0].new_text.clone(),
            None => source.to_string(),
        }
    }

    #[test]
    fn formatting_never_changes_code_inside_a_line() {
        let source = "start:\n\tif a == b\n\t\tprint(\"Hi. There, you\")\n\tinteger c = a - 1\n";
        assert_eq!(format(source), source);
    }

    #[test]
    fn formatting_turns_space_indentation_into_tabs() {
        assert_eq!(
            format("start:\n    if x >= 1\n        print(1)   \n"),
            "start:\n\tif x >= 1\n\t\tprint(1)\n"
        );
    }
}
