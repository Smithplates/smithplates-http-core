use super::Value;
use std::collections::HashSet;

pub(super) fn check(
    language: &mut super::Language<'_>,
    path: &str,
    entry: &mut Value,
    server: bool,
    client: bool,
) {
    for key in ["targets", "namespaces", "tags"] {
        let Some(items) = entry.get_mut(key).and_then(Value::as_array_mut) else {
            continue;
        };
        if items.is_empty() {
            language
                .errors
                .push(format!("{path}.{key} must be a nonempty array"));
        }
        for (index, item) in items.iter().enumerate() {
            let field = format!("{path}.{key}[{index}]");
            let Some(text) = item.as_str() else {
                language.errors.push(format!("{field} must be a string"));
                continue;
            };
            if key == "targets" {
                match text {
                        "server" if !server => language.errors.push(format!("{field} requires http.server for target server")),
                        "client" if !client => language.errors.push(format!("{field} requires http.client for target client")),
                        "models" | "runtime" | "server" | "client" => (),
                        _ => language.errors.push(format!("{field}: unknown HTTP output target '{text}' (expected client, server, models or runtime)")),
                    }
            } else if text.trim().is_empty() {
                language
                    .errors
                    .push(format!("{field} must be a nonblank string"));
            }
        }
        let mut seen = HashSet::new();
        items.retain(|item| seen.insert(item.clone()));
    }
    let selected = entry["targets"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if entry.get("namespaces").is_some() && !(selected.len() == 1 && selected[0] == "models") {
        language.errors.push(format!(
            "{path}.namespaces requires targets [models]; use services to select service outputs"
        ));
    }
    if !selected.is_empty() && entry["testOutputDir"].is_null() {
        entry["testOutputDir"] = "tests".into();
    }
}
