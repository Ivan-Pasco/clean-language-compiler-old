//! `cln dev-queue`.

use crate::cli::args::DevQueueCommands;

pub(crate) fn handle_dev_queue(
    cmd: DevQueueCommands,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    use clean_language_compiler::telemetry::dev_queue;
    match cmd {
        DevQueueCommands::Count => {
            println!("{}", dev_queue::count());
        }
        DevQueueCommands::List { full } => {
            let mut entries = dev_queue::load();
            // Newest first by last_seen_at
            entries.sort_by(|a, b| b.last_seen_at.cmp(&a.last_seen_at));
            if json {
                println!("{}", serde_json::to_string_pretty(&entries)?);
                return Ok(());
            }
            if entries.is_empty() {
                println!("Dev queue is empty.");
                return Ok(());
            }
            println!(
                "{:<16}  {:<8}  {:>5}  {:<19}  message",
                "fingerprint", "code", "×", "last seen (UTC)"
            );
            println!("{}", "-".repeat(96));
            for e in &entries {
                let msg = if full {
                    e.message.clone()
                } else {
                    clean_language_compiler::error::truncate_chars(
                        &e.message.replace('\n', " "),
                        80,
                    )
                };
                let ts = e.last_seen_at.trim_end_matches('Z').replace('T', " ");
                println!(
                    "{:<16}  {:<8}  {:>5}  {:<19}  {}",
                    e.fingerprint, e.error_code, e.occurrences, ts, msg
                );
            }
            println!();
            println!(
                "{} distinct error(s) in dev queue. Show one: `cln dev-queue show <prefix>`",
                entries.len()
            );
        }
        DevQueueCommands::Show { fingerprint } => {
            let entries = dev_queue::load();
            let matches: Vec<_> = entries
                .iter()
                .filter(|e| e.fingerprint.starts_with(&fingerprint))
                .collect();
            match matches.len() {
                0 => {
                    eprintln!("error: no entry matching prefix '{}'", fingerprint);
                    std::process::exit(1);
                }
                1 if json => {
                    println!("{}", serde_json::to_string_pretty(matches[0])?);
                }
                1 => {
                    let e = matches[0];
                    println!("Fingerprint:     {}", e.fingerprint);
                    println!("Error code:      {}", e.error_code);
                    println!("Component:       {}", e.component);
                    println!("Occurrences:     {}", e.occurrences);
                    println!("First seen:      {}", e.first_seen_at);
                    println!("Last seen:       {}", e.last_seen_at);
                    println!("Compiler:        {}", e.compiler_version);
                    println!("Dev reason:      {}", e.dev_reason);
                    if let Some(ref f) = e.file_context {
                        println!("Source:          {}", f);
                    }
                    println!();
                    println!("Message:");
                    println!("{}", e.message);
                }
                n => {
                    eprintln!("error: prefix '{}' matches {} entries:", fingerprint, n);
                    for e in &matches {
                        eprintln!("  {}  {}  ×{}", e.fingerprint, e.error_code, e.occurrences);
                    }
                    std::process::exit(1);
                }
            }
        }
        DevQueueCommands::Clear { fingerprint } => match dev_queue::clear_by_prefix(&fingerprint) {
            Ok(true) => println!("Removed entry matching '{}'.", fingerprint),
            Ok(false) => {
                eprintln!("error: no entry matching '{}'", fingerprint);
                std::process::exit(1);
            }
            Err(e) => {
                eprintln!("error: {}", e);
                std::process::exit(1);
            }
        },
        DevQueueCommands::ClearAll => match dev_queue::clear_all() {
            Ok(n) => println!("Cleared {} entries from dev queue.", n),
            Err(e) => {
                eprintln!("error: {}", e);
                std::process::exit(1);
            }
        },
    }
    Ok(())
}
