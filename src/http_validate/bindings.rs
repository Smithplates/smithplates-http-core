use super::*;
use std::collections::BTreeMap;

pub(super) struct Resources<'a> {
    shapes: &'a Value,
    known: BTreeSet<&'a str>,
    operations: BTreeMap<&'a str, &'a str>,
}

impl<'a> Resources<'a> {
    pub(super) fn new(shapes: &'a Value, api: &'a Value) -> Self {
        let mut known = BTreeSet::new();
        let mut operations = BTreeMap::new();
        let mut pending: Vec<_> = refs(api, "resources").collect();
        pending.reverse();
        while let Some(id) = pending.pop() {
            if !known.insert(id) {
                continue;
            }
            let resource = &shapes[id];
            let lifecycle = ["create", "put", "read", "update", "delete", "list"]
                .into_iter()
                .filter_map(|key| resource.get(key).map(target));
            for op in lifecycle
                .chain(refs(resource, "operations"))
                .chain(refs(resource, "collectionOperations"))
            {
                operations.entry(op).or_insert(id);
            }
            pending.extend(
                resource["resources"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .rev()
                    .map(target),
            );
        }
        Self {
            shapes,
            known,
            operations,
        }
    }

    pub(super) fn check(&self, operation: &str, input: &Value) -> Result<(), String> {
        let reference = &input["traits"]["smithy.api#references"][0];
        let resource = reference["resource"]
            .as_str()
            .or_else(|| self.operations.get(operation).copied());
        if let Some(id) = resource
            && !self.known.contains(id)
        {
            return Err(format!("input is bound to unknown resource '{id}'"));
        }
        for (key, member) in members(input) {
            let explicit = member["traits"]
                .get("smithy.api#resourceIdentifier")
                .map(|v| v.as_str().filter(|s| !s.is_empty()).unwrap_or(key));
            let mapped = reference["ids"]
                .as_object()
                .into_iter()
                .flatten()
                .find_map(|(k, v)| (v == key).then_some(k.as_str()));
            let Some(identifier) = explicit.or(mapped) else {
                continue;
            };
            let Some(resource) = resource else {
                return Err(format!(
                    "input member '{key}' is a resource identifier but input shape is not bound to a resource"
                ));
            };
            let ids = &self.shapes[resource]["identifiers"];
            if ids.get(identifier).is_none() {
                let declared = ids
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(k, _)| k.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(format!(
                    "input member '{key}' references resource identifier '{identifier}' but resource '{}' declares identifiers: {declared}",
                    name(resource)
                ));
            }
        }
        Ok(())
    }
}

fn body(member: &Value) -> bool {
    ![LABEL, QUERY, HEADER].iter().any(|key| has(member, key))
}

/// A signed structure may be reused across REST operations, but never as a
/// response, a WebSocket message, or a standalone nested model.
pub(super) fn signatures(
    model: &Value,
    service: &str,
    operations: &[String],
) -> Result<(), String> {
    let shapes = &model["shapes"];
    let mut signed = Vec::new();
    let wrong_position = "only supported on HTTP input payloads, not outputs or WebSockets";
    for (id, shape) in shapes.as_object().into_iter().flatten() {
        if has(shape, SIGNED) {
            return Err(format!("Invalid @signedBy on '{id}': {wrong_position}"));
        }
        for key in ["member", "key", "value"] {
            if has(&shape[key], SIGNED) {
                return Err(format!(
                    "Invalid @signedBy on '{id}${key}': {wrong_position}"
                ));
            }
        }
        for (key, field) in members(shape).filter(|(_, m)| has(m, SIGNED)) {
            signed.push((id.as_str(), key, field));
        }
    }
    if signed.is_empty() {
        return Ok(());
    }
    let mut inputs = BTreeSet::new();
    let mut excluded = BTreeSet::new();
    let mut include = |api: &str, ops: &[String]| {
        excluded.extend(refs(&shapes[api], "errors"));
        for id in ops {
            let op = &shapes[id];
            let input = target(&op["input"]);
            if has(op, SOCKET) {
                excluded.insert(input);
            } else {
                inputs.insert(input);
            }
            excluded.insert(target(&op["output"]));
            excluded.extend(refs(op, "errors"));
        }
    };
    include(service, operations);
    if shapes
        .as_object()
        .into_iter()
        .flatten()
        .any(|(id, s)| id != service && has(s, model::HTTP))
    {
        for other in model::services(model, model::HTTP)? {
            if other.id != service {
                include(&other.id, &other.operations);
            }
        }
    }
    signed.sort_by_key(|&(id, key, _)| (id, key));
    for (id, key, field) in signed {
        let shape = &shapes[id];
        let invalid = |reason: &str| format!("Invalid @signedBy on '{id}${key}': {reason}");
        if !inputs.contains(id) || excluded.contains(id) || shape["type"] != "structure" {
            return Err(invalid(wrong_position));
        }
        if !has(field, PAYLOAD) || !has(field, REQUIRED) || !body(field) {
            return Err(invalid("requires a required @httpPayload member"));
        }
        if has(&shapes[target(field)], "smithy.api#streaming") {
            return Err(invalid("streaming payloads cannot be signed"));
        }
        let signature = field["traits"][SIGNED].as_str().unwrap_or_default();
        let Some(sibling) = shape["members"].get(signature) else {
            return Err(invalid(&format!("unknown signature member '{signature}'")));
        };
        if signature == key {
            return Err(invalid("a payload cannot sign itself"));
        }
        if !has(sibling, REQUIRED) {
            return Err(invalid(&format!(
                "signature member '{signature}' must be required"
            )));
        }
        if body(sibling) {
            return Err(invalid(&format!(
                "signature member '{signature}' must use @httpHeader, @httpQuery, or @httpLabel"
            )));
        }
        if members(shape).filter(|(_, m)| body(m)).count() != 1 {
            return Err(invalid("the signed payload must be the only body member"));
        }
        if shapes[target(sibling)]["type"] != "string" {
            return Err(invalid(&format!(
                "signature member '{signature}' must target a string"
            )));
        }
    }
    Ok(())
}

/// Placement on the wire, in request parameter order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Binding {
    Header,
    /// Zero-based label position in the path. `{key+}` is greedy.
    Label {
        position: usize,
        greedy: bool,
    },
    Query,
    /// Wire location reserved for a custom backend, identified by its trait ID.
    Other(&'static str),
    /// The single explicit `@httpPayload` member.
    Payload,
    /// A member of the JSON body.
    Document,
}

/// One projected member with its effective wire metadata for this operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Member<'a> {
    pub key: &'a str,
    pub field: &'a Value,
    pub target: &'a str,
    /// Smithy type of `target`, including aliases such as named strings.
    pub kind: &'a str,
    pub binding: Binding,
    pub wire: &'a str,
    pub json_name: &'a str,
    pub required: bool,
    /// Member before target. An explicit `null` cancels an inherited default.
    pub default: Option<&'a Value>,
    pub nested: bool,
    /// Name of the route member carrying the payload signature.
    pub signed_by: Option<&'a str>,
    pub streaming: bool,
    pub media_type: Option<&'a str>,
}

impl<'a> Member<'a> {
    fn new(shapes: &'a Value, key: &'a str, field: &'a Value, binding: Binding) -> Self {
        let target = target(field);
        let shape = &shapes[target];
        let traits = &field["traits"];
        let json_name = traits["smithy.api#jsonName"].as_str().unwrap_or(key);
        let http_name = |id: &str| traits[id].as_str().filter(|s| !s.is_empty()).unwrap_or(key);
        let wire = match binding {
            Binding::Header => http_name(HEADER),
            Binding::Query => http_name(QUERY),
            Binding::Label { .. } => key,
            Binding::Other(id) => http_name(id),
            Binding::Payload | Binding::Document => json_name,
        };
        let default = effective_default(field, shape);
        Self {
            key,
            field,
            target,
            kind: shape["type"].as_str().unwrap_or_default(),
            binding,
            wire,
            json_name,
            required: has(field, REQUIRED),
            default,
            nested: has(field, "smithy.api#nestedProperties"),
            signed_by: traits[SIGNED].as_str(),
            streaming: has(shape, "smithy.api#streaming"),
            media_type: shape["traits"]["smithy.api#mediaType"].as_str(),
        }
    }

    pub(super) fn route(&self) -> bool {
        matches!(
            self.binding,
            Binding::Header | Binding::Label { .. } | Binding::Query
        )
    }
}

fn static_header(shape: &Value) -> Option<(&str, &str)> {
    let header = &shape["traits"]["smithplates.codegen.http#httpStaticHeader"];
    Some((header["name"].as_str()?, header["value"].as_str()?))
}

// Keep unsupported wire locations out of the JSON body for custom backends.
fn other_location(member: &Value) -> Option<Binding> {
    [
        "smithy.api#httpQueryParams",
        "smithy.api#httpPrefixHeaders",
        "smithy.api#httpResponseCode",
    ]
    .into_iter()
    .find(|id| has(member, id))
    .map(Binding::Other)
}

/// Input structure and its bindings in declaration order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request<'a> {
    pub id: &'a str,
    pub members: Vec<Member<'a>>,
    pub static_header: Option<(&'a str, &'a str)>,
}

impl<'a> Request<'a> {
    pub(super) fn new(shapes: &'a Value, id: &'a str, uri: &str) -> Result<Self, String> {
        let input = &shapes[id];
        let mut request = Self {
            id,
            members: Vec::new(),
            static_header: static_header(input),
        };
        let path = uri.split('?').next().unwrap_or_default();
        let mut labels = Vec::new();
        let mut greedy = None;
        for part in path.split('/').filter(|s| s.contains(['{', '}'])) {
            let label = part
                .strip_prefix('{')
                .and_then(|v| v.strip_suffix('}'))
                .ok_or_else(|| format!("invalid URI label '{part}'"))?;
            let key = label.strip_suffix('+').unwrap_or(label);
            if key.is_empty() || labels.contains(&key) {
                return Err(format!("empty or duplicate URI label '{part}'"));
            }
            if label != key && greedy.replace(key).is_some() {
                return Err("an @http URI may contain only one greedy label".into());
            }
            labels.push(key);
        }
        let mut payload = None;
        let mut body = 0;
        for (key, member) in members(input).filter(|_| input["type"] == "structure") {
            let other = other_location(member);
            if [LABEL, QUERY, HEADER, PAYLOAD]
                .into_iter()
                .filter(|t| has(member, t))
                .count()
                + usize::from(other.is_some())
                > 1
            {
                return Err(format!(
                    "input member '{key}' has conflicting HTTP bindings"
                ));
            }
            let binding = if has(member, LABEL) {
                if !has(member, REQUIRED) {
                    return Err(format!("@httpLabel member '{key}' must be required"));
                }
                let index = labels
                    .iter()
                    .position(|&label| label == key)
                    .ok_or_else(|| {
                        format!("@httpLabel member '{key}' does not match a URI label in '{uri}'")
                    })?;
                if greedy == Some(key)
                    && !matches!(
                        shapes[target(member)]["type"].as_str(),
                        Some("string" | "enum")
                    )
                {
                    return Err(format!(
                        "greedy @httpLabel member '{key}' must target a string"
                    ));
                }
                match shapes[target(member)]["type"].as_str() {
                    Some(
                        "string" | "enum" | "intEnum" | "timestamp" | "boolean" | "byte" | "short"
                        | "integer" | "long" | "bigInteger" | "float" | "double" | "bigDecimal",
                    ) => (),
                    _ => {
                        return Err(format!(
                            "@httpLabel member '{key}' must target a scalar shape"
                        ));
                    }
                }
                Binding::Label {
                    position: index,
                    greedy: greedy == Some(key),
                }
            } else if has(member, QUERY) {
                Binding::Query
            } else if has(member, HEADER) {
                Binding::Header
            } else if let Some(binding) = other {
                binding
            } else {
                body += 1;
                if has(member, PAYLOAD) && payload.replace(key).is_some() {
                    return Err(format!("{id}: multiple @httpPayload members"));
                }
                if has(member, "smithy.api#nestedProperties")
                    && shapes[target(member)]["type"] != "structure"
                {
                    return Err(format!(
                        "{id}${key}: @nestedProperties must target a structure"
                    ));
                }
                if has(member, PAYLOAD) {
                    Binding::Payload
                } else {
                    Binding::Document
                }
            };
            let member = Member::new(shapes, key, member, binding);
            let name = member.wire;
            if binding == Binding::Query && request.uses_query(name) {
                return Err(format!(
                    "multiple input members bound to query parameter '{name}'"
                ));
            }
            if binding == Binding::Header && request.uses_header(name) {
                return Err(format!("multiple input members bound to header '{name}'"));
            }
            request.members.push(member);
        }
        for (index, key) in labels.iter().enumerate() {
            if !request
                .members
                .iter()
                .any(|m| matches!(m.binding, Binding::Label { position, .. } if position == index))
            {
                return Err(format!(
                    "URI label '{{{key}}}' has no matching @httpLabel input member"
                ));
            }
        }
        if let Some(key) = payload
            && body != 1
        {
            return Err(format!(
                "{id}${key}: @httpPayload must be the only body member"
            ));
        }
        Ok(request)
    }

    /// Headers, labels in URI order, queries, then body fields. Stable within each group.
    pub fn ordered(&self) -> impl Iterator<Item = &Member<'a>> {
        let mut sorted: Vec<_> = self.members.iter().collect();
        sorted.sort_by_key(|m| m.binding);
        sorted.into_iter()
    }

    /// Explicit `@httpPayload`, including nested JSON and binary bodies.
    pub fn payload(&self) -> Option<&Member<'a>> {
        self.members.iter().find(|m| m.binding == Binding::Payload)
    }

    /// Whether the explicit payload targets a blob.
    pub fn blob(&self) -> bool {
        self.payload().is_some_and(|m| m.kind == "blob")
    }

    pub(super) fn signed(&self) -> Option<&'a str> {
        self.payload()
            .filter(|m| m.signed_by.is_some())
            .map(|m| m.key)
    }

    pub(super) fn uses_header(&self, name: &str) -> bool {
        self.members
            .iter()
            .any(|m| m.binding == Binding::Header && m.wire.eq_ignore_ascii_case(name))
    }

    pub(super) fn uses_query(&self, name: &str) -> bool {
        self.members
            .iter()
            .any(|m| m.binding == Binding::Query && m.wire == name)
    }

    pub(super) fn flattened(&self) -> bool {
        self.blob() || self.members.iter().any(Member::route)
    }

    pub(super) fn order_warning(&self, service: &str, op: &str) -> Option<String> {
        let routes = self.members.iter().filter(|m| m.route());
        if routes.clone().map(|m| m.binding).is_sorted() {
            return None;
        }
        let declared: Vec<_> = routes.map(|m| m.key).collect();
        let expected: Vec<_> = self
            .ordered()
            .filter(|m| m.route())
            .map(|m| m.key)
            .collect();
        Some(format!(
            "HTTP operation '{op}' on service '{service}' (input {}) declares route input members out of order: [{}]; expected headers, then URI path labels in URI order, then queries: [{}]",
            self.id,
            declared.join(", "),
            expected.join(", ")
        ))
    }
}

/// Success or modeled error. `id` always identifies the wrapper shape.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response<'a> {
    pub id: &'a str,
    pub status: u16,
    pub members: Vec<Member<'a>>,
    pub static_header: Option<(&'a str, &'a str)>,
    /// The explicit `@httpProblem` trait, if present.
    pub problem: Option<&'a Value>,
}

impl<'a> Response<'a> {
    pub(super) fn new(
        shapes: &'a Value,
        id: &'a str,
        status: u16,
        websocket: bool,
    ) -> Result<Self, String> {
        let shape = &shapes[id];
        let mut fields = Vec::new();
        let mut payload = None;
        let mut body = 0;
        for (key, member) in members(shape) {
            let binding = if let Some(binding) = other_location(member) {
                if has(member, HEADER) || has(member, PAYLOAD) {
                    return Err(format!("{id}${key}: conflicting HTTP bindings"));
                }
                binding
            } else if !websocket && has(member, HEADER) {
                if has(member, PAYLOAD) {
                    return Err(format!(
                        "{id}${key}: conflicting @httpHeader and @httpPayload bindings"
                    ));
                }
                Binding::Header
            } else {
                body += 1;
                if has(member, PAYLOAD) {
                    if !websocket && payload.replace(key).is_some() {
                        return Err(format!("{id}: multiple @httpPayload members"));
                    }
                    Binding::Payload
                } else {
                    Binding::Document
                }
            };
            fields.push(Member::new(shapes, key, member, binding));
        }
        if let Some(key) = payload
            && body != 1
        {
            return Err(format!(
                "{id}${key}: @httpPayload must be the only response body member"
            ));
        }
        Ok(Self {
            id,
            status,
            members: fields,
            static_header: static_header(shape),
            problem: shape["traits"].get(PROBLEM),
        })
    }

    /// Response headers in declaration order.
    pub fn headers(&self) -> impl Iterator<Item = &Member<'a>> {
        self.members.iter().filter(|m| m.binding == Binding::Header)
    }

    /// Explicit `@httpPayload` on the response wrapper.
    pub fn payload(&self) -> Option<&Member<'a>> {
        self.members.iter().find(|m| m.binding == Binding::Payload)
    }

    /// Whether an explicit payload targets a blob.
    pub fn blob(&self) -> bool {
        self.members
            .iter()
            .any(|m| m.binding == Binding::Payload && m.kind == "blob")
    }
}
