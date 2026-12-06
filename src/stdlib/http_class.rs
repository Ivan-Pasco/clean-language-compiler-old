use crate::codegen::CodeGenerator;
use crate::error::CompilerError;
use crate::stdlib::register_stdlib_function;
use crate::types::WasmType;
use wasm_encoder::Instruction;

/// The `http.` client functions `HttpClass` provides that are not in the
/// resolver's symbol table (client configuration and response accessors):
/// the type checker accepts them by name.
pub const HTTP_CLIENT_CODEGEN_FUNCTIONS: [&str; 10] = [
    "patchJson",
    "setUserAgent",
    "setTimeout",
    "setMaxRedirects",
    "enableCookies",
    "getResponseCode",
    "responseCode",
    "getResponseBody",
    "responseBody",
    "getResponseHeaders",
];

/// Http class implementation for Clean Language
/// Provides HTTP client operations as static methods
pub struct HttpClass;

impl Default for HttpClass {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpClass {
    pub fn new() -> Self {
        Self
    }

    /// Register all Http class methods as static functions.
    ///
    /// Skipped entirely when the module does not reference any `http_*`
    /// import: every wrapper method here calls one of the HTTP host bridge
    /// imports, and those get tree-shaken under the Import Minimality Rule
    /// (EXECUTION_LAYERS.md) when unused. Generating wrappers that call
    /// tree-shaken imports would fail here and produce invalid WASM even
    /// if it succeeded. Client-only programs (e.g. `plugins: frame.ui`
    /// running in a browser) need this skip so the output does not carry
    /// any Layer 2 HTTP imports the host cannot provide.
    pub fn register_functions(&self, codegen: &mut CodeGenerator) -> Result<(), CompilerError> {
        if !codegen.has_reachable_prefix("http_") {
            tracing::debug!(
                "HttpClass: no http_* imports reachable, skipping wrapper registration"
            );
            return Ok(());
        }

        // Basic HTTP operations
        self.register_basic_operations(codegen)?;

        // Advanced HTTP operations
        self.register_advanced_operations(codegen)?;

        // Utility operations
        self.register_utility_operations(codegen)?;

        Ok(())
    }

    fn register_basic_operations(&self, codegen: &mut CodeGenerator) -> Result<(), CompilerError> {
        // Each wrapper is gated on whether its specific host import was
        // emitted. The Import Minimality Rule (EXECUTION_LAYERS.md) tree-shakes
        // unused `http_*` imports at `emit_import`, so a module that only
        // calls `http.post` will not have `http_get` registered. Generating
        // the `http.get` wrapper in that case would reference a missing import.

        // http.get(string url) -> string
        if codegen.get_http_import_index("http_get").is_some() {
            register_request(
                codegen,
                "http.get",
                &[WasmType::I32],
                self.generate_get_with_host_call(codegen, "http_get")?,
                "http_get",
            )?;
        }

        // http.post(string url, string data) -> string
        if codegen.get_http_import_index("http_post").is_some() {
            register_request(
                codegen,
                "http.post",
                &[WasmType::I32, WasmType::I32],
                self.generate_post_with_host_call(codegen, "http_post")?,
                "http_post",
            )?;
        }

        // http.put(string url, string data) -> string
        if codegen.get_http_import_index("http_put").is_some() {
            register_request(
                codegen,
                "http.put",
                &[WasmType::I32, WasmType::I32],
                self.generate_post_with_host_call(codegen, "http_put")?,
                "http_put",
            )?;
        }

        // http.patch(string url, string data) -> string
        if codegen.get_http_import_index("http_patch").is_some() {
            register_request(
                codegen,
                "http.patch",
                &[WasmType::I32, WasmType::I32],
                self.generate_post_with_host_call(codegen, "http_patch")?,
                "http_patch",
            )?;
        }

        // http.delete(string url) -> string
        if codegen.get_http_import_index("http_delete").is_some() {
            register_request(
                codegen,
                "http.delete",
                &[WasmType::I32],
                self.generate_get_with_host_call(codegen, "http_delete")?,
                "http_delete",
            )?;
        }

        // http.head(string url) -> string
        if codegen.get_http_import_index("http_head").is_some() {
            register_request(
                codegen,
                "http.head",
                &[WasmType::I32],
                self.generate_get_with_host_call(codegen, "http_head")?,
                "http_head",
            )?;
        }

        // http.options(string url) -> string
        if codegen.get_http_import_index("http_options").is_some() {
            register_request(
                codegen,
                "http.options",
                &[WasmType::I32],
                self.generate_get_with_host_call(codegen, "http_options")?,
                "http_options",
            )?;
        }

        Ok(())
    }

    fn register_advanced_operations(
        &self,
        codegen: &mut CodeGenerator,
    ) -> Result<(), CompilerError> {
        // http.getWithHeaders(string url, array<string> headers) -> string
        if codegen
            .get_http_import_index("http_get_with_headers")
            .is_some()
        {
            register_request(
                codegen,
                "http.getWithHeaders",
                &[WasmType::I32, WasmType::I32],
                self.generate_post_with_host_call(codegen, "http_get_with_headers")?,
                "http_get_with_headers",
            )?;
        }

        // http.postWithHeaders(string url, string data, array<string> headers) -> string
        if codegen
            .get_http_import_index("http_post_with_headers")
            .is_some()
        {
            register_request(
                codegen,
                "http.postWithHeaders",
                &[WasmType::I32, WasmType::I32, WasmType::I32],
                self.generate_post_with_headers_host_call(codegen, "http_post_with_headers")?,
                "http_post_with_headers",
            )?;
        }

        // http.putWithHeaders / http.patchWithHeaders(string url, string data,
        // string headersJson) and http.deleteWithHeaders(string url, string
        // headersJson): what `http.put(url, body, headers)` and its siblings
        // call (decision 3.7).
        for (name, host_name) in [
            ("http.putWithHeaders", "http_put_with_headers"),
            ("http.patchWithHeaders", "http_patch_with_headers"),
        ] {
            if codegen.get_http_import_index(host_name).is_some() {
                register_request(
                    codegen,
                    name,
                    &[WasmType::I32, WasmType::I32, WasmType::I32],
                    self.generate_post_with_headers_host_call(codegen, host_name)?,
                    host_name,
                )?;
            }
        }
        if codegen
            .get_http_import_index("http_delete_with_headers")
            .is_some()
        {
            register_request(
                codegen,
                "http.deleteWithHeaders",
                &[WasmType::I32, WasmType::I32],
                self.generate_post_with_host_call(codegen, "http_delete_with_headers")?,
                "http_delete_with_headers",
            )?;
        }

        // http.postJson(string url, string jsonData) -> string
        if codegen.get_http_import_index("http_post_json").is_some() {
            register_request(
                codegen,
                "http.postJson",
                &[WasmType::I32, WasmType::I32],
                self.generate_post_with_host_call(codegen, "http_post_json")?,
                "http_post_json",
            )?;
        }

        // http.putJson(string url, string jsonData) -> string
        if codegen.get_http_import_index("http_put_json").is_some() {
            register_request(
                codegen,
                "http.putJson",
                &[WasmType::I32, WasmType::I32],
                self.generate_post_with_host_call(codegen, "http_put_json")?,
                "http_put_json",
            )?;
        }

        // http.patchJson(string url, string jsonData) -> string
        if codegen.get_http_import_index("http_patch_json").is_some() {
            register_request(
                codegen,
                "http.patchJson",
                &[WasmType::I32, WasmType::I32],
                self.generate_post_with_host_call(codegen, "http_patch_json")?,
                "http_patch_json",
            )?;
        }

        // http.postForm(string url, array<string> formData) -> string
        if codegen.get_http_import_index("http_post_form").is_some() {
            register_request(
                codegen,
                "http.postForm",
                &[WasmType::I32, WasmType::I32],
                self.generate_post_with_host_call(codegen, "http_post_form")?,
                "http_post_form",
            )?;
        }

        Ok(())
    }

    fn register_utility_operations(
        &self,
        codegen: &mut CodeGenerator,
    ) -> Result<(), CompilerError> {
        // http.setUserAgent(string userAgent) -> void
        if codegen
            .get_http_import_index("http_set_user_agent")
            .is_some()
        {
            register_stdlib_function(
                codegen,
                "http.setUserAgent",
                &[WasmType::I32],
                None,
                self.generate_set_user_agent_host_call(codegen, "http_set_user_agent")?,
            )?;
        }

        // http.setTimeout(integer timeoutMs) -> void
        if codegen.get_http_import_index("http_set_timeout").is_some() {
            register_stdlib_function(
                codegen,
                "http.setTimeout",
                // an integer (i64, decision 2.9)
                &[WasmType::I64],
                None,
                self.generate_simple_host_call(codegen, "http_set_timeout")?,
            )?;
        }

        // http.setMaxRedirects(integer maxRedirects) -> void
        if codegen
            .get_http_import_index("http_set_max_redirects")
            .is_some()
        {
            register_stdlib_function(
                codegen,
                "http.setMaxRedirects",
                // an integer (i64, decision 2.9)
                &[WasmType::I64],
                None,
                self.generate_simple_host_call(codegen, "http_set_max_redirects")?,
            )?;
        }

        // http.enableCookies(boolean enable) -> void
        if codegen
            .get_http_import_index("http_enable_cookies")
            .is_some()
        {
            register_stdlib_function(
                codegen,
                "http.enableCookies",
                &[WasmType::I32],
                None,
                self.generate_simple_host_call(codegen, "http_enable_cookies")?,
            )?;
        }

        // http.getResponseCode() -> integer
        // Also registered as http.responseCode (shorter canonical name).
        if codegen
            .get_http_import_index("http_get_response_code")
            .is_some()
        {
            // The host gives the status code as an i64 (decision 2.9); the
            // program reads it as a runtime count (i32, KNOWLEDGE.md §28),
            // and every HTTP status fits.
            let mut body = self.generate_no_params_host_call(codegen, "http_get_response_code")?;
            body.push(Instruction::I32WrapI64);
            register_stdlib_function(
                codegen,
                "http.getResponseCode",
                &[],
                Some(WasmType::I32),
                body,
            )?;
            if let Some(idx) = codegen.get_function_index("http.getResponseCode") {
                codegen.add_function_alias("http.responseCode", idx);
            }
        }

        // http.getResponseBody() -> string
        // Also registered as http.responseBody (shorter canonical name).
        if codegen
            .get_http_import_index("http_get_response_body")
            .is_some()
        {
            register_request(
                codegen,
                "http.getResponseBody",
                &[],
                self.generate_no_params_host_call(codegen, "http_get_response_body")?,
                "http_get_response_body",
            )?;
            if let Some(idx) = codegen.get_function_index("http.getResponseBody") {
                codegen.add_function_alias("http.responseBody", idx);
            }
        }

        // http.getResponseHeaders() -> array<string>
        if codegen
            .get_http_import_index("http_get_response_headers")
            .is_some()
        {
            register_request(
                codegen,
                "http.getResponseHeaders",
                &[],
                self.generate_no_params_host_call(codegen, "http_get_response_headers")?,
                "http_get_response_headers",
            )?;
        }

        // http.encodeUrl(string url) -> string
        if codegen.get_http_import_index("http_encode_url").is_some() {
            register_request(
                codegen,
                "http.encodeUrl",
                &[WasmType::I32],
                self.generate_get_with_host_call(codegen, "http_encode_url")?,
                "http_encode_url",
            )?;
        }

        // http.decodeUrl(string encodedUrl) -> string
        if codegen.get_http_import_index("http_decode_url").is_some() {
            register_request(
                codegen,
                "http.decodeUrl",
                &[WasmType::I32],
                self.generate_get_with_host_call(codegen, "http_decode_url")?,
                "http_decode_url",
            )?;
        }

        // http.buildQuery(array<string> params) -> string
        if codegen.get_http_import_index("http_build_query").is_some() {
            register_request(
                codegen,
                "http.buildQuery",
                &[WasmType::I32],
                self.generate_get_with_host_call(codegen, "http_build_query")?,
                "http_build_query",
            )?;
        }

        Ok(())
    }

    // Implementation methods for HTTP operations

    /// Generate instructions for HTTP GET-style calls (single URL parameter)
    fn generate_get_with_host_call(
        &self,
        codegen: &CodeGenerator,
        host_func_name: &str,
    ) -> Result<Vec<Instruction>, CompilerError> {
        let import_index = codegen
            .get_http_import_index(host_func_name)
            .ok_or_else(|| {
                CompilerError::codegen_error(
                    format!("HTTP import function '{host_func_name}' not found"),
                    Some("Make sure HTTP imports are properly registered".to_string()),
                    None,
                )
            })?;

        Ok(vec![
            // Extract string data pointer (skip 4-byte length prefix)
            Instruction::LocalGet(0), // url string pointer (parameter)
            Instruction::I32Const(4), // offset to string data (past length field)
            Instruction::I32Add,      // ptr + 4 = actual string data pointer
            // Extract string length from the length field
            Instruction::LocalGet(0), // url string pointer again
            Instruction::I32Load(wasm_encoder::MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }), // load string length from [ptr]
            // Call the HTTP host function with [data_ptr, length] on stack
            // The host function must return i32 per its signature
            Instruction::Call(import_index),
        ])
    }

    /// Generate instructions for HTTP POST-style calls (URL + body parameters)
    fn generate_post_with_host_call(
        &self,
        codegen: &CodeGenerator,
        host_func_name: &str,
    ) -> Result<Vec<Instruction>, CompilerError> {
        let import_index = codegen
            .get_http_import_index(host_func_name)
            .ok_or_else(|| {
                CompilerError::codegen_error(
                    format!("HTTP import function '{host_func_name}' not found"),
                    Some("Make sure HTTP imports are properly registered".to_string()),
                    None,
                )
            })?;

        Ok(vec![
            // Parameters: url_string_ptr (local 0), body_string_ptr (local 1)
            // Both are length-prefixed strings

            // Extract URL data pointer and length
            Instruction::LocalGet(0), // url string pointer
            Instruction::I32Const(4),
            Instruction::I32Add,      // url data ptr
            Instruction::LocalGet(0), // url string pointer again
            Instruction::I32Load(wasm_encoder::MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }), // url length
            // Extract body data pointer and length
            Instruction::LocalGet(1), // body string pointer
            Instruction::I32Const(4),
            Instruction::I32Add,      // body data ptr
            Instruction::LocalGet(1), // body string pointer again
            Instruction::I32Load(wasm_encoder::MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }), // body length
            // Call the HTTP host function with [url_data_ptr, url_len, body_data_ptr, body_len] on stack
            Instruction::Call(import_index),
        ])
    }

    /// Generate instructions for HTTP calls with headers (URL + body + headers parameters)
    fn generate_post_with_headers_host_call(
        &self,
        codegen: &CodeGenerator,
        host_func_name: &str,
    ) -> Result<Vec<Instruction>, CompilerError> {
        let import_index = codegen
            .get_http_import_index(host_func_name)
            .ok_or_else(|| {
                CompilerError::codegen_error(
                    format!("HTTP import function '{host_func_name}' not found"),
                    Some("Make sure HTTP imports are properly registered".to_string()),
                    None,
                )
            })?;

        Ok(vec![
            // Load URL string data pointer and length
            Instruction::LocalGet(0), // url string pointer
            Instruction::I32Const(4),
            Instruction::I32Add, // url data ptr
            Instruction::LocalGet(0),
            Instruction::I32Load(wasm_encoder::MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }), // url length
            // Load body string data pointer and length
            Instruction::LocalGet(1), // body string pointer
            Instruction::I32Const(4),
            Instruction::I32Add, // body data ptr
            Instruction::LocalGet(1),
            Instruction::I32Load(wasm_encoder::MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }), // body length
            // Load headers string data pointer and length
            Instruction::LocalGet(2), // headers string pointer
            Instruction::I32Const(4),
            Instruction::I32Add, // headers data ptr
            Instruction::LocalGet(2),
            Instruction::I32Load(wasm_encoder::MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }), // headers length
            // Call the HTTP host function
            Instruction::Call(import_index),
        ])
    }

    /// Generate instructions for simple HTTP calls with one integer parameter
    fn generate_simple_host_call(
        &self,
        codegen: &CodeGenerator,
        host_func_name: &str,
    ) -> Result<Vec<Instruction>, CompilerError> {
        let import_index = codegen
            .get_http_import_index(host_func_name)
            .ok_or_else(|| {
                CompilerError::codegen_error(
                    format!("HTTP import function '{host_func_name}' not found"),
                    Some("Make sure HTTP imports are properly registered".to_string()),
                    None,
                )
            })?;

        Ok(vec![
            // Pass the integer parameter directly
            Instruction::LocalGet(0),
            // Call the HTTP host function
            Instruction::Call(import_index),
        ])
    }

    /// Generate instructions for HTTP calls with no parameters
    fn generate_no_params_host_call(
        &self,
        codegen: &CodeGenerator,
        host_func_name: &str,
    ) -> Result<Vec<Instruction>, CompilerError> {
        let import_index = codegen
            .get_http_import_index(host_func_name)
            .ok_or_else(|| {
                CompilerError::codegen_error(
                    format!("HTTP import function '{host_func_name}' not found"),
                    Some("Make sure HTTP imports are properly registered".to_string()),
                    None,
                )
            })?;

        Ok(vec![
            // Call the HTTP host function with no parameters
            Instruction::Call(import_index),
        ])
    }

    /// Generate instructions for setUserAgent (string parameter)
    fn generate_set_user_agent_host_call(
        &self,
        codegen: &CodeGenerator,
        host_func_name: &str,
    ) -> Result<Vec<Instruction>, CompilerError> {
        let import_index = codegen
            .get_http_import_index(host_func_name)
            .ok_or_else(|| {
                CompilerError::codegen_error(
                    format!("HTTP import function '{host_func_name}' not found"),
                    Some("Make sure HTTP imports are properly registered".to_string()),
                    None,
                )
            })?;

        Ok(vec![
            // Load user agent string data pointer and length
            Instruction::LocalGet(0), // string pointer
            Instruction::I32Const(4),
            Instruction::I32Add, // string data ptr
            Instruction::LocalGet(0),
            Instruction::I32Load(wasm_encoder::MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }), // string length
            // Call the HTTP host function
            Instruction::Call(import_index),
        ])
    }
}

/// Register an `http.*` request wrapper. A request that got no response
/// returns the null pointer 0 (HOST_BRIDGE.md "Host function failures",
/// decision ERR-13): the wrapper raises the failure, which `onError`
/// handles (issue #136).
fn register_request(
    codegen: &mut CodeGenerator,
    name: &str,
    params: &[WasmType],
    mut body: Vec<Instruction<'_>>,
    host_name: &str,
) -> Result<u32, CompilerError> {
    let raise = codegen.get_function_index("__err_raise");
    let (Some(message), Some(raise)) = (crate::stdlib::host_failure_message(host_name), raise)
    else {
        return register_stdlib_function(codegen, name, params, Some(WasmType::I32), body);
    };
    let result = params.len() as u32;
    let message_ptr = codegen.get_or_create_string_offset(message)?;
    body.extend([
        Instruction::LocalTee(result),
        Instruction::I32Eqz,
        Instruction::If(wasm_encoder::BlockType::Empty),
        Instruction::I32Const(message_ptr as i32),
        Instruction::Call(raise),
        Instruction::End,
        Instruction::LocalGet(result),
    ]);
    crate::stdlib::register_stdlib_function_with_locals(
        codegen,
        name,
        params,
        Some(WasmType::I32),
        &[WasmType::I32],
        body,
    )
}
