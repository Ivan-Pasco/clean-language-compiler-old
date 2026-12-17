//! `later r = api.get(url)` in browser code (frame.client): the rest of the
//! function runs when the response arrives (grammar.ebnf §4.9
//! later_assignment; docs/language/deferred-calls.md "later with api").
//!
//! The browser calls an exported function by name when the response
//! arrives, so the function is split at each `later` (continuation-passing
//! style, done here on the AST before HIR lowering):
//!
//! - Everything in scope before the `later` line (parameters and locals)
//!   stays in scope after it (issue #126): the values are stored in hidden
//!   `state:` lists under a token, the frame.client runtime reads the token
//!   of the request it starts from the exported `__later_token()` and passes
//!   it back to the response handler, and the exported entry
//!   `__later_N_<fn>(integer token)` reads them back and calls the body
//!   `__later_N_<fn>_body(<variables>)`. In a class method (a frame.ui
//!   component) the object is stored too and the body is a method, so the
//!   class's fields (component state) stay in scope.
//! - `later` inside `if` / `else` and `while` (issue #128): the statements
//!   after the `if` become a join function both branches end with; a `while`
//!   loop becomes a loop function that calls itself for the next iteration,
//!   so each iteration waits for its response. `break` / `continue` in the
//!   loop call the code after the loop / the next iteration.
//! - Each response is read as its own value (issue #129): `r.ok`,
//!   `r.status`, `r.text` and `r.error` are read once when the response
//!   arrives; `r.data()` parses `r.text` as JSON (`any`, read with
//!   `.asX()`, gap CLI-03); `r.header(name)` reads the live response and is
//!   allowed until the next `later` and a compile error after it.
//! - Any HTTP status is a response (`ok` is false for a non-2xx one and
//!   `error` holds the message the server sent); no response at all
//!   (network, timeout, CORS) is a failure (gap CLI-05). An `onError:` block
//!   on the `later` line handles it and the lines after the `later` do not
//!   run; without one, the first read of the response raises it.
//! - A member a response does not have is SEM002 naming the member
//!   (issue #130).
//! - An `api.*` request is only the started value of a `later` line
//!   (gap CLI-08): the browser answers it later, so a plain call is an
//!   error.
//! - A function that waits with `later` returns before the response
//!   arrives, so it cannot return a value (issue #127): `return <value>` in
//!   such a function is a clear error.

use crate::ast::{
    AssignmentTarget, BinaryOperator, Class, Expression, Function, Parameter, Program,
    SourceLocation, StateBlock, StateDeclaration, StateScope, Statement, StringPart, Type, Value,
    Visibility,
};
use crate::error::CompilerError;

/// Hidden state holding the token of the next `later` request.
const PENDING_TOKEN: &str = "__later_pending_token";
/// Exported function the frame.client runtime calls when a request starts,
/// to learn the token it passes to the response handler.
const TOKEN_EXPORT: &str = "__later_token";
/// Hidden state holding the name of the response handler of the next
/// request, and the export the runtime reads it from when the request
/// starts.
const PENDING_ENTRY: &str = "__later_pending_entry";
const ENTRY_EXPORT: &str = "__later_entry";

/// Members of a response read once when it arrives: name, the frame.client
/// bridge that reads it, and its type.
const SNAPSHOT_MEMBERS: [(&str, &str); 4] = [
    ("ok", "_api_ok"),
    ("status", "_api_status"),
    ("text", "_api_text"),
    ("error", "_api_error"),
];

/// The request functions of the `api` namespace (frame.client).
const API_VERBS: [&str; 6] = ["get", "post", "put", "patch", "delete", "upload"];

/// Generated readers: a read of a response that never arrived raises the
/// failure (status 0 marks "no response"; `why` is the runtime's message).
const READERS: &str = "functions:
	boolean __later_read_boolean(integer status, string why, boolean value)
		if status == 0
			error(why)
		return value
	integer __later_read_integer(integer status, string why, integer value)
		if status == 0
			error(why)
		return value
	string __later_read_string(integer status, string why, string value)
		if status == 0
			error(why)
		return value
	void __later_raise(string why)
		error(why)
";

/// Split every function that contains `later r = api.*(...)`.
pub fn transform_program(program: &mut Program) -> Result<(), CompilerError> {
    reject_plain_api_calls(program)?;
    if !program_has_api_later(program) {
        return Ok(());
    }
    let mut out = Output::default();

    let mut functions = std::mem::take(&mut program.functions);
    for function in functions.iter_mut() {
        transform_function(function, None, &mut out, &mut Vec::new())?;
    }
    if let Some(start) = program.start_function.as_mut() {
        transform_function(start, None, &mut out, &mut Vec::new())?;
    }
    functions.append(&mut out.free_functions);
    program.functions = functions;

    for class in program.classes.iter_mut() {
        let mut methods = std::mem::take(&mut class.methods);
        let mut generated = Vec::new();
        for method in methods.iter_mut() {
            transform_function(method, Some(class_ref(class)), &mut out, &mut generated)?;
        }
        methods.append(&mut generated);
        class.methods = methods;
    }
    program.functions.append(&mut out.free_functions);

    for statement in &program.screen_blocks {
        if let Statement::ScreenBlockStmt {
            functions,
            location,
            ..
        } = statement
        {
            if functions.iter().any(|f| contains_api_later(&f.body)) {
                return Err(CompilerError::semantic_error_with_code(
                    "`later ... = api.*` is not supported inside a screen block".to_string(),
                    Some("Move the request into a top-level function the screen calls".to_string()),
                    location.clone(),
                    "SYN002",
                ));
            }
        }
    }

    // `integer __later_token()`: the token of the request being started.
    out.state.push(StateDeclaration::new(
        PENDING_TOKEN.to_string(),
        Type::Integer,
        Expression::Literal(Value::Integer(0)),
        None,
    ));
    let mut token_fn = Function::new(
        TOKEN_EXPORT.to_string(),
        Vec::new(),
        Type::Integer,
        vec![Statement::Return {
            value: Some(Expression::Variable(PENDING_TOKEN.to_string())),
            location: None,
        }],
        None,
    );
    token_fn.visibility = Visibility::Public;
    program.functions.push(token_fn);

    // `string __later_entry()`: the response handler of the request being
    // started (the runtime calls it by this name when the answer comes).
    out.state.push(StateDeclaration::new(
        PENDING_ENTRY.to_string(),
        Type::String,
        Expression::Literal(Value::String(String::new())),
        None,
    ));
    let mut entry_fn = Function::new(
        ENTRY_EXPORT.to_string(),
        Vec::new(),
        Type::String,
        vec![Statement::Return {
            value: Some(Expression::Variable(PENDING_ENTRY.to_string())),
            location: None,
        }],
        None,
    );
    entry_fn.visibility = Visibility::Public;
    program.functions.push(entry_fn);

    // The readers that raise a failed request at its first read.
    let readers = crate::hir::validator_gen::parse_generated(READERS)?;
    program.functions.extend(readers.functions);

    if !out.state.is_empty() {
        let block = program
            .state
            .get_or_insert_with(|| StateBlock::new(StateScope::App, None));
        block.declarations.append(&mut out.state);
    }
    Ok(())
}

/// An `api.*` request written outside the value of a `later` line
/// (gap CLI-08): the answer comes later, so the call has nowhere to go.
fn reject_plain_api_calls(program: &mut Program) -> Result<(), CompilerError> {
    for function in program.functions.iter_mut() {
        check_plain_api_calls(&mut function.body)?;
    }
    if let Some(start) = program.start_function.as_mut() {
        check_plain_api_calls(&mut start.body)?;
    }
    for class in program.classes.iter_mut() {
        for method in class.methods.iter_mut() {
            check_plain_api_calls(&mut method.body)?;
        }
    }
    Ok(())
}

fn check_plain_api_calls(stmts: &mut [Statement]) -> Result<(), CompilerError> {
    for statement in stmts.iter_mut() {
        match statement {
            Statement::LaterAssignment { expression, .. } if api_request(expression).is_some() => {
                let (_, mut arguments, _) =
                    api_request(expression).expect("api_request checked above");
                for argument in arguments.iter_mut() {
                    walk_expression(argument, &mut plain_api_call_error)?;
                }
            }
            Statement::If {
                condition,
                then_branch,
                else_branch,
                ..
            } => {
                walk_expression(condition, &mut plain_api_call_error)?;
                check_plain_api_calls(then_branch)?;
                if let Some(else_branch) = else_branch {
                    check_plain_api_calls(else_branch)?;
                }
            }
            Statement::While {
                condition, body, ..
            } => {
                walk_expression(condition, &mut plain_api_call_error)?;
                check_plain_api_calls(body)?;
            }
            Statement::Iterate {
                collection, body, ..
            } => {
                walk_expression(collection, &mut plain_api_call_error)?;
                check_plain_api_calls(body)?;
            }
            Statement::RangeIterate { body, .. }
            | Statement::Test { body, .. }
            | Statement::StandaloneErrorHandler { body, .. } => check_plain_api_calls(body)?,
            Statement::OnErrorBlock {
                expression,
                error_block,
                ..
            } => {
                walk_expression(expression, &mut plain_api_call_error)?;
                check_plain_api_calls(error_block)?;
            }
            other => walk_statement(other, &mut plain_api_call_error)?,
        }
    }
    Ok(())
}

fn plain_api_call_error(expression: &mut Expression) -> Result<(), CompilerError> {
    let Some((verb, _)) = api_call(expression) else {
        return Ok(());
    };
    if !API_VERBS.contains(&verb.as_str()) {
        return Ok(());
    }
    let location = match expression {
        Expression::NamespaceCall { location, .. }
        | Expression::MethodCall { location, .. }
        | Expression::StaticMethodCall { location, .. } => Some(location.clone()),
        _ => None,
    };
    Err(CompilerError::semantic_error_with_code(
        format!("`api.{verb}` is a request the browser answers later: start it on a `later` line"),
        Some(format!(
            "Write `later ApiResponse result = start api.{verb}(...)` and read `result` on the lines after it"
        )),
        location,
        "SEM001",
    ))
}

fn class_ref(class: &Class) -> String {
    class.name.clone()
}

#[derive(Default)]
struct Output {
    /// Free functions to add to the program (entries; in free-function mode
    /// also bodies, joins and loops).
    free_functions: Vec<Function>,
    /// Hidden state lists holding the stored variables.
    state: Vec<StateDeclaration>,
    /// Counter naming the generated functions.
    counter: usize,
}

/// Variables in scope: name and type, in declaration order.
type Env = Vec<(String, Type)>;

/// A `later` response variable.
#[derive(Clone)]
struct Response {
    name: String,
    /// True until the next `later`: `json(path)` / `header(name)` still read
    /// this response.
    current: bool,
}

struct FnCtx<'a> {
    out: &'a mut Output,
    /// Name of the function being split (for generated names).
    function: String,
    /// The class of a method, `None` for a free function.
    class: Option<String>,
    /// Generated methods (method mode).
    methods: &'a mut Vec<Function>,
    location: Option<SourceLocation>,
}

fn transform_function(
    function: &mut Function,
    class: Option<String>,
    out: &mut Output,
    methods: &mut Vec<Function>,
) -> Result<(), CompilerError> {
    if !contains_api_later(&function.body) {
        return Ok(());
    }
    if !matches!(function.return_type, Type::Void) && returns_value(&function.body) {
        return Err(CompilerError::semantic_error_with_code(
            format!(
                "Function '{}' waits for an api response with `later`, so it cannot return a value",
                function.name
            ),
            Some(
                "The function ends when the request starts; the lines after `later` run when the \
                 response arrives. Make it `void` and store the result in state, or call a \
                 function with it"
                    .to_string(),
            ),
            later_location(&function.body).or_else(|| function.location.clone()),
            "SEM001",
        ));
    }
    let env: Env = function
        .parameters
        .iter()
        .map(|p| (p.name.clone(), p.type_.clone()))
        .collect();
    let body = std::mem::take(&mut function.body);
    let mut ctx = FnCtx {
        out,
        function: sanitize(&match &class {
            Some(c) => format!("{}_{}", c, function.name),
            None => function.name.clone(),
        }),
        class,
        methods,
        location: function.location.clone(),
    };
    function.body = cps(&mut ctx, &body, Vec::new(), &env, &[])?;
    Ok(())
}

/// True when the statements contain `return <value>` at any depth.
fn returns_value(stmts: &[Statement]) -> bool {
    stmts.iter().any(|statement| match statement {
        Statement::Return { value, .. } => value.is_some(),
        Statement::If {
            then_branch,
            else_branch,
            ..
        } => returns_value(then_branch) || else_branch.as_deref().is_some_and(returns_value),
        Statement::While { body, .. }
        | Statement::Iterate { body, .. }
        | Statement::RangeIterate { body, .. }
        | Statement::StandaloneErrorHandler { body, .. } => returns_value(body),
        Statement::OnErrorBlock { error_block, .. } => returns_value(error_block),
        _ => false,
    })
}

fn sanitize(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Lower `stmts` followed by `after` (a tail call or nothing).
fn cps(
    ctx: &mut FnCtx,
    stmts: &[Statement],
    after: Vec<Statement>,
    env: &Env,
    responses: &[Response],
) -> Result<Vec<Statement>, CompilerError> {
    let mut out = Vec::new();
    let mut env = env.clone();
    for (index, statement) in stmts.iter().enumerate() {
        if !contains_api_later(std::slice::from_ref(statement)) {
            let mut statement = statement.clone();
            rewrite_responses(&mut statement, responses)?;
            env.extend(declared_by(&statement));
            out.push(statement);
            continue;
        }
        let rest = &stmts[index + 1..];
        match statement {
            Statement::LaterAssignment {
                variable,
                declared_type,
                expression,
                location,
            } => {
                check_api_later_type(variable, declared_type.as_ref(), location.as_ref())?;
                let (method, mut arguments, failure) =
                    api_request(expression).expect("contains_api_later checked the api call");
                if matches!(failure, Failure::OneLine) {
                    return Err(CompilerError::semantic_error_with_code(
                        "An api request has no fallback value: handle a request that gets no \
                         response with an `onError:` block on the `later` line"
                            .to_string(),
                        Some(format!(
                            "later ApiResponse {variable} = start api.{method}(...) onError:\n\t<lines that run when no response arrives>"
                        )),
                        location.clone(),
                        "SYN002",
                    ));
                }
                for argument in arguments.iter_mut() {
                    rewrite_expression(argument, responses)?;
                }
                let site = next_site(ctx);
                let body_name = format!("{site}_body");
                let entry_name = site.clone();

                let mut body_responses: Vec<Response> = responses
                    .iter()
                    .map(|r| Response {
                        name: r.name.clone(),
                        current: false,
                    })
                    .collect();
                body_responses.push(Response {
                    name: variable.clone(),
                    current: true,
                });
                let mut body_env = env.clone();
                let mut body = Vec::new();
                for (member, bridge) in SNAPSHOT_MEMBERS {
                    let name = snapshot_name(variable, member);
                    let type_ = member_type(member);
                    let read = Expression::Call(bridge.to_string(), vec![]);
                    let initializer = if member == "ok" {
                        Expression::Binary(
                            Box::new(read),
                            BinaryOperator::Equal,
                            Box::new(Expression::Literal(Value::Integer(1))),
                            crate::ast::OpLocation::none(),
                        )
                    } else {
                        read
                    };
                    body.push(Statement::VariableDecl {
                        name: name.clone(),
                        type_: type_.clone(),
                        initializer: Some(initializer),
                        location: location.clone(),
                    });
                    body_env.push((name, type_));
                }
                // No response at all: the `onError:` block runs instead of
                // the lines after the `later` (gap CLI-05), with `error`
                // holding the runtime's message.
                if let Failure::Block(mut handler) = failure {
                    let stale_responses = stale(responses);
                    for statement in handler.iter_mut() {
                        rewrite_responses(statement, &stale_responses)?;
                    }
                    let raise = Statement::OnErrorBlock {
                        expression: Expression::Call(
                            "__later_raise".to_string(),
                            vec![Expression::Variable(snapshot_name(variable, "error"))],
                        ),
                        error_block: handler,
                        location: location.clone(),
                    };
                    body.push(Statement::If {
                        condition: Expression::Binary(
                            Box::new(Expression::Variable(snapshot_name(variable, "status"))),
                            BinaryOperator::Equal,
                            Box::new(Expression::Literal(Value::Integer(0))),
                            crate::ast::OpLocation::none(),
                        ),
                        then_branch: vec![
                            raise,
                            Statement::Return {
                                value: None,
                                location: location.clone(),
                            },
                        ],
                        else_branch: None,
                        location: location.clone(),
                    });
                }
                body.extend(cps(ctx, rest, after, &body_env, &body_responses)?);
                add_function(ctx, &body_name, &env, body);
                add_entry(ctx, &entry_name, &body_name, &env, location)?;

                out.extend(store_and_request(
                    ctx,
                    &site,
                    &env,
                    &method,
                    arguments,
                    &entry_name,
                    location,
                )?);
                return Ok(out);
            }
            Statement::If {
                condition,
                then_branch,
                else_branch,
                location,
            } => {
                let tail = join(ctx, rest, after, &env, responses, "join")?;
                let mut condition = condition.clone();
                rewrite_expression(&mut condition, responses)?;
                let then_branch = cps(ctx, then_branch, tail.clone(), &env, responses)?;
                let else_branch = cps(
                    ctx,
                    else_branch.as_deref().unwrap_or(&[]),
                    tail,
                    &env,
                    responses,
                )?;
                out.push(Statement::If {
                    condition,
                    then_branch,
                    else_branch: if else_branch.is_empty() {
                        None
                    } else {
                        Some(else_branch)
                    },
                    location: location.clone(),
                });
                return Ok(out);
            }
            Statement::While {
                condition,
                body,
                location,
            } => {
                let stale = stale(responses);
                // R: the code after the loop
                let after_name = format!("{}_after", next_site(ctx));
                let after_body = cps(ctx, rest, after, &env, &stale)?;
                add_function(ctx, &after_name, &env, after_body);
                let call_after = call_generated(ctx, &after_name, &env, location);
                // L: one iteration, then the next one
                let loop_name = format!("{}_loop", next_site(ctx));
                let call_loop = call_generated(ctx, &loop_name, &env, location);
                let mut loop_body = body.clone();
                rewrite_loop_jumps(&mut loop_body, &call_loop, &call_after);
                let mut condition = condition.clone();
                rewrite_expression(&mut condition, &stale)?;
                let iteration = cps(ctx, &loop_body, vec![call_loop.clone()], &env, &stale)?;
                let loop_fn = vec![Statement::If {
                    condition,
                    then_branch: iteration,
                    else_branch: Some(vec![call_after]),
                    location: location.clone(),
                }];
                add_function(ctx, &loop_name, &env, loop_fn);
                out.push(call_loop);
                return Ok(out);
            }
            other => {
                return Err(CompilerError::semantic_error_with_code(
                    format!(
                        "`later ... = api.*` is not supported inside {}",
                        statement_kind(other)
                    ),
                    Some(
                        "Use it at the top of a function body, inside if / else or inside a \
                         while loop"
                            .to_string(),
                    ),
                    statement_location(other),
                    "SYN002",
                ));
            }
        }
    }
    if !ends_with_jump(&out) {
        out.extend(after);
    }
    Ok(out)
}

/// The code after an `if` that contains a `later`: a join function both
/// branches call (or `after` when nothing follows).
fn join(
    ctx: &mut FnCtx,
    rest: &[Statement],
    after: Vec<Statement>,
    env: &Env,
    responses: &[Response],
    kind: &str,
) -> Result<Vec<Statement>, CompilerError> {
    if rest.is_empty() {
        return Ok(after);
    }
    let name = format!("{}_{kind}", next_site(ctx));
    let body = cps(ctx, rest, after, env, &stale(responses))?;
    add_function(ctx, &name, env, body);
    Ok(vec![call_generated(ctx, &name, env, &None)])
}

fn stale(responses: &[Response]) -> Vec<Response> {
    responses
        .iter()
        .map(|r| Response {
            name: r.name.clone(),
            current: false,
        })
        .collect()
}

fn next_site(ctx: &mut FnCtx) -> String {
    let n = ctx.out.counter;
    ctx.out.counter += 1;
    format!("__later_{}_{}", n, ctx.function)
}

fn snapshot_name(variable: &str, member: &str) -> String {
    format!("__later_{variable}_{member}")
}

fn parameters(env: &Env) -> Vec<Parameter> {
    env.iter()
        .map(|(name, type_)| Parameter {
            name: name.clone(),
            type_: type_.clone(),
            default_value: None,
            default_location: None,
        })
        .collect()
}

/// A generated body / join / loop function taking `env`.
fn add_function(ctx: &mut FnCtx, name: &str, env: &Env, body: Vec<Statement>) {
    let mut function = Function::new(
        name.to_string(),
        parameters(env),
        Type::Void,
        body,
        ctx.location.clone(),
    );
    function.visibility = Visibility::Public;
    if ctx.class.is_some() {
        ctx.methods.push(function);
    } else {
        ctx.out.free_functions.push(function);
    }
}

fn variables(env: &Env) -> Vec<Expression> {
    env.iter()
        .map(|(name, _)| Expression::Variable(name.clone()))
        .collect()
}

fn loc(location: &Option<SourceLocation>) -> SourceLocation {
    location.clone().unwrap_or_default()
}

/// `name(env...)`, or `this.name(env...)` in a method.
fn call_generated(
    ctx: &FnCtx,
    name: &str,
    env: &Env,
    location: &Option<SourceLocation>,
) -> Statement {
    let expr = if ctx.class.is_some() {
        Expression::MethodCall {
            object: Box::new(Expression::Variable("this".to_string())),
            method: name.to_string(),
            arguments: variables(env),
            location: loc(location),
        }
    } else {
        Expression::Call(name.to_string(), variables(env))
    };
    Statement::Expression {
        expr,
        location: location.clone(),
    }
}

fn store_name(site: &str, variable: &str) -> String {
    format!("{site}_v_{variable}")
}

fn count_name(site: &str) -> String {
    format!("{site}_count")
}

fn this_store(site: &str) -> String {
    format!("{site}_this")
}

/// The exported entry `site(integer token)` the browser calls: read the
/// stored variables back and run the body.
fn add_entry(
    ctx: &mut FnCtx,
    entry: &str,
    body: &str,
    env: &Env,
    location: &Option<SourceLocation>,
) -> Result<(), CompilerError> {
    let site = entry;
    let token = || Expression::Variable("token".to_string());
    let arguments: Vec<Expression> = env
        .iter()
        .map(|(name, _)| {
            Expression::ListAccess(
                Box::new(Expression::Variable(store_name(site, name))),
                Box::new(token()),
            )
        })
        .collect();
    let call = match &ctx.class {
        Some(_) => Expression::MethodCall {
            object: Box::new(Expression::ListAccess(
                Box::new(Expression::Variable(this_store(site))),
                Box::new(token()),
            )),
            method: body.to_string(),
            arguments,
            location: loc(location),
        },
        None => Expression::Call(body.to_string(), arguments),
    };
    let mut function = Function::new(
        entry.to_string(),
        vec![Parameter {
            name: "token".to_string(),
            type_: Type::Integer,
            default_value: None,
            default_location: None,
        }],
        Type::Void,
        vec![Statement::Expression {
            expr: call,
            location: location.clone(),
        }],
        ctx.location.clone(),
    );
    function.visibility = Visibility::Public;
    ctx.out.free_functions.push(function);
    Ok(())
}

/// Store the variables under a new token and start the request:
///
/// ```text
/// integer __later_N_token = __later_N_count
/// __later_N_count = __later_N_count + 1
/// __later_N_v_x.add(x)            // each variable in scope
/// __later_N_this.add(this)        // in a method
/// __later_pending_token = __later_N_token
/// __later_pending_entry = "__later_N_fn"
/// api.get(url)
/// ```
fn store_and_request(
    ctx: &mut FnCtx,
    site: &str,
    env: &Env,
    method: &str,
    arguments: Vec<Expression>,
    entry: &str,
    location: &Option<SourceLocation>,
) -> Result<Vec<Statement>, CompilerError> {
    let l = loc(location);
    let mut out = Vec::new();
    let token_name = format!("{site}_token");
    let count = count_name(site);
    ctx.out.state.push(StateDeclaration::new(
        count.clone(),
        Type::Integer,
        Expression::Literal(Value::Integer(0)),
        location.clone(),
    ));
    out.push(Statement::VariableDecl {
        name: token_name.clone(),
        type_: Type::Integer,
        initializer: Some(Expression::Variable(count.clone())),
        location: location.clone(),
    });
    out.push(Statement::Assignment {
        target: AssignmentTarget::Variable(count.clone()),
        value: Expression::Binary(
            Box::new(Expression::Variable(count)),
            BinaryOperator::Add,
            Box::new(Expression::Literal(Value::Integer(1))),
            crate::ast::OpLocation::none(),
        ),
        location: location.clone(),
    });
    let mut stored: Vec<(String, Type, Expression)> = env
        .iter()
        .map(|(name, type_)| {
            (
                store_name(site, name),
                type_.clone(),
                Expression::Variable(name.clone()),
            )
        })
        .collect();
    if let Some(class) = &ctx.class {
        stored.push((
            this_store(site),
            Type::Object(class.clone()),
            Expression::Variable("this".to_string()),
        ));
    }
    for (store, type_, value) in stored {
        if matches!(
            type_,
            Type::Handler | Type::TypeParameter(_) | Type::Generic(..)
        ) {
            return Err(CompilerError::semantic_error_with_code(
                format!(
                    "`later` keeps the variables in scope, but a value of type {type_} cannot be kept"
                ),
                None,
                location.clone(),
                "SEM001",
            ));
        }
        ctx.out.state.push(StateDeclaration::new(
            store.clone(),
            Type::List(Box::new(type_), crate::ast::ListBehavior::Default),
            Expression::ListLiteral(vec![]),
            location.clone(),
        ));
        out.push(Statement::Expression {
            expr: Expression::MethodCall {
                object: Box::new(Expression::Variable(store)),
                method: "add".to_string(),
                arguments: vec![value],
                location: l.clone(),
            },
            location: location.clone(),
        });
    }
    out.push(Statement::Assignment {
        target: AssignmentTarget::Variable(PENDING_TOKEN.to_string()),
        value: Expression::Variable(token_name),
        location: location.clone(),
    });
    out.push(Statement::Assignment {
        target: AssignmentTarget::Variable(PENDING_ENTRY.to_string()),
        value: Expression::Literal(Value::String(entry.to_string())),
        location: location.clone(),
    });
    out.push(Statement::Expression {
        expr: api_expr(method, arguments, location),
        location: location.clone(),
    });
    Ok(out)
}

/// `api.<method>(arguments)`.
fn api_expr(
    method: &str,
    arguments: Vec<Expression>,
    location: &Option<SourceLocation>,
) -> Expression {
    Expression::NamespaceCall {
        namespace: "api".to_string(),
        function: method.to_string(),
        arguments,
        location: loc(location),
    }
}

/// `break` → run the code after the loop; `continue` → the next iteration
/// (not inside nested loops).
fn rewrite_loop_jumps(stmts: &mut Vec<Statement>, call_loop: &Statement, call_after: &Statement) {
    let mut index = 0;
    while index < stmts.len() {
        let replacement = match &mut stmts[index] {
            Statement::Break { location } => Some((call_after.clone(), location.clone())),
            Statement::Continue { location } => Some((call_loop.clone(), location.clone())),
            Statement::If {
                then_branch,
                else_branch,
                ..
            } => {
                rewrite_loop_jumps(then_branch, call_loop, call_after);
                if let Some(else_branch) = else_branch {
                    rewrite_loop_jumps(else_branch, call_loop, call_after);
                }
                None
            }
            Statement::OnErrorBlock { error_block, .. } => {
                rewrite_loop_jumps(error_block, call_loop, call_after);
                None
            }
            _ => None,
        };
        if let Some((call, location)) = replacement {
            stmts.splice(
                index..=index,
                [
                    call,
                    Statement::Return {
                        value: None,
                        location,
                    },
                ],
            );
            index += 2;
        } else {
            index += 1;
        }
    }
}

fn ends_with_jump(stmts: &[Statement]) -> bool {
    matches!(
        stmts.last(),
        Some(Statement::Return { .. } | Statement::Break { .. } | Statement::Continue { .. })
    )
}

/// The variables a statement declares in the enclosing block.
fn declared_by(statement: &Statement) -> Env {
    match statement {
        Statement::VariableDecl { name, type_, .. } => vec![(name.clone(), type_.clone())],
        Statement::TypeApplyBlock {
            type_, assignments, ..
        } => assignments
            .iter()
            .map(|a| (a.name.clone(), type_.clone()))
            .collect(),
        Statement::ConstantApplyBlock { constants, .. } => constants
            .iter()
            .map(|c| (c.name.clone(), c.type_.clone()))
            .collect(),
        _ => Vec::new(),
    }
}

/// `api.<method>(args)` in any of its parsed forms.
/// The type of a `later` that starts an `api.*` call is `ApiResponse`
/// (CLI-01, ASY-01): `later ApiResponse r = start api.get(url)`. The old
/// form without a type gets it written in by `cln migrate`.
fn check_api_later_type(
    variable: &str,
    declared_type: Option<&Type>,
    location: Option<&crate::ast::SourceLocation>,
) -> Result<(), CompilerError> {
    match declared_type {
        None => {
            if crate::migrate::collector::active() {
                if let Some(location) = location {
                    crate::migrate::collector::record(
                        "later-typed",
                        location.clone(),
                        crate::migrate::collector::SiteKind::Replace {
                            old: format!("later {variable}"),
                            new: format!("later ApiResponse {variable}"),
                        },
                    );
                }
            }
            Ok(())
        }
        Some(Type::Object(name)) | Some(Type::Class { name, .. }) if name == "ApiResponse" => Ok(()),
        Some(other) => Err(CompilerError::semantic_error_with_code(
            format!(
                "An `api` call's result is an `ApiResponse`, not `{other}`: write `later ApiResponse {variable} = start api.get(url)`"
            ),
            None,
            location.cloned(),
            "SEM001",
        )),
    }
}

fn api_call(expression: &Expression) -> Option<(String, Vec<Expression>)> {
    match expression {
        // `later r = start api.get(...)` (ASY-07): the started call.
        Expression::StartExpression { expression, .. } => api_call(expression),
        Expression::NamespaceCall {
            namespace,
            function,
            arguments,
            ..
        } if namespace == "api" => Some((function.clone(), arguments.clone())),
        Expression::MethodCall {
            object,
            method,
            arguments,
            ..
        } if matches!(object.as_ref(), Expression::Variable(ns) if ns == "api") => {
            Some((method.clone(), arguments.clone()))
        }
        Expression::StaticMethodCall {
            namespace,
            class_name,
            method,
            arguments,
            ..
        } => {
            let ns = if namespace.is_empty() {
                class_name.as_str()
            } else {
                namespace[0].as_str()
            };
            (ns == "api").then(|| (method.clone(), arguments.clone()))
        }
        _ => None,
    }
}

/// What handles a request that gets no response.
enum Failure {
    /// Nothing: the first read of the response raises the failure.
    None,
    /// `onError:` block on the `later` line.
    Block(Vec<Statement>),
    /// A one-line `onError <value>`: not possible for a response.
    OneLine,
}

/// The value of a `later` line that starts an `api.*` request: the verb,
/// its arguments and the failure handling written with it.
fn api_request(expression: &Expression) -> Option<(String, Vec<Expression>, Failure)> {
    match expression {
        Expression::OnErrorBlock {
            expression,
            error_handler,
            ..
        } => {
            let (method, arguments, _) = api_request(expression)?;
            Some((method, arguments, Failure::Block(error_handler.clone())))
        }
        Expression::StartExpression { expression, .. } => match expression.as_ref() {
            Expression::OnError { expression, .. } => {
                api_call(expression).map(|(m, a)| (m, a, Failure::OneLine))
            }
            Expression::OnErrorBlock {
                expression,
                error_handler,
                ..
            } => api_call(expression).map(|(m, a)| (m, a, Failure::Block(error_handler.clone()))),
            other => api_call(other).map(|(m, a)| (m, a, Failure::None)),
        },
        other => api_call(other).map(|(m, a)| (m, a, Failure::None)),
    }
}

fn is_api_later(statement: &Statement) -> bool {
    matches!(statement, Statement::LaterAssignment { expression, .. } if api_request(expression).is_some())
}

/// True when the statements contain `later r = api.*(...)` at any depth.
pub fn contains_api_later(stmts: &[Statement]) -> bool {
    stmts.iter().any(|statement| {
        is_api_later(statement)
            || match statement {
                Statement::If {
                    then_branch,
                    else_branch,
                    ..
                } => {
                    contains_api_later(then_branch)
                        || else_branch.as_deref().is_some_and(contains_api_later)
                }
                Statement::While { body, .. }
                | Statement::Iterate { body, .. }
                | Statement::RangeIterate { body, .. }
                | Statement::Test { body, .. }
                | Statement::StandaloneErrorHandler { body, .. } => contains_api_later(body),
                Statement::OnErrorBlock { error_block, .. } => contains_api_later(error_block),
                _ => false,
            }
    })
}

fn program_has_api_later(program: &Program) -> bool {
    program
        .functions
        .iter()
        .any(|f| contains_api_later(&f.body))
        || program
            .start_function
            .as_ref()
            .is_some_and(|f| contains_api_later(&f.body))
        || program
            .classes
            .iter()
            .any(|c| c.methods.iter().any(|m| contains_api_later(&m.body)))
        || program.screen_blocks.iter().any(|s| {
            matches!(s, Statement::ScreenBlockStmt { functions, .. }
                if functions.iter().any(|f| contains_api_later(&f.body)))
        })
}

fn later_location(stmts: &[Statement]) -> Option<SourceLocation> {
    for statement in stmts {
        if is_api_later(statement) {
            return statement_location(statement);
        }
        let nested = match statement {
            Statement::If {
                then_branch,
                else_branch,
                ..
            } => later_location(then_branch)
                .or_else(|| else_branch.as_deref().and_then(later_location)),
            Statement::While { body, .. }
            | Statement::Iterate { body, .. }
            | Statement::RangeIterate { body, .. } => later_location(body),
            _ => None,
        };
        if nested.is_some() {
            return nested;
        }
    }
    None
}

fn statement_location(statement: &Statement) -> Option<SourceLocation> {
    match statement {
        Statement::LaterAssignment { location, .. }
        | Statement::Iterate { location, .. }
        | Statement::RangeIterate { location, .. }
        | Statement::While { location, .. }
        | Statement::If { location, .. }
        | Statement::Test { location, .. }
        | Statement::OnErrorBlock { location, .. }
        | Statement::StandaloneErrorHandler { location, .. } => location.clone(),
        _ => None,
    }
}

fn statement_kind(statement: &Statement) -> &'static str {
    match statement {
        Statement::Iterate { .. } => "an iterate loop",
        Statement::RangeIterate { .. } => "a counting loop",
        Statement::OnErrorBlock { .. } | Statement::StandaloneErrorHandler { .. } => {
            "an onError block"
        }
        Statement::Test { .. } => "a test",
        _ => "this statement",
    }
}

// ---------------------------------------------------------------------------
// Response reads
// ---------------------------------------------------------------------------

fn rewrite_responses(
    statement: &mut Statement,
    responses: &[Response],
) -> Result<(), CompilerError> {
    if responses.is_empty() {
        return Ok(());
    }
    walk_statement(statement, &mut |e| rewrite_read(e, responses))
}

fn rewrite_expression(
    expression: &mut Expression,
    responses: &[Response],
) -> Result<(), CompilerError> {
    if responses.is_empty() {
        return Ok(());
    }
    walk_expression(expression, &mut |e| rewrite_read(e, responses))
}

fn unknown_member(variable: &str, member: &str, location: &SourceLocation) -> CompilerError {
    let message = match member {
        "body" => format!("`{variable}.body` was renamed: write `{variable}.text`"),
        "json" => format!(
            "`{variable}.json(path)` was removed: read the body with `{variable}.data()` and `.asX()`, e.g. `{variable}.data().name.asString()`"
        ),
        _ => format!("'{member}' is not a member of the api response '{variable}'"),
    };
    CompilerError::semantic_error_with_code(
        message,
        Some(format!(
            "A response has {variable}.ok, {variable}.status, {variable}.text, \
             {variable}.error, {variable}.data() and {variable}.header(name)"
        )),
        Some(location.clone()),
        "SEM002",
    )
}

/// The type of a response member read once when it arrives.
fn member_type(member: &str) -> Type {
    match member {
        "ok" => Type::Boolean,
        "status" => Type::Integer,
        _ => Type::String,
    }
}

/// `value` read from response `variable`: raises the failure when no
/// response arrived.
fn checked_read(variable: &str, type_: &Type, value: Expression) -> Expression {
    let reader = match type_ {
        Type::Boolean => "__later_read_boolean",
        Type::Integer => "__later_read_integer",
        _ => "__later_read_string",
    };
    Expression::Call(
        reader.to_string(),
        vec![
            Expression::Variable(snapshot_name(variable, "status")),
            Expression::Variable(snapshot_name(variable, "error")),
            value,
        ],
    )
}

fn rewrite_read(expression: &mut Expression, responses: &[Response]) -> Result<(), CompilerError> {
    let replacement = match expression {
        Expression::PropertyAccess {
            object,
            property,
            location,
        } => {
            let Expression::Variable(variable) = object.as_ref() else {
                return Ok(());
            };
            if !responses.iter().any(|r| r.name == *variable) {
                return Ok(());
            }
            if !SNAPSHOT_MEMBERS.iter().any(|(m, _)| m == property) {
                if property == "body" && crate::migrate::collector::active() {
                    crate::migrate::collector::record(
                        "client-calls",
                        location.clone(),
                        crate::migrate::collector::SiteKind::Replace {
                            old: format!("{variable}.body"),
                            new: format!("{variable}.text"),
                        },
                    );
                    *property = "text".to_string();
                } else {
                    return Err(unknown_member(variable, property, location));
                }
            }
            let variable = variable.clone();
            checked_read(
                &variable,
                &member_type(property),
                Expression::Variable(snapshot_name(&variable, property)),
            )
        }
        Expression::MethodCall {
            object,
            method,
            arguments,
            location,
        } => {
            let Expression::Variable(variable) = object.as_ref() else {
                return Ok(());
            };
            let Some(response) = responses.iter().find(|r| r.name == *variable) else {
                return Ok(());
            };
            let variable = variable.clone();
            match method.as_str() {
                // `r.data()`: the body as JSON, read with `.asX()` (CLI-03).
                "data" if arguments.is_empty() => Expression::NamespaceCall {
                    namespace: "json".to_string(),
                    function: "textToData".to_string(),
                    arguments: vec![checked_read(
                        &variable,
                        &Type::String,
                        Expression::Variable(snapshot_name(&variable, "text")),
                    )],
                    location: location.clone(),
                },
                "header" => {
                    if !response.current {
                        return Err(CompilerError::semantic_error_with_code(
                            format!(
                                "{variable}.{method}(...) reads the response only until the next `later`"
                            ),
                            Some(format!(
                                "Read {variable}.{method}(...) into a variable before the next `later` line"
                            )),
                            Some(location.clone()),
                            "SEM001",
                        ));
                    }
                    let read = Expression::Call(
                        "_api_responseHeader".to_string(),
                        std::mem::take(arguments),
                    );
                    checked_read(&variable, &Type::String, read)
                }
                "json" if crate::migrate::collector::active() => {
                    crate::migrate::collector::record(
                        "client-calls",
                        location.clone(),
                        crate::migrate::collector::SiteKind::Todo {
                            message: format!(
                                "`{variable}.json(path)` was removed: read the body with `{variable}.data()` and `.asX()` (`{variable}.data().name.asString()`); a missing value now raises instead of giving \"\""
                            ),
                        },
                    );
                    // Carry on with a text value so the rest of the file
                    // is still checked.
                    checked_read(
                        &variable,
                        &Type::String,
                        Expression::Variable(snapshot_name(&variable, "text")),
                    )
                }
                _ => return Err(unknown_member(&variable, method, location)),
            }
        }
        _ => return Ok(()),
    };
    *expression = replacement;
    Ok(())
}

type Visit<'a> = dyn FnMut(&mut Expression) -> Result<(), CompilerError> + 'a;

fn walk_block(stmts: &mut [Statement], f: &mut Visit) -> Result<(), CompilerError> {
    for statement in stmts {
        walk_statement(statement, f)?;
    }
    Ok(())
}

fn walk_opt(expression: &mut Option<Expression>, f: &mut Visit) -> Result<(), CompilerError> {
    if let Some(expression) = expression {
        walk_expression(expression, f)?;
    }
    Ok(())
}

/// Visit every expression of a statement (children first).
fn walk_statement(statement: &mut Statement, f: &mut Visit) -> Result<(), CompilerError> {
    match statement {
        Statement::Require { condition, .. } | Statement::Ensure { condition, .. } => {
            walk_expression(condition, f)
        }
        Statement::VariableDecl { initializer, .. } => walk_opt(initializer, f),
        Statement::TypeApplyBlock { assignments, .. } => {
            for assignment in assignments {
                walk_opt(&mut assignment.initializer, f)?;
            }
            Ok(())
        }
        Statement::FunctionApplyBlock { expressions, .. }
        | Statement::MethodApplyBlock { expressions, .. }
        | Statement::PrintBlock { expressions, .. } => {
            for expression in expressions {
                walk_expression(expression, f)?;
            }
            Ok(())
        }
        Statement::ConstantApplyBlock { constants, .. } => {
            for constant in constants {
                walk_expression(&mut constant.value, f)?;
            }
            Ok(())
        }
        Statement::Assignment { target, value, .. } => {
            if let AssignmentTarget::Index { index, .. } = target {
                walk_expression(index, f)?;
            }
            walk_expression(value, f)
        }
        Statement::Print { expression, .. }
        | Statement::Expression {
            expr: expression, ..
        }
        | Statement::Error {
            message: expression,
            ..
        }
        | Statement::LaterAssignment { expression, .. }
        | Statement::Background { expression, .. } => walk_expression(expression, f),
        Statement::Return { value, .. } => walk_opt(value, f),
        Statement::If {
            condition,
            then_branch,
            else_branch,
            ..
        } => {
            walk_expression(condition, f)?;
            walk_block(then_branch, f)?;
            if let Some(else_branch) = else_branch {
                walk_block(else_branch, f)?;
            }
            Ok(())
        }
        Statement::Iterate {
            collection, body, ..
        } => {
            walk_expression(collection, f)?;
            walk_block(body, f)
        }
        Statement::RangeIterate {
            start,
            end,
            step,
            body,
            ..
        } => {
            walk_expression(start, f)?;
            walk_expression(end, f)?;
            walk_opt(step, f)?;
            walk_block(body, f)
        }
        Statement::While {
            condition, body, ..
        } => {
            walk_expression(condition, f)?;
            walk_block(body, f)
        }
        Statement::Test { body, .. } | Statement::StandaloneErrorHandler { body, .. } => {
            walk_block(body, f)
        }
        Statement::OnErrorBlock {
            expression,
            error_block,
            ..
        } => {
            walk_expression(expression, f)?;
            walk_block(error_block, f)
        }
        _ => Ok(()),
    }
}

/// Visit every expression inside `expression`, then `expression` itself.
fn walk_expression(expression: &mut Expression, f: &mut Visit) -> Result<(), CompilerError> {
    match expression {
        Expression::ListLiteral(items) => {
            for item in items {
                walk_expression(item, f)?;
            }
        }
        Expression::Binary(left, _, right, ..) => {
            walk_expression(left, f)?;
            walk_expression(right, f)?;
        }
        Expression::Unary(_, operand) => walk_expression(operand, f)?,
        Expression::Call(_, arguments)
        | Expression::NamespaceCall { arguments, .. }
        | Expression::StaticMethodCall { arguments, .. }
        | Expression::ObjectCreation { arguments, .. }
        | Expression::BaseCall { arguments, .. } => {
            for argument in arguments {
                walk_expression(argument, f)?;
            }
        }
        Expression::PropertyAccess { object, .. } => walk_expression(object, f)?,
        Expression::MethodCall {
            object, arguments, ..
        } => {
            walk_expression(object, f)?;
            for argument in arguments {
                walk_expression(argument, f)?;
            }
        }
        Expression::ListAccess(list, index) => {
            walk_expression(list, f)?;
            walk_expression(index, f)?;
        }
        Expression::StringInterpolation(parts) => {
            for part in parts {
                if let StringPart::Interpolation(inner) = part {
                    walk_expression(inner, f)?;
                }
            }
        }
        Expression::OnError {
            expression,
            fallback,
            ..
        } => {
            walk_expression(expression, f)?;
            walk_expression(fallback, f)?;
        }
        Expression::OnErrorBlock {
            expression,
            error_handler,
            ..
        } => {
            walk_expression(expression, f)?;
            walk_block(error_handler, f)?;
        }
        Expression::Conditional {
            condition,
            then_expr,
            else_expr,
            ..
        } => {
            walk_expression(condition, f)?;
            walk_expression(then_expr, f)?;
            walk_expression(else_expr, f)?;
        }
        Expression::StartExpression { expression, .. } => walk_expression(expression, f)?,
        Expression::ObjectLiteral { fields, .. } => {
            for (_, value) in fields {
                walk_expression(value, f)?;
            }
        }
        Expression::NamedArgBinding { value, .. } => walk_expression(value, f)?,
        _ => {}
    }
    f(expression)
}
