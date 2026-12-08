//! `validator Name:` blocks become classes (foundation/docs/libraries/validator.md).
//!
//! The validator is plain Clean compiled into the program: each block turns
//! into a class `Name` whose `check(input)` and `checkField(field, value)`
//! return a `ValidationResult`. The classes are written as Clean source,
//! parsed, and added to the program before the HIR is built, so they go
//! through the same checks as any other class. The shared part — the
//! `ValidationResult` and `ValidationError` classes, the capabilities
//! `Check` and `CheckInput`, and the helper class `__Validator` — is added
//! once per file that declares a block.
//!
//! Every generated class has four more public methods whose names users
//! cannot write (`__fieldNames`, `__checkInto`, `__checkField`,
//! `__checkInput`); `extends:` and `rules:` reach another rule set through
//! them, so a rule set of an imported file works too.

use std::collections::HashMap;

use crate::ast::{
    MessagePart, Program, SourceLocation, Statement, ValidatorBlock, ValidatorRule, ValidatorValue,
};
use crate::error::CompilerError;

/// File marker of the generated code.
pub const GENERATED_FILE: &str = "<plugin:validator>";

/// One message per pattern name (decision VAL-25), in the words that follow
/// the field name.
pub const PATTERN_MESSAGES: [(&str, &str); 14] = [
    ("email", "must be a valid email address"),
    ("url", "must be a valid URL"),
    ("uuid", "must be a valid UUID"),
    ("phone", "must be a valid phone number"),
    ("date", "must be a date in YYYY-MM-DD format"),
    ("time", "must be a time in HH:MM or HH:MM:SS format"),
    ("integer", "must contain only digits"),
    ("number", "must be a number"),
    ("alpha", "must contain only letters"),
    ("alphanumeric", "must contain only letters and digits"),
    ("numeric", "must contain only digits"),
    (
        "slug",
        "must contain only lowercase letters, digits, and hyphens",
    ),
    ("ipv4", "must be a valid IPv4 address"),
    ("hexColor", "must be a hex color like #RGB or #RRGGBB"),
];

/// The classes, capabilities and helpers every file with a block gets.
const PRELUDE: &str = r#"can Check:
	boolean check(any value)

can CheckInput:
	list<ValidationError> checkInput(pairs<string, any> data)

class ValidationError
	public:
		string field
		string rule
		string message

class ValidationResult
	public:
		boolean ok
		pairs<string, any>? value
		list<ValidationError> errors
		ValidationError? firstError

	functions:
		public:
			list<ValidationError> errorsFor(string field)
				list<ValidationError> found = []
				iterate problem in errors
					if problem.field == field
						found.add(problem)
				return found

class __ValidatorRun
	public:
		list<ValidationError> errors
		pairs<string, any> checked

	functions:
		public:
			void fail(string field, string rule, string message)
				errors.add(ValidationError(field, rule, message))

			void failAll(list<ValidationError> more)
				iterate problem in more
					errors.add(problem)

			void put(string key, any value)
				checked[key] = value

class __Validator
	functions:
		public:
			ValidationResult result(pairs<string, any> checked, list<ValidationError> errors)
				if errors.length() == 0
					return ValidationResult(true, checked, errors, none)
				return ValidationResult(false, none, errors, errors[0])

			any valueAt(pairs<string, any> data, string key)
				if data.has(key)
					return data[key]
				return none

			boolean absent(any value)
				string kind = value.typeName()
				if kind == "none"
					return true
				if kind == "string"
					string text = value.asString() onError ""
					return text == ""
				return false

			any trimmed(any value)
				if value.typeName() == "string"
					string text = value.asString() onError ""
					return text.trim()
				return value

			boolean hasType(any value, string kind)
				string actual = value.typeName()
				if kind == "string" or kind == "list" or kind == "pairs" or kind == "boolean"
					if actual == kind
						return true
				if kind == "number" and (actual == "number" or actual == "integer")
					return true
				if kind == "integer" and (actual == "number" or actual == "integer")
					integer first = value.asInteger() onError -1
					integer second = value.asInteger() onError -2
					return first != -1 or second != -2
				if actual != "string"
					return false
				string text = value.asString() onError ""
				if kind == "integer"
					integer first = text.toInteger() onError -1
					integer second = text.toInteger() onError -2
					return first != -1 or second != -2
				if kind == "number"
					number first = text.toNumber() onError -1.0
					number second = text.toNumber() onError -2.0
					return first != -1.0 or second != -2.0
				if kind == "boolean"
					return text == "true" or text == "false"
				return false

			any converted(any value, string kind)
				string actual = value.typeName()
				if kind == "integer" and actual == "number"
					integer whole = value.asInteger() onError 0
					return whole
				if actual != "string"
					return value
				string text = value.asString() onError ""
				if kind == "integer"
					integer whole = text.toInteger() onError 0
					return whole
				if kind == "number"
					number amount = text.toNumber() onError 0.0
					return amount
				if kind == "boolean"
					return text == "true"
				return value

			boolean isNumber(any value)
				string kind = value.typeName()
				return kind == "integer" or kind == "number"

			number numberOf(any value)
				number amount = value.asNumber() onError 0.0
				return amount

			boolean isText(any value)
				return value.typeName() == "string"

			string textOf(any value)
				string text = value.asString() onError ""
				return text

			boolean same(any first, any second)
				if __Validator.isNumber(first) and __Validator.isNumber(second)
					return __Validator.numberOf(first) == __Validator.numberOf(second)
				string firstText = json.dataToText(first)
				string secondText = json.dataToText(second)
				return first.typeName() == second.typeName() and firstText == secondText

			string text(any value)
				if value.typeName() == "string"
					string plain = value.asString() onError ""
					return plain
				return json.dataToText(value)

			string nestedPath(string label, string field)
				if field == ""
					return label
				return label + "." + field

			pairs<string, any> pairsOf(any value)
				pairs<string, any> copy = value.asPairs() onError {}
				return copy

			list<any> listOf(any value)
				list<any> copy = value.asList() onError []
				return copy
"#;

fn error(
    code: &'static str,
    message: String,
    help: &str,
    location: &SourceLocation,
) -> CompilerError {
    CompilerError::semantic_error_with_code(
        message,
        Some(help.to_string()),
        Some(location.clone()),
        code,
    )
}

/// A Clean text literal holding `text` exactly.
fn literal(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

/// The text a quoted rule value stands for (its escapes resolved).
fn unescape(raw: &str) -> String {
    let mut out = String::new();
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// A rule value as shown in a message (`{min}`, `{values}`).
fn shown(value: &ValidatorValue) -> String {
    match value {
        ValidatorValue::Text(t) => unescape(t),
        ValidatorValue::Integer(n) => n.to_string(),
        ValidatorValue::Number(n) => n.to_string(),
        ValidatorValue::Boolean(b) => b.to_string(),
        ValidatorValue::Name(n) => n.clone(),
    }
}

/// A rule value as a Clean expression of type `any`'s content.
fn value_code(value: &ValidatorValue) -> String {
    match value {
        ValidatorValue::Text(t) => literal(&unescape(t)),
        ValidatorValue::Integer(n) => n.to_string(),
        ValidatorValue::Number(n) => number_code(*n),
        ValidatorValue::Boolean(b) => b.to_string(),
        ValidatorValue::Name(n) => n.clone(),
    }
}

fn number_code(n: f64) -> String {
    let text = n.to_string();
    if text.contains('.') || text.contains('e') {
        text
    } else {
        format!("{text}.0")
    }
}

fn as_number(value: &ValidatorValue) -> f64 {
    match value {
        ValidatorValue::Integer(n) => *n as f64,
        ValidatorValue::Number(n) => *n,
        _ => 0.0,
    }
}

fn text_value(rule: &ValidatorRule) -> String {
    match rule.values.first() {
        Some(ValidatorValue::Text(t)) => unescape(t),
        Some(other) => shown(other),
        None => String::new(),
    }
}

fn name_value(rule: &ValidatorRule) -> String {
    match rule.values.first() {
        Some(ValidatorValue::Name(n)) => n.clone(),
        _ => String::new(),
    }
}

/// The default message of a rule, with its placeholders (§4.6, VAL-25).
fn default_message(rule: &ValidatorRule) -> String {
    let words = match rule.name.as_str() {
        "required" | "requiredIf" => "is required".to_string(),
        "type" => match name_value(rule).as_str() {
            "string" => "must be a string",
            "integer" => "must be a whole number",
            "number" => "must be a number",
            "boolean" => "must be true or false",
            "list" => "must be a list",
            _ => "must be an object",
        }
        .to_string(),
        "allowedValues" => "must be one of: {values}".to_string(),
        "match" => {
            let pattern = text_value(rule);
            PATTERN_MESSAGES
                .iter()
                .find(|(p, _)| *p == pattern)
                .map(|(_, m)| m.to_string())
                .unwrap_or_else(|| "must be a valid {pattern}".to_string())
        }
        "min" => "must be at least {min}".to_string(),
        "max" => "must be at most {max}".to_string(),
        "minLength" => "must be at least {min} characters".to_string(),
        "maxLength" => "must be at most {max} characters".to_string(),
        "sameAs" => "must match {other}".to_string(),
        _ => "is not valid".to_string(),
    };
    format!("{{field}} {words}")
}

/// The message parts of a default message (its words never hold escapes).
fn template_parts(template: &str) -> Vec<MessagePart> {
    let mut parts = Vec::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        if open > 0 {
            parts.push(MessagePart::Text(rest[..open].to_string()));
        }
        let close = rest[open..]
            .find('}')
            .map(|c| c + open)
            .unwrap_or(rest.len() - 1);
        parts.push(MessagePart::Placeholder(rest[open + 1..close].to_string()));
        rest = &rest[close + 1..];
    }
    if !rest.is_empty() {
        parts.push(MessagePart::Text(rest.to_string()));
    }
    parts
}

/// The Clean expression of a rule's message: text joined with the label
/// and the value at run time, the rule's own values written in.
fn message_code(rule: &ValidatorRule, value_var: &str, label_var: &str) -> String {
    let parts = rule
        .message
        .clone()
        .unwrap_or_else(|| template_parts(&default_message(rule)));
    let mut pieces: Vec<String> = Vec::new();
    let mut text = String::new();
    let flush = |text: &mut String, pieces: &mut Vec<String>| {
        if !text.is_empty() {
            pieces.push(literal(text));
            text.clear();
        }
    };
    for part in &parts {
        match part {
            MessagePart::Text(t) => text.push_str(t),
            MessagePart::Placeholder(name) => match name.as_str() {
                "field" => {
                    flush(&mut text, &mut pieces);
                    pieces.push(label_var.to_string());
                }
                "value" => {
                    flush(&mut text, &mut pieces);
                    pieces.push(format!("__Validator.text({value_var})"));
                }
                "min" | "max" | "pattern" | "other" => {
                    text.push_str(&rule.values.first().map(shown).unwrap_or_default())
                }
                "values" => {
                    text.push_str(&rule.values.iter().map(shown).collect::<Vec<_>>().join(", "))
                }
                _ => {}
            },
        }
    }
    flush(&mut text, &mut pieces);
    if pieces.is_empty() {
        return "\"\"".to_string();
    }
    pieces.join(" + ")
}

/// Writes indented Clean lines and hands out fresh local names.
struct Writer {
    out: String,
    counter: usize,
}

impl Writer {
    fn line(&mut self, level: usize, text: &str) {
        for _ in 0..level {
            self.out.push('\t');
        }
        self.out.push_str(text);
        self.out.push('\n');
    }

    fn fresh(&mut self, stem: &str) -> String {
        self.counter += 1;
        format!("{stem}{}", self.counter)
    }
}

/// The checks of one value (a field's, or a list element's): `v` holds the
/// value and is updated with the trimmed / converted / checked value.
fn value_checks(w: &mut Writer, level: usize, rules: &[ValidatorRule], v: &str, label: &str) {
    let find = |name: &str| rules.iter().find(|r| r.name == name);
    let add_error = |w: &mut Writer, level: usize, rule: &ValidatorRule| {
        let message = message_code(rule, v, label);
        w.line(
            level,
            &format!("run.fail({label}, \"{}\", {message})", rule.name),
        );
    };
    if find("trim").is_some() {
        w.line(level, &format!("{v} = __Validator.trimmed({v})"));
    }
    let present = w.fresh("present");
    w.line(
        level,
        &format!("boolean {present} = not __Validator.absent({v})"),
    );
    let absent_rules: Vec<&ValidatorRule> = rules
        .iter()
        .filter(|r| matches!(r.name.as_str(), "default" | "required" | "requiredIf"))
        .collect();
    if !absent_rules.is_empty() {
        w.line(level, &format!("if not {present}"));
        for rule in absent_rules {
            match rule.name.as_str() {
                "default" => w.line(level + 1, &format!("{v} = {}", value_code(&rule.values[0]))),
                "required" => add_error(w, level + 1, rule),
                _ => {
                    let other = text_value(rule);
                    w.line(
                        level + 1,
                        &format!(
                            "if whole and __Validator.same(__Validator.valueAt(data, {}), {})",
                            literal(&other),
                            value_code(&rule.values[1])
                        ),
                    );
                    add_error(w, level + 2, rule);
                }
            }
        }
    }
    let other_rules: Vec<&ValidatorRule> = rules
        .iter()
        .filter(|r| {
            !matches!(
                r.name.as_str(),
                "default" | "required" | "requiredIf" | "trim" | "type"
            )
        })
        .collect();
    let type_rule = find("type");
    if type_rule.is_none() && other_rules.is_empty() {
        return;
    }
    w.line(level, &format!("if {present}"));
    let mut level = level + 1;
    if let Some(type_rule) = type_rule {
        let kind = name_value(type_rule);
        w.line(
            level,
            &format!("if not __Validator.hasType({v}, \"{kind}\")"),
        );
        add_error(w, level + 1, type_rule);
        if other_rules.is_empty() {
            w.line(level, "else");
            w.line(
                level + 1,
                &format!("{v} = __Validator.converted({v}, \"{kind}\")"),
            );
            return;
        }
        w.line(level, "else");
        level += 1;
        w.line(
            level,
            &format!("{v} = __Validator.converted({v}, \"{kind}\")"),
        );
    }
    for rule in other_rules {
        match rule.name.as_str() {
            "allowedValues" => {
                let tests: Vec<String> = rule
                    .values
                    .iter()
                    .map(|value| format!("__Validator.same({v}, {})", value_code(value)))
                    .collect();
                w.line(level, &format!("if not ({})", tests.join(" or ")));
                add_error(w, level + 1, rule);
            }
            "match" => {
                w.line(
                    level,
                    &format!(
                        "if __Validator.isText({v}) and not __Validator.textOf({v}).matches({})",
                        literal(&text_value(rule))
                    ),
                );
                add_error(w, level + 1, rule);
            }
            "min" | "max" => {
                let op = if rule.name == "min" { "<" } else { ">" };
                w.line(
                    level,
                    &format!(
                        "if __Validator.isNumber({v}) and __Validator.numberOf({v}) {op} {}",
                        number_code(as_number(&rule.values[0]))
                    ),
                );
                add_error(w, level + 1, rule);
            }
            "minLength" | "maxLength" => {
                let op = if rule.name == "minLength" { "<" } else { ">" };
                w.line(
                    level,
                    &format!(
                        "if __Validator.isText({v}) and __Validator.textOf({v}).length() {op} {}",
                        shown(&rule.values[0])
                    ),
                );
                add_error(w, level + 1, rule);
            }
            "sameAs" => {
                w.line(
                    level,
                    &format!(
                        "if whole and not __Validator.same({v}, __Validator.valueAt(run.checked, {}))",
                        literal(&text_value(rule))
                    ),
                );
                add_error(w, level + 1, rule);
            }
            "custom" => {
                let checker = w.fresh("checker");
                w.line(level, &format!("Check {checker} = {}()", name_value(rule)));
                w.line(level, &format!("if not {checker}.check({v})"));
                add_error(w, level + 1, rule);
            }
            "rules" => {
                let inner = w.fresh("inner");
                w.line(
                    level,
                    &format!(
                        "__ValidatorRun {inner} = {}.__checkInto(__Validator.pairsOf({v}), {label} + \".\")",
                        name_value(rule)
                    ),
                );
                w.line(level, &format!("run.failAll({inner}.errors)"));
                // The nested rule set's own whole-input check, its paths
                // under the field's.
                let whole = w.fresh("whole");
                let problem = w.fresh("problem");
                w.line(
                    level,
                    &format!(
                        "list<ValidationError> {whole} = {}.__checkInput(__Validator.pairsOf({v}))",
                        name_value(rule)
                    ),
                );
                w.line(level, &format!("iterate {problem} in {whole}"));
                w.line(
                    level + 1,
                    &format!(
                        "run.fail(__Validator.nestedPath({label}, {problem}.field), {problem}.rule, {problem}.message)"
                    ),
                );
                w.line(level, &format!("{v} = {inner}.checked"));
            }
            "items" => {
                let items = w.fresh("items");
                let index = w.fresh("index");
                let element = w.fresh("element");
                let item_label = w.fresh("label");
                let item = w.fresh("value");
                w.line(level, &format!("list<any> {items} = []"));
                w.line(level, &format!("integer {index} = 0"));
                w.line(
                    level,
                    &format!("iterate {element} in __Validator.listOf({v})"),
                );
                let position = w.fresh("position");
                w.line(
                    level + 1,
                    &format!("string {position} = {index}.toString()"),
                );
                w.line(
                    level + 1,
                    &format!("string {item_label} = {label} + \"[\" + {position} + \"]\""),
                );
                w.line(level + 1, &format!("any {item} = {element}"));
                value_checks(w, level + 1, &rule.items, &item, &item_label);
                w.line(level + 1, &format!("{items}.add({item})"));
                w.line(level + 1, &format!("{index} = {index} + 1"));
                w.line(level, &format!("{v} = {items}"));
            }
            _ => {}
        }
    }
}

/// The class of one block.
fn block_class(w: &mut Writer, block: &ValidatorBlock) {
    let name = &block.name;
    let parent = block.extends.as_ref().map(|(p, _)| p.as_str());
    w.line(0, &format!("class {name}"));
    w.line(1, "functions:");
    w.line(2, "public:");
    // check(input)
    w.line(3, "ValidationResult check(pairs<string, any> data)");
    w.line(
        4,
        &format!("__ValidatorRun run = {name}.__checkInto(data, \"\")"),
    );
    w.line(
        4,
        &format!("list<ValidationError> more = {name}.__checkInput(data)"),
    );
    w.line(4, "run.failAll(more)");
    w.line(4, "return __Validator.result(run.checked, run.errors)");
    w.line(0, "");
    // checkField(field, value)
    w.line(3, "ValidationResult checkField(string field, any value)");
    w.line(4, "__ValidatorRun run = __ValidatorRun([], {})");
    w.line(4, "pairs<string, any> nothing = {}");
    w.line(
        4,
        &format!("boolean known = {name}.__checkField(field, value, nothing, run, field, false)"),
    );
    w.line(4, "if not known");
    w.line(
        5,
        &format!(
            "run.fail(field, \"field\", field + {})",
            literal(&format!(" is not a field of {name}"))
        ),
    );
    w.line(4, "return __Validator.result(run.checked, run.errors)");
    w.line(0, "");
    // __fieldNames()
    w.line(3, "list<string> __fieldNames()");
    match parent {
        Some(parent) => w.line(4, &format!("list<string> names = {parent}.__fieldNames()")),
        None => w.line(4, "list<string> names = []"),
    }
    for field in &block.fields {
        let quoted = literal(&field.name);
        if parent.is_some() {
            w.line(4, &format!("if not names.contains({quoted})"));
            w.line(5, &format!("names.add({quoted})"));
        } else {
            w.line(4, &format!("names.add({quoted})"));
        }
    }
    w.line(4, "return names");
    w.line(0, "");
    // __checkInto(data, prefix, errors)
    w.line(
        3,
        "__ValidatorRun __checkInto(pairs<string, any> data, string prefix)",
    );
    w.line(
        4,
        "__ValidatorRun run = __ValidatorRun([], __Validator.pairsOf(data))",
    );
    w.line(4, &format!("iterate name in {name}.__fieldNames()"));
    w.line(5, "any value = __Validator.valueAt(data, name)");
    w.line(
        5,
        &format!(
            "boolean known = {name}.__checkField(name, value, data, run, prefix + name, true)"
        ),
    );
    w.line(4, "return run");
    w.line(0, "");
    // __checkField(...)
    w.line(
        3,
        "boolean __checkField(string name, any value, pairs<string, any> data, __ValidatorRun run, string label, boolean whole)",
    );
    for field in &block.fields {
        w.line(4, &format!("if name == {}", literal(&field.name)));
        let v = w.fresh("value");
        w.line(5, &format!("any {v} = value"));
        value_checks(w, 5, &field.rules, &v, "label");
        w.line(5, &format!("if {v}.typeName() != \"none\""));
        w.line(6, &format!("run.put(name, {v})"));
        w.line(5, "return true");
    }
    match parent {
        Some(parent) => w.line(
            4,
            &format!("return {parent}.__checkField(name, value, data, run, label, whole)"),
        ),
        None => w.line(4, "return false"),
    }
    w.line(0, "");
    // __checkInput(data)
    w.line(
        3,
        "list<ValidationError> __checkInput(pairs<string, any> data)",
    );
    match parent {
        Some(parent) => w.line(
            4,
            &format!("list<ValidationError> problems = {parent}.__checkInput(data)"),
        ),
        None => w.line(4, "list<ValidationError> problems = []"),
    }
    if let Some((check, _)) = &block.check {
        w.line(4, &format!("CheckInput checker = {check}()"));
        w.line(4, "list<ValidationError> found = checker.checkInput(data)");
        w.line(4, "iterate problem in found");
        w.line(5, "problems.add(problem)");
    }
    w.line(4, "return problems");
    w.line(0, "");
}

/// The Clean source of the prelude and the classes of `blocks`.
pub fn generate(blocks: &[&ValidatorBlock]) -> String {
    let mut w = Writer {
        out: String::from(PRELUDE),
        counter: 0,
    };
    w.line(0, "");
    for block in blocks {
        block_class(&mut w, block);
    }
    w.out
}

/// Every rule list of a field, its `items:` rules included.
fn each_rule<'a>(rules: &'a [ValidatorRule], f: &mut dyn FnMut(&'a ValidatorRule, bool)) {
    for rule in rules {
        f(rule, false);
        each_rule_in_items(&rule.items, f);
    }
}

fn each_rule_in_items<'a>(rules: &'a [ValidatorRule], f: &mut dyn FnMut(&'a ValidatorRule, bool)) {
    for rule in rules {
        f(rule, true);
        each_rule_in_items(&rule.items, f);
    }
}

/// The checks that need the rest of the file: names of classes and blocks,
/// `extends:` chains, the fields `sameAs:` and `requiredIf:` name.
fn check_references(
    program: &Program,
    blocks: &[&ValidatorBlock],
) -> Result<HashMap<String, Vec<String>>, CompilerError> {
    let block_of = |name: &str| blocks.iter().find(|b| b.name == name).copied();
    let class_of = |name: &str| program.classes.iter().find(|c| c.name == name);
    // A name the file does not declare may come from an imported file; a
    // file without imports has nowhere else to find it.
    let elsewhere = !program.imports.is_empty();
    let mut fields: HashMap<String, Vec<String>> = HashMap::new();
    for (i, block) in blocks.iter().enumerate() {
        if blocks[..i].iter().any(|b| b.name == block.name)
            || class_of(&block.name).is_some()
            || matches!(
                block.name.as_str(),
                "ValidationResult" | "ValidationError" | "Check" | "CheckInput"
            )
        {
            return Err(error(
                "SEM003",
                format!("`{}` is already declared in this file", block.name),
                "A validator block is a class: give it a name no other class or block has",
                &block.location,
            ));
        }
        if let Some((parent, at)) = &block.extends {
            match block_of(parent) {
                Some(_) => {
                    // A chain of extends: never comes back to its own block.
                    let mut seen = vec![block.name.clone()];
                    let mut next = Some(parent.clone());
                    while let Some(name) = next {
                        if seen.contains(&name) {
                            return Err(error(
                                "VAL009",
                                format!(
                                    "the extends: chain of {} comes back to {name}",
                                    block.name
                                ),
                                "Remove one `extends:` line from the chain",
                                at,
                            ));
                        }
                        seen.push(name.clone());
                        next =
                            block_of(&name).and_then(|b| b.extends.as_ref().map(|e| e.0.clone()));
                    }
                }
                None if class_of(parent).is_some() || !elsewhere => {
                    return Err(error(
                        "VAL009",
                        format!("extends: {parent} names no validator block"),
                        "extends: names another `validator` block",
                        at,
                    ))
                }
                None => {}
            }
        }
        if let Some((check, at)) = &block.check {
            match class_of(check) {
                Some(class) if !class.capabilities.iter().any(|c| c == "CheckInput") => {
                    return Err(error(
                        "VAL006",
                        format!("check: {check} does not claim the capability CheckInput"),
                        &format!("Write `class {check} can CheckInput` with `list<ValidationError> checkInput(pairs<string, any> data)`"),
                        at,
                    ))
                }
                None if !elsewhere => {
                    return Err(error(
                        "VAL006",
                        format!("check: {check} names no class"),
                        "check: names a class with the capability CheckInput",
                        at,
                    ))
                }
                _ => {}
            }
        }
        // Field names known at compile time (the parent's first).
        let mut known: Option<Vec<String>> = Some(Vec::new());
        let mut chain = Vec::new();
        let mut cursor = Some(*block);
        while let Some(b) = cursor {
            chain.push(b);
            cursor = match &b.extends {
                Some((p, _)) => match block_of(p) {
                    Some(parent) => Some(parent),
                    None => {
                        known = None;
                        None
                    }
                },
                None => None,
            };
        }
        if let Some(names) = known.as_mut() {
            for b in chain.iter().rev() {
                for field in &b.fields {
                    if !names.contains(&field.name) {
                        names.push(field.name.clone());
                    }
                }
            }
        }
        for field in &block.fields {
            let mut failure: Option<CompilerError> = None;
            each_rule(&field.rules, &mut |rule, in_items| {
                if failure.is_some() {
                    return;
                }
                let target = match rule.values.first() {
                    Some(ValidatorValue::Name(n)) => n.clone(),
                    Some(ValidatorValue::Text(t)) => unescape(t),
                    _ => String::new(),
                };
                match rule.name.as_str() {
                    "custom" => match class_of(&target) {
                        Some(class) if !class.capabilities.iter().any(|c| c == "Check") => {
                            failure = Some(error(
                                "VAL004",
                                format!("custom: {target} does not claim the capability Check"),
                                &format!("Write `class {target} can Check` with `boolean check(any value)`"),
                                &rule.location,
                            ))
                        }
                        None if !elsewhere => {
                            failure = Some(error(
                                "VAL004",
                                format!("custom: {target} names no class"),
                                "custom: names a class with the capability Check",
                                &rule.location,
                            ))
                        }
                        _ => {}
                    },
                    "rules" => {
                        if block_of(&target).is_none() && (class_of(&target).is_some() || !elsewhere)
                        {
                            failure = Some(error(
                                "VAL007",
                                format!("rules: {target} names no validator block"),
                                "rules: names another `validator` block",
                                &rule.location,
                            ))
                        }
                    }
                    "sameAs" | "requiredIf" if in_items => {
                        failure = Some(error(
                            "VAL008",
                            format!("`{}:` compares with another field, which an element under items: does not have", rule.name),
                            "Use it on a field of the block",
                            &rule.location,
                        ))
                    }
                    // The other field may be one the block does not name:
                    // it is read from the input.
                    "sameAs" | "requiredIf" if target == field.name => {
                        failure = Some(error(
                            "VAL002",
                            format!("`{}:` on {target} names the field itself", rule.name),
                            "Name another field of the input",
                            &rule.location,
                        ))
                    }
                    _ => {}
                }
            });
            if let Some(failure) = failure {
                return Err(failure);
            }
        }
        if let Some(names) = known {
            fields.insert(block.name.clone(), names);
        }
    }
    Ok(fields)
}

/// Turn the `validator` blocks of `program` into classes. Returns the field
/// names of each block, where they are known at compile time.
pub fn expand(program: &mut Program) -> Result<HashMap<String, Vec<String>>, CompilerError> {
    let blocks: Vec<ValidatorBlock> = program
        .statements
        .iter()
        .filter_map(|s| match s {
            Statement::ValidatorDeclaration { block, .. } => Some(block.clone()),
            _ => None,
        })
        .collect();
    if blocks.is_empty() {
        // A file without a block may still use the shared declarations: a
        // check class in a file of its own, a function that takes a
        // ValidationResult.
        if uses_shared_declarations(program) {
            let generated = parse_generated(&generate(&[]))?;
            add_generated(program, generated);
        }
        return Ok(HashMap::new());
    }
    let refs: Vec<&ValidatorBlock> = blocks.iter().collect();
    let fields = check_references(program, &refs)?;
    let source = generate(&refs);
    if std::env::var_os("CLN_VALIDATOR_SOURCE").is_some() {
        eprintln!("{source}");
    }
    let generated = parse_generated(&source)?;
    add_generated(program, generated);
    Ok(fields)
}

/// The names the compiler declares for the validator.
const SHARED_NAMES: [&str; 4] = ["ValidationResult", "ValidationError", "Check", "CheckInput"];

/// Whether a file with no block uses the validator's shared declarations
/// (and does not declare one of their names itself).
fn uses_shared_declarations(program: &Program) -> bool {
    let declares = |name: &str| {
        program.classes.iter().any(|c| c.name == name)
            || program.capabilities.iter().any(|c| c.name == name)
    };
    if SHARED_NAMES.iter().any(|n| declares(n)) {
        return false;
    }
    if program.classes.iter().any(|c| {
        c.capabilities
            .iter()
            .any(|n| n == "Check" || n == "CheckInput")
    }) {
        return true;
    }
    serde_json::to_string(program)
        .map(|text| text.contains("\"ValidationResult\"") || text.contains("\"ValidationError\""))
        .unwrap_or(false)
}

/// Add generated capabilities and classes to the program. The capabilities
/// come before the user's, so a user class can claim `Check` whatever its
/// place in the file.
fn add_generated(program: &mut Program, generated: Program) {
    let mut capabilities = generated.capabilities;
    capabilities.append(&mut program.capabilities);
    program.capabilities = capabilities;
    program.classes.extend(generated.classes);
}

/// Parse the generated source with the production parser.
pub fn parse_generated(source: &str) -> Result<Program, CompilerError> {
    use crate::lexer::specification_lexer::{SourceCode, SpecificationLexer};
    use crate::parser::SpecificationParser;
    let code = SourceCode::new(source.to_string(), GENERATED_FILE.to_string());
    let mut lexer = SpecificationLexer::new(&code);
    let tokens = lexer.tokenize().map_err(|e| {
        CompilerError::semantic_error_with_code(
            format!("validator: the generated code does not tokenize: {e}"),
            None,
            None,
            "COM001",
        )
    })?;
    let mut parser = SpecificationParser::new(tokens);
    parser.set_lenient_section_order(true);
    parser.parse_program()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_code_parses() {
        let block = crate::parser::validator_block::parse(
            "validator SignupRules:\n\tfield email:\n\t\trequired: true\n\t\ttrim: true\n\t\tmatch: \"email\"\n\tfield tags:\n\t\ttype: list\n\t\titems:\n\t\t\tmaxLength: 4\n\t\t\t\tmessage: \"{field} too long: {value} > {max}\"\n",
            "t.cln",
            1,
            0,
        )
        .unwrap();
        let source = generate(&[&block]);
        let program = parse_generated(&source).unwrap();
        assert!(program.classes.iter().any(|c| c.name == "SignupRules"));
        assert!(program.classes.iter().any(|c| c.name == "ValidationResult"));
        assert_eq!(program.capabilities.len(), 2);
    }
}
