#![doc = include_str!("../docs/operations.md")]

use crate::{model, name};
use serde_json::Value;
use std::{collections::BTreeSet, path::Path, sync::Arc};

mod auth;
mod bindings;
mod capabilities;
#[cfg(test)]
mod tests;

pub use auth::{Alternatives, Scheme};
pub use bindings::{Binding, Member, Request, Response};
pub use capabilities::rust_get;

const UNIT: &str = "smithy.api#Unit";
const SOCKET: &str = "smithplates.codegen.http#websocket";
const PROBLEM: &str = "smithplates.codegen.http#httpProblem";
const SIGNED: &str = "smithplates.codegen.http#signedBy";
const PAYLOAD: &str = "smithy.api#httpPayload";
const HEADER: &str = "smithy.api#httpHeader";
const QUERY: &str = "smithy.api#httpQuery";
const LABEL: &str = "smithy.api#httpLabel";
const REQUIRED: &str = "smithy.api#required";

fn has(shape: &Value, id: &str) -> bool {
    shape["traits"].get(id).is_some()
}

/// Member defaults override target defaults. An explicit null cancels inheritance.
pub fn effective_default<'a>(field: &'a Value, target: &'a Value) -> Option<&'a Value> {
    field["traits"]
        .get("smithy.api#default")
        .or_else(|| target["traits"].get("smithy.api#default"))
        .filter(|v| !v.is_null())
}

fn target(reference: &Value) -> &str {
    reference["target"].as_str().unwrap_or(UNIT)
}

fn refs<'a>(shape: &'a Value, key: &str) -> impl Iterator<Item = &'a str> {
    shape[key].as_array().into_iter().flatten().map(target)
}

fn members(shape: &Value) -> impl Iterator<Item = (&str, &Value)> {
    shape["members"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, v)| (k.as_str(), v))
}

/// Complete service contract, before output filtering.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServicePlan<'a> {
    pub warnings: Vec<String>,
    /// Selected operations require unmodified bundled HTTP templates.
    pub protected: bool,
    pub operations: Vec<Operation<'a>>,
}

/// Run [`plan`] without classpath assets and discard the checked operations.
pub fn validate(
    model: &Value,
    service: &str,
    operations: &[String],
    language: &str,
    settings: &Value,
    root: &Path,
) -> Result<(Vec<String>, bool), String> {
    plan(model, service, operations, language, settings, root, |_| {
        None
    })
    .map(|plan| (plan.warnings, plan.protected))
}

/// Validate every operation in a normalized [`model::Service`], then check
/// target capabilities for each selected output, including models and runtime.
/// `asset` resolves classpath decks when checking protected template overrides.
pub fn plan<'a>(
    model: &'a Value,
    service: &'a str,
    operations: &'a [String],
    language: &str,
    settings: &Value,
    root: &Path,
    asset: crate::Lookup,
) -> Result<ServicePlan<'a>, String> {
    let shapes = &model["shapes"];
    let api = &shapes[service];
    let invalid = |reason: String| format!("Invalid @httpService '{service}': {reason}");
    if api["version"].as_str().is_none_or(str::is_empty) {
        return Err(format!(
            "@httpService '{service}' requires a non-empty service version"
        ));
    }
    if let Some(format) = api["traits"][model::HTTP].get("serialization")
        && format != "json"
    {
        return Err(invalid(format!(
            "Unsupported @httpService serialization '{}'",
            format.as_str().unwrap_or_default()
        )));
    }
    let auth = auth::Catalog::new(shapes, api).map_err(invalid)?;
    let mut warnings = Vec::new();
    let service_errors: Arc<[_]> = errors(shapes, api, "service").map_err(invalid)?.into();
    for error in service_errors.iter() {
        let id = error.id;
        let Some(problem) = error.problem.filter(|value| !value.is_null()) else {
            continue;
        };
        let kind = problem["type"].as_str().unwrap_or("about:blank");
        if !kind.starts_with("https://") {
            warnings.push(format!(
                "@httpProblem on error structure '{id}' in service '{service}' uses type '{kind}'; prefer an HTTPS URL to human-readable documentation (RFC 9457 recommends a URI reference identifying the problem type)"
            ));
        }
    }
    if operations.is_empty() {
        return Err(format!(
            "@httpService '{service}' must declare at least one HTTP-bound operation"
        ));
    }
    bindings::signatures(model, service, operations)?;
    let resources = bindings::Resources::new(shapes, api);
    let mut checked = Vec::with_capacity(operations.len());
    let mut failures = Vec::new();
    for id in operations {
        match Operation::check(service, id, shapes, &auth, &resources, &service_errors) {
            Ok(op) => {
                if let Some(warning) = op.request.order_warning(service, name(id)) {
                    warnings.push(warning);
                }
                checked.push(op);
            }
            Err(reason) => failures.push(format!(
                "Invalid HTTP operation '{}' on service '{service}': {reason}",
                name(id)
            )),
        }
    }
    if !failures.is_empty() {
        return Err(failures.join("\n"));
    }
    check_models(model, service, operations)?;
    let protected = capabilities::check(shapes, service, &checked, language, settings, root, asset)
        .map_err(invalid)?;
    Ok(ServicePlan {
        warnings,
        protected,
        operations: checked,
    })
}

/// Wire contract for one operation in one service.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Operation<'a> {
    pub service: &'a str,
    pub id: &'a str,
    pub method: &'a str,
    pub uri: &'a str,
    /// Successful response code. Defaults to 200.
    pub status: u16,
    pub websocket: bool,
    /// Whether the operation also declares `@emptySuccess`.
    pub empty_success: bool,
    pub auth: Alternatives<'a>,
    pub request: Request<'a>,
    pub response: Response<'a>,
    pub operation_errors: Vec<Response<'a>>,
    pub service_errors: Arc<[Response<'a>]>,
}

impl<'a> Operation<'a> {
    /// Operation errors followed by inherited errors, once per absolute ID.
    pub fn errors(&self) -> impl Iterator<Item = &Response<'a>> {
        self.operation_errors.iter().chain(
            self.service_errors
                .iter()
                .filter(|e| !self.operation_errors.iter().any(|op| op.id == e.id)),
        )
    }

    fn check(
        service: &'a str,
        id: &'a str,
        shapes: &'a Value,
        catalog: &auth::Catalog<'a>,
        resources: &bindings::Resources<'a>,
        service_errors: &Arc<[Response<'a>]>,
    ) -> Result<Self, String> {
        let op = &shapes[id];
        let http = &op["traits"]["smithy.api#http"];
        let method = http["method"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("@http requires a non-empty method")?;
        let uri = http["uri"]
            .as_str()
            .filter(|u| u.starts_with('/'))
            .ok_or("@http URI must begin with '/'")?;
        let status = http.get("code").map_or(Ok(200), |code| status(id, code))?;
        let websocket = has(op, SOCKET);
        let input = target(&op["input"]);
        let output = target(&op["output"]);
        if websocket && input == UNIT && output == UNIT {
            return Err("@websocket operations must declare at least an input shape (client-to-server messages) or an output shape (server-to-client messages)".into());
        }
        for (side, shape) in [("input", input), ("output", output)] {
            let kind = &shapes[shape]["type"];
            if shape != UNIT && kind != "structure" && !(websocket && kind == "union") {
                let allowed = if websocket {
                    "a structure, union or Unit"
                } else {
                    "a structure or Unit"
                };
                return Err(format!("{side} shape '{shape}' must be {allowed}"));
            }
        }
        let operation_errors = errors(shapes, op, "operation")?;
        let auth = catalog.operation(shapes, op)?;
        resources.check(id, &shapes[input])?;
        let request = Request::new(shapes, input, uri)?;
        auth.check_bindings(&request)?;
        let response = Response::new(shapes, output, status, websocket)?;
        Ok(Self {
            service,
            id,
            method,
            uri,
            status,
            websocket,
            empty_success: has(op, "smithplates.codegen.http#emptySuccess"),
            auth,
            request,
            response,
            operation_errors,
            service_errors: Arc::clone(service_errors),
        })
    }
}

fn status(id: &str, code: &Value) -> Result<u16, String> {
    code.as_u64()
        .filter(|n| (100..=599).contains(n))
        .map(|n| n as u16)
        .ok_or_else(|| format!("{id}: HTTP status code {code} is not a valid HTTP status"))
}

fn errors<'a>(
    shapes: &'a Value,
    owner: &'a Value,
    scope: &str,
) -> Result<Vec<Response<'a>>, String> {
    let mut responses = Vec::new();
    let mut seen = BTreeSet::new();
    for id in refs(owner, "errors").filter(|id| seen.insert(*id)) {
        let error = &shapes[id];
        let context = format!("{scope} error shape '{id}'");
        if error["type"] != "structure" {
            return Err(format!("{context} must be a structure"));
        }
        if !matches!(
            error["traits"]["smithy.api#error"].as_str(),
            Some("client" | "server")
        ) {
            return Err(format!("{context} must declare @error"));
        }
        let problem = &error["traits"][PROBLEM];
        let code = match (
            error["traits"].get("smithy.api#httpError"),
            problem.get("code"),
        ) {
            (Some(a), Some(b)) if a != b => {
                return Err(format!(
                    "{context} declares @httpError({a}) and @httpProblem(code: {b}) with different status codes"
                ));
            }
            (Some(code), _) | (_, Some(code)) => code,
            _ => {
                return Err(format!(
                    "{context} must declare @httpError or @httpProblem(code: ...)"
                ));
            }
        };
        responses.push(Response::new(shapes, id, status(id, code)?, false)?);
    }
    Ok(responses)
}

fn check_models(model: &Value, service: &str, operations: &[String]) -> Result<(), String> {
    let selected = model::Service {
        id: service.into(),
        operations: operations.to_vec(),
    };
    let shapes = &model["shapes"];
    for id in model::reachable(model, &[selected])? {
        let shape = &shapes[&id];
        if let Some(problem) = shape["traits"].get(PROBLEM) {
            if !has(shape, "smithy.api#error") {
                return Err(format!("{id}: @httpProblem requires @error"));
            }
            if problem["title"].as_str().is_none_or(str::is_empty) {
                return Err(format!("{id}: @httpProblem requires a non-empty title"));
            }
        }
        if let Some(header) = shape["traits"].get("smithplates.codegen.http#httpStaticHeader") {
            if header["name"].as_str().is_none_or(str::is_empty) {
                return Err(format!("{id}: @httpStaticHeader requires a non-empty name"));
            }
            if !header["value"].is_string() {
                return Err(format!("{id}: @httpStaticHeader requires a value"));
            }
        }
        for (key, member) in members(shape) {
            let format = "smithy.api#timestampFormat";
            let value = member["traits"]
                .get(format)
                .or_else(|| shapes[target(member)]["traits"].get(format));
            if let Some(value) = value
                && !matches!(
                    value.as_str(),
                    Some("date-time" | "epoch-seconds" | "http-date")
                )
                && targets_timestamp(shapes, member)
            {
                return Err(format!(
                    "{id}: input member '{key}' has unsupported @timestampFormat value"
                ));
            }
        }
    }
    Ok(())
}

fn targets_timestamp(shapes: &Value, member: &Value) -> bool {
    let mut seen = BTreeSet::new();
    let mut id = target(member);
    while seen.insert(id) {
        let shape = &shapes[id];
        id = match shape["type"].as_str() {
            Some("timestamp") => return true,
            Some("map") => target(&shape["value"]),
            Some("list" | "set") => target(&shape["member"]),
            _ => return false,
        };
    }
    false
}
