# Clean Language

Clean Language is a readable, type-safe programming language designed for humans and AI to write together, compiled to WebAssembly. It is for beginners and for people building web apps with AI assistants.

This repository holds the compiler, `cln`. It parses `.cln` files, type-checks them and emits WebAssembly modules that run on the Clean Server or in the browser.

## A first look

```clean
start:
	list<string> names = ["Ada", "Grace"]
	integer visits = 0
	iterate name in names
		print(greet(name, visits))
		visits = visits + 1

functions:
	string greet(string name, integer visits)
		if visits == 0
			return "Welcome, {name}!"
		integer nextVisit = visits + 1
		return "Welcome back, {name}. Visit number {nextVisit}."
```

Output:

```
Welcome, Ada!
Welcome back, Grace. Visit number 2.
```

Blocks are introduced by a keyword and a colon, indentation uses tabs, types come before names, and strings interpolate `{expressions}`. The full syntax is at <https://cleanlanguage.dev/syntax>.

## Install

```sh
curl -sSL https://github.com/Ivan-Pasco/clean-language-manager-old/releases/latest/download/install.sh | bash
```

This installs `cleen`, the version manager, which then installs the compiler and the rest of the toolchain. Windows instructions and other options: <https://cleanlanguage.dev/install>.

Then:

```sh
cln run hello.cln
```

## What's in the toolchain

- Compiler (`cln`): this repository. Compiles Clean to WebAssembly and includes the language server.
- [Clean Server](https://cleanlanguage.dev/server): runs compiled apps, serves HTTP, provides database, file and network access.
- [Frame framework](https://cleanlanguage.dev/framework): plugins for HTTP routing, data models, UI components, auth and canvas.
- [cleen version manager](https://github.com/Ivan-Pasco/clean-language-manager-old): installs and switches toolchain versions.
- [VS Code extension](https://marketplace.visualstudio.com/items?itemName=IvanPasco.clean-language): highlighting, completions and diagnostics from the language server. Works in Cursor too.
- [MCP server for AI assistants](https://cleanlanguage.dev/ai): built into `cln`, gives assistants the current syntax, type checking and compilation.

## Learn more

- Website: <https://cleanlanguage.dev>
- How it works: <https://cleanlanguage.dev/how-it-works>
- Tutorials: <https://cleanlanguage.dev/tutorials>
- Articles: <https://cleanlanguage.dev/articles>

## Status

Clean Language is in beta. This repository is the current toolchain and is in maintenance: it receives bug fixes that affect real apps, but no new features. A new compiler with a revised syntax is in development and will replace it.

## Build from source

Requires a stable Rust toolchain.

```sh
cargo build
cargo test
cargo run --bin cln -- compile file.cln -o output.wasm
```

Language tests written in Clean live in `tests/cln/`, grouped by category. Rust integration tests live in `tests/`.

## Contributing

Bug reports and fixes are welcome. Open an issue in this repository with the smallest `.cln` file that reproduces the problem, the compiler version from `cln --version`, and what you expected to happen. Pull requests should keep `cargo test` passing and add a test under `tests/cln/` for the behavior they fix.

Because this toolchain is in maintenance, changes to the language itself are not accepted here. The grammar and semantics are fixed by the language specification at <https://cleanlanguage.dev/syntax>.

## License

MIT. See [LICENSE](LICENSE).
