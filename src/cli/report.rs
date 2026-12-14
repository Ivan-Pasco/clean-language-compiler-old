//! `cln report`: draft a GitHub issue for a compiler bug.

use crate::cli::output::OutputConfig;

pub(crate) fn handle_report(
    error: Option<String>,
    code: Option<String>,
    description: Option<String>,
    component: &str,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    use clean_language_compiler::telemetry::{self, IssueDraft};

    let error_code = error.unwrap_or_else(|| "USR001".to_string());
    let message = description.unwrap_or_else(|| "Manually reported error".to_string());

    let mut body = format!(
        "{}\n\nError {}: {}\n",
        telemetry::environment_section(),
        error_code,
        message
    );
    if let Some(repro) = &code {
        body.push_str(&format!(
            "\nMinimal reproduction:\n```clean\n{repro}\n```\n"
        ));
    }
    let draft = IssueDraft::new(
        component,
        format!(
            "{}: {}",
            error_code,
            clean_language_compiler::error::truncate_chars(&message, 80)
        ),
        body,
    );

    // Inside the component's own source tree the report also goes to the
    // local dev queue (override with CLEEN_TELEMETRY_FORCE=publish).
    let recorded = telemetry::record_in_dev_queue(draft.component, &error_code, &message, None);

    if output_config.json_mode {
        let json = serde_json::json!({
            "recorded_in_dev_queue": recorded.is_some(),
            "fingerprint": recorded.as_ref().map(|(_, o)| o.fingerprint.clone()),
            "repo": draft.repo(),
            "title": draft.title,
            "body": draft.body,
            "gh_command": draft.gh_command(),
        });
        println!("{}", serde_json::to_string_pretty(&json)?);
        return Ok(());
    }

    if let Some((ctx, outcome)) = &recorded {
        println!(
            "Recorded in the local dev queue: {} \u{00d7}{} (fingerprint {})\nReason: {}\nView: cln dev-queue list",
            error_code,
            outcome.occurrences,
            outcome.fingerprint,
            ctx.reason().unwrap_or("dev"),
        );
        println!();
    }
    println!(
        "Nothing was sent anywhere. File the bug in {} with:",
        draft.repo()
    );
    println!();
    println!("{}", draft.gh_command());
    Ok(())
}
