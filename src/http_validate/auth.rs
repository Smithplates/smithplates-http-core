use super::{bindings::Request, has};
use serde_json::Value;
use std::sync::Arc;

const BEARER: &str = "smithy.api#httpBearerAuth";
const API_KEY: &str = "smithy.api#httpApiKeyAuth";
const COOKIE: &str = "smithplates.codegen.http#httpCookieAuth";

fn definition(shapes: &Value, id: &str) -> bool {
    matches!(
        id,
        BEARER | API_KEY | COOKIE | "smithy.api#httpBasicAuth" | "smithy.api#httpDigestAuth"
    ) || has(&shapes[id], "smithy.api#authDefinition")
}

/// A configured HTTP authentication scheme with its original wire name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Scheme<'a> {
    pub id: &'a str,
    /// `header`, `query`, or `cookie`.
    pub location: &'static str,
    pub name: &'a str,
    pub prefix: Option<&'a str>,
}

impl<'a> Scheme<'a> {
    fn new(id: &'a str, config: &'a Value) -> Result<Self, String> {
        let name = config["name"].as_str().unwrap_or_default();
        let (location, name, prefix) = match id {
            BEARER => ("header", "Authorization", Some("Bearer")),
            COOKIE => {
                if name.is_empty()
                    || !name
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"!#$%&'*+.^_`|~-".contains(&c))
                {
                    return Err("@httpCookieAuth name must be a valid HTTP cookie name".into());
                }
                ("cookie", name, None)
            }
            API_KEY => {
                if name.is_empty() {
                    return Err("@httpApiKeyAuth name must not be empty".into());
                }
                match config["in"].as_str() {
                    Some("query") if config.get("scheme").is_some() => {
                        return Err(
                            "@httpApiKeyAuth scheme is only supported when in is 'header'".into(),
                        );
                    }
                    Some("header") => ("header", name, config["scheme"].as_str()),
                    Some("query") => ("query", name, None),
                    _ => {
                        return Err(
                            "@httpApiKeyAuth requires 'in' to be 'header' or 'query'".into()
                        );
                    }
                }
            }
            _ => return Err(format!("authentication scheme '{id}' is not supported")),
        };
        Ok(Self {
            id,
            location,
            name,
            prefix,
        })
    }

    fn wire_binding(&self) -> (&str, &str) {
        // Cookies reserve the entire Cookie header for conflict detection.
        if self.location == "cookie" {
            ("header", "Cookie")
        } else {
            (self.location, self.name)
        }
    }
}

pub(super) struct Catalog<'a> {
    schemes: Arc<[Scheme<'a>]>,
    defaults: Vec<Scheme<'a>>,
}

/// Service configuration and effective authentication choices for one operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alternatives<'a> {
    /// All configured schemes, service defaults first, then remaining IDs in sorted order.
    pub schemes: Arc<[Scheme<'a>]>,
    /// Ordered alternatives after applying `@auth`. Empty for a public operation.
    pub active: Vec<Scheme<'a>>,
    /// `@optionalAuth` permits anonymous fallback after active choices.
    pub optional: bool,
}

impl<'a> Catalog<'a> {
    pub(super) fn new(shapes: &'a Value, api: &'a Value) -> Result<Self, String> {
        let mut schemes = Vec::new();
        for (id, config) in api["traits"].as_object().into_iter().flatten() {
            if definition(shapes, id) {
                schemes.push(Scheme::new(id, config)?);
            }
        }
        schemes.sort_by_key(|s| s.id);
        let mut catalog = Self {
            defaults: schemes.clone(),
            schemes: schemes.into(),
        };
        catalog.defaults = catalog.resolve(shapes, api)?;
        Arc::make_mut(&mut catalog.schemes).sort_by_key(|s| {
            catalog
                .defaults
                .iter()
                .position(|d| d.id == s.id)
                .unwrap_or(usize::MAX)
        });
        Ok(catalog)
    }

    fn resolve(&self, shapes: &Value, owner: &Value) -> Result<Vec<Scheme<'a>>, String> {
        let Some(auth) = owner["traits"].get("smithy.api#auth") else {
            return Ok(self.defaults.clone());
        };
        let mut result = Vec::new();
        for value in auth
            .as_array()
            .ok_or("@auth must be an array of scheme IDs")?
        {
            let id = value
                .as_str()
                .ok_or("@auth requires authentication scheme IDs")?;
            if !definition(shapes, id) {
                return Err(format!(
                    "@auth references '{id}', which is not a defined authentication scheme"
                ));
            }
            let scheme = self.schemes.iter().find(|s| s.id == id).ok_or_else(|| {
                format!("@auth references '{id}', but that scheme is not configured on the service")
            })?;
            if !result.contains(scheme) {
                result.push(*scheme);
            }
        }
        Ok(result)
    }

    pub(super) fn operation(&self, shapes: &Value, op: &Value) -> Result<Alternatives<'a>, String> {
        let active = self.resolve(shapes, op)?;
        let optional = !active.is_empty() && has(op, "smithy.api#optionalAuth");
        Ok(Alternatives {
            schemes: Arc::clone(&self.schemes),
            active,
            optional,
        })
    }
}

impl Alternatives<'_> {
    /// Whether any scheme can be used, even if anonymous fallback is allowed.
    pub fn authenticated(&self) -> bool {
        !self.active.is_empty()
    }

    pub(super) fn bearer_only(&self) -> bool {
        self.active.iter().all(|s| s.id == BEARER)
    }

    pub(super) fn uses_header(&self, name: &str) -> bool {
        self.active
            .iter()
            .any(|s| matches!(s.wire_binding(), ("header", key) if key.eq_ignore_ascii_case(name)))
    }

    pub(super) fn check_bindings(&self, request: &Request<'_>) -> Result<(), String> {
        for (i, scheme) in self.active.iter().enumerate() {
            let (location, name) = scheme.wire_binding();
            let header = location == "header";
            for other in &self.active[..i] {
                let (other_location, other_name) = other.wire_binding();
                let same_name = if header {
                    name.eq_ignore_ascii_case(other_name)
                } else {
                    name == other_name
                };
                let distinct = matches!((scheme.prefix, other.prefix), (Some(a), Some(b)) if !a.eq_ignore_ascii_case(b));
                if location == other_location && same_name && !distinct {
                    let key = if header {
                        name.to_ascii_lowercase()
                    } else {
                        name.into()
                    };
                    return Err(format!(
                        "authentication schemes collide on {location} '{key}'"
                    ));
                }
            }
            if header && request.uses_header(name) {
                return Err(format!(
                    "authentication conflicts with input member bound to header '{name}'"
                ));
            }
            if !header && request.uses_query(name) {
                return Err(format!(
                    "authentication conflicts with input member bound to query parameter '{name}'"
                ));
            }
        }
        if request.signed().is_some() || request.blob() {
            for key in ["Content-Type", "Content-Length", "Transfer-Encoding"] {
                if request.uses_header(key) || self.uses_header(key) {
                    let reason = format!("cannot bind transport-controlled {key} header");
                    return Err(match request.signed() {
                        Some(field) => {
                            format!("Invalid @signedBy on '{}${field}': {reason}", request.id)
                        }
                        None => reason,
                    });
                }
            }
        }
        Ok(())
    }
}
