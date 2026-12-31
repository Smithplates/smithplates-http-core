use super::*;
use crate::Strategy;
use std::collections::BTreeMap;

struct Target<'a> {
    framework: &'a str,
    directory: String,
    rest_auth: bool,
    python: bool,
    payloads: Payloads,
    defer_reqwest_payloads: bool,
    tracing: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Payloads {
    General,
    JsonOnly,
    TypeScript,
    Reqwest,
    RustGet,
}

impl<'a> Target<'a> {
    fn new(
        language: &str,
        settings: &'a Value,
        role: &str,
        protected: bool,
        root: &std::path::Path,
        asset: crate::Lookup,
    ) -> Result<Self, String> {
        let side = &settings["http"][role];
        let framework = if role == "server" {
            side["webFramework"].as_str().unwrap_or("fastapi")
        } else if language == "rust" && side["bindingsOnly"] == true {
            "bindings"
        } else {
            side["httpLibrary"].as_str().unwrap_or(match language {
                "python" => "httpx",
                "rust" => "reqwest",
                _ => "",
            })
        };
        let directory = side["templateDirectory"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("classpath:{language}/src/http/{role}"));
        let path = directory
            .strip_prefix("classpath:")
            .unwrap_or_default()
            .trim_matches('/');
        let bundled = matches!(
            (path, framework),
            ("python/src/http/server", "fastapi")
                | ("python/src/http/client", "httpx" | "httpx2")
                | ("typescript/src/http/client", "fetch")
                | ("rust/src/http/client", "reqwest")
        );
        let rest_auth = bundled
            && (!protected || !crate::deck::has_overrides(settings, side, framework, root, asset)?);
        let python = rest_auth && matches!(framework, "fastapi" | "httpx" | "httpx2");
        let payloads = match (path, framework) {
            ("rust/src/http/client", "bindings" | "ureq") => Payloads::RustGet,
            ("rust/src/http/client", "reqwest") => Payloads::Reqwest,
            ("typescript/src/http/client", _) => Payloads::TypeScript,
            ("rust/src/http/client", _) => Payloads::JsonOnly,
            _ => Payloads::General,
        };
        let signal = |key: &str, default: bool| {
            side["openTelemetry"][key]
                .as_bool()
                .or_else(|| settings["openTelemetry"][key].as_bool())
                .unwrap_or(default)
        };
        let tracing = matches!(framework, "httpx" | "httpx2")
            && signal("enabled", false)
            && signal("traces", true);
        Ok(Self {
            framework,
            directory,
            rest_auth,
            python,
            payloads,
            defer_reqwest_payloads: false,
            tracing,
        })
    }

    fn operation(&self, op: &Operation<'_>) -> Result<(), String> {
        let name = name(op.id);
        if self.python || self.payloads != Payloads::General {
            for (id, members) in std::iter::once((op.request.id, &op.request.members)).chain(
                std::iter::once(&op.response)
                    .chain(op.errors())
                    .map(|r| (r.id, &r.members)),
            ) {
                for member in members {
                    if let Binding::Other(binding) = member.binding {
                        return Err(format!(
                            "{id}${}: unsupported @{binding} binding",
                            member.key
                        ));
                    }
                }
            }
        }
        if op.auth.authenticated() {
            if op.websocket && (!self.python || !op.auth.bearer_only()) {
                return Err(format!(
                    "authenticated WebSocket operation '{name}' is not supported; only bundled Python FastAPI, HTTPX and HTTPX2 targets support bearer authentication on WebSockets"
                ));
            }
            if !op.websocket && !self.rest_auth {
                return Err(format!(
                    "authenticated REST operation '{name}' is not supported by HTTP target '{}' from '{}'",
                    self.framework, self.directory
                ));
            }
        }
        let signed = op.request.signed().is_some();
        let binary = op.request.blob() || op.response.blob();
        if signed && !self.python {
            return Err(format!(
                "@signedBy on '{name}' requires bundled Python FastAPI, HTTPX or HTTPX2 without overrides"
            ));
        }
        if self.tracing
            && (signed || binary)
            && ["TraceParent", "TraceState"]
                .into_iter()
                .any(|key| op.request.uses_header(key) || op.auth.uses_header(key))
        {
            return Err(format!(
                "signed or binary operation '{name}' cannot use TraceParent or TraceState headers with client tracing"
            ));
        }
        let supports_binary = match self.payloads {
            Payloads::General => true,
            Payloads::TypeScript | Payloads::JsonOnly => false,
            Payloads::Reqwest | Payloads::RustGet => {
                !op.request.blob()
                    && !op.websocket
                    && op.method == "GET"
                    && op
                        .response
                        .payload()
                        .is_some_and(|m| m.required && !m.streaming)
            }
        };
        if binary && !supports_binary {
            return Err(format!(
                "blob HTTP payload on '{name}' is unsupported by '{}'",
                self.framework
            ));
        }
        if self.payloads == Payloads::TypeScript {
            let mut statuses = BTreeSet::from([op.status]);
            for error in op.errors() {
                if !statuses.insert(error.status) {
                    return Err(format!(
                        "{}: response statuses must uniquely identify a response model (HTTP {})",
                        op.id, error.status
                    ));
                }
                if error.blob() {
                    return Err(format!(
                        "blob HTTP payload on error '{}' of '{name}' is unsupported by '{}'",
                        error.id, self.framework
                    ));
                }
                if error.payload().is_some() {
                    return Err(format!(
                        "@httpPayload on error '{}' of '{name}' is unsupported by '{}'",
                        error.id, self.framework
                    ));
                }
            }
            // The client passes a JSON object to a generated model parser.
            if !op.websocket
                && let Some(member) = op.response.payload()
                && (op.response.headers().next().is_some()
                    || !matches!(member.kind, "structure" | "union"))
            {
                return Err(format!(
                    "response payload '{}' on '{name}' requires a structure or union without dynamic headers for '{}'",
                    member.target, self.framework
                ));
            }
        }
        if (signed || binary) && op.uri.contains('?') {
            return Err(format!(
                "signed or binary operation '{name}' cannot use URI query literals; use @httpQuery"
            ));
        }
        if op.response.blob() && op.response.headers().next().is_some() {
            return Err(format!(
                "blob response on '{name}' cannot be combined with dynamic response headers"
            ));
        }
        // A replacement can handle its own document response. In that case
        // the planner checks the GET contract on surviving reqwest outputs.
        if self.payloads == Payloads::RustGet
            || (self.payloads == Payloads::Reqwest
                && (!self.defer_reqwest_payloads || binary)
                && op.response.payload().is_some())
        {
            rust_get(op, self.payloads == Payloads::Reqwest)?;
        }
        Ok(())
    }
}

/// Check the GET binding contract for an explicit Rust response payload.
/// Only async reqwest supports modeled errors. Renderers imported into a
/// custom deck must also check this contract before using GET constructors.
pub fn rust_get(op: &Operation<'_>, reqwest: bool) -> Result<(), String> {
    let id = op.id;
    if op.websocket || op.method != "GET" || op.auth.authenticated() {
        return Err(format!(
            "{id}: request bindings require an unauthenticated HTTP GET"
        ));
    }
    if op.uri.contains(['?', '%', '#']) {
        return Err(format!(
            "{id}: unsupported URI query, fragment or percent escape"
        ));
    }
    if !reqwest && op.errors().next().is_some() {
        return Err(format!(
            "{id}: modeled errors require the async reqwest client"
        ));
    }
    if !(200..300).contains(&op.status) || matches!(op.status, 204 | 205) || op.empty_success {
        return Err(format!(
            "{id}: expected one success status with a response body"
        ));
    }
    if op.response.static_header.is_some()
        || op.response.members.len() != 1
        || !op.response.payload().is_some_and(|m| {
            m.required
                && !m.streaming
                && !m.nested
                && m.media_type.is_none()
                && m.default.is_none()
                && matches!(m.kind, "document" | "blob")
        })
    {
        return Err(format!(
            "{id}: expected a required document or blob @httpPayload without response headers"
        ));
    }
    for m in &op.request.members {
        let supported = match m.binding {
            Binding::Label { .. } => m.default.is_none(),
            Binding::Header => m.default.is_none_or(|v| {
                !m.required && v.as_str().is_some_and(|s| !s.contains(['\r', '\n']))
            }),
            _ => false,
        };
        if m.kind != "string" || m.streaming || m.nested || m.media_type.is_some() || !supported {
            return Err(format!(
                "{}${}: Rust GET bindings support only required string labels and string headers with optional string defaults",
                op.request.id, m.key
            ));
        }
    }
    if let Some((name, _)) = op.request.static_header
        && op.request.uses_header(name)
    {
        return Err(format!("{id}: static header conflicts with '{name}'"));
    }
    Ok(())
}

pub(super) fn check(
    shapes: &Value,
    service: &str,
    operations: &[Operation<'_>],
    language: &str,
    settings: &Value,
    root: &std::path::Path,
    asset: crate::Lookup,
) -> Result<bool, String> {
    let http = &settings["http"];
    let outputs = http["outputs"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[Value::Null]);
    let mut groups = Vec::new();
    for entry in outputs {
        let selected = model::selector(entry, "services");
        if !selected.is_empty() && !selected.contains(service) && !selected.contains(name(service))
        {
            continue;
        }
        let tags = model::selector(entry, "tags");
        let group: Vec<_> = operations
            .iter()
            .filter(|op| {
                tags.is_empty() || model::tags(&shapes[op.id]).any(|tag| tags.contains(tag))
            })
            .collect();
        if !group.is_empty() {
            groups.push(group);
        }
    }
    if groups.is_empty() {
        return Ok(false);
    }
    let protected = groups
        .iter()
        .flatten()
        .any(|op| op.auth.authenticated() || op.request.signed().is_some());
    let mut targets = ["server", "client"]
        .into_iter()
        .filter(|role| http[*role].is_object())
        .map(|role| Target::new(language, settings, role, protected, root, asset))
        .collect::<Result<Vec<_>, _>>()?;
    if !protected
        && let Some(reqwest) = targets.iter_mut().find(|t| t.payloads == Payloads::Reqwest)
        && groups
            .iter()
            .flatten()
            .any(|op| op.response.payload().is_some() && !op.response.blob())
    {
        reqwest.defer_reqwest_payloads =
            crate::deck::has_overrides(settings, &http["client"], "reqwest", root, asset)?;
    }
    let python = targets
        .iter()
        .any(|t| t.python)
        .then(|| Strategy::new("python"))
        .transpose()?;
    let client = targets
        .iter()
        .any(|t| t.python && matches!(t.framework, "httpx" | "httpx2"));
    for group in groups {
        let mut aliases: BTreeMap<String, Vec<&Operation<'_>>> = BTreeMap::new();
        for op in group {
            for target in &targets {
                target.operation(op)?;
            }
            if let Some(strategy) = &python {
                let raw = name(op.id);
                let method = strategy.function(raw);
                if method != raw {
                    aliases.entry(method).or_default().push(op);
                }
                aliases.entry(raw.to_owned()).or_default().push(op);
                if !op.websocket {
                    parameters(strategy, shapes, op)?;
                }
                if client {
                    client_bindings(shapes, op)?;
                }
            }
        }
        for (key, ops) in aliases {
            if ops.windows(2).any(|pair| pair[0].auth != pair[1].auth) {
                let names = ops
                    .iter()
                    .map(|op| name(op.id))
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(format!(
                    "ambiguous Python auth binding '{key}' for operations {names}"
                ));
            }
        }
    }
    Ok(protected)
}

fn parameters(strategy: &Strategy, shapes: &Value, op: &Operation<'_>) -> Result<(), String> {
    if !op.request.flattened() {
        return Ok(());
    }
    let mut parameters: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for member in &op.request.members {
        let key = member.key;
        parameters
            .entry(strategy.member(key))
            .or_default()
            .push(key);
        if member.signed_by.is_some()
            && let Some(value) = member.default
            && !supported_default(&shapes[member.target], value)
        {
            return Err(format!(
                "Unsupported @default on @signedBy payload '{key}' of type {}",
                shapes[member.target]["type"]
            ));
        }
    }
    for (param, mut raw) in parameters {
        if raw.len() > 1 {
            raw.sort_unstable();
            return Err(format!(
                "ambiguous Python parameter '{param}' on '{}' for members {}",
                name(op.id),
                raw.join(", ")
            ));
        }
    }
    Ok(())
}

fn supported_default(shape: &Value, value: &Value) -> bool {
    match shape["type"].as_str() {
        Some("string") => value.is_string(),
        Some("boolean") => value.is_boolean(),
        Some(
            "byte" | "short" | "integer" | "long" | "bigInteger" | "float" | "double"
            | "bigDecimal",
        ) => value.is_number(),
        Some("list" | "set") => value.as_array().is_some_and(Vec::is_empty),
        Some("map") => value.as_object().is_some_and(serde_json::Map::is_empty),
        Some("enum" | "intEnum") => members(shape).any(|(key, member)| {
            let literal = &member["traits"]["smithy.api#enumValue"];
            literal == value || (literal.is_null() && value == key)
        }),
        _ => false,
    }
}

fn client_bindings(shapes: &Value, op: &Operation<'_>) -> Result<(), String> {
    for member in &op.request.members {
        if let Some(filename) =
            member.field["traits"]["smithplates.codegen.http#multipartFile"].as_str()
        {
            if member.kind != "blob"
                || member.binding != Binding::Payload
                || !member.required
                || member.signed_by.is_some()
                || member.streaming
            {
                return Err(format!(
                    "{}${}: @multipartFile requires a non-streaming blob payload",
                    op.request.id, member.key
                ));
            }
            if !op.request.members.iter().any(|sibling| {
                sibling.key == filename
                    && sibling.required
                    && sibling.route()
                    && sibling.kind == "string"
                    && (matches!(sibling.binding, Binding::Label { .. })
                        || sibling.default.is_none())
            }) {
                return Err(format!(
                    "{}: @multipartFile requires a required string route member '{filename}'",
                    op.id
                ));
            }
        }
    }
    if op.websocket {
        return Ok(());
    }
    let output = op.response.id;
    let success = if op.response.blob() {
        None
    } else if op.response.headers().next().is_none() {
        Some(op.response.payload().map_or(output, |m| m.target))
    } else {
        Some(output)
    };
    for id in success.into_iter().chain(op.errors().map(|error| error.id)) {
        let body = members(&shapes[id])
            .filter(|(_, field)| !has(field, HEADER))
            .collect::<Vec<_>>();
        if body.len() > 1
            && body.iter().any(|(_, field)| {
                has(field, "smithplates.codegen.http#jsonRoot") || has(field, PAYLOAD)
            })
        {
            return Err(format!(
                "{}: a JSON root must be the only response body member",
                op.id
            ));
        }
    }
    Ok(())
}
