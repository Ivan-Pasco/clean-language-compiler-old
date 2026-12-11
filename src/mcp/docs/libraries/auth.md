# Auth

**Status:** Old toolchain (compiler clean-language-compiler 0.33.218, clean-server 1.9.140)
**Mirrors:** new specs `components/framework/libraries/auth.md` (working specs copied 2026-12-04)
**Audience:** Application developers.
**Scope:** The `frame.auth` plugin: sessions, JWT, CSRF, roles, multi-tenancy and password reset, as the old compiler and `clean-server` run them today.
**Plugin:** `frame.auth` 3.0.0 (`clean-framework/plugins/frame.auth/`)
**Old formal spec:** `foundation/docs/archive/spec/framework/frame-auth-semantics.md`, `foundation/spec/framework/grammar/frame-auth.ebnf`
**Gap report:** `foundation/convergence/gaps/lib-auth.md`

All examples were compiled with the compiler above (the fragments with the §3.1 `auth:` block and a `User` / `Project` data model) and, where they answer HTTP requests, run under `clean-server` and checked with `curl` (`clean-framework/tests/framework/integration/web_auth/auth-security-test.sh` checks the security behavior end to end). Old source files indent with tabs.

---

## 1. Purpose

**frame.auth is the authentication and authorization layer for Clean applications: sessions, JWT, roles/permissions and route guards.**

- frame.auth gives applications built with Clean Language and the Frame framework one place for sign-in, tokens and access checks. It works together with `frame.server` (route guards, request data).
- It is **simple by default** (cookie + server-side session) and **extensible** (JWT for APIs, multi-tenant claims).
- Sessions, CSRF tokens, JWT signing, reset tokens and role checks are **bridge functions** that `clean-server` implements. The plugin's `auth:` block is turned into module state, the classes `Identity` and `TokenPair`, and generated helper functions at compile time. The helpers have internal `__auth_*` names: application code sees only the documented `auth.*` functions, and an app may define its own functions named `login`, `user`, `hasPermission` and so on.
- Every function that answers a request takes that request first, written `req`.
- Route guards and the CSRF check run in the server before the handler.

```clean
libraries: server, auth

auth:
	session:
		cookie = "sid"
	roles:
		admin: ["*"]
		editor: ["post.create", "post.edit", "post.read"]

endpoints:
	POST "/auth/logout":
		auth.logout(req)
		return server.json({ok: true})

	POST "/admin/publish" [editor, admin]:
		return server.json({ok: true})
```

### 1.1 Goals

| Goal | Description |
|------|-------------|
| **Secure by default** | Session cookie always `HttpOnly`; every unsafe request is CSRF-checked, anonymous forms too; `sameSite = "none"` without `secure = true` is a compile error; a reused refresh token ends every session of its sign-in. |
| **Type-safe** | The signed-in user is an `Identity` (`userId`, `roles`, `claims`, `method`); claims are `pairs<string, string>`; tokens come back as a `TokenPair`. |
| **Simple to use** | One `auth:` block; `auth.login(req, ...)` signs in with one call. |
| **Composable** | Inline `[role]` guards on `frame.server` routes; `auth.can(req, ...)` in handlers; policies are ordinary functions of an `Identity`. |
| **Secrets stay out of code** | The JWT secret must be written `secret = env.get("NAME")`; a literal string is a compile error. |

> **Not ported (class D):** the JWT key is read from an environment variable named in the `auth:` block; the host `[crypto.jwtKeys.<keyId>]` configuration (`keyId`) needs the new toolchain's host configuration (gap AUT-10).

### 1.2 Key Concepts

- **Identity**: the signed-in user of the current request, a class the `auth:` block emits:

  ```
  class Identity
  	public:
  		string userId = ""
  		list<string> roles = []
  		pairs<string, string> claims = {}
  		string method = ""   // "session" or "token"
  ```

  `auth.user(req)` returns it (`Identity?`, `none` when nobody is signed in), `auth.require(req)` returns it or raises.
- **Session**: server-side record named by an opaque, `HttpOnly` cookie (64 hex characters). The cookie carries only the id.
- **Token (JWT)**: self-contained identity for APIs or mobile/desktop apps, signed with the `jwt:` secret. `auth.jwt.issue` returns a `TokenPair`; the refresh half lives in the `HttpOnly` `frame.refresh` cookie the library sets.
- **Role**: a named set of permissions (`admin`, `editor`, `viewer`). A user holds a **list** of roles.
- **Permission**: a string (`post.create`). The permission `"*"` grants every permission. Roles do not inherit.

### 1.3 AI Development Context

- The plugin's `plugin.toml` lists every `auth.*` function with its parameter and result types; the MCP `list_plugins` tool returns it.
- Standard error envelope and codes are in §4.2.
- The bridge functions behind each surface are listed in §6, so agents can mock login flows.

When prompting an AI agent, include this file and the server library doc; provide the `auth:` block (`app/auth/auth.cln`) if relevant.

---

## 2. Library Scope

**Auth configuration lives in `app/auth/`; handlers that sign users in live in server files. The plugin's bridges are server-only.**

- Config: `app/auth/auth.cln` (the `auth:` block), or a separate top-level `roles:` block (conventionally `app/auth/roles.cln`).
- Server handlers: `app/server/api/` (an `endpoints:` block elsewhere compiles with a warning).
- An `auth:` block outside `app/auth/` compiles with the warning `auth: config should be in app/auth/`.
- Tests: `tests/auth/` by convention (no tool support).

> **Decided:** a misplaced `auth:` block is a warning, as for the other libraries' folders; `app/auth/` is the one place (gap AUT-05).

---

## 3. Blocks and API

**The `auth:` block (plus an optional top-level `roles:` block), and the `auth.*` functions for sessions, CSRF, JWT, roles, tenants and password reset.**

### 3.1 The `auth:` Block

**File:** `app/auth/auth.cln`
```clean
libraries: auth

auth:
	session:
		cookie = "sid"
		sameSite = "lax"         // "lax" | "strict" | "none"
		secure = true            // HTTPS-only cookie
		domain = "example.com"   // share the session with the subdomains
		timeoutMinutes = 60      // idle timeout, whole minutes

	jwt:
		secret = env.get("JWT_SECRET")
		alg = "HS256"
		ttlMinutes = 15
		refreshTtlMinutes = 43200
		issuer = "my-app"
		audience = "my-api"

	roles:
		admin: ["*"]
		editor: ["post.create", "post.edit", "post.read"]
		viewer: ["post.read"]
```

The top level of `auth:` holds only the sections `session:`, `jwt:` and `roles:`. Every line of a section is `key = value`; an unknown key or a `key: value` line is a compile error (`PLUGIN003 ... unknown setting`).

**`session:`**

| Key | Value | Default |
|---|---|---|
| `cookie` | string | `"frame.sid"` |
| `sameSite` | `"lax"`, `"strict"` or `"none"` (lower case) | `"lax"` |
| `secure` | `true` / `false` | `true` |
| `domain` | string; `domain? = none` is the default | none: exact host |
| `timeoutMinutes` | integer literal | `60` |

The session cookie is always `HttpOnly` with `Path=/`. `sameSite = "none"` without `secure = true` is a compile error. The removed settings say what to do: `httpOnly` ("the session cookie is always HttpOnly"), `path` ("always /"), `store` ("not supported in this version").

**`jwt:`** — JWT is on when the section is present; without it `auth.jwt.*` raise "JWT is not configured" and a bearer token is not an identity.

| Key | Value | Default |
|---|---|---|
| `secret` | must be `env.get("NAME")`; a literal is a compile error; required | — |
| `alg` | `"HS256"`, `"HS384"`, `"HS512"` | `"HS256"` |
| `ttlMinutes` | integer: access token lifetime | `15` |
| `refreshTtlMinutes` | integer: refresh token lifetime | `43200` (30 days) |
| `issuer` | string: the `iss` of issued tokens, checked on verify | none |
| `audience` | string: the `aud` of issued tokens, checked on verify | none |

**`roles:`** — `name: ["perm", ...]`. Role names match `[a-z][a-z0-9._-]{0,63}` (`Admin` is `FRAME-AUTH-E005`). Roles are registered with the server at start-up. The table may instead be a top-level `roles:` block in its own file; a program that declares both gets ``FRAME-AUTH-E003 roles are declared twice, in `auth: roles:` and in a top-level `roles:` block; declare the roles table in one place``. Every role a route guard names must be declared (`FRAME-SERVER-E009`).

The `csrf:` section (CSRF is always on, §3.4), the `tenant:` section (the tenant claim is always `tenantId`, §3.7) and `jwt: enabled` were removed; each is a compile error naming what to write instead. `cln migrate` (rule `auth-config`) rewrites `sameSite = "Lax"` to `"lax"` and deletes `httpOnly = true`, `path = "/"`, `domain? = null`, `jwt: enabled = true`, `csrf: enabled = true` and `tenant: field = "tenantId"`; any other value is a to-do.

> **Decided:** lifetimes stay whole minutes (`timeoutMinutes`, `ttlMinutes`, `refreshTtlMinutes`) until duration literals are ported (batch 1 Group 3, gaps AUT-06, AUT-13).

> **Not ported (class D):** the session store choice (`clean.toml [session]`) and the role manifest handed to `clean:roles` (gaps AUT-09, AUT-18).

### 3.2 Password Hashing

- `auth.hashPassword(password) -> string` and `auth.verifyPassword(password, hash) -> boolean` (plain password first). `hash` is a `string?`.
- New hashes are Argon2id (`$argon2id$v=19$m=19456,t=2,p=1$...`). Hashes written by older servers (bcrypt, `$2b$12$...`) still verify; they are not rehashed on login.
- With no stored hash — `none` or `""`, an unknown user — `auth.verifyPassword` checks the password against a fixed dummy Argon2id hash and answers `false`, so an unknown email takes as long as a wrong password and the response time does not reveal which emails are registered. An empty password never verifies.
- The functions need no request and no `auth:` block: they work in any function and in `start:` of a program that names the library (`libraries: auth`).
- `crypto.hashPassword` / `crypto.verifyPassword` were removed (FUNC001 naming `auth.hashPassword`; `cln migrate` rule `auth-calls`).

```clean
endpoints:
	POST "/pw":
		string h = auth.hashPassword("s3cret")
		return server.json({ok: auth.verifyPassword("s3cret", h), bad: auth.verifyPassword("nope", h), unknown: auth.verifyPassword("s3cret", none)})
```
Returns `{"ok":true,"bad":false,"unknown":false}`.

### 3.3 Session Authentication (Cookie-based)

#### Flow
1. The client posts credentials (with its CSRF token, §3.4) to a login endpoint.
2. The handler checks the password with `auth.verifyPassword` and calls `auth.login(req, userId, roles: [...], claims: {...})`: it ends the request's session, stores `{"userId":..,"roles":[..],"claims":{..}}` under a new random id, adds `Set-Cookie: <cookie>=<id>; Path=/; SameSite=Lax; [Domain; Secure;] HttpOnly; Max-Age=<timeoutMinutes*60>` to the response and gives the client a new CSRF token. From then on the request's identity is the new user.
3. Later requests send the cookie; the server resolves the identity before the handler runs. Each use slides the idle timeout and re-sends the cookie.

#### Example: Login handler (Clean)
```clean
endpoints:
	POST "/auth/login":
		string address = req.form["email"] default ""
		string password = req.form["password"] default ""
		User? found = User.first:
			where:
				email == address
		string? stored = none
		if found isnt none
			stored = found!.passwordHash
		if not auth.verifyPassword(password, stored)
			return server.unauthorized()
		User user = found!
		auth.login(req, user.id.toString(), roles: [user.role], claims: {email: user.email})
		return server.json({ok: true})

	POST "/auth/logout":
		auth.logout(req)
		return server.json({ok: true})
```

- `auth.login` takes the user id as text (a number is written `id.toString()`, a UUID as it is), the roles as a list and the claims as a pairs literal; `roles` and `claims` may be left out (`[]`, `{}`) and may be written by name. An empty user id raises.
- `auth.logout(req)` deletes the session and clears the cookie (`sid=; ... Max-Age=0`).
- `auth.user(req)` and `auth.require(req)` read the identity of the request (§3.6).
- The `login:` block was removed; it is `FRAME-AUTH-E004` naming the handler form above.

`auth.session.create` / `setCookie` / `get` / `destroy`, `auth.setSession`, `auth.clearSession`, `auth.getCurrentUser`, `auth.userId`, `auth.userRole`, `auth.isAuthenticated` and `session.get` / `delete` / `exists` were removed: each is FUNC001 naming its replacement. `cln migrate` (rule `auth-calls`) rewrites the calls with the same meaning (`auth.session.destroy()` as a statement → `auth.logout(req)`, `auth.isAuthenticated()` → `(auth.user(req) isnt none)`) and lists the others as to-dos.

#### Refresh Token Endpoint

```clean
endpoints:
	POST "/auth/refresh":
		TokenPair pair = auth.jwt.refresh(req) onError:
			return server.unauthorized()
		return server.json({token: pair.accessToken, expiresAt: pair.expiresAt})
```

`auth.jwt.refresh(req)` reads the refresh token from the `frame.refresh` cookie, uses it once, puts the rotated refresh token back in the cookie (`HttpOnly`, the session cookie's `SameSite` / `Domain` / `Secure`, `Max-Age` = `refreshTtlMinutes`) and returns a new access token. A missing, invalid, expired, used or revoked token raises, and the cookie is cleared.

> **Decided:** the library owns the refresh cookie: `auth.jwt.issue` sets it and `auth.jwt.refresh(req)` reads it, rotates it and returns a typed `TokenPair`, so an application never handles the refresh token and cannot store it unsafely or forget to set the rotated one (gap AUT-26, F-3).

### 3.4 CSRF

- Every client has one CSRF token, kept in its `cl_csrf` cookie (`Path=/; SameSite=Lax; HttpOnly`, plus `Domain` / `Secure` like the session cookie), with or without a session. A client without one gets a token the first time a page asks for it — frame.ui does that for every non-GET form it renders — and `auth.login` gives the client a new one.
- In a program with the auth library, `POST`, `PUT`, `PATCH` and `DELETE` requests must carry the token, as the header `X-CSRF-Token` or the form field `_csrf` (url-encoded or multipart body). It is compared in constant time with the `cl_csrf` cookie token (double submit). The server checks it before the handler, for anonymous forms such as login and register too, so an attacker cannot sign a victim into the attacker's account.
- A request with neither a session cookie nor the `cl_csrf` cookie passes only when it is not a cross-site browser request (`Sec-Fetch-Site: cross-site`, or an `Origin` that is not the server's host), so webhooks and API clients without cookies keep working. A request with a session cookie but no `cl_csrf` cookie is refused.
- A missing or wrong token gets `403` and `{"ok":false,"err":{"code":"CSRF_FAIL","message":"CSRF token missing or invalid"}}`; the handler does not run.
- Exempt: safe methods, requests authenticated by `Authorization: Bearer`, and routes declared `csrf("exempt")` on their header line (`csrf("enforce")` is the default):

```clean
endpoints:
	POST "/hooks/payments" csrf("exempt"):
		return server.json({received: true})
```

| Surface | Returns | When to call |
|---|---|---|
| `auth.csrf.token(req)` | `string` | The client's token, to put in a form; a client without one gets a new token, which the server sets on this response |
| `auth.csrf.rotate(req)` | `string` | Give the client a new token and get it |
| `auth.csrf.validate(req, token)` | `boolean` | Check a token yourself (compared through SHA-256 digests) |

Embed the token in the form (frame.ui adds the hidden `_csrf` input to non-GET forms it renders):

```html
<form method="post" action="/api/profile">
    <input type="hidden" name="_csrf" value="{csrf}" />
    <input name="displayName" />
    <button type="submit">Save</button>
</form>
```

```clean
endpoints:
	GET "/csrf":
		return server.json({token: auth.csrf.token(req)})
```

**Defaults:** one token per client, 32 random bytes as 64 hex characters. `auth.csrf.generate()` was removed (`cln migrate` writes `auth.csrf.rotate(req)`).

> **Decided:** a route's CSRF policy is the `csrf("exempt")` / `csrf("enforce")` modifier on its header line, after the guard and `cache()` (gap AUT-14).

### 3.5 JWT Authentication (API/Mobile/Desktop)

#### Issue Tokens
```clean
endpoints:
	POST "/token":
		TokenPair pair = auth.jwt.issue("u-9", roles: ["editor"], claims: {plan: "pro"})
		return server.json({access: pair.accessToken, expiresAt: pair.expiresAt})
```

- `auth.jwt.issue(userId, roles: [...], claims: {...})` signs an access token and a refresh token of a new family with the `jwt:` secret and `alg`, sets the refresh token in the `frame.refresh` cookie and returns `TokenPair` (`accessToken`, `expiresAt` in Unix seconds).
- The payload is `{"iat","nbf","exp","jti","typ":"access"|"refresh","sub":<userId>,"roles":[...],"claims":{...}}`, plus `"iss"` / `"aud"` when `issuer` / `audience` are set and `"fam"` (the family) on refresh tokens. Access tokens last `ttlMinutes`, refresh tokens `refreshTtlMinutes`.
- `auth.jwt.sign` / `auth.jwt.signRefresh` and the raw `jwt.sign` / `jwt.verify` / `jwt.decode` were removed (FUNC001 naming `auth.jwt.issue` / `auth.jwt.verify`).

#### Verify Tokens

A request with `Authorization: Bearer <access token>` is authenticated by the server when it has no live session cookie: guards, `auth.user(req)` and `auth.require(req)` see the user (`method` `"token"`).

```clean
endpoints:
	POST "/verify":
		Identity who = auth.jwt.verify(req.body.toText()) onError:
			return server.unauthorized()
		return server.json({user: who.userId, roles: who.roles})
```

`auth.jwt.verify(token)` returns the `Identity` of a valid access token and raises for a malformed, badly signed, expired or not-yet-valid (`nbf`, 60 seconds of leeway) token, a refresh token, or a token whose `iss` / `aud` is not the configured `issuer` / `audience`.

#### Refresh Flow
- Short-lived access tokens; refresh tokens in the `HttpOnly` `frame.refresh` cookie (§3.3).
- `auth.jwt.refresh(req)` checks signature, expiry and `typ`, consumes the token's `jti` atomically, sets a rotated refresh token of the same family in the cookie and returns a new access token. Each refresh keeps the user signed in.
- `auth.jwt.revoke(req)` revokes the family of the cookie's refresh token and clears the cookie (sign-out for token clients).

**Refresh token policy — single use, family revocation:** a refresh token works once. Using a consumed refresh token again revokes its whole family: the rotated token issued by the first use stops working too, so a stolen-and-used token ends every session of that sign-in.

> **Decided:** `auth.jwt.revoke(req)` revokes the family of the refresh cookie, which the library owns (gap AUT-26).

> **Not ported (class D):** tokens of other parties are verified with `crypto.jwtVerify(keyId, ...)` against keys in the host `[crypto]` configuration; the old toolchain has no host key configuration, and the raw `jwt.verify(token, secret, algo)` was removed (gaps AUT-10, AUT-30).

### 3.6 Roles & Permissions

#### Check Permissions
```clean
endpoints:
	POST "/posts/:id/publish":
		boolean allowed = auth.can(req, "post.publish") onError:
			return server.unauthorized()
		if not allowed
			return server.forbidden()
		return server.json({ok: true})
```

`auth.can(req, permission)` is `true` when one of the signed-in user's roles grants the permission; it raises when nobody is signed in. `auth.user(req)` returns the `Identity` or `none`; `auth.require(req)` returns it or raises "auth: not signed in". A role test reads the identity's list: `auth.require(req).roles.contains("editor")`.

#### Guard in Endpoints
```clean
endpoints:
	POST "/admin/publish" [editor, admin]:
		return server.json({ok: true})
```

The listed roles are an any-of check, run before the handler. Anonymous requests get `401` with code `AUTH_ERROR` ("Authentication required"). A signed-in user (session or bearer token) holding none of the listed roles gets `403` with code `PERMISSION_DENIED` ("Access denied").

#### Policy Functions (Pro)

A policy is an ordinary function of an `Identity`; `auth.hasPermission(identity, permission)` needs no request, so policies can be tested on their own:

```clean
functions:
	boolean canEdit(Identity who, string authorId)
		return auth.hasPermission(who, "post.edit") or who.userId == authorId

endpoints:
	POST "/api/posts/:id/publish":
		Identity me = auth.require(req) onError:
			return server.unauthorized()
		if not canEdit(me, "u-3")
			return server.forbidden()
		return server.json({ok: true})
```

**Order of checks:** 1) the route guard (roles only, in the server); 2) checks the handler makes.

A route with no guard is open to anyone.

#### Patterns

- Single role: `GET "/api/admin/users" [admin]:`
- Any-of: `GET "/api/reports" [admin, manager]:`
- Programmatic: `auth.can(req, "perm")`, `auth.require(req).roles.contains("editor")`, a policy function of the `Identity`.

`auth.hasRole`, `auth.getCurrentUser` and the `frame.server` shortcuts `auth.getSession`, `auth.requireAuth`, `auth.requireRole`, `auth.hasAnyRole` were removed (FUNC001 naming the new form).

### 3.7 Multi-Tenant (Optional)

Put the tenant id in the `tenantId` claim at sign-in; the helpers read it back from the signed-in user.

```clean
endpoints:
	POST "/auth/login":
		auth.login(req, "7", roles: ["editor"], claims: {tenantId: "t1"})
		return server.json({ok: true})

	GET "/projects" [editor]:
		string tenant = auth.tenant.require(req)
		list<Project> projects = Project.find:
			where:
				tenantId == tenant
		return server.json({count: projects.length()})
```

#### Tenant helpers

| Function | Returns | When to use |
|---|---|---|
| `auth.tenant.require(req)` | `string`: the tenant id; raises when there is none | Top of tenant-scoped endpoints |
| `auth.tenant.getId(req)` | `string?`: the tenant id, `none` without one | Optional tenant |
| `auth.tenant.matches(req, tenantId)` | `boolean` | Defense in depth for ids received in payloads |

The claim name is always `tenantId`. Every query of tenant-owned rows names its tenant (`tenantId == tenant`): frame.data adds no hidden filter.

### 3.8 Password Reset Flow

1. **Request reset** at `POST /auth/reset-request`.
2. **Generate token**: `auth.createResetToken(userId, ttlSeconds)` returns 32 random bytes as lowercase hex; the server keeps only its SHA-256 with the user id and expiry. An empty user id or a lifetime below one second raises.
3. **Validate & reset**: `auth.consumeResetToken(token)` atomically looks the token up, deletes it and returns the user id (text); an unknown, used or expired token raises.

```clean
endpoints:
	POST "/reset":
		string tok = auth.createResetToken("u-9", 900)
		string uid = auth.consumeResetToken(tok)
		string again = auth.consumeResetToken(tok) onError "used"
		return server.json({uid: uid, again: again})
```
Returns `{"uid":"u-9","again":"used"}`. Both need no request.

**Anti-patterns:** emailing a plain temporary password; short numeric codes; storing the plain token; reusing a token after reset.

> **Decided:** the reset lifetime is a number of seconds until duration literals are ported (batch 1 Group 3, gap AUT-40).

### 3.9 UI Integration

- Gate UI elements with values computed on the server (`auth.can(req, ...)`, the identity's roles in the handler) and pass booleans to the page.
- Claims are not sent to client islands by default; derive minimal booleans such as `cannotPublish`.

```html
<ui-button onClick="publish" disabled="{cannotPublish}">Publish</ui-button>
```

Not verified at runtime in the browser.

---

## 4. Semantics

**Security practices, the error values the server and applications use, and how to test auth.**

### 4.1 Security Best Practices

- Use HTTPS; keep `secure = true`.
- Use `sameSite = "lax"` or `"strict"`.
- Rotate the JWT secret (the environment variable named in `secret = env.get(...)`).
- Prefer short `ttlMinutes` with the refresh flow; set `issuer` / `audience` when several services share a secret.
- Enforce CSP; avoid inline scripts.
- Rate-limit login endpoints with the server's rate limiting (frame.auth has no limiter of its own).
- Log suspicious activity; the server logs refresh-token reuse as a warning.

> **Not ported (class D):** JWT keys in host `[crypto.jwtKeys]` and rate limits in `clean.toml [[rateLimit.rule]]` (gaps AUT-10, AUT-41).

### 4.2 Application Error Values

Values an application (and the server, for guards and CSRF) puts in the error response; they are not diagnostics.

```json
{ "ok": false, "err": { "code": "AUTH_ERROR", "message": "Authentication required" } }
```

| Code | Meaning |
|------|---------|
| `AUTH_ERROR` | No signed-in user (guard: 401; `server.unauthorized()`) |
| `PERMISSION_DENIED` | Signed in without a needed role or permission (guard: 403; `server.forbidden()`) |
| `CSRF_FAIL` | CSRF token missing or wrong (403, sent by the server) |
| `INVALID_CREDENTIALS` | Wrong email/password (for the application's own login answer) |
| `SESSION_EXPIRED` | Session timed out |
| `TOKEN_INVALID` | Bad or expired JWT |
| `TOKEN_REPLAY` | Same token seen twice |

The `auth.*` functions raise errors whose message starts with `auth:` ("auth: not signed in", "auth: the refresh token was already used or revoked", ...); a handler turns them into a response with `onError`.

### 4.3 Testing

- **Unit:** check policy functions with an `Identity` built in the test (`Identity who = Identity()`, set `roles`).
- **Integration:** login/logout, cookie set/clear, CSRF checks — run the app under `clean-server` and drive it with HTTP (`auth-security-test.sh` in clean-framework is a worked example).
- **Security:** wrong role 403, anonymous 401, CSRF on anonymous and signed-in forms, refresh rotation, refresh-token reuse, login timing, cookie flags.

Test helpers live in `tests/auth/` by convention.

---

## 5. Configuration

**All auth settings are in the `auth:` block (§3.1). There is no `clean.toml`.**

### 5.1 Session Store

- Sessions, reset tokens, the refresh-token `jti` list and revoked refresh families live in `clean-server`'s in-memory store: one node only, lost on restart.
- `session: store = ...` is rejected at compile time.

> **Not ported (class D):** backends chosen in `clean.toml [session]` / `[auth]` (e.g. `kv` on Redis) (gaps AUT-09, AUT-42).

---

## 6. Host Interfaces

**Every `auth.*` function lowers to `clean-server` bridge functions declared in `frame.auth/plugin.toml [bridge]`.**

| Plugin surface | Bridge functions |
|-----------------|-----------|
| `auth.login`, `auth.logout` | `_session_delete`, `_session_store`, `_http_set_header`, `_session_set_csrf`, `_crypto_random_hex`, `_auth_clear_session` |
| `auth.user`, `auth.require`, `auth.can`, `auth.hasPermission`, `roles:` | `_auth_identity`, `_roles_register`, `_role_has_permission` |
| `auth.jwt.*` | `_jwt_sign`, `_jwt_verify`, `_jwt_refresh_and_rotate`, `_jwt_revoke`, `_req_cookie`, `_time_now`, `_env_get` |
| `auth.createResetToken`, `auth.consumeResetToken` | `_auth_create_reset_token`, `_auth_consume_reset_token` |
| `auth.csrf.*` | `_session_get_csrf`, `_session_set_csrf`, `_crypto_hash_sha256` |
| `auth.tenant.*` | `_auth_identity` |
| `auth.hashPassword`, `auth.verifyPassword` | `_crypto_hash_password`, `_crypto_verify_password` |
| `csrf("exempt")` (frame.server) | `_http_route_csrf_exempt` |

The server calls three generated functions: `__auth_csrf_enabled()` and `__auth_build_cookie_header(sessionId)` at start-up, and `__auth_jwt_verify(token)` per bearer request. Failures of `auth.*` calls are raised errors.

> **Not ported (class D):** the capability interfaces `clean:auth`, `clean:roles`, `clean:session` and `clean:bridge/crypto` with their WIT error cases (gap AUT-43).

---

## 7. Library Contract

**`frame.auth` is a plugin: `plugin.toml` declares its blocks (`auth`, `roles`), its `auth.*` functions and its bridge functions.**

- **Hosts.** Session, JWT, role and reset bridges are declared `hosts = ["server"]`; the crypto helpers `hosts = ["all"]`. Client builds get stubs for server-only bridges.
- **Bridge file.** There is no `host_bridge.cln`; bridges are listed in `plugin.toml [bridge]`, and the plugin's WASM (`expand_block_typed`, `validate_block`) generates the classes and helper functions into the program.

> **Not ported (class D):** the `server` world and direct calls to capability interfaces (gap AUT-44).
