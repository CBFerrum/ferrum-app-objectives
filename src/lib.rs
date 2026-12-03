//! Portfolio and objectives (FERRUM-ECOSYSTEM-011): objectives aligned to their parents, key
//! results measured by check-ins, progress rolled up the tree, and the projects and portfolios
//! behind them (Projects' records).
//!
//! * `okr`: key results' progress from their latest check-in, objectives' progress as the average
//!   of their key results and the objectives aligned to them, alignment that never loops, periods
//!   within the parent's, and closing with a score; key results measured from the records with
//!   their owner's rights (by a query of their own, or, with Metrics, a certified metric they name),
//!   and reminders to check in on the others.
//!
//! This app's own design; no code was copied (docs/PROVENANCE.md). Hooks are registered per entity,
//! so a workspace without the `objectives` package never runs them.

mod okr;
mod review;

use ferrum_domain::reports::ReportSource;
use ferrum_kernel::{Doc, HookRegistry, Kernel, Result};
use serde_json::Value;
use std::sync::Arc;
use uuid::Uuid;

include!(concat!(env!("OUT_DIR"), "/packages.rs"));
include!(concat!(env!("OUT_DIR"), "/ui.rs"));

/// This app's manifest (`app.yaml`).
pub const MANIFEST: &str = include_str!("../app.yaml");

/// This app's metadata packages, embedded at build time.
pub fn packages() -> std::result::Result<Vec<ferrum_meta::Package>, ferrum_meta::MetaError> {
    ferrum_meta::catalog::load_embedded(EMBEDDED)
}

/// Registers this app's document hooks.
/// Call it inside the platform's registration of the app, `hooks.app("objectives", …)`: it takes its own vault handle there,
/// which its connector with HR calls HR's operation with.
pub fn register(hooks: &mut HookRegistry) {
    let handle = hooks.vault();
    hooks
        .register("Objective", Arc::new(okr::ObjectiveHook))
        .register("KeyResult", Arc::new(okr::KeyResultHook))
        .register("CheckIn", Arc::new(okr::CheckInHook))
        .register("OkrCycle", Arc::new(okr::CycleHook))
        .register("ObjectiveTemplate", Arc::new(okr::TemplateHook));
    // The connector with HR: only where Objectives and Reviews is installed.
    hooks.scoped(&[HR_CONNECTOR_PACKAGE.to_string()], |h| {
        h.register("Objective", Arc::new(review::ReviewHook { handle }));
    });
}

/// The connector with HR.
pub const HR_CONNECTOR_PACKAGE: &str = "objectives_hr";

/// The manifest of the connector app with HR (`connectors/hr/app.yaml`): its package is `objectives_hr`, its code this
/// crate's. It ships with Objectives.
pub const HR_CONNECTOR_MANIFEST: &str = include_str!("../connectors/hr/app.yaml");

/// The connector with Metrics' package.
pub const CONNECTOR_PACKAGE: &str = "objectives_metrics";

/// The manifest of the connector app with Metrics (`connectors/metrics/app.yaml`): its package is
/// `objectives_metrics`, its code this crate's. It ships with Objectives.
pub const CONNECTOR_MANIFEST: &str = include_str!("../connectors/metrics/app.yaml");

/// This app's reports: none of its own yet.
pub fn reports() -> Vec<Arc<dyn ReportSource>> {
    vec![]
}

/// Upkeep, for one workspace: the day's measure of key results measured from the records, and reminders to check in
/// on the others.
pub async fn maintenance(k: &Kernel, tenant: Uuid) -> Result<()> {
    okr::upkeep(k, tenant).await
}

/// A document from JSON.
pub(crate) fn obj(v: Value) -> Doc {
    v.as_object().cloned().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_interface_is_a_release_the_platform_takes() {
        let m = ferrum_apps::AppManifest::parse(MANIFEST).expect("app.yaml");
        assert_eq!(m.routes(), vec![("objectives".to_string(), vec![])]);
        let files = UI.iter().map(|(p, b)| (p.to_string(), b.to_vec())).collect();
        let ui = ferrum_apps::ui::prepare("objectives", files).expect("ui/dist is an interface release");
        assert!(UI.iter().any(|(p, _)| *p == "index.html") && !UI.iter().any(|(p, _)| p.starts_with('.')), "{}", ui.digest);
        let connector = ferrum_apps::AppManifest::parse(CONNECTOR_MANIFEST).expect("connectors/metrics/app.yaml");
        assert_eq!(connector.packages, vec![CONNECTOR_PACKAGE.to_string()]);
        let hr = ferrum_apps::AppManifest::parse(HR_CONNECTOR_MANIFEST).expect("connectors/hr/app.yaml");
        assert_eq!(hr.packages, vec![HR_CONNECTOR_PACKAGE.to_string()]);
    }
}
