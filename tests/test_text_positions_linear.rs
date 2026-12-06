//! Text positions in characters run in linear time (decision 02 2.13).
//!
//! `length()`, `charAt()`, `charCodeAt()`, `substring()` and `indexOf()`
//! count Unicode code points. A scan that asks for every position of a text
//! must stay linear: an ASCII text maps a position to a byte in O(1), and a
//! non-ASCII text walks from the position asked last
//! (`codegen/native_stdlib/text_cache.rs`). Before the cache, every call
//! walked the text from its start, so these scans took quadratic time
//! (a 1 MB scan ran for minutes) and plugin builds had to count bytes.
//!
//! Each scan is timed at two sizes. Linear time grows about 4x when the
//! text grows 4x; quadratic time grows about 16x. Both runs must also
//! finish within a generous bound.

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

fn compile(dir: &Path, name: &str, source: &str) -> std::path::PathBuf {
    let file = dir.join(format!("{name}.cln"));
    let wasm = dir.join(format!("{name}.wasm"));
    std::fs::write(&file, source).expect("write source");
    let out = Command::new(env!("CARGO_BIN_EXE_cln"))
        .arg("compile")
        .arg(&file)
        .arg("-o")
        .arg(&wasm)
        .env("CLEAN_PLUGIN_REGISTRY_VALIDATION", "off")
        .output()
        .expect("run cln");
    assert!(
        out.status.success(),
        "{name} must compile:\n{source}\n{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    wasm
}

/// Run the program; its output lines and the wall time of the run.
fn run(wasm: &Path) -> (Vec<String>, Duration) {
    let started = Instant::now();
    let out = Command::new(env!("CARGO_BIN_EXE_wasmtime_runner"))
        .arg(wasm)
        .output()
        .expect("run wasmtime_runner");
    let elapsed = started.elapsed();
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        out.status.success(),
        "the scan must run:\n{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let body = stdout
        .split_once("--- Output ---\n")
        .map(|(_, rest)| rest)
        .unwrap_or("");
    let body = body.split("--- End Output ---").next().unwrap_or("");
    (body.lines().map(str::to_string).collect(), elapsed)
}

/// A program that doubles `seed` `doublings` times, then walks the result
/// position by position: `length()` and `charCodeAt(i)` on every step, and a
/// `substring(i, i + 1)` compared with the first character every 1024 steps.
/// It prints the length, the sum of the character codes and how many
/// sampled characters equal the first.
fn scan_program(seed: &str, doublings: u32) -> String {
    format!(
        "start:\n\
         \tstring text = \"{seed}\"\n\
         \tinteger d = 0\n\
         \twhile d < {doublings}\n\
         \t\ttext = text + text\n\
         \t\td = d + 1\n\
         \tstring first = text.charAt(0)\n\
         \tinteger sum = 0\n\
         \tinteger same = 0\n\
         \tinteger i = 0\n\
         \twhile i < text.length()\n\
         \t\tsum = sum + text.charCodeAt(i)\n\
         \t\tif i % 1024 == 0\n\
         \t\t\tif text.substring(i, i + 1) == first\n\
         \t\t\t\tsame = same + 1\n\
         \t\ti = i + 1\n\
         \tprint(text.length())\n\
         \tprint(sum)\n\
         \tprint(same)\n"
    )
}

/// The expected output of `scan_program`, computed in Rust.
fn expected(seed: &str, doublings: u32) -> Vec<String> {
    let text = seed.repeat(1 << doublings);
    let chars: Vec<char> = text.chars().collect();
    let sum: u64 = chars.iter().map(|&c| c as u64).sum();
    let same = (0..chars.len())
        .step_by(1024)
        .filter(|&i| chars[i] == chars[0])
        .count();
    vec![chars.len().to_string(), sum.to_string(), same.to_string()]
}

/// Scan a text of `doublings - 2` and of `doublings` doublings (4x the
/// size) and check the results and that the time grew linearly.
fn assert_linear_scan(name: &str, seed: &str, doublings: u32, bound: Duration) {
    let dir = tempfile::tempdir().expect("tempdir");
    let small = compile(
        dir.path(),
        &format!("{name}_small"),
        &scan_program(seed, doublings - 2),
    );
    let large = compile(
        dir.path(),
        &format!("{name}_large"),
        &scan_program(seed, doublings),
    );

    let (small_lines, small_time) = run(&small);
    assert_eq!(
        small_lines,
        expected(seed, doublings - 2),
        "{name}: small scan"
    );
    let (large_lines, large_time) = run(&large);
    assert_eq!(large_lines, expected(seed, doublings), "{name}: large scan");

    assert!(
        large_time < bound,
        "{name}: scanning {} bytes took {large_time:?} (bound {bound:?})",
        seed.len() << doublings
    );
    // Process start and module compilation are a fixed cost on top of the
    // scan, which only makes the ratio smaller for a linear scan. A
    // quadratic scan grows ~16x.
    let ratio = large_time.as_secs_f64() / small_time.as_secs_f64().max(0.001);
    assert!(
        ratio < 9.0,
        "{name}: 4x the text took {ratio:.1}x the time ({small_time:?} -> {large_time:?}): \
         the scan is not linear"
    );
}

#[test]
fn ascii_scan_of_one_megabyte_is_linear() {
    // 16 bytes doubled 16 times: 1 MB of ASCII.
    assert_linear_scan("ascii", "abcdefghijklmnop", 16, Duration::from_secs(60));
}

#[test]
fn non_ascii_scan_of_one_hundred_kilobytes_is_linear() {
    // 26 bytes (17 characters of 1 to 4 bytes) doubled 12 times: 104 KB.
    assert_linear_scan(
        "non_ascii",
        "aé€😀bcdéfghij€klm",
        12,
        Duration::from_secs(60),
    );
}

/// Walking a non-ASCII text from its end to its start is linear too (the
/// checkpoint walks back).
#[test]
fn non_ascii_reverse_scan_is_linear() {
    let program = |doublings: u32| {
        format!(
            "start:\n\
             \tstring text = \"aé€😀bcdéfghij€klm\"\n\
             \tinteger d = 0\n\
             \twhile d < {doublings}\n\
             \t\ttext = text + text\n\
             \t\td = d + 1\n\
             \tinteger sum = 0\n\
             \tinteger i = text.length() - 1\n\
             \twhile i >= 0\n\
             \t\tsum = sum + text.charCodeAt(i)\n\
             \t\ti = i - 1\n\
             \tprint(sum)\n"
        )
    };
    let dir = tempfile::tempdir().expect("tempdir");
    let small = compile(dir.path(), "reverse_small", &program(10));
    let large = compile(dir.path(), "reverse_large", &program(12));
    let (small_lines, small_time) = run(&small);
    let (large_lines, large_time) = run(&large);
    let sum = |doublings: u32| -> String {
        "aé€😀bcdéfghij€klm"
            .repeat(1 << doublings)
            .chars()
            .map(|c| c as u64)
            .sum::<u64>()
            .to_string()
    };
    assert_eq!(small_lines, vec![sum(10)]);
    assert_eq!(large_lines, vec![sum(12)]);
    assert!(
        large_time < Duration::from_secs(60),
        "reverse scan took {large_time:?}"
    );
    let ratio = large_time.as_secs_f64() / small_time.as_secs_f64().max(0.001);
    assert!(
        ratio < 9.0,
        "reverse scan: 4x the text took {ratio:.1}x the time ({small_time:?} -> {large_time:?})"
    );
}
