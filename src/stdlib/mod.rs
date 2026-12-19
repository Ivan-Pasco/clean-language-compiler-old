//! Standard library functions compiled to native WASM and registered with the
//! code generator (see `codegen_registration.rs`).
pub mod bytes_class;
pub mod file_class;
pub mod http_class;
pub mod json_class;
pub mod list_behavior;
pub mod list_class;
pub mod list_ops;
pub mod math_class;
pub mod matrix_class;
pub mod method_style;
pub mod patterns;
pub mod process_class;
pub mod string_class;
pub mod text;

pub use json_class::JsonClass;

use crate::codegen::CodeGenerator;
use crate::error::CompilerError;
use crate::types::WasmType;
use wasm_encoder::Instruction;

/// Helper function to register stdlib functions
pub(crate) fn register_stdlib_function(
    codegen: &mut CodeGenerator,
    name: &str,
    params: &[WasmType],
    return_type: Option<WasmType>,
    instructions: Vec<Instruction>,
) -> Result<u32, CompilerError> {
    let function_index = codegen.register_function(name, params, return_type, &instructions)?;
    Ok(function_index)
}

/// Enhanced helper function to register stdlib functions with explicit local variable types
pub(crate) fn register_stdlib_function_with_locals(
    codegen: &mut CodeGenerator,
    name: &str,
    params: &[WasmType],
    return_type: Option<WasmType>,
    local_types: &[WasmType],
    instructions: Vec<Instruction>,
) -> Result<u32, CompilerError> {
    let function_index = codegen.register_function_with_locals(
        name,
        params,
        return_type,
        local_types,
        &instructions,
    )?;
    Ok(function_index)
}

/// The failure a host function's null-pointer result raises: the functions
/// HOST_BRIDGE.md "Host function failures" lists (decision ERR-13, issue
/// #136), by bridge name (`http_get`) or by the name programs call
/// (`http.get`, `http.postJson`, `locale.formatNumber`).
pub fn host_failure_message(name: &str) -> Option<&'static str> {
    let bridge = if let Some(function) = name.strip_prefix("http.") {
        let mut snake = String::from("http_");
        for c in function.chars() {
            if c.is_ascii_uppercase() {
                snake.push('_');
                snake.push(c.to_ascii_lowercase());
            } else {
                snake.push(c);
            }
        }
        snake
    } else {
        match name {
            "locale.formatNumber" => "_i18n_format_number".to_string(),
            "locale.formatCurrency" => "_i18n_format_currency".to_string(),
            "locale.formatDate" => "_i18n_format_date".to_string(),
            other => other.to_string(),
        }
    };
    match bridge.as_str() {
        "http_get"
        | "http_post"
        | "http_put"
        | "http_patch"
        | "http_delete"
        | "http_head"
        | "http_options"
        | "http_post_json"
        | "http_put_json"
        | "http_patch_json"
        | "http_post_form"
        | "http_get_with_headers"
        | "http_post_with_headers"
        | "http_put_with_headers"
        | "http_patch_with_headers"
        | "http_delete_with_headers" => Some("HTTP request failed: no response"),
        "_i18n_format_number" => Some("Number formatting failed"),
        "_i18n_format_currency" => Some("Currency formatting failed"),
        // An unknown style or tag, or an empty tag (decisions LOC-16, LOC-17).
        "_i18n_format_date" => Some("Date formatting failed"),
        _ => None,
    }
}
