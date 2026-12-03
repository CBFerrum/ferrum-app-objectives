//! Objectives' connector with HR (`objectives_hr`): an objective put into its owner's appraisal as a goal.
//!
//! Nothing of HR's is written from here. The action asks HR's own operation (`hr.appraisal.set_goal`) through the gate,
//! in the action's transaction, with a key: HR keeps one goal per reference, so asking again for the same objective and
//! appraisal updates its words and note and never adds a second. Who may read or write an appraisal is HR's roles' alone:
//! the appraisal is read as the caller, and a caller who may not write it is refused before anything is sent.

use async_trait::async_trait;
use ferrum_domain::util::{d, id, s};
use ferrum_kernel::capability::Invocation;
use ferrum_kernel::vault::Vault;
use ferrum_kernel::{Action, Doc, DocHook, Error, HookCtx, Result};
use serde_json::{Value, json};

/// HR's operation, declared in `objectives_hr` with the versions it was built for.
const SET_GOAL: &str = "hr.appraisal.set_goal";

/// The one thing refused when the appraisal is not the caller's to use: the same words whether it does not exist or
/// is not theirs to read, so nothing is learnt about an appraisal one may not see.
const NO_APPRAISAL: &str = "is not an appraisal of yours to put this in, or does not exist";

pub struct ReviewHook {
    /// This app's own handle on the vault: it proves the call is Objectives', and stays inside this crate.
    pub handle: Vault,
}

#[async_trait]
impl DocHook for ReviewHook {
    fn name(&self) -> &'static str {
        "objectives.review"
    }

    async fn action(&self, hc: &mut HookCtx<'_>, name: &str, doc: &Doc, params: &Value) -> Result<Option<Value>> {
        if name != "add_to_review" {
            return Ok(None);
        }
        let appraisal = params["appraisal"].as_str().and_then(|v| v.parse().ok()).ok_or_else(|| Error::field("appraisal", "is required"))?;
        // As the caller: not found and not readable are one answer.
        let appraised = match hc.kernel.get_tx(hc.ctx, hc.tx, "Appraisal", appraisal, false).await {
            Ok(a) => a,
            Err(Error::NotFound(_) | Error::Forbidden(_)) => return Err(Error::field("appraisal", NO_APPRAISAL)),
            Err(e) => return Err(e),
        };
        hc.ctx.require("Appraisal", Action::Write)?;
        let owner = s(doc, "owner").map(str::to_lowercase);
        if owner.is_none() || owner != s(&appraised, "employee_user").map(str::to_lowercase) {
            return Err(Error::field("appraisal", "is not this objective's owner's: an objective goes into its own owner's appraisal"));
        }
        let objective = id(doc, "id").ok_or_else(|| Error::internal("an objective without an id"))?;
        // Where it stands, as figures: the score on the workspace's scale when it is closed, else its progress.
        let note = match (s(doc, "status"), s(doc, "score_on_scale")) {
            (Some("Closed"), Some(score)) => score.to_string(),
            _ => format!("{}%", d(doc, "progress").normalize()),
        };
        let title = s(doc, "title").unwrap_or_default();
        let input = json!({"id": appraisal.to_string(), "params": {"title": title, "reference_entity": "Objective", "reference_id": objective.to_string(), "note": note}});
        let key = format!("review:{appraisal}:{objective}:{note}");
        let receipt = hc.kernel.call_tx(&self.handle, hc.ctx, hc.tx, &Invocation::new(SET_GOAL, input).key(key)).await?;
        Ok(Some(json!({"goal": receipt.result.get("goal").cloned().unwrap_or(Value::Null)})))
    }
}
