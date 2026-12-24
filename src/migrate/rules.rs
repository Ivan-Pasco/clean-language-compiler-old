//! The rewrite rules `cln migrate` knows, one per removed old form.
//!
//! The compiler finds the old forms (see [`super::collector`]); this table
//! names them for `--rule` and the report.

/// A rewrite rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rule {
    pub id: &'static str,
    /// The convergence decision that removed the old form.
    pub decision: &'static str,
    /// Old form → new form, in one line.
    pub summary: &'static str,
}

pub const RULES: &[Rule] = &[
    Rule {
        id: "none-word",
        decision: "1.6",
        summary: "`null` → `none`",
    },
    Rule {
        id: "none-compare",
        decision: "1.3",
        summary: "`x == none` → `x is none`, `x != none` → `x isnt none`",
    },
    Rule {
        id: "print-one",
        decision: "2.3",
        summary:
            "`printl`/`println`/`print(a, b)` → `print(x)`; forms without a new line are to-dos",
    },
    Rule {
        id: "text-join",
        decision: "2.4",
        summary: "`\"Age: \" + age` (a side that is not text) → `\"Age: {age}\"`",
    },
    Rule {
        id: "placeholder-name",
        decision: "2.5",
        summary: "`\"{xs.length()}\"` → a local before the statement, `\"{count}\"`",
    },
    Rule {
        id: "literal-brace",
        decision: "1.8",
        summary: "a literal `{` in text → `\\{` (and its `}` → `\\}`)",
    },
    Rule {
        id: "if-expression",
        decision: "1.7",
        summary: "`if c then a else b` as a value → an `if` statement setting a variable",
    },
    Rule {
        id: "underscore-name",
        decision: "2.6",
        summary: "a declared name starting with `_` → the name without it (`_count` → `count`)",
    },
    Rule {
        id: "reserved-name",
        decision: "2.7, 2.12",
        summary: "a reserved word, type or module name used as a name → `<word>Value` (`assert` → `check`)",
    },
    Rule {
        id: "namespace-call",
        decision: "MTH-01..05",
        summary: "`string.length(t)` → `t.length()`, `list.join(xs, s)` → `xs.join(s)`, `string.concat(a, b)` → `a + b`",
    },
    Rule {
        id: "function-name",
        decision: "STD-04, STD-39",
        summary: "`math.log(x)` → `math.ln(x)`, `json.encode(v)` → `json.dataToText(v)`, `json.decode(t)` → `json.textToData(t)`",
    },
    Rule {
        id: "math-constant",
        decision: "STD-01",
        summary: "`math.pi()` / `math.e()` / `math.tau()` → `math.pi` / `math.e` / `math.tau`",
    },
    Rule {
        id: "method-name",
        decision: "MTH-06",
        summary: "`.size()` → `.length()`, `.push(x)` → `.add(x)`, `.pop()` → `.removeLast()`, `.replaceAll(` → `.replace(`, `.cols()` → `.columns()`",
    },
    Rule {
        id: "concat-method",
        decision: "MTH-06",
        summary: "`a.concat(b)` → `a + b`",
    },
    Rule {
        id: "element-access",
        decision: "TYP-07",
        summary: "`items.get(i)` → `items[i]`, `items.set(i, x)` → `items[i] = x`",
    },
    Rule {
        id: "math-pow",
        decision: "MTH-04",
        summary: "`math.pow(a, b)` → `a ^ b`",
    },
    Rule {
        id: "not-empty",
        decision: "STD-09",
        summary: "`x.isNotEmpty()` → `not x.isEmpty()`",
    },
    Rule {
        id: "text-repeat",
        decision: "3.6",
        summary: "`t.repeat(n)` → `repeatText(t, n)`, a helper added to the file",
    },
    Rule {
        id: "index-from",
        decision: "3.6",
        summary: "`t.indexOf(s, from)` / `t.lastIndexOf(s, from)` → `indexFrom(t, s, from)` / `lastIndexFrom(...)`, helpers added to the file",
    },
    Rule {
        id: "libraries",
        decision: "2.2",
        summary: "a `plugins:` block → `libraries: server, data` (one line, short names, first section)",
    },
    Rule {
        id: "section-order",
        decision: "1.11, 2.1, 2.2",
        summary: "top-level sections → libraries:, import:, source:, start:, state:/constant:, can, class, functions:, watch, tests:",
    },
    Rule {
        id: "indent",
        decision: "1.11",
        summary: "a block more than one tab deeper than its header → one tab deeper",
    },
    Rule {
        id: "pairs-key",
        decision: "2.9",
        summary: "`{ \"name\": v }` → `{ name: v }`; number and boolean keys are to-dos",
    },
    Rule {
        id: "import-path",
        decision: "2.3, MOD-01..07, MOD-09, MOD-11",
        summary: "`\"app/utils.cln\"`, `data.models`, `utils.add`, a name found outside the root → the path from the project root; short names get the file name in front; a missing import is added; a built-in module is removed",
    },
    Rule {
        id: "import-alias",
        decision: "2.3",
        summary: "`utils as U` → `utils` (and `U.add()` → `utils.add()`) unless two imports share the file name",
    },
    Rule {
        id: "json-parse",
        decision: "STD-38",
        summary: "`json.tryTextToData(t)` → `json.textToData(t) onError none`",
    },
    Rule {
        id: "http-verb",
        decision: "STD-28",
        summary: "`postJson`/`putJson`/`patchJson`/`postForm` → the verb with a `Content-Type` header; `getWithHeaders`/`postWithHeaders` (headers as JSON text) and `head`/`options` are to-dos",
    },
    Rule {
        id: "start-entry",
        decision: "2.4 (batch 2)",
        summary: "`start:` in an imported file → a to-do (only the entry file has `start:`)",
    },
    Rule {
        id: "explicit-return",
        decision: "2.5 (batch 2)",
        summary: "a function's last line used as its result → `return <value>`",
    },
    Rule {
        id: "handler-type",
        decision: "2.6 (batch 2)",
        summary: "a `handler` variable or parameter → a to-do (functions are not values)",
    },
    Rule {
        id: "contract-blocks",
        decision: "2.8 (batch 2)",
        summary: "`require c` / `ensure c` lines → a `before:` / `after:` block, one condition per line",
    },
    Rule {
        id: "base-call",
        decision: "2.11 (batch 2)",
        summary: "a child constructor without `base(...)` whose parent has a written constructor → `base()` first",
    },
    Rule {
        id: "constructor-body",
        decision: "2.10 (batch 2)",
        summary: "a body-less `constructor(...)` → removed when the automatic constructor does the same, else a constructor with a body",
    },
    Rule {
        id: "constructor-args",
        decision: "2.10 (batch 2)",
        summary: "`Point()` for a class with fields without starting values → `Point(x: 0, y: 0)` (their old zero values)",
    },
    Rule {
        id: "local-constant",
        decision: "3.1",
        summary: "a `constant:` block inside a function → its lines as variables",
    },
    Rule {
        id: "later-typed",
        decision: "ASY-01, ASY-07",
        summary: "`later x = f()` / `later x = start f()` → `later T x = start f()`",
    },
    Rule {
        id: "start-later",
        decision: "ASY-08",
        summary: "`start f()` that is not a `later` value → `f()`",
    },
    Rule {
        id: "intent",
        decision: "AI-07",
        summary: "`intent \"...\"` → `description \"...\"` as the first line of the body (a to-do when it cannot be)",
    },
    Rule {
        id: "spec-place",
        decision: "AI-01, AI-02",
        summary: "`spec` outside a function header, or with an absolute path → a to-do",
    },
    Rule {
        id: "source-block",
        decision: "AI-04, AI-05",
        summary: "`spec \"a.md\"` in `source:` → `spec: \"a.md\"`; a missing or empty `spec`/`version` → a to-do",
    },
    Rule {
        id: "endpoint-test",
        decision: "TST-07",
        summary: "an endpoint test (`test \"name\"` + `GET \"/path\"`) → a to-do (it never ran)",
    },
    Rule {
        id: "shared-import",
        decision: "MOD-19",
        summary: "a name from a `shared:` folder file (or another file) used without an import → the file added to `import:`, functions called through the file name",
    },
    Rule {
        id: "json-path",
        decision: "STD-40",
        summary: "`json.get(data, \"a.0.b\")` → `data.a[0].b`; on JSON text (every value was text) or with a path built at run time, a to-do",
    },
    Rule {
        id: "list-next",
        decision: "TYP-21",
        summary: "`items.remove()` / `items.peek()` on a plain list → `items.removeLast()` / `items.last()`; on a `.unique` list → `items.remove(0)` / `items.first()`",
    },
    Rule {
        id: "list-behavior",
        decision: "TYP-22",
        summary: "a list stored in a variable of another behavior (`.line` into `.pile`) → a to-do (copy the items)",
    },
    Rule {
        id: "type-arguments",
        decision: "TYP-09",
        summary: "a bare `list` / `pairs` / `matrix` type → `list<any>` / `pairs<string, any>` / `matrix<any>`",
    },
    Rule {
        id: "optional-any",
        decision: "TYP-10",
        summary: "`any?` / `void?` → `any` / `void`",
    },
    Rule {
        id: "input-text",
        decision: "1.9, STM-11",
        summary: "`input(p)` / `input.string(p)` / `input_string(p)` → `input.text(p)`; `input_integer(p)` / `input_number(p)` / `input_yesNo(p)` → `input.integer(p)` / `input.number(p)` / `input.yesNo(p)`",
    },
    Rule {
        id: "narrowing",
        decision: "TYP-05",
        summary: "a value stored into a smaller or differently-signed size → `value.toInteger()` / `value.toNumber()`",
    },
    Rule {
        id: "list-copy",
        decision: "TYP-25",
        summary: "a `list<integer>` stored where a `list<number>` is expected (a hidden copy) → a to-do (copy the items)",
    },
    Rule {
        id: "server-response",
        decision: "4.1",
        summary: "`json(x)`/`html(x)`/`httpError(s, m)`/`redirect(u)`/`notFound()`/`status(c, t)`/`jsonResponse(t)`/`httpHeader(n, v)`, `http.respond(s, t, b)`, `http.redirect(s, u)` and the other response aliases → `server.json(x, status)`, `server.html`, `server.error`, `server.redirect`, `server.notFound`, `res.header`, `res.text(b, t, s)`",
    },
    Rule {
        id: "request-fields",
        decision: "SRV-04 to SRV-12",
        summary: "`req.param(\"id\")` → `req.params.id`, `req.query(\"q\")` → `req.query.q default \"\"`, `req.cookie(\"c\")` → `req.cookies[\"c\"] default \"\"`, `req.body()`/`req.method()`/`req.path()`/`req.ip()` → fields; `req.headers()`/`req.form()` (JSON text) are to-dos",
    },
    Rule {
        id: "stream-endpoint",
        decision: "SRV-28",
        summary: "`FEED \"/path\" :` → `STREAM \"/path\" :`, `feed.emit(...)` → `stream.emit(...)`",
    },
    Rule {
        id: "live-connection",
        decision: "SRV-30 to SRV-32",
        summary: "`live.onMessage:`/`live.onClose:` → `onMessage:`/`onClose:`; `live.clientId()` → `conn.id()`, `live.message()` → `message.text()`, `live.roomJoin(live.clientId(), r)` → `conn.join(r)`, other ids → `live.server.*`",
    },
    Rule {
        id: "middleware-response",
        decision: "SRV-21",
        summary: "`Request handle(Request req)` → `Response? handle(Request req)`; `req.response = x` → `return x`, `return req` → `return none`",
    },
    Rule {
        id: "route-sub-blocks",
        decision: "SRV-24",
        summary: "route `guard:`/`cache:`/`middleware:`/`returns:`/`handle:` sub-blocks → `[roles] cache() middleware()` on the route header and the handler under the route",
    },
    Rule {
        id: "routes-to",
        decision: "SRV-49",
        summary: "`redirect: \"/a\" → \"/b\"` → `redirect: \"/a\" to \"/b\"`",
    },
    Rule {
        id: "server-static",
        decision: "SRV-43",
        summary: "`server: static:` removed (files in public/ are served at /public/): a to-do",
    },
    Rule {
        id: "email-send",
        decision: "SRV-36, SRV-37",
        summary: "`emailSendFrom(to, s, h, t, from)` → `email.sendFrom(from, to, s, h, t)`; a boolean result of `email.send`, `email.lastError()` and `email.sendFrom` argument order are to-dos",
    },
    Rule {
        id: "validator-block",
        decision: "VAL-01..VAL-20",
        summary: "`validate name:` with one line per field → `validator Name:` with `field x:` and one rule per line (`messages:` → `message:` under each rule); `custom:` functions, blocks inside functions, `name.check input:` and `validator.*` calls are to-dos",
    },
    Rule {
        id: "auth-config",
        decision: "AUT-07, AUT-08, AUT-12, AUT-14, AUT-15",
        summary: "`auth:` settings: `sameSite = \"Lax\"` → `\"lax\"`; `httpOnly = true`, `path = \"/\"`, `domain? = null`, `jwt: enabled = true`, `csrf: enabled = true` and `tenant: field = \"tenantId\"` deleted; other values are to-dos",
    },
    Rule {
        id: "auth-calls",
        decision: "AUT-04, AUT-20 to AUT-47",
        summary: "`crypto.hashPassword` → `auth.hashPassword`, `auth.csrf.generate()` → `auth.csrf.rotate(req)`, `auth.tenant.require()` → `(auth.tenant.getId(req) default \"\")`, `auth.session.destroy()` → `auth.logout(req)`, ...; calls whose result type or failure changed and the `login:` block are to-dos",
    },
    Rule {
        id: "storage-calls",
        decision: "STO-02, STO-04",
        summary: "`storage.write` used as a value (it returns nothing and raises on failure) and an absolute storage path are to-dos",
    },
    Rule {
        id: "jobs-calls",
        decision: "JOB-01, JOB-08, JOB-09, JOB-13, JOB-15",
        summary: "`job.args()` / `job.id()` / `job.attempt()` → `job.args` / `job.id` / `job.attempt`; the `error(...)` after `job.retryAfter(n)` and the `return` after `job.fail(r)` deleted; `schedule.cron` / `schedule.cancel` and a `queue.result` not read as `string?` are to-dos",
    },
    Rule {
        id: "mcp-calls",
        decision: "4.1, MCP-03, MCP-05, MCP-14",
        summary: "`mcpJson(` / `mcpText(` / `mcpError(` → `mcp.json(` / `mcp.text(` / `mcp.error(`; `{{ expr }}` in a prompt's text → `{expr}`; an `mcp` block without `transport:` gets `transport: stdio`; an `mcp.log` level outside trace/debug/info/warn/error is a to-do",
    },
    Rule {
        id: "bytes-body",
        decision: "TYP-02, SRV-09, STO-01",
        summary: "`req.body` read as text → `req.body.toText()`, `req.body_bytes()` → `req.body` (`integer h = ...` → `bytes h = req.body`), `storage.write(p, text)` → `storage.write(p, text.toBytes())`, `storage.read(p)` → `storage.read(p).toText()`",
    },
    Rule {
        id: "named-folders",
        decision: "05 (5.2, 5.3)",
        summary: "`storage.write` / `read` / `exists` / `delete` → `file.writeBytes` / `readBytes` / `exists` / `delete` with the path in the `data` folder (`\"a.png\"` → `\"data/a.png\"`, `p` → `\"data/\" + p`); `storage` dropped from `libraries:` and `frame.storage` from plugin lists; a `file.*` call whose literal path (or the literal start of a built path) does not start with a known folder is a to-do",
    },
    Rule {
        id: "client-calls",
        decision: "CLI-03, CLI-06, CLI-07, CLI-09, CLI-12, CLI-15, CLI-17, CLI-19",
        summary: "`r.body` → `r.text` on an api response; `r.json(path)`, `api.header` / `api.timeout` / `api.auth` / `api.clearAuth` / `api.submit`, `live.open` / `live.send` / ... / `feed.*` and a top-level `load:` / `form:` / `send:` block are to-dos naming the new form",
    },
    Rule {
        id: "locale-calls",
        decision: "LOC-07, LOC-10, LOC-11, LOC-14, LOC-16, LOC-17, LOC-20",
        summary: "`i18n.*` → `t` / `tc` / `locale.*`; JSON-text params and options → pairs literals; `locale.formatNumber(v, tag, options)` → `(v, options, tag)`; a `\"\"` or `locale.current()` tag left out; a seconds literal in `formatDate` → milliseconds; `detection = \"header\"` deleted; `cookie` / `query` detection, a `path` line and an `app/i18n` folder are to-dos",
    },
    Rule {
        id: "data-model",
        decision: "4.3, DAT-01..DAT-03, DAT-13, DAT-14, DAT-17, DAT-18, DAT-20, DAT-22, DAT-26, DAT-27, DAT-31, DAT-36, DAT-38",
        summary: "`data M:` → `class M` (app/entities/M.cln) + `data MData:` (app/data/MData.cln); `M.migrate()` → a `migrate \"000_create_<table>\":` block; `x.save()` / `x.delete()` → `Database.save(x)` / `Database.delete(x)`; `M.query(...)` → `M.data.query(...)`; key reads → `x.id!` / `is none`; one-line list clauses → blocks, `paginate:` / `cursor:` sub-blocks flattened; `db.execute(sql, params)` → `db.execute:` (a used count kept when the SQL fixes it: 0 for CREATE/ALTER/DROP, 1 for a one-row INSERT); `string v = db.query(...)` read only for its count → `db.query:` rows and `v.length()`; params filled by `p.add(...)` → a `params:` list; `db.begin()` … `db.commit()` on one level → `transaction:`; join:/group:/having:, other db.query(...) uses, an UPDATE/DELETE count that is used, db.rollback, db.paginate/cursorPage and used `Database.*` results are to-dos",
    },
    Rule {
        id: "ui-calls",
        decision: "4.5, 4.6, UI-03, UI-07, UI-14, UI-20, UI-23, UI-24, UI-32, UI-38, UI-40, UI-48, UI-59, UI-63, UI-65, UI-66, UI-67",
        summary: "`component: tag=\"t\" client=\"c\"` → `component Name:` with `tag = ...` / `client = ...` body settings; component sections in the fixed order (`events:` joins `functions:`, `computed:` moves into `state:`); `integer s = ui.addClass(...)` → `ui.addClass(...)`; `ui.updateAttr` → `ui.setAttr`; `ui.clipboardWriteRaw(t)` → `ui.clipboardWrite(t, \"\", \"\")`; `ui.checked(s) == 1` → `ui.checked(s)`; `storage.local.get(k)` → `... default \"\"`; `cl-external` → `data-reload`; `cl-if={e}` → `cl-if=\"e\"`; `/public/` asset URLs → `/`; event readers, removed functions, directives and tags, and placeholders that are not a name or field path are to-dos",
    },
    Rule {
        id: "canvas-scene",
        decision: "4.4, CNV-01, CNV-04, CNV-06, CNV-07, CNV-11, CNV-17..CNV-26, CNV-32, CNV-34..CNV-37, CNV-40, CNV-43, CNV-45, CNV-46, CNV-49",
        summary: "a `canvasScene:` with a scene-wide `draw:` / `onFrame:` / handlers → an actor class `Stage` (`can CanvasDraw`) with those methods, `on layer` blocks of `draw:` → one actor per layer, placed by a `scene:` block, `state:` first; `background=` → the colour of the bare `canvas.clear`; `canvas.image src=` / `opacity=` → first value / `alpha=`, `canvas.scale x= y=` → `scaleX= scaleY=`, `r=` / `radiusX=` / `radiusY=` → `radius=` / `rx=` / `ry=`, `filled=false` → `stroke=1 strokeColor=`, `canvas.blendMode` → `canvas.blend`, `canvas.clip` with its shape word, old size / text / tint defaults written out; old easing names → family-first; `audio.masterVolume value=` → `audio.setMasterVolume volume=`; `fade` / `instant` transitions → `fadeOut` / `none`; camera.shake defaults and follow `smoothing` (1 - old); path `curveTo cx= cy=` → `quadTo cpX= cpY=`, `closePath` → `closed = true`, `arcTo` radians → degrees; `orient = true` → the angle variable; `tween \"t\"` steps → `play tween \"t\"`; `->` transitions and ramps → `to`; input polling, `time()`, `fps()`, `camera.setPosition` / `setZoom`, the immediate path API, one-line effects and `crossfade` are to-dos",
    },
    Rule {
        id: "always-place",
        decision: "CON-09",
        summary: "a class `always:` block after the fields, constructor or methods → a to-do (it comes first in the class body)",
    },
    Rule {
        id: "return-type",
        decision: "FUN-05, CLS-08",
        summary: "a function, method or capability signature without a return type → `void` in front (`greet()` → `void greet()`)",
    },
    Rule {
        id: "input-block",
        decision: "FUN-07",
        summary: "an `input` block or `input` line in a function body → a to-do (write the parameters and defaults in the signature)",
    },
    Rule {
        id: "capability-body",
        decision: "CLS-07",
        summary: "a body under a signature in a `can:` block → a to-do (write it in each class that claims the capability)",
    },
    Rule {
        id: "build-block",
        decision: "FS-11",
        summary: "`build:` with `stripChecks = false` → deleted; with `stripChecks = true` → a to-do (`stripChecks: true` in the package manifest, or `cln compile --release`)",
    },
    Rule {
        id: "screen-block",
        decision: "STA-02",
        summary: "a `screen Name:` block → a to-do (a file of its own with its `state:`, `watch` and `functions:`)",
    },
    Rule {
        id: "error-region",
        decision: "ERR-11",
        summary: "a stand-alone `onError:` after one statement → that statement's `onError:`; after several → a to-do",
    },
    Rule {
        id: "url-text",
        decision: "STD-29",
        summary: "`http.encodeUrl(t)` / `http.decodeUrl(t)` → `t.encodeUrl()` / `t.decodeUrl()`; `http.buildQuery(...)` → a to-do",
    },
    Rule {
        id: "error-fields",
        decision: "ERR-04, ERR-05",
        summary: "`error` in an `onError` handler (the failure's text) → `error.message`",
    },
    Rule {
        id: "file-result",
        decision: "STD-24, STD-25",
        summary: "the result of `file.write` / `file.append` / `file.delete` kept in a variable (they give nothing now and raise on failure) → a to-do",
    },
    Rule {
        id: "header-order",
        decision: "FUN-06, AI-08",
        summary: "a `description` that is not the first line of the body → a to-do (header order `description`, `spec`, `before:`, `after:`)",
    },
];

/// Rules whose old form the compiler rejects. A rule ships in `cln migrate`
/// first and is enforced in a later release, once the code that used the
/// old form has been rewritten (PHASE4_PLAN.md, release train).
pub const ENFORCED: &[&str] = &[
    "none-word",
    "none-compare",
    "print-one",
    "text-join",
    "placeholder-name",
    "literal-brace",
    "if-expression",
    "underscore-name",
    "reserved-name",
    "namespace-call",
    "function-name",
    "math-constant",
    "method-name",
    "concat-method",
    "element-access",
    "math-pow",
    "not-empty",
    "text-repeat",
    "index-from",
    "libraries",
    "section-order",
    "indent",
    "pairs-key",
    "import-path",
    "import-alias",
    "start-entry",
    "json-parse",
    "http-verb",
    "explicit-return",
    "handler-type",
    "contract-blocks",
    "base-call",
    "constructor-body",
    "constructor-args",
    "local-constant",
    "later-typed",
    "start-later",
    "intent",
    "spec-place",
    "source-block",
    "endpoint-test",
    "shared-import",
    "json-path",
    "list-next",
    "list-behavior",
    "type-arguments",
    "optional-any",
    "list-copy",
    "input-text",
    "narrowing",
    "server-response",
    "request-fields",
    "stream-endpoint",
    "live-connection",
    "middleware-response",
    "route-sub-blocks",
    "routes-to",
    "server-static",
    "email-send",
    "validator-block",
    "auth-config",
    "auth-calls",
    "storage-calls",
    "jobs-calls",
    "mcp-calls",
    "bytes-body",
    "named-folders",
    "client-calls",
    "locale-calls",
    "data-model",
    "ui-calls",
    "canvas-scene",
    "always-place",
    "header-order",
    "return-type",
    "input-block",
    "capability-body",
    "build-block",
    "screen-block",
    "error-region",
    "url-text",
    "error-fields",
    "file-result",
];

/// Whether the compiler rejects this rule's old form.
pub fn enforced(id: &str) -> bool {
    ENFORCED.contains(&id)
}

/// The rule with this id.
pub fn find(id: &str) -> Option<&'static Rule> {
    RULES.iter().find(|r| r.id == id)
}

/// Built-in functions the symbol table still knows (so `cln migrate` can
/// read old programs) but the language removed: listing tools leave them
/// out.
pub fn removed_builtin(name: &str) -> bool {
    if let Some(method) = name.strip_prefix("string.") {
        return method != "fromCharCode";
    }
    if let Some(function) = name.strip_prefix("list.") {
        return !matches!(function, "range" | "fill");
    }
    matches!(
        name,
        "math.pow"
            | "math.log"
            | "db.query"
            | "db.execute"
            | "db.begin"
            | "db.commit"
            | "db.rollback"
            | "json.encode"
            | "json.decode"
            | "json.tryTextToData"
            | "json.get"
            | "http.encodeUrl"
            | "http.decodeUrl"
            | "http.buildQuery"
            | "http.head"
            | "http.options"
            | "http.postJson"
            | "http.putJson"
            | "http.patchJson"
            | "http.postForm"
            | "http.getWithHeaders"
            | "http.postWithHeaders"
            | "println"
            | "printl"
            | "input"
            | "input_string"
            | "input_integer"
            | "input_number"
            | "input_yesNo"
            | "crypto.hashPassword"
            | "crypto.verifyPassword"
            | "jwt.sign"
            | "jwt.verify"
            | "jwt.decode"
            // FUNC001 naming `req.body` (libraries/server.md); the table keeps
            // the signature for the server library's generated code.
            | "req.body_bytes"
    )
}
