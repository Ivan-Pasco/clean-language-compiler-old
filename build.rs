//! Build script for the Clean Language compiler.
//!
//! Responsibilities:
//!
//! 1. **Spec vendoring**: copies
//!    `foundation/spec/platform/function-registry.toml` into
//!    `src/plugins/function-registry.toml`, the runtime-ABI schema into
//!    `src/plugins/runtime-abi-v1.toml`, `foundation/docs/platform/error-codes.md`
//!    plus `foundation/docs/language/semantics.md` into `src/error/spec/`, and
//!    the language and library docs into `src/mcp/docs/` when
//!    the sibling foundation workspace is present, so `include_str!` always
//!    picks up edits during local development.
//!
//! 2. **Typed-emission op-code hash**: computes the SHA-256 of
//!    `foundation/spec/plugins/contracts/typed-emission-ops.toml` and emits
//!    it as the `EMISSION_OPS_HASH` environment variable consumed by
//!    `src/plugins/plugin_abi.rs`. When the foundation copy is absent (CI
//!    without the spec workspace), the hash of the vendored fallback copy at
//!    `src/plugins/typed-emission-ops.toml` is used. If neither exists the
//!    hash is the all-zeros sentinel ("0000…0000") and the loader skips the
//!    check for plugins that omit the field.
//!
//! See:
//!   - foundation/spec/plugins/contracts/typed-emission.md §3.10
//!   - foundation/spec/plugins/contracts/typed-emission-ops.toml

use std::path::PathBuf;

/// Compute the lowercase-hex SHA-256 of `bytes`.
fn sha256_hex(bytes: &[u8]) -> String {
    use std::num::Wrapping;

    // Pure-Rust SHA-256 so the build script has zero extra dependencies.
    // Reference: FIPS 180-4.
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    let mut h: [Wrapping<u32>; 8] = [
        Wrapping(0x6a09e667u32),
        Wrapping(0xbb67ae85),
        Wrapping(0x3c6ef372),
        Wrapping(0xa54ff53a),
        Wrapping(0x510e527f),
        Wrapping(0x9b05688c),
        Wrapping(0x1f83d9ab),
        Wrapping(0x5be0cd19),
    ];

    // Pre-processing: pad the message.
    let bit_len = (bytes.len() as u64) * 8;
    let mut msg = bytes.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    // Process each 64-byte block.
    for block in msg.chunks(64) {
        let mut w = [Wrapping(0u32); 64];
        for (i, chunk) in block.chunks(4).enumerate().take(16) {
            w[i] = Wrapping(u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
        }
        for i in 16..64 {
            let s0 =
                w[i - 15].0.rotate_right(7) ^ w[i - 15].0.rotate_right(18) ^ (w[i - 15].0 >> 3);
            let s1 = w[i - 2].0.rotate_right(17) ^ w[i - 2].0.rotate_right(19) ^ (w[i - 2].0 >> 10);
            w[i] = w[i - 16] + Wrapping(s0) + w[i - 7] + Wrapping(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.0.rotate_right(6) ^ e.0.rotate_right(11) ^ e.0.rotate_right(25);
            let ch = (e.0 & f.0) ^ (!e.0 & g.0);
            let temp1 = hh + Wrapping(s1) + Wrapping(ch) + Wrapping(K[i]) + w[i];
            let s0 = a.0.rotate_right(2) ^ a.0.rotate_right(13) ^ a.0.rotate_right(22);
            let maj = (a.0 & b.0) ^ (a.0 & c.0) ^ (b.0 & c.0);
            let temp2 = Wrapping(s0) + Wrapping(maj);

            hh = g;
            g = f;
            f = e;
            e = d + temp1;
            d = c;
            c = b;
            b = a;
            a = temp1 + temp2;
        }
        h[0] += a;
        h[1] += b;
        h[2] += c;
        h[3] += d;
        h[4] += e;
        h[5] += f;
        h[6] += g;
        h[7] += hh;
    }

    format!(
        "{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}",
        h[0].0, h[1].0, h[2].0, h[3].0, h[4].0, h[5].0, h[6].0, h[7].0
    )
}

fn main() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));

    // ── 1. Function-registry vendor ──────────────────────────────────────────
    let foundation_registry = manifest_dir
        .parent()
        .map(|p| p.join("foundation/spec/platform/function-registry.toml"));
    let vendored_registry = manifest_dir.join("src/plugins/function-registry.toml");

    if let Some(src) = foundation_registry {
        if src.is_file() {
            let bytes = std::fs::read(&src)
                .unwrap_or_else(|e| panic!("read foundation registry at {}: {e}", src.display()));
            // Avoid spurious rebuilds when content is unchanged.
            let existing = std::fs::read(&vendored_registry).unwrap_or_default();
            if existing != bytes {
                std::fs::write(&vendored_registry, &bytes).unwrap_or_else(|e| {
                    panic!(
                        "write vendored registry at {}: {e}",
                        vendored_registry.display()
                    )
                });
            }
            println!("cargo:rerun-if-changed={}", src.display());
        }
    }
    println!("cargo:rerun-if-changed={}", vendored_registry.display());

    // ── 1b. Runtime-ABI schema vendor ────────────────────────────────────────
    // Copies foundation/spec/platform/runtime-abi/v1.toml into
    // src/plugins/runtime-abi-v1.toml so `include_str!` in
    // src/plugins/runtime_abi_schema.rs always picks up edits during local
    // development. In CI (without the foundation sibling) the last vendored
    // copy is used. The runtime CI parity gate rejects drift between them.
    let foundation_abi = manifest_dir
        .parent()
        .map(|p| p.join("foundation/spec/platform/runtime-abi/v1.toml"));
    let vendored_abi = manifest_dir.join("src/plugins/runtime-abi-v1.toml");

    if let Some(src) = foundation_abi {
        if src.is_file() {
            let bytes = std::fs::read(&src).unwrap_or_else(|e| {
                panic!("read foundation runtime-abi at {}: {e}", src.display())
            });
            let existing = std::fs::read(&vendored_abi).unwrap_or_default();
            if existing != bytes {
                std::fs::write(&vendored_abi, &bytes).unwrap_or_else(|e| {
                    panic!(
                        "write vendored runtime-abi at {}: {e}",
                        vendored_abi.display()
                    )
                });
            }
            println!("cargo:rerun-if-changed={}", src.display());
        }
    }
    println!("cargo:rerun-if-changed={}", vendored_abi.display());

    // ── 1c. Error-code catalog vendor ───────────────────────────────────────
    // `cln explain` and the MCP error tools read the error-code registry
    // (foundation/docs/platform/error-codes.md) and the rule definitions
    // (foundation/docs/language/semantics.md) from vendored copies under
    // src/error/spec/ (embedded with `include_str!` in src/error/catalog.rs).
    // Refresh them from the foundation workspace when it is present.
    for (name, foundation_path) in [
        ("error-codes.md", "foundation/docs/platform/error-codes.md"),
        ("semantics.md", "foundation/docs/language/semantics.md"),
    ] {
        let vendored = manifest_dir.join("src/error/spec").join(name);
        if let Some(src) = manifest_dir.parent().map(|p| p.join(foundation_path)) {
            if src.is_file() {
                let bytes =
                    std::fs::read(&src).unwrap_or_else(|e| panic!("read {}: {e}", src.display()));
                let existing = std::fs::read(&vendored).unwrap_or_default();
                if existing != bytes {
                    std::fs::write(&vendored, &bytes)
                        .unwrap_or_else(|e| panic!("write {}: {e}", vendored.display()));
                }
                println!("cargo:rerun-if-changed={}", src.display());
            }
        }
        println!("cargo:rerun-if-changed={}", vendored.display());
    }

    // ── 1d. Language and library docs vendor ────────────────────────────────
    // The MCP `get_specification` and `get_feature_spec` tools serve the
    // specification pages — foundation/docs/language/**, docs/libraries/**,
    // docs/platform/error-codes.md and docs/glossary.md — embedded from the
    // vendored copies in src/mcp/docs/ (same relative paths). Refresh the
    // copies from the foundation workspace when it is present, then generate
    // the list of embedded pages for `include!` in src/mcp/server.rs.
    let vendored_docs = manifest_dir.join("src/mcp/docs");
    if let Some(foundation_docs) = manifest_dir
        .parent()
        .map(|p| p.join("foundation/docs"))
        .filter(|d| d.join("language/README.md").is_file())
    {
        let mut wanted: Vec<PathBuf> = Vec::new();
        for dir in ["language", "libraries"] {
            collect_markdown(&foundation_docs.join(dir), &mut wanted);
        }
        for file in ["platform/error-codes.md", "glossary.md"] {
            let path = foundation_docs.join(file);
            if path.is_file() {
                wanted.push(path);
            }
        }
        // Drop vendored pages the foundation no longer has.
        let mut existing: Vec<PathBuf> = Vec::new();
        collect_markdown(&vendored_docs, &mut existing);
        for old in existing {
            let rel = old.strip_prefix(&vendored_docs).expect("vendored page");
            if !foundation_docs.join(rel).is_file() {
                std::fs::remove_file(&old)
                    .unwrap_or_else(|e| panic!("remove {}: {e}", old.display()));
            }
        }
        for src in &wanted {
            let rel = src.strip_prefix(&foundation_docs).expect("foundation page");
            let target = vendored_docs.join(rel);
            let bytes =
                std::fs::read(src).unwrap_or_else(|e| panic!("read {}: {e}", src.display()));
            if std::fs::read(&target).unwrap_or_default() != bytes {
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent)
                        .unwrap_or_else(|e| panic!("create {}: {e}", parent.display()));
                }
                std::fs::write(&target, &bytes)
                    .unwrap_or_else(|e| panic!("write {}: {e}", target.display()));
            }
            println!("cargo:rerun-if-changed={}", src.display());
        }
        println!(
            "cargo:rerun-if-changed={}",
            foundation_docs.join("language").display()
        );
        println!(
            "cargo:rerun-if-changed={}",
            foundation_docs.join("libraries").display()
        );
    }
    let mut pages: Vec<PathBuf> = Vec::new();
    collect_markdown(&vendored_docs, &mut pages);
    pages.sort();
    let mut generated = String::from("&[\n");
    for page in &pages {
        let rel = page
            .strip_prefix(&vendored_docs)
            .expect("vendored page")
            .to_string_lossy()
            .replace('\\', "/");
        generated.push_str(&format!(
            "    ({:?}, include_str!({:?})),\n",
            rel,
            page.display().to_string()
        ));
        println!("cargo:rerun-if-changed={}", page.display());
    }
    generated.push(']');
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    std::fs::write(out_dir.join("spec_docs.rs"), generated).expect("write spec_docs.rs");
    println!("cargo:rerun-if-changed={}", vendored_docs.display());

    // The quick reference served by `get_quick_reference`.
    println!(
        "cargo:rerun-if-changed={}",
        manifest_dir.join("src/mcp/quick_reference.md").display()
    );

    // ── 1d. Example programs for the MCP `list_examples` tool ───────────────
    // The compiler's own examples/*.cln, embedded so an installed `cln`
    // lists them instead of whatever examples/ folder the MCP client's
    // working directory happens to have.
    let examples_dir = manifest_dir.join("examples");
    let mut examples: Vec<PathBuf> = std::fs::read_dir(&examples_dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("cln"))
                .collect()
        })
        .unwrap_or_default();
    examples.sort();
    let mut generated = String::from("&[\n");
    for example in &examples {
        generated.push_str(&format!(
            "    ({:?}, include_str!({:?})),\n",
            example
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default(),
            example.display().to_string()
        ));
        println!("cargo:rerun-if-changed={}", example.display());
    }
    generated.push(']');
    std::fs::write(out_dir.join("examples.rs"), generated).expect("write examples.rs");
    println!("cargo:rerun-if-changed={}", examples_dir.display());

    // ── 1e. Release history for the MCP `get_changelog` tool ─────────────────
    // The compiler's own recent commits, captured at build time so an
    // installed `cln` reports its history instead of whatever repository the
    // MCP client happens to run in. Empty when built outside a git checkout.
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(&manifest_dir)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
    };
    let history = git(&["log", "--no-decorate", "--format=%h %s", "-50"]).unwrap_or_default();
    std::fs::write(out_dir.join("changelog.txt"), history).expect("write changelog.txt");
    if let Some(reflog) = git(&["rev-parse", "--git-path", "logs/HEAD"]) {
        let reflog = manifest_dir.join(reflog.trim());
        println!("cargo:rerun-if-changed={}", reflog.display());
    }

    // ── 2. Typed-emission op-code hash ───────────────────────────────────────
    //
    // Primary source: foundation/spec/plugins/contracts/typed-emission-ops.toml
    // Fallback: src/plugins/typed-emission-ops.toml (vendored copy for CI)
    // Sentinel: 64 zeros when neither is present.
    let foundation_ops = manifest_dir
        .parent()
        .map(|p| p.join("foundation/spec/plugins/contracts/typed-emission-ops.toml"));
    let vendored_ops = manifest_dir.join("src/plugins/typed-emission-ops.toml");

    let ops_bytes: Option<Vec<u8>> = foundation_ops
        .as_ref()
        .and_then(|p| {
            if p.is_file() {
                std::fs::read(p).ok()
            } else {
                None
            }
        })
        .or_else(|| {
            if vendored_ops.is_file() {
                std::fs::read(&vendored_ops).ok()
            } else {
                None
            }
        });

    let ops_hash = match ops_bytes.as_ref() {
        Some(bytes) => sha256_hex(bytes),
        None => "0".repeat(64),
    };

    println!("cargo:rustc-env=EMISSION_OPS_HASH={}", ops_hash);

    // Trigger rebuild when spec TOML changes.
    if let Some(fp) = foundation_ops {
        println!("cargo:rerun-if-changed={}", fp.display());
    }
    println!("cargo:rerun-if-changed={}", vendored_ops.display());
    println!("cargo:rerun-if-changed=build.rs");
}

/// Every `.md` file under `dir`, recursively (nothing when `dir` is absent).
fn collect_markdown(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_markdown(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("md") {
            out.push(path);
        }
    }
}
