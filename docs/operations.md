# Checked HTTP operations

Use `smithplates_http_core::http_validate::plan` on a normalized model.
Pass the complete operation list from `model::services`, including operations
on nested resources. `settings` is the normalized object for one language
(`{"http": ...}`); `root` resolves external decks. Pass the backend's
`asset: smithplates_http_core::Lookup` to check bundled override decks.

```rust
use serde_json::Value;
use smithplates_http_core::{http_validate::{self, Binding}, model};
use std::path::Path;

fn labels(input: &Value, settings: &Value, root: &Path, asset: smithplates_http_core::Lookup)
    -> Result<(), String>
{
    let model = model::normalize(input)?;
    let services = model::services(&model, model::HTTP)?;
    for service in &services {
        let plan = http_validate::plan(
            &model, &service.id, &service.operations, "rust", settings, root, asset,
        )?;
        for op in &plan.operations {
            for member in op.request.ordered() {
                if let Binding::Label { position, greedy } = member.binding {
                    println!("{} {} {position} {} {greedy}", op.service, op.id, member.key);
                }
            }
        }
    }
    Ok(())
}
```

`ServicePlan` borrows the normalized model, service ID and operation IDs.
It contains all checked `operations` in the supplied order, ordered `warnings`
and `protected` (selected authentication or signing requires original HTTP
templates). `validate` runs the checks without classpath assets and returns
`(warnings, protected)`.
Invalid service contracts fail even outside the selected tags. Target checks
run for each selected group, including model-only and runtime-only outputs.
The planner also runs `Renderer::validate` on each selected service for
bundled decks, before inspection, copying or rendering. Only roles that
contribute selected outputs run renderer checks. If neither role contributes
an output, the planner still checks the surviving bundled renderers.
Replacement filesystem decks supply their own rendering rules.

Grouped model pages see only their selected definitions. For a bundled
client page that references all selected operations, return `false` from
`Renderer::uses_model_group`. Validation, inspection and rendering then
use the service's full model list. Grouping still selects paths and tags.
Verbatim helpers check each matching model or group. Alias filters still
select copies, but aliases add no model definitions. These helpers check
the service once with an empty model list if any alias matches.

In a renderer, `programs.operation(service_id, operation_id)` looks up the
checked `Operation` by **both** absolute IDs. A shared operation can inherit
different auth and errors in each service. Two operations can also bind the
same input to different paths.

## Wire fields

All types below are exported by `http_validate`. Strings borrow the model
or ID list. Wire names are unescaped. Apply language naming and transport
encoding in the renderer.

- `Operation`: `service`, `id`, `method`, `uri`, `status: u16` (default 200),
  `websocket`, `empty_success`, `request: Request`, `response: Response`,
  `auth: Alternatives`, `operation_errors` and `service_errors`.
- `Request` and `Response`: `id` is the absolute input or output ID
  (`smithy.api#Unit` for an omitted slot). `members: Vec<Member>` preserves
  declaration order. `payload()` returns `Option<&Member>` for the explicit
  `@httpPayload`; `blob()` identifies a blob payload. `static_header` is the
  shape's explicit `Option<(&str, &str)>` name and value.
- `Request::ordered()` yields `&Member` in header, path, query, body order.
  Path labels follow the URI. Other members keep declaration order within
  their group. `Response::headers()` yields dynamic headers. `Response.status`
  is the checked success or error code. `Response.problem: Option<&Value>`
  contains the projected `@httpProblem` trait.
- `Member`: `key` is the member name, `field` the projected member (`&Value`),
  `target` its absolute shape ID, `kind` the target Smithy type, `required`
  the explicit `@required` flag. `default: Option<&Value>` resolves member
  before target. Explicit `null` cancels an inherited default. `json_name`
  respects `@jsonName`; `wire` holds the HTTP name for a route or header
  and the JSON name for a body member. `nested`, `signed_by`, `streaming`
  and `media_type` describe `@nestedProperties`, the signature member name
  and the target's streaming and media traits.
- `Member.binding` is `Binding::Header`, `Label { position: usize, greedy: bool }`,
  `Query`, `Payload` or `Document`. `position` counts labels from zero in
  the path, ignoring literal segments. `greedy` applies only to `{name+}` in
  this operation. Empty header and query names fall back to `key`.
  `Binding::Other(trait_id)` identifies `@httpQueryParams`, `@httpPrefixHeaders`
  and `@httpResponseCode`. Bundled targets reject these locations on inputs,
  outputs and modeled errors. Custom decks can still use the model.

## Authentication and errors

`auth.schemes` lists all schemes configured on the service, explicit defaults
first, then remaining schemes sorted by ID. `auth.active` is the effective
`Vec<Scheme>` in preference order, with duplicates removed at first use.
An operation's `@auth` replaces the service defaults. Empty `active` means
public; `auth.authenticated()` tests for a nonempty list. `auth.optional`
allows anonymous fallback after active choices. Each `Scheme` has `id`,
`location` (`"header"`, `"query"` or `"cookie"`), `name` and optional
`prefix`. Cookie schemes retain the cookie name and reserve the `Cookie` header.

`operation_errors: Vec<Response>` and `service_errors: Arc<[Response]>`
retain declaration order and the first reference per shape in each scope.
`op.errors()` iterates `&Response` for client dispatch: operation errors
first, then service errors whose IDs have not appeared. Use `response.id`
for the wrapper identity and `response.payload()` for the body. `empty_success`
reports the extra `@emptySuccess` trait separately from the primary status.

## Rust GET capabilities

The bundled Rust GET clients load `rust/src/http/client/get.json`.
An external deck can append `classpath:rust/src/http/client` to select
the same client. Renderer checks apply to surviving outputs of that
client, including runtime-only selections. A custom key named `bindings`
or `ureq.sync` alone still imports the shared reqwest files. Rendering
`models.rs` requires reqwest checks. A model-only output checks names
within its selected namespaces. Copying `http_problem.rs` by itself
requires no client. Whole-service checks precede overrides. When the
reqwest deck has overrides, the renderer checks wire locations and the
GET contract for document responses after selection. A fully replaced
client can handle its own bindings and document responses.

`client.bindingsOnly: true` selects the internal `bindings` variant.
`client.httpLibrary: "ureq"` with `client.mode: "sync"` selects `ureq.sync`.
Both require unauthenticated GET operations with string labels and headers,
no query or request body, and a single 2xx status that permits a body.
Only optional string headers can have defaults. The success wrapper must
contain one required, non-streaming `Document` or `Blob` payload without
response headers. The same checks apply to explicit success payloads on
async reqwest, which also supports modeled errors and its existing JSON
operations. Rust rejects binary request payloads. The language provider
checks generated identifiers and additional transport restrictions.

## Provider telemetry decks

`Renderer::telemetry(settings, role)` returns `None` by default. When it
returns a `TelemetryDeck`, the selected HTTP role expands that builtin
resource directory with the supplied ordered variant keys after the primary,
model and additional decks. The provider owns the resource directory, paths
and signal selection. Core appends artifacts without hardcoding a telemetry
path or role mapping.
