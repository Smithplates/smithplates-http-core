use crate::{
    Backend, Generation, Lookup, Strategy,
    deck::{self, Artifact, Source},
    external::Programs,
    http_validate,
    model::{self, Service},
    namespace,
};
use serde_json::Value;
pub use smithplates_codegen_core::planner::*;
use std::{collections::BTreeMap, path::Path};
type Result<T> = std::result::Result<T, String>;
/// A reused operation can have different authentication and errors per service.
pub type Operations<'a> = BTreeMap<&'a str, BTreeMap<&'a str, http_validate::Operation<'a>>>;

/// A configured language with access to the caller's complete asset catalog.
/// A filesystem-only target needs no bundled renderer.
pub struct Target<'a> {
    pub model: &'a Value,
    pub language: &'a str,
    pub settings: &'a Value,
    pub root: &'a Path,
    pub backend: Option<Backend>,
    pub asset: Lookup,
    pub http_page: Lookup,
    /// Additional override rules for classpath decks supplied by the host.
    pub check_override: fn(&Artifact, &Artifact) -> Result<()>,
}

impl Target<'_> {
    pub fn generate(&self, result: &mut Generation, inspect: &mut Inspection<'_>) -> Result<()> {
        let strategy = self.strategy()?;
        let available = model::services(self.model, model::HTTP)?;
        let (warnings, mut programs) = self.check(&available)?;
        result.warnings.extend(warnings);
        self.render(&available, &strategy, &mut programs, result, inspect)
    }

    /// Resolve HTTP-specific names independently of any other output.
    pub fn strategy(&self) -> Result<Strategy> {
        match self.language {
            "python" => Strategy::python_http(self.model),
            "java" if crate::settings::java_entities(self.settings) => {
                let http = serde_json::json!({
                    "http": self.settings["http"],
                    "enableExternalTemplates": self.settings["enableExternalTemplates"]
                });
                Strategy::configured(self.language, &http, self.root)
            }
            _ => Strategy::configured(self.language, self.settings, self.root),
        }
    }

    /// Validate the complete service set before any feature loads a page.
    pub fn check<'a>(&'a self, available: &'a [Service]) -> Result<(Vec<String>, Programs<'a>)> {
        let mut warnings = Vec::new();
        let mut programs = Programs::new(false);
        programs.http_page = self.http_page;
        for service in available {
            let plan = http_validate::plan(
                self.model,
                &service.id,
                &service.operations,
                self.language,
                self.settings,
                self.root,
                self.asset,
            )?;
            if plan.protected {
                programs.protect_http();
            }
            warnings.extend(plan.warnings);
            programs.operations.insert(
                &service.id,
                plan.operations.into_iter().map(|op| (op.id, op)).collect(),
            );
        }
        Ok((warnings, programs))
    }

    /// Add HTTP artifacts to the caller's checked output tree.
    pub fn render(
        &self,
        available: &[Service],
        strategy: &Strategy,
        programs: &mut Programs<'_>,
        result: &mut Generation,
        inspect: &mut Inspection<'_>,
    ) -> Result<()> {
        let Self {
            language,
            model,
            settings,
            root,
            ..
        } = *self;
        let section = &settings["http"];
        let renderer = self.backend.map(|backend| (backend.renderer)(model));
        for (index, entry) in section["outputs"]
            .as_array()
            .ok_or("missing outputs")?
            .iter()
            .enumerate()
        {
            let selected = model::select(model, available, entry);
            if skip_empty(
                &selected,
                entry,
                available,
                model::HTTP,
                &format!("{language}.http.outputs[{index}]"),
                result,
            ) {
                continue;
            }
            if language == "rust" && selected.len() > 1 {
                return Err(
                    "bundled Rust client requires exactly one selected service per output".into(),
                );
            }
            let models = model::reachable(model, &selected)?;
            let aliases = aliases(model, &selected, &models)?;
            let roles = deck::select_entry(self, entry, renderer.as_deref())?;
            if selected.is_empty() {
                continue;
            }
            for (role, selection) in roles {
                let deck::Selection {
                    outputs,
                    renderer_variants,
                    grouped_models,
                    ..
                } = selection;
                let plan = Plan {
                    model,
                    settings,
                    language,
                    entry,
                    services: &selected,
                    models: &models,
                    aliases: &aliases,
                    root,
                    strategy,
                    section,
                    target: &section[role],
                };
                if let Some(renderer) = &renderer {
                    let validate = |service: &Service, models: &[String], variant: &str| {
                        let package = plan.package(namespace(&service.id));
                        let mut view = plan.view(service, &package);
                        view.role = role;
                        view.models = models;
                        view.variant = variant;
                        renderer
                            .validate(&view, programs)
                            .map_err(|e| format!("{language}.http.outputs[{index}] {role}: {e}"))
                    };
                    for service in &selected {
                        for &variant in &renderer_variants {
                            validate(service, &models, variant)?;
                        }
                    }
                    for (output, variant) in grouped_models {
                        let artifact = &outputs[output];
                        // Tags can repeat a definition even when the ungrouped
                        // service already passed the same renderer's checks.
                        let tagged_page = matches!(artifact.source, Source::Bundled)
                            && artifact.binding.group_by.as_deref() == Some("tag");
                        if renderer_variants.contains(variant) && !tagged_page {
                            continue;
                        }
                        let copies = matches!(artifact.source, Source::Copy(_));
                        let groups = plan.expand(artifact);
                        // Alias helpers select paths, not model definitions.
                        // Check the service once if any alias matched.
                        if copies
                            && artifact
                                .binding
                                .filters
                                .iter()
                                .any(|f| f["kind"] == "alias")
                        {
                            if let Some(group) = groups.first() {
                                validate(group.service, &[], variant)?;
                            }
                            continue;
                        }
                        for mut group in groups {
                            scope_models(renderer.as_ref(), artifact, &mut group);
                            // Copies use the subject or group as a filter and
                            // emit no definitions. Repeated tags are adjacent.
                            if copies {
                                if let Some(id) = group.subject {
                                    group.members = Some(vec![id.to_owned()]);
                                } else if let Some(ids) = &mut group.members {
                                    ids.dedup();
                                }
                            }
                            validate(
                                group.service,
                                group.members.as_deref().unwrap_or(&models),
                                variant,
                            )?;
                        }
                    }
                }
                run(&plan, &outputs, self.backend, programs, result, inspect)
                    .map_err(|e| format!("{language}.http.outputs[{index}] {role}: {e}"))?;
            }
        }
        Ok(())
    }
}

fn scope_models(renderer: &dyn crate::Renderer, artifact: &Artifact, group: &mut Group<'_>) {
    if artifact.binding.kind == "model"
        && group.members.is_some()
        && matches!(artifact.source, Source::Bundled)
        && !renderer.uses_model_group(&artifact.template)
    {
        group.members = None;
    }
}

/// Execute a checked deck, including model pages requested by another feature.
pub fn run(
    plan: &Plan<'_>,
    outputs: &[Artifact],
    backend: Option<Backend>,
    programs: &mut Programs<'_>,
    result: &mut Generation,
    inspect: &mut Inspection<'_>,
) -> Result<()> {
    let mut paths = BTreeMap::new();
    let mut jobs = vec![];
    for artifact in outputs {
        plan.jobs(artifact, &mut paths, &mut jobs)?;
    }
    let mut cache = backend.map(|b| (b.renderer)(plan.model));
    for (path, artifact, mut group) in jobs {
        if let Some(renderer) = cache.as_deref() {
            scope_models(renderer, artifact, &mut group);
        }
        let package = plan.package(namespace(&group.service.id));
        let view = plan.job_view(artifact, &group, &package);
        if let Some((wanted, contexts)) = inspect {
            if path == *wanted && !matches!(artifact.source, Source::Copy(_)) {
                contexts.push(programs.inspect(&view)?);
            }
            continue;
        }
        let data = match &artifact.source {
            Source::Copy(bytes) => bytes.clone(),
            Source::Template(dir) => programs
                .render(&view, dir)
                .map_err(|e| format!("{}: {e}", artifact.id))?
                .into_bytes(),
            Source::Bundled => {
                let Some(backend) = backend else {
                    return Err(format!("no bundled renderer for {}", artifact.id));
                };
                // A model group narrows the set of reserved class names.
                let text = if artifact.binding.kind == "model" && group.members.is_some() {
                    (backend.renderer)(plan.model).render(&view, programs)
                } else {
                    cache.as_mut().unwrap().render(&view, programs)
                };
                text.map_err(|e| format!("{} ({}): {e}", artifact.id, group.service.id))?
                    .into_bytes()
            }
        };
        result.insert(&path, data)?;
    }
    Ok(())
}
