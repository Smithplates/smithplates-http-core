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
            let mut emit_models = true;
            for role in ["server", "client"] {
                let target = &section[role];
                if !target.is_object() {
                    continue;
                }
                let deck::Selection {
                    outputs,
                    bundled,
                    renderer_variants,
                    grouped_models,
                } = deck::select(self, entry, role, emit_models, renderer.as_deref())?;
                if bundled {
                    emit_models = false;
                }
                if selected.is_empty() {
                    continue;
                }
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
                    target,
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
                        if renderer_variants.contains(variant) {
                            continue;
                        }
                        // Use the same namespace and binding filters as job_view.
                        for group in plan.expand(&outputs[output]) {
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
    for (path, artifact, group) in jobs {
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
