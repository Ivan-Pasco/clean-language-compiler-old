# Data

**Status:** Old toolchain (compiler clean-language-compiler 0.33.226, plugin frame.data 4.0.0, clean-server 1.9.145)
**Mirrors:** new specs `components/framework/libraries/data.md` (working specs copied 2026-12-04)
**Audience:** Application developers.
**Scope:** The `frame.data` plugin of the old toolchain: entities and their data companions, queries, the `Database` service, transactions, report classes, raw SQL and migrations.
**Related:** [frame.data semantics (archived)](../archive/spec/framework/frame-data-semantics.md), [frame.data grammar](../../spec/framework/grammar/frame-data.ebnf), [frame.data prose spec (archived)](../archive/companions/framework-plugins/data.md), [Host Bridge §Database](../../spec/platform/HOST_BRIDGE.md), plugin source `clean-framework/plugins/frame.data/`.
**Gap report:** [`foundation/convergence/gaps/lib-data.md`](../../convergence/gaps/lib-data.md)
**Decisions:** [`foundation/convergence/decisions/04-libraries.md`](../../convergence/decisions/04-libraries.md) (4.3 and the DAT-* recommendations of the gap report)

In the old toolchain `data` is the **plugin** `frame.data`, named `data` in a file's `libraries:` line. Its source is `clean-framework/plugins/frame.data/` (`plugin.toml` + `src/main.cln`), installed under `~/.cleen/plugins/frame.data/`. The plugin turns `data`, `migrate`, `transaction:`, `db.query:`, `db.queryAs(T):` and `db.execute:` blocks and the query verbs into ordinary Clean code that calls the server's `_db_*` bridge functions.

Every example on this page was compiled with the old compiler and run with `clean-server` against SQLite and PostgreSQL. `cln migrate` rewrites the forms this page replaced (rule `data-model`; [CLI reference](../compiler/cli-reference.md)): it splits each one-class `data M:` block into the entity `class M` and the companion `data MData:` (in a project into `app/entities/M.cln` and `app/data/MData.cln`), turns `M.migrate()` into a `migrate` block, and rewrites calls, keys and query clauses.

---

## 1. Purpose

**`data` is the ORM and persistence library for Clean Language, built on a two-object model.**

- **Domain classes (entities)** live in `app/entities/`, one per file named like the class (`User.cln`). They declare fields, invariants and business methods. They know nothing about persistence.
- **Data companions** live in `app/data/`, one per file named like the companion (`UserData.cln`). Each one pairs with an entity by name — the companion of `User` is `UserData`, of `UserRole` is `UserRoleData` — and declares the persistence schema, queries and relations.
- This separation keeps business logic out of persistence declarations.

```clean
libraries: data

start:
	User newUser = User(email: "ana@example.com", status: "pending", createdAt: "2026-12-01 10:00:00")
	Database.save(newUser)
	integer newId = newUser.id!
	print("id={newId}")
	User? existing = User.data.findByEmail("ana@example.com")
	if existing isnt none
		string existingEmail = existing!.email
		print("found {existingEmail}")

migrate "001_create_users":
	up:
		createTable("users", "integer id primary generated", "string email required unique", "string status required", "string created_at required")
	down:
		dropTable("users")

class User
	public:
		integer? id
		string email
		string status
		string createdAt

data UserData:
	table "users"
	fields:
		integer id primary generated
		string email required unique
		string status required
		datetime createdAt as "created_at" required
	queries:
		User? findByEmail(string emailAddress)
			return User.first:
				where:
					email == emailAddress
```

Output: `id=1`, `found ana@example.com`. A one-file program holds both parts; in a project they go in `app/entities/User.cln` and `app/data/UserData.cln` (§2).

### 1.1 Summary

- **Entity in `app/entities/`** — fields, business methods, `always:` invariants, persistence-ignorant.
- **Data block in `app/data/`** — schema declaration + reusable queries. Paired to the entity by name (`User` ↔ `UserData`).
- **`.data` accessor** — `User.data.findByEmail(...)` calls a query of the companion.
- **`Database` service** — writes. Sets the entity's `id` in place on insert; returns nothing, a failure raises.
- **`transaction:` block** — atomic multi-write.
- **Report class in `app/data/reports/`** — aggregate or cross-entity queries with `db.queryAs`.
- **Raw SQL via `db.query:` / `db.queryAs(T):` / `db.execute:`** — escape hatch.

Mutations go through the `Database` service; the query DSL (`find`, `first`, `findOrFail`, `count`, `exists`, `paginate`, `cursor`) and the `transaction:` block cover reads and atomic operations.

> **Decided:** the old toolchain keeps one raw write form, the `db.execute:` block with `sql:` / `params:`, shaped like the reads and returning nothing; a failure raises (decision DAT-27, Third way). Bulk `UPDATE … WHERE` / `DELETE … WHERE` have no other form.

---

## 2. Library Scope

**Entities, data blocks, reports and migrations each have their own folder.**

| Folder | Holds |
|---|---|
| `app/entities/` | Domain classes, one per file named like the class (§3.1) |
| `app/data/` | Data blocks, one per file named like the companion (§3.2) |
| `app/data/reports/` | Report classes (§3.9) |
| `app/data/migrations/` | Migration files (§3.10) |

- In a project (files under `app/`), an entity that has a data companion must be declared in `app/entities/<Entity>.cln` and the companion in `app/data/<Entity>Data.cln`; anywhere else is the compile error `FRAME-DATA-E030` ("class `User` is paired with `data UserData`, so it lives in app/entities/User.cln"). A one-file program outside a project keeps both in its file.
- A `data` block outside `app/data/` gets the warning "a data companion lives in app/data/<Entity>Data.cln", and a `migrate` block outside `app/data/migrations/` the warning "migrate blocks must be in app/data/migrations/".
- The plugin owns `app/entities`, `app/data`, `app/data/reports` and `app/data/migrations`. Files that use another file's entity import it (`import:` + `app/entities/User`); a project manifest whose `shared:` folders list `app/data` lists `app/entities` too.
- Every `_db_*` bridge function is declared `hosts = ["server"]`: the data plugin runs where the old `clean-server` runs.

> **Not ported (class D):** the new library runs in the `server`, `worker` and `cli` worlds; the old toolchain has no worlds (gap DAT-35).

**Guidelines.**
- A data block holds no methods other than its `queries:`; a `functions:` block, an `always:` block or a constructor in it is `DATA004` (§3.2.3).

---

## 3. Blocks and API

**Entities, `data` blocks, the query DSL, the `Database` service, transactions, raw queries, reports and migrations.**

### 3.1 Domain Classes (`app/entities/`)

Domain classes are persistence-ignorant. They declare fields, invariants and business methods.

#### 3.1.1 Declaring a Domain Class

```clean
// app/entities/User.cln
class User
	always:
		status == "active" or status == "pending" or status == "suspended"

	public:
		integer? id
		string email
		string passwordHash
		string status
		string createdAt

	functions:
		public:
			boolean canPost()
				return status == "active"

			void promote()
				before:
					status == "pending"
				status = "active"
```

**Rules:**

- Domain classes hold **no persistence code** — no SQL, no `Database` calls of their own. The data companion adds the methods `Database.save` / `Database.delete` dispatch to; user code cannot see them as a business method (their names start with `__frame_data_`).
- They can still be *queried through* their companion (§3.3, §3.5): `User.find:`, `User.first:`, `User.data.findByEmail(...)` work at any call site.
- The key is optional on the entity, `integer? id`, and holds `none` until the first save (an optional field without a starting value holds `none`, and the automatic constructor may leave it out). A key the database or the library generates is written `T?` on the entity; a key the program assigns (`string code primary`) is a plain `T`.
- `always:` invariants hold on every entity `Database.save` receives: they are checked after the constructor and around every public method ([Contracts](../language/types/contracts.md)). `Database.save` adds no check of its own.
- Business methods live in the `functions:` block with a `public:` sub-section for methods callable from outside. Fields read and set from outside are under `public:`.
- An entity is built with its automatic constructor, named arguments included (`User(email: "a@x.io", ...)`), in its own file or in any other file of the build.

#### 3.1.2 Computed / Derived Properties

Domain properties that are computed from other fields are methods, not fields:

```clean
class Person
	public:
		string firstName
		string lastName
		string email

	functions:
		public:
			string fullName()
				return firstName + " " + lastName

			string emailDomain()
				integer at = email.indexOf("@")
				return email.substring(at + 1, email.length())
```

### 3.2 Data Block Definition (`app/data/`)

#### 3.2.1 Declaring a Data Block

A data block lives in `app/data/<Entity>Data.cln` and pairs with the entity whose name is the companion's name without `Data`.

```clean
// app/data/UserData.cln
data UserData:
	table "users"

	fields:
		integer id primary generated
		string email required unique
		string passwordHash as "password_hash" required
		string status required
		datetime createdAt as "created_at" required

	indexes:
		(status, createdAt)
		email

	relations:
		orders: has_many Order on userId

	queries:
		User findOrFailById(integer userId)
			return User.findOrFail:
				where:
					id == userId

		User? findByEmail(string emailAddress)
			return User.first:
				where:
					email == emailAddress

		list<User> findActive()
			return User.find:
				where:
					status == "active"

		list<User> findRecentByStatus(string wantedStatus, integer resultLimit)
			return User.find:
				where:
					status == wantedStatus
				order:
					createdAt desc
				limit: resultLimit
```

**Rules:**

- The file is named exactly like the companion: `UserData.cln` (`FRAME-DATA-E030` in a project, §2).
- One data block per file in a project.
- The `fields:` sub-block is required; every persisted field is declared here, type-first.
- Every field in `fields:` exists on the paired entity (`DATA001`) with the same type (`DATA002`); a field without a type is `DATA028`. The entity's type of a field is the companion's type, except: a generated key is optional (`integer id primary generated` ↔ `integer? id`), and the storage types `datetime`, `date`, `text`, `uuid` and `json` are `string` on the entity.
- A data block with no entity of its name is `DATA005` ("`data OrderData` pairs with the class `Order`, which is not declared").
- A query in `queries:` names the entity: `return User.find:`. The form without the name (`return find:`) is a compile error that shows the form with it.

```text
error[DATA001]: `data NoteData` stores the field `title`, which class `Note` does not declare
error[DATA002]: `data NoteData` stores `id` as `integer?`, but class `Note` declares it `integer`
```

The one-class form `data M:` (a block whose name does not end in `Data` and that declared the class itself) was removed: it is a compile error that names the two files to write, and `cln migrate` splits it.

#### 3.2.2 Sub-blocks

**`table "<name>"`** — SQL table name. Defaults to the snake_case plural of the companion's name without `Data`: `UserData` → `users`, `AccessTokenData` → `access_tokens`, `CategoryData` → `categories`.

**`fields:`** — required. Declares which entity fields are persisted, each written `Type name` followed by its constraints. Field types: `integer`, `number`, `string`, `boolean`, `datetime` (held as text in Clean, e.g. `"2026-12-01 10:00:00"`), `uuid`, `text`, `json`, `date`, and an optional `T?`.

Field constraints:
- `primary` — primary key.
- `generated` — the key is set on the first save: by the database for `integer`, as a random UUID v4 for `uuid`. A table without a `primary` field has the generated `integer id`.
- `required` — `NOT NULL` column in a `createTable` migration helper.
- `unique` — unique column in a `createTable` migration helper.
- `default: <literal>` — the column default a `createTable` migration helper writes. The entity's own starting value is written on the entity (`string role = "user"`).
- `as "<column_name>"` — override the SQL column name.

**`indexes:`** — a field name or a parenthesized tuple per line; suffix `unique` for a unique index. Indexes are created by migrations (`createIndex`, §3.10.2).

**`relations:`** — `<name>: has_many|has_one|belongs_to <Entity> on <field>`. The `on` field is a field name (for `belongs_to` of this entity, otherwise of the target entity). The relation name is used by `include:`.

**`queries:`** — query methods, called as `<Entity>.data.<method>(...)` (§3.5).

A data companion creates no table: tables come from migrations (§3.10).

#### 3.2.3 Restrictions

A data block cannot contain (`DATA004`):
- A `functions:` block. Non-query methods belong on the entity or in `logic/`.
- An `always:` block. Invariants live on the entity.
- A `constructor`. Data blocks are not instantiable.

Any other member line (not `table`, `fields:`, `indexes:`, `relations:`, `queries:`) is rejected the same way. The message starts with the code: ``DATA004: data ItemData: `functions:` is not allowed in a data block; methods belong on the entity class``.

### 3.3 Query DSL

The query DSL is invoked on the entity class name with a dot accessor and a verb, followed by a block body with clauses.

**One rule for every clause:** a clause that takes one value is one line (`limit: 20`, `offset: 40`, `page: 3`, `perPage: 20`, `after: previousCursor`, `by: id`); a clause that takes a list is a block with one entry per line (`where:`, `order:`, `select:`, `include:`, `link:`). A one-line `order: createdAt desc` or a `limit:` block is a compile error naming the form to write. An unknown clause is a compile error.

#### 3.3.1 Query Verbs

| Verb | Returns | Semantics |
|---|---|---|
| `find` | `list<T>` | Returns matching rows (possibly empty). |
| `first` | `T?` | Returns first matching row or `none`. |
| `findOrFail` | `T` | Returns first matching row; raises an error when none matches. |
| `count` | `integer` | Returns count of matching rows. `T.count` with no clauses counts all rows. |
| `exists` | `boolean` | Returns `true` if at least one row matches. |
| `paginate` | `PagedResult<T>` | One page plus totals (§3.3.8). |
| `cursor` | `CursorResult<T>` | One page after a cursor (§3.3.8). |

#### 3.3.2 Simple Select

```clean
list<User> users = User.find:
	where:
		status == "active"
```

#### 3.3.3 Filtered with Ordering and Limit

```clean
list<User> users = User.find:
	where:
		status == "active"
		createdAt >= "2026-01-01"
	order:
		createdAt desc
	limit: 20
```

- Lines in `where:` are joined with AND. `or`, `and`, parentheses, `in [..]`, `like` and `is none` / `isnt none` are accepted. Values are bound as parameters, never put into the SQL text.
- `order:` takes one `field [asc|desc]` per line; the direction defaults to `asc`.
- A bare field name on the left of a `where:` condition, and a field in `order:`, must be a field of the entity: an unknown name is a compile error, e.g. "Item has no field `nme` — fields: id, name". A name before a dot is the entity, an `include:` relation or a `link:` entity; any other `a.b` or `a[0]` on the left reads inside a column and is a compile error (JSON-path conditions belong in a report class).

#### 3.3.4 Retrieve One Record

```clean
User? u = User.first:
	where:
		email == "alice@example.com"
```

#### 3.3.5 Find Or Fail

Raises an error when no row matches; the message names the entity: `NOT_FOUND: no User matches the query`. Handle it with `onError` ([Error Handling](../language/errors.md)).

```clean
User u = User.findOrFail:
	where:
		id == userId
```

#### 3.3.6 Count and Exists

```clean
integer total = User.count:
	where:
		status == "active"

boolean taken = User.exists:
	where:
		email == candidateEmail
```

#### 3.3.7 Column Projection

```clean
list<User> users = User.find:
	select:
		id
		email
	where:
		status == "active"
```

Fields not selected hold their zero value (`0`, `""`, `false`) on the returned entities, and an optional field holds `none`.

#### 3.3.8 Pagination

Offset-based:

```clean
list<User> users = User.find:
	where:
		status == "active"
	order:
		createdAt desc
	limit: perPage
	offset: (page - 1) * perPage
```

Page-based:

```clean
PagedResult<User> result = User.paginate:
	where:
		status == "active"
	page: 3
	perPage: 20
```

Cursor-based:

```clean
CursorResult<User> result = User.cursor:
	where:
		status == "active"
	after: previousCursor
	perPage: 20
	by: id
```

- `PagedResult<User>` is the class `PagedResult_User` the plugin emits for each entity, with fields `items` (`list<User>`), `totalCount`, `totalPages`, `currentPage`, `perPage` (`integer`), `hasNext`, `hasPrev` (`boolean`).
- `CursorResult<User>` has `items`, `nextCursor` (a `string`, `""` when there is none), `hasNext`, `hasPrev`, `count`.
- `page:` and `perPage:` belong to `paginate` queries, `after:`, `perPage:` and `by:` to `cursor` queries; the old `paginate:` / `cursor:` sub-blocks are compile errors.

#### 3.3.9 Eager Loading (`include:`)

```clean
list<Post> posts = Post.find:
	include:
		author
		tags
	where:
		published == true
	order:
		createdAt desc
	limit: 10
```

`include:` joins the relations declared in `relations:` and returns each row of the entity once (a semi-join, no N+1 queries). The included rows are not attached to the returned entities; `include:` is used to filter on the relation (§3.3.10).

#### 3.3.10 Filtering on Included Relations

```clean
list<User> users = User.find:
	include:
		orders
	where:
		tenantId == currentTenantId
		orders.status == "pending"
```

There is no hidden tenant filter: a tenant condition is written in the query.

#### 3.3.11 Many-to-Many via `link:`

A query reaches the far side of a junction entity with a `link:` block. The junction entity and the `link:` syntax are in [§3.8 Many-to-Many Relationships](#38-many-to-many-relationships).

### 3.4 Persistence Operations (`Database` Service)

`Database` is a class the plugin emits once, with the capability `can Persist`. Every entity with a data companion conforms to it.

#### 3.4.1 Save

`Database.save(entity)` inserts if the entity's `id` is `none`; updates otherwise. It returns nothing.

```clean
User newUser = User(email: "ana@example.com", passwordHash: "h", status: "pending", createdAt: "2026-12-01 10:00:00")
Database.save(newUser)
// newUser.id holds the generated id
```

A key the program assigns (`string code primary`) is updated by key, and inserted when no row was updated.

A failed write raises an error whose text starts with its `data-error` case (§4.2), e.g. `constraint-violation: User was not saved: error returned from database: (code: 2067) UNIQUE constraint failed: users.email`. Handle it with `onError`:

```clean
Database.save(dup) onError:
	print("not saved: {error.message}")
```

#### 3.4.2 Delete

```clean
Database.delete(user)         // lenient — no-op if row missing
Database.deleteOrFail(user)   // strict — raises an error if row missing
```

`Database.deleteOrFail` raises `NOT_FOUND: no row to delete`. A delete the database refuses raises its case like `save`.

#### 3.4.3 Bulk Save and Delete

```clean
list<User> newUsers = [ana, bea]
Database.saveAll(newUsers)

list<User> toRemove = [ana, bea]
Database.deleteAll(toRemove)
```

Neither returns a value; the first refused write raises and stops the loop.

#### 3.4.4 Update via Load-Mutate-Save

There is no `update:` block form. Update by loading the entity, mutating it, and calling `Database.save`:

```clean
User user = User.data.findOrFailById(userId)
user.promote()
Database.save(user)
```

### 3.5 The `.data` Accessor

Query methods declared inside a data block's `queries:` sub-block are callable via the entity's `.data` accessor:

```clean
// app/logic/Auth.cln
class Auth
	functions:
		public:
			User? lookupByEmail(string emailInput)
				return User.data.findByEmail(emailInput)
```

**Rules:**

- `<Entity>.data.<method>` is a compile-time namespace, not a runtime value: it calls the method of the companion class `<Entity>Data`.
- Only methods declared in the paired data block's `queries:` sub-block are dispatchable; another name is "Method 'x' not found on class 'UserData'", and an entity without a companion is SEM001 "`Order.data.find(...)` calls a query of the data companion `OrderData`, which is not declared".
- Query method bodies are a single `return` statement invoking the query DSL.

> **Decided:** `User.data.<query>` is the one companion form the language keeps; general `Class.field.method()` companion access was dropped (decision CLS-09, gap CLS-18).

### 3.6 Transactions

```clean
transaction:
	User user = User(email: "ana@example.com", passwordHash: "h", status: "pending", createdAt: "2026-12-01 10:00:00")
	Database.save(user)

	Profile profile = Profile(userId: user.id!, displayName: "Ana")
	Database.save(profile)
```

The rules of a `transaction:` block are in §4.1.

### 3.7 Raw Queries (Escape Hatch)

Typed — any class is a row type; each row is built with `T.fromData`, columns matched to fields by name:

```clean
list<UserSummary> summaries = db.queryAs(UserSummary):
	sql: "SELECT users.id AS id, users.email AS email, COUNT(*) AS postCount FROM users JOIN posts ON posts.userId = users.id GROUP BY users.id, users.email"
```

Untyped:

```clean
list<pairs<string, any>> results = db.query:
	sql: "SELECT COUNT(*) AS total FROM users"
```

Raw write:

```clean
db.execute:
	sql: "UPDATE scores SET points = points + $1 WHERE player = $2"
	params: [10, "bea"]
```

- `params:` values are bound as parameters and are never interpolated into the SQL text. Each value is bound on its own, so the list may mix types.
- Placeholders are always `$1`, `$2`, …; the server rewrites them for MySQL.
- A column that a `queryAs` row type lacks is ignored; a field the row lacks fails the conversion unless the field is optional. SQLite stores booleans as `0` / `1`, so a boolean report field is selected as `... = 1` there.
- A `NUMERIC` / `DECIMAL` column reads as a number on every database: a whole value as an `integer`, any other as a `number` (as SQLite stores it), so a `number` field or `asNumber()` takes it.
- `db.query:` also runs a write that ends in `RETURNING` and answers the rows it returns, on SQLite and PostgreSQL (`UPDATE … WHERE … RETURNING 1` answers one row per changed row). On MySQL only `INSERT … RETURNING` works, on a table with an `AUTO_INCREMENT` key; `UPDATE` / `DELETE … RETURNING` fail with "UPDATE ... RETURNING is not supported on MySQL; read the rows with a SELECT".
- `db.execute:` returns nothing; writing it as a value is a compile error. A failure raises (`query-failed: db.execute: ...`).
- The old function forms `db.query(sql, json)`, `db.execute(sql, json)`, `db.begin()`, `db.commit()`, `db.rollback()`, `db.paginate(...)` and `db.cursorPage(...)` were removed; each is a compile error that names the block or query to write.

### 3.8 Many-to-Many Relationships

#### 3.8.1 Defining a Junction Model

```clean
// app/entities/UserRole.cln
class UserRole
	public:
		integer? id
		integer userId
		integer roleId
		string assignedAt
```

```clean
// app/data/UserRoleData.cln
data UserRoleData:
	table "user_roles"

	fields:
		integer id primary generated
		integer userId as "user_id" required
		integer roleId as "role_id" required
		datetime assignedAt as "assigned_at" required

	indexes:
		(userId, roleId) unique

	relations:
		user: belongs_to User on userId
		role: belongs_to Role on roleId

	queries:
		UserRole findOrFailByUserAndRole(integer wantedUser, integer wantedRole)
			return UserRole.findOrFail:
				where:
					userId == wantedUser
					roleId == wantedRole
```

#### 3.8.2 Creating and Removing Links

```clean
UserRole ur = UserRole(userId: user.id!, roleId: role.id!, assignedAt: "2026-12-05 09:00:00")
Database.save(ur)

// Remove
UserRole existing = UserRole.data.findOrFailByUserAndRole(user.id!, role.id!)
Database.delete(existing)
```

#### 3.8.3 Querying Through the Junction (`link:`)

```clean
list<Role> roles = Role.find:
	link:
		UserRole roleId == id
	where:
		UserRole.userId == currentUserId
```

A bare `id` in the `link:` line is the key of the entity being queried. Entity names are replaced as whole words, so a junction whose name ends with the queried entity's name (`Role` and `UserRole`) works.

### 3.9 Report Classes (`app/data/reports/`)

Queries that don't return a single entity type live in report classes under `app/data/reports/`. Joins under an alias, grouping and aggregates are written here in SQL; the query DSL has no `join:`, `group:` or `having:`.

```clean
// app/data/reports/RegionRevenue.cln
class RegionRevenue
	public:
		string region
		number revenue

// app/data/reports/SalesByRegion.cln
class SalesByRegion
	functions:
		public:
			list<RegionRevenue> forQuarter(integer year, integer quarter)
				return db.queryAs(RegionRevenue):
					sql: "SELECT region, SUM(total) AS revenue FROM orders WHERE year = $1 AND quarter = $2 GROUP BY region"
					params: [year, quarter]
```

### 3.10 Migrations

#### 3.10.1 CLI

Schema changes only through migrations: a data companion never creates or changes a table, and the old `M.migrate()` was removed (`cln migrate` writes a `migrate "000_create_<table>":` block from the old data block instead).

- The server applies every pending `migrate` block when it starts, in name order, before the program's `start:` body runs, and records it in the table `_clean_migrations (name, applied_at)`.
- On PostgreSQL and MySQL each statement of `up:` / `down:` runs on its own; on SQLite the list runs as one.

> **Not ported (class D):** `cln db migrate` (create, apply, roll back, verify, checksums), dispatched by the Manager to the runtime; the old toolchain applies migrations when the server starts (gap DAT-30).

#### 3.10.2 Per-Migration File

```clean
// app/data/migrations/003_add_user_status_index.cln
migrate "003_add_user_status_index":
	up:
		"CREATE INDEX idx_users_status ON users (status)"
	down:
		"DROP INDEX idx_users_status"
```

- `up:` and `down:` hold SQL string literals or schema helper calls, one per line.
- `down:` is required.

Schema helpers available in `up:` / `down:`:
`createTable`, `dropTable`, `addColumn`, `dropColumn`, `renameColumn`, `createIndex`, `dropIndex`, `addForeignKey`, `dropForeignKey`, `execute`. A column is written as a `fields:` line, e.g. `createTable("users", "integer id primary generated", "string email required unique")`; a `primary generated` integer key is the engine's auto-increment key.

---

## 4. Semantics

**How transactions behave and how database failures reach application code.**

### 4.1 Transactions

- A `transaction:` block begins a transaction, runs its statements on one connection, and commits.
- Any error inside the block rolls back all its writes and is raised again unchanged.
- A `transaction:` block inside another is `DATA003`.

> **Not ported (class D):** retrying a block after a `serialization-failure` depends on the `clean:data` bridge's transaction model (gap DAT-25); the failure is raised with its case like any other.

### 4.2 Failures

- A failed operation raises an error whose text starts with its `data-error` case: `constraint-violation`, `syntax-error`, `serialization-failure`, `backend-unavailable`, `connection-lost`, `timeout` or `query-failed`, then what failed and the database's message, e.g. `query-failed: error returned from database: no such table: notes`.
- `findOrFail` raises `NOT_FOUND: no <Entity> matches the query`; `deleteOrFail` raises `NOT_FOUND: no row to delete`.
- Handle it with `onError`, or let it reach the server: in an endpoint an unhandled error becomes an HTTP 500. How a program reads the case from `error` is described in [Error Handling](../language/errors.md).

---

## 5. Configuration

**The database is chosen when the server starts; nothing about the connection is in Clean source.**

- `clean-server app.wasm --database <url>`, or the environment variable `DATABASE_URL` (the flag wins).
- The URL scheme selects the database: `sqlite:` / `sqlite://`, `postgres://` / `postgresql://`, `mysql://`.
- `--db-pool-size <n>` sets the pool size (default 10).
- A SQLite file that does not exist yet is created (`sqlite://app.db`, `sqlite:app.db`, `sqlite:///abs/path/app.db`), unless the URL sets an open mode itself (`?mode=ro` never creates).
- Without a URL the server starts with database features disabled, and every database operation raises `backend-unavailable`. A URL that cannot be opened stops the start with an error.

> **Not ported (class D):** `clean.toml [data]` (backend, `${NAME}` secrets, pool size, `[data.limits]`) and the build-time `CFG005` need the new project manifest (gap DAT-33).

---

## 6. Host Interfaces

**Every database operation lowers onto `_db_*` bridge functions that `clean-server` implements** (declared in `plugin.toml [bridge]`, `hosts = ["server"]`):

| Library surface | Bridge function |
|---|---|
| Entity queries, `.data` queries, `db.query:`, `db.queryAs:` | `_db_query(sql, params)` → JSON text |
| `Database.save/delete/saveAll/deleteAll`, `db.execute:` | `_db_query(sql, params)` (writes use `INSERT … RETURNING` and the affected row count) |
| `transaction:` | `_db_begin`, `_db_commit`, `_db_rollback` |
| `paginate` / `cursor` | `_db_paginate`, `_db_cursor_page` |
| Migrations | `_db_register_migration` (applied by the server) |
| `uuid … generated` keys | `_crypto_random_hex` |

> **Not ported (class D):** the `clean:data` component bridge (`query`, `execute`, `transaction`) of the new runtime (gap DAT-34).

---

## 7. Library Contract

**`frame.data` is a typed-emission plugin that handles the `data` and `migrate` blocks plus expression forms and reports the `DATA` codes.**

- **Hosts.** Server only (every `_db_*` bridge is `hosts = ["server"]`).
- **Blocks.** `[handles] blocks = ["data", "migrate"]`; `transaction:`, `db.query:`, `db.queryAs`, `db.execute:` and the `*.find:` … `*.cursor:` verbs are listed under `expressions`.
- **Class extension.** A companion adds its methods to the entity through a class extension (typed-emission contract, Amendment 15); the compiler checks the stored fields when the build's files are merged.
- **Codes.**

| Code | Meaning |
|---|---|
| `DATA001` | A field of the data block does not exist on the paired entity |
| `DATA002` | A field of the data block has a type other than the entity field's |
| `DATA003` | A `transaction:` block is inside another |
| `DATA004` | A data block holds a `functions:` block, an `always:` block or a constructor |
| `DATA005` | A data block names an entity the program does not declare |
| `DATA028` | A field of the data block has no type |
| `FRAME-DATA-E030` | In a project, the entity or its companion is outside its folder |

`DATA004` and `DATA028` are reported through the plugin's validation error (`PLUGIN003 Plugin 'frame.data' validation failed: DATA004: ...`); the query and form errors keep their `FRAME-DATA-E…` codes.

> **Not ported (class D):** the library package (`library.toml`, worlds, `[handles] blocks` including `transaction`, `[mcp.diagnostics]`) of the new toolchain (gap DAT-35). `DATA005` and `FRAME-DATA-E030` are old-only codes.

> **Decided:** `datetime`, `date`, `uuid`, `text` and `json` fields are held as text on the entity (`string`); the `datetime` and `duration` types are not ported (batch 1, gaps TYP-03 / DAT-39).

---

## 8. Examples

**One feature end to end: entity, data block, logic layer and server endpoints.** Tested as a project: `app/entities/User.cln`, `app/data/UserData.cln`, `app/data/migrations/001_create_users.cln`, `app/logic/Auth.cln` and `app/server/api/auth.cln`, built from a manifest whose server entry imports nothing else.

### 8.1 Entity

```clean
// app/entities/User.cln
libraries: auth

class User
	always:
		status == "active" or status == "pending" or status == "suspended"

	public:
		integer? id
		string email
		string passwordHash
		string status

	functions:
		public:
			boolean canPost()
				return status == "active"

			boolean verifiesPassword(string password)
				return auth.verifyPassword(password, passwordHash)
```

### 8.2 Data Block

```clean
// app/data/UserData.cln
libraries: data

data UserData:
	table "users"

	fields:
		integer id primary generated
		string email required unique
		string passwordHash as "password_hash" required
		string status required

	queries:
		User? findByEmail(string emailAddress)
			return User.first:
				where:
					email == emailAddress

		User findOrFailById(integer userId)
			return User.findOrFail:
				where:
					id == userId
```

```clean
// app/data/migrations/001_create_users.cln
libraries: data

migrate "001_create_users":
	up:
		createTable("users", "integer id primary generated", "string email required unique", "string password_hash required", "string status required")
	down:
		dropTable("users")
```

### 8.3 Logic Layer

```clean
// app/logic/Auth.cln
libraries: data, auth

import:
	app/entities/User

class Auth
	functions:
		public:
			integer register(string emailInput, string passwordInput)
				User? existing = User.data.findByEmail(emailInput)
				if existing isnt none
					error("user already exists")
				User newUser = User(email: emailInput, passwordHash: auth.hashPassword(passwordInput), status: "active")
				Database.save(newUser)
				return newUser.id!

			User login(string emailInput, string passwordInput)
				User? found = User.data.findByEmail(emailInput)
				if found is none
					error("user not found")
				User user = found!
				if not user.verifiesPassword(passwordInput)
					error("invalid password")
				if not user.canPost()
					error("user cannot post")
				return user

			void deleteAccount(integer userId)
				User user = User.data.findOrFailById(userId)
				Database.delete(user)
```

### 8.4 Server Endpoints

```clean
// app/server/api/auth.cln
import:
	app/entities/User
	app/logic/Auth

endpoints:
	POST "/api/register":
		any body = json.textToData(req.body.toText())
		string email = body.email.asString() onError ""
		string password = body.password.asString() onError ""
		integer userId = Auth().register(email, password)
		return server.json({id: userId})

	POST "/api/login":
		any body = json.textToData(req.body.toText())
		string email = body.email.asString() onError ""
		string password = body.password.asString() onError ""
		User user = Auth().login(email, password)
		integer userId = user.id!
		return server.json({id: userId, email: user.email})

	DELETE "/api/users/:id":
		Auth().deleteAccount(req.params.id.toInteger())
		return server.json({ok: true})
```

Run with `clean-server app.wasm --database "sqlite:/path/app.db?mode=rwc"` (or a `postgres://` URL): register answers `{"id":1}`, login `{"id":1,"email":"a@x.io"}`, delete `{"ok":true}`; a second register raises "user already exists" (HTTP 500).

Read each field into a `string` with `asString()` as shown before passing it on: an `any` is not converted by itself (SEM023).
