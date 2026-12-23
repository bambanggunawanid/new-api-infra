//! Adds one item to the list `models` of Continue's `config.yaml`. Only the usual form with one item per line is changed;
//! anything else is left to the customer.

use super::SetupError;

/// The text of one item, with its first line's dash, at this indentation.
fn item(fields: &[(&'static str, String)], indent: &str) -> String {
    let line = |(at, (name, value)): (usize, &(&'static str, String))| {
        format!("{indent}{} {name}: {}\n", if at == 0 { "-" } else { " " }, scalar(value))
    };
    fields.iter().enumerate().map(line).collect()
}

/// A text as YAML reads it. A JSON string is always valid YAML.
pub(super) fn scalar(text: &str) -> String {
    let first = text.bytes().next().is_some_and(|b| b.is_ascii_alphabetic());
    let plain = first
        && text.bytes().all(|b| b.is_ascii_alphanumeric() || b" ./_:-".contains(&b))
        && !text.contains(": ")
        && !text.ends_with([' ', ':'])
        && !matches!(text.to_ascii_lowercase().as_str(), "true" | "false" | "null" | "yes" | "no" | "on" | "off");
    if plain { text.to_owned() } else { serde_json::Value::from(text).to_string() }
}

/// The new text, and the lines that were added.
pub(super) fn add(text: &str, fields: &[(&'static str, String)]) -> Result<(String, String), SetupError> {
    let windows = text.contains("\r\n");
    let ends = |block: String| if windows { block.replace('\n', "\r\n") } else { block };
    if text.trim().is_empty() {
        let block = format!("name: Local Config\nversion: 1.0.0\nschema: v1\nmodels:\n{}", item(fields, "  "));
        return Ok((format!("{text}{block}"), block));
    }
    if !is_plain(text) {
        return Err(SetupError::OtherForm("models".to_owned()));
    }
    if text.contains('\t') && text.lines().any(|line| line.trim_start_matches(' ').starts_with('\t')) {
        return Err(SetupError::OtherSyntax("a line begins with a tab".to_owned()));
    }
    let mut at = 0;
    let mut heads = Vec::new();
    for line in text.split_inclusive('\n') {
        if line.strip_prefix("models").is_some_and(|rest| rest.trim_start().starts_with(':')) {
            heads.push((at, line));
        }
        at += line.len();
    }
    match heads.as_slice() {
        [] => {
            let gap = if text.ends_with('\n') { "" } else { "\n" };
            let block = ends(format!("{gap}models:\n{}", item(fields, "  ")));
            Ok((format!("{text}{block}"), block))
        }
        [(at, line)] => {
            let rest = line.trim_start_matches("models").trim_start().trim_start_matches(':').trim();
            if !(rest.is_empty() || rest.starts_with('#')) || !line.ends_with('\n') {
                return Err(SetupError::OtherForm("models".to_owned()));
            }
            let begin = at + line.len();
            let indent = first_item_indent(&text[begin..]).ok_or_else(|| SetupError::OtherForm("models".to_owned()))?;
            let block = ends(item(fields, &indent));
            Ok((format!("{}{block}{}", &text[..begin], &text[begin..]), block))
        }
        _ => Err(SetupError::Twice("models".to_owned())),
    }
}

/// Whether every line at the left edge is a plain name, an item of a list or a comment, in one document. In any other form,
/// such as JSON or names in quotes, our lines could land in a wrong place.
fn is_plain(text: &str) -> bool {
    let mut begun = false;
    text.lines().filter(|line| !line.trim().is_empty() && !line.starts_with([' ', '\t', '#'])).all(|line| {
        if line.trim_end() == "---" {
            return !std::mem::replace(&mut begun, true);
        }
        begun = true;
        let name = line.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
        let is_name = name.len() < line.len() && !line.starts_with('-');
        let after = name.trim_start_matches(' ').strip_prefix(':');
        let entry = is_name && after.is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '\t']));
        entry || line.starts_with("- ") || line.trim_end() == "-"
    })
}

/// The indentation of the first item, two spaces for an empty list; `None` when something else follows.
fn first_item_indent(rest: &str) -> Option<String> {
    for line in rest.lines() {
        let body = line.trim_start_matches(' ');
        if body.trim().is_empty() || body.starts_with('#') {
            continue;
        }
        let indent = &line[..line.len() - body.len()];
        return if body.starts_with("- ") || body.trim_end() == "-" {
            Some(indent.to_owned())
        } else {
            // The next name at the top: the list is empty.
            indent.is_empty().then(|| "  ".to_owned())
        };
    }
    Some("  ".to_owned())
}

/// The lines of an item as [`add`] writes them, with this address.
pub(super) fn find(text: &str, address: &str) -> Option<String> {
    const NAMES: [&str; 5] = ["name", "provider", "model", "apiBase", "apiKey"];
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let fits = |item: &&[&str]| {
        let named = item.iter().zip(NAMES).enumerate().all(|(at, (line, name))| {
            let line = line.trim_start_matches(' ');
            let line = if at == 0 { line.strip_prefix("- ").unwrap_or_default() } else { line };
            line.strip_prefix(name).is_some_and(|rest| rest.starts_with(':'))
        });
        named && item[3].split_once(':').is_some_and(|(_, value)| value.trim().trim_matches('"') == address)
    };
    lines.windows(NAMES.len()).find(fits).map(|item| item.concat())
}

/// Takes the added lines out again. `false`: they are not there as they were written.
pub(super) fn remove(text: &str, block: &str) -> Option<String> {
    let at = text.find(block)?;
    let line = at == 0 || text[..at].ends_with('\n') || block.starts_with(['\n', '\r']);
    line.then(|| format!("{}{}", &text[..at], &text[at + block.len()..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields() -> Vec<(&'static str, String)> {
        vec![("name", "Sonnet 5.6".into()), ("apiBase", "https://api.example.com/v1".into())]
    }

    fn both_ways(text: &str, wanted: &str) {
        let (new, block) = add(text, &fields()).unwrap();
        assert_eq!(new, wanted);
        assert_eq!(remove(&new, &block).unwrap(), text);
    }

    #[test]
    fn an_item_is_added_in_the_style_of_the_file_and_taken_out_again() {
        both_ways(
            "name: x\nmodels:\n  # mine\n  - name: a\n    provider: p\nrules: []\n",
            "name: x\nmodels:\n  - name: Sonnet 5.6\n    apiBase: https://api.example.com/v1\n  # mine\n  - name: a\n    provider: p\nrules: []\n",
        );
        both_ways(
            "models:\n- name: a\n",
            "models:\n- name: Sonnet 5.6\n  apiBase: https://api.example.com/v1\n- name: a\n",
        );
        both_ways("name: x", "name: x\nmodels:\n  - name: Sonnet 5.6\n    apiBase: https://api.example.com/v1\n");
        both_ways(
            "models: # none\nname: x\n",
            "models: # none\n  - name: Sonnet 5.6\n    apiBase: https://api.example.com/v1\nname: x\n",
        );
        both_ways(
            "name: x\r\nmodels:\r\n",
            "name: x\r\nmodels:\r\n  - name: Sonnet 5.6\r\n    apiBase: https://api.example.com/v1\r\n",
        );
        both_ways("---\nmodels:\n", "---\nmodels:\n  - name: Sonnet 5.6\n    apiBase: https://api.example.com/v1\n");
        let (new, _) = add("", &fields()).unwrap();
        assert!(new.starts_with("name: Local Config\nversion: 1.0.0\nschema: v1\nmodels:\n  - name: Sonnet"));
    }

    #[test]
    fn other_forms_are_left_alone() {
        for text in [
            "\"models\":\n  - a: 1\n",
            "'models':\n",
            "{\"name\": \"x\"}\n",
            "a: 1\n...\n",
            "a: 1\n---\nb: 1\n",
            "a: {\n}\n",
            "%YAML 1.2\n---\na: 1\n",
            "models: []\n",
            "models: [{a: 1}]\n",
            "models:\n  a: 1\n",
            "models:\nmodels:\n",
            "a:\n\tb: 1\n",
            "models:",
        ] {
            assert!(add(text, &fields()).is_err(), "{text}");
        }
        assert_eq!(remove("x\n", "y\n"), None);
    }

    #[test]
    fn a_text_that_yaml_would_read_differently_is_quoted() {
        for plain in ["Sonnet 5.6", "https://a.b/v1", "sk-blc-1"] {
            assert_eq!(scalar(plain), plain);
        }
        for odd in ["", "true", "5", "a: b", "a #b", "- x", "a:", "\"", "é", "@x"] {
            assert_eq!(scalar(odd), serde_json::Value::from(odd).to_string());
        }
    }
}
