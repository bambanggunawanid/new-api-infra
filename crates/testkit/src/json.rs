use serde_json::Value;

const MOST_DIFFERENCES: usize = 20;

/// Where two JSON values differ, as readable lines with a path. The order of object keys does not count; the order of
/// lists does. Empty: the values are the same.
pub fn json_differences(actual: &Value, expected: &Value) -> Vec<String> {
    let mut out = Vec::new();
    compare("$", actual, expected, true, &mut out);
    out
}

/// Ends the test when two JSON values differ, naming every place. The order of object keys does not count.
#[track_caller]
pub fn assert_json(actual: &Value, expected: &Value) {
    let found = json_differences(actual, expected);
    assert!(found.is_empty(), "the JSON differs:\n{}\nin {actual}", found.join("\n"));
}

/// Like [`assert_json`], but fields of objects that `expected` does not name are ignored.
#[track_caller]
pub fn assert_json_includes(actual: &Value, expected: &Value) {
    let mut found = Vec::new();
    compare("$", actual, expected, false, &mut found);
    assert!(found.is_empty(), "the JSON differs:\n{}\nin {actual}", found.join("\n"));
}

/// The same value with every list sorted, for comparing answers whose lists have no order.
#[must_use]
pub fn as_set(value: &Value) -> Value {
    match value {
        Value::Array(items) => {
            let mut items: Vec<Value> = items.iter().map(as_set).collect();
            items.sort_by_cached_key(in_order_of_keys);
            Value::Array(items)
        }
        Value::Object(fields) => {
            Value::Object(fields.iter().map(|(key, value)| (key.clone(), as_set(value))).collect())
        }
        other => other.clone(),
    }
}

/// A text that does not depend on the order of keys.
fn in_order_of_keys(value: &Value) -> String {
    let mut value = value.clone();
    value.sort_all_objects();
    value.to_string()
}

fn compare(path: &str, actual: &Value, expected: &Value, complete: bool, out: &mut Vec<String>) {
    if out.len() >= MOST_DIFFERENCES {
        return;
    }
    match (actual, expected) {
        (Value::Object(have), Value::Object(want)) => {
            for (key, value) in want {
                match have.get(key) {
                    Some(found) => compare(&format!("{path}.{key}"), found, value, complete, out),
                    None => out.push(format!("{path}.{key}: missing, expected {value}")),
                }
            }
            if complete {
                for (key, value) in have.iter().filter(|(key, _)| !want.contains_key(*key)) {
                    out.push(format!("{path}.{key}: not expected, found {value}"));
                }
            }
        }
        (Value::Array(have), Value::Array(want)) => {
            if have.len() != want.len() {
                out.push(format!("{path}: {} entries, expected {}", have.len(), want.len()));
            }
            for (at, (found, value)) in have.iter().zip(want).enumerate() {
                compare(&format!("{path}[{at}]"), found, value, complete, out);
            }
        }
        _ if actual == expected => {}
        _ => out.push(format!("{path}: {actual}, expected {expected}")),
    }
}
