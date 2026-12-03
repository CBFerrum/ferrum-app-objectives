//! Objectives' connector with HR (`objectives_hr`) against a real PostgreSQL (`FERRUM_OBJECTIVES_HR_TEST_DATABASE_URL`,
//! default `postgres://ferrum:ferrum@localhost:5432/ferrum_objectives_hr_test`; reset first), with HR, Projects and
//! ERP installed: a person puts their own objective into their own appraisal as a goal through HR's operation, once
//! per appraisal, and only into the review of the person who owns it; HR's refusals reach the caller; without the
//! connector there is no such action; and nothing of HR's is written from this crate's code.

use chrono::{Duration, Utc};
use ferrum_kernel::capability::Invocation;
use ferrum_kernel::tenant::NewTenant;
use ferrum_kernel::{Ctx, Db, DbConfig, Doc, Error, HookRegistry, Kernel, KernelSettings, ListQuery};
use ferrum_meta::Catalog;
use serde_json::{Value, json};
use std::sync::Arc;
use uuid::Uuid;

const PW: &str = "Correct-Horse-9";

fn obj(v: Value) -> Doc {
    v.as_object().cloned().expect("an object")
}

fn uid(v: &Value) -> Uuid {
    v.as_str().unwrap_or_else(|| panic!("not an id: {v}")).parse().unwrap()
}

/// What opens the test's vault: the database password of `url`, with Argon2id kept cheap for tests.
fn opener(url: &str) -> ferrum_kernel::vault::Opener {
    ferrum_kernel::vault::Opener {
        database_url: url.to_string(),
        file: "/nonexistent/root.key".into(),
        kdf: ferrum_kernel::vault::Kdf { m_kib: 64, t: 1, p: 1 },
        ..Default::default()
    }
}

struct T {
    k: Arc<Kernel>,
    tenant: Uuid,
    slug: String,
    admin: Ctx,
}

impl T {
    async fn new(k: &Arc<Kernel>, slug: &str, packages: &[&str]) -> T {
        let tenant = k
            .create_tenant(NewTenant {
                slug: slug.into(),
                name: format!("{slug} Ltd"),
                admin_email: format!("admin@{slug}.test"),
                admin_password: PW.into(),
                admin_name: None,
                packages: packages.iter().map(|p| p.to_string()).collect(),
                settings: Some(json!({"timezone": "UTC"})),
            })
            .await
            .expect("tenant");
        let session = k.login(slug, &format!("admin@{slug}.test"), PW).await.expect("login");
        let admin = k.load_ctx(tenant, session.user, Some(session.token_version), "it".into()).await.expect("ctx");
        T { k: k.clone(), tenant, slug: slug.into(), admin }
    }
    async fn user(&self, email: &str, roles: &[&str]) -> Ctx {
        let roles: Vec<String> = roles.iter().map(|r| r.to_string()).collect();
        let id = self.k.create_user(&self.admin, email, email, Some(PW), &roles, false).await.unwrap_or_else(|e| panic!("user {email}: {e:?}"));
        let s = self.k.login(&self.slug, email, PW).await.expect("login");
        self.k.load_ctx(self.tenant, id, Some(s.token_version), "it".into()).await.expect("user ctx")
    }
    async fn insert(&self, ctx: &Ctx, entity: &str, v: Value) -> Doc {
        self.k.insert(ctx, entity, obj(v)).await.unwrap_or_else(|e| panic!("insert {entity}: {e:?}"))
    }
    async fn get(&self, ctx: &Ctx, entity: &str, id: Uuid) -> Doc {
        self.k.get(ctx, entity, id, false).await.unwrap_or_else(|e| panic!("get {entity}: {e:?}"))
    }
    async fn one(&self, ctx: &Ctx, entity: &str, filters: Value) -> Doc {
        let q = ListQuery { filters: ferrum_kernel::query::parse_filters(&filters).unwrap(), limit: Some(50), ..Default::default() };
        let rows = self.k.list(ctx, entity, &q).await.unwrap_or_else(|e| panic!("list {entity}: {e:?}")).rows;
        assert_eq!(rows.len(), 1, "one {entity} of {filters}");
        rows[0].clone()
    }
    async fn add(&self, who: &Ctx, objective: Uuid, appraisal: Uuid) -> ferrum_kernel::Result<Value> {
        self.k.run_action(who, "Objective", objective, "add_to_review", json!({"appraisal": appraisal.to_string()})).await
    }
    /// An active objective of `owner`, with one key result that stands at `value` of 10 on the day before today.
    async fn objective(&self, who: &Ctx, owner: &str, title: &str, value: &str) -> Uuid {
        let today = Utc::now().date_naive();
        let o = self
            .insert(
                who,
                "Objective",
                json!({"title": title, "owner": owner, "starts_on": (today - Duration::days(30)).to_string(), "ends_on": (today + Duration::days(60)).to_string()}),
            )
            .await;
        let o = uid(&o["id"]);
        let kr = self.insert(who, "KeyResult", json!({"objective": o.to_string(), "title": "Stand", "start_value": "0", "target_value": "10"})).await;
        self.check_in(who, uid(&kr["id"]), value, 1).await;
        o
    }
    async fn check_in(&self, who: &Ctx, kr: Uuid, value: &str, days_ago: i64) {
        let day = (Utc::now().date_naive() - Duration::days(days_ago)).to_string();
        self.insert(who, "CheckIn", json!({"key_result": kr.to_string(), "date": day, "value": value, "confidence": "On Track"})).await;
    }
    async fn goals(&self, who: &Ctx, appraisal: Uuid) -> Vec<Value> {
        self.get(who, "Appraisal", appraisal).await["goals"].as_array().cloned().unwrap_or_default()
    }
}

fn mine(goals: &[Value], objective: Uuid) -> Vec<Value> {
    goals.iter().filter(|g| g["reference_id"] == json!(objective.to_string())).cloned().collect()
}

#[test]
fn an_objective_in_a_review() {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().thread_stack_size(16 << 20).build().unwrap();
    rt.block_on(async { tokio::spawn(scenario()).await.unwrap() });
}

async fn scenario() {
    let url =
        std::env::var("FERRUM_OBJECTIVES_HR_TEST_DATABASE_URL").unwrap_or_else(|_| "postgres://ferrum:ferrum@localhost:5432/ferrum_objectives_hr_test".into());
    let db = Db::connect(DbConfig { url: url.clone(), max_connections: 16, ..Default::default() }).await.expect("connect");
    sqlx::raw_sql("drop schema if exists vault cascade; drop schema if exists public cascade; create schema public;").execute(&db.pool).await.expect("reset");
    ferrum_kernel::vault::open(&db, opener(&url), false).await.expect("the vault");
    let mut packages = ferrum_domain::packages().expect("platform packages");
    packages.extend(ferrum_app_erp::packages().expect("ERP's packages"));
    packages.extend(ferrum_app_projects::packages().expect("Projects' packages"));
    let hr_packages = ferrum_app_hr::packages().expect("HR's packages");
    let hr_names: Vec<String> = hr_packages.iter().map(|p| p.name().to_string()).collect();
    packages.extend(hr_packages);
    // Objectives and its connector with HR; Metrics' connector needs Metrics' packages (tests/metrics_it.rs).
    let ours: Vec<_> =
        ferrum_app_objectives::packages().expect("app packages").into_iter().filter(|p| p.name() != ferrum_app_objectives::CONNECTOR_PACKAGE).collect();
    let own: Vec<String> = ours.iter().map(|p| p.name().to_string()).collect();
    packages.extend(ours);
    let catalog = Catalog::from_packages(packages).expect("catalog");
    let mut hooks = HookRegistry::default();
    ferrum_domain::register(&mut hooks);
    hooks.app("erp", &[], ferrum_app_erp::register);
    ferrum_app_projects::register(&mut hooks);
    hooks.app("hr", &[], ferrum_app_hr::register);
    hooks.own("hr", &hr_names);
    hooks.app("objectives", &[], ferrum_app_objectives::register);
    hooks.own("objectives", &own);
    let k = Kernel::boot(db, catalog, hooks, KernelSettings::default(), None).await.expect("boot");
    ferrum_domain::maintenance(&k).await.expect("partitions");

    // ───────────── a company, three people and a review cycle ─────────────
    let t = T::new(&k, "revs", &["objectives", "hr", "objectives_hr"]).await;
    let hr = t.user("hr@revs.test", &["HR Manager", "Objectives Owner"]).await;
    let asha = t.user("asha@revs.test", &["Employee", "Objectives Owner"]).await;
    let omar = t.user("omar@revs.test", &["Employee", "Objectives Owner"]).await;
    let maya = t.user("maya@revs.test", &["Employee", "Objectives Owner"]).await;
    let inr = t.one(&t.admin, "Currency", json!({"code": "INR"})).await;
    let company = t.insert(&t.admin, "Company", json!({"company_name": "Revs Pvt Ltd", "abbr": "REV", "default_currency": inr["id"]})).await;
    let employee = |first: &str, extra: Value| {
        let mut v = obj(json!({"first_name": first, "last_name": "Test", "company": company["id"], "date_of_joining": "2024-06-01"}));
        v.extend(obj(extra));
        Value::Object(v)
    };
    let maya_emp = t.insert(&t.admin, "Employee", employee("Maya", json!({"user": "maya@revs.test"}))).await;
    let asha_emp = t.insert(&t.admin, "Employee", employee("Asha", json!({"user": "asha@revs.test", "reports_to": maya_emp["id"]}))).await;
    let omar_emp = t.insert(&t.admin, "Employee", employee("Omar", json!({"user": "omar@revs.test", "reports_to": maya_emp["id"]}))).await;
    let template = t
        .insert(
            &hr,
            "AppraisalTemplate",
            json!({"template_title": "Core", "goals": [{"kra": "Delivery", "per_weightage": "60"}, {"kra": "Quality", "per_weightage": "40"}]}),
        )
        .await;
    let cycle =
        t.insert(&hr, "AppraisalCycle", json!({"cycle_name": "H2 2026", "company": company["id"], "start_date": "2026-10-01", "end_date": "2027-03-31"})).await;
    t.k.run_action(&hr, "AppraisalCycle", uid(&cycle["id"]), "start", json!({"appraisal_template": template["id"]})).await.expect("cycle started");
    let review_of = |emp: &Doc| {
        let (t, hr, cycle, id) = (&t, &hr, &cycle, emp["id"].clone());
        async move { uid(&t.one(hr, "Appraisal", json!({"employee": id, "appraisal_cycle": cycle["id"]})).await["id"]) }
    };
    let (asha_review, omar_review) = (review_of(&asha_emp).await, review_of(&omar_emp).await);

    // ───────────── an_objective_becomes_a_goal_of_its_owners_appraisal ─────────────
    let ashas = t.objective(&asha, "asha@revs.test", "Ship the thing", "6.25").await;
    let out = t.add(&asha, ashas, asha_review).await.expect("added to her own review");
    assert!(out["goal"].is_string(), "{out}");
    let goals = t.goals(&hr, asha_review).await;
    assert_eq!(goals.len(), 3, "the template's two and this one");
    let g = mine(&goals, ashas);
    assert_eq!(g.len(), 1);
    assert_eq!((g[0]["kra"].as_str(), g[0]["reference_entity"].as_str(), g[0]["note"].as_str()), (Some("Ship the thing"), Some("Objective"), Some("62.5%")));

    // ───────────── adding_again_updates_and_never_duplicates ─────────────
    let kr = uid(&t.one(&asha, "KeyResult", json!({"objective": ashas.to_string()})).await["id"]);
    t.check_in(&asha, kr, "8", 0).await;
    t.add(&asha, ashas, asha_review).await.expect("again");
    let g = mine(&t.goals(&hr, asha_review).await, ashas);
    assert_eq!((g.len(), g[0]["note"].as_str()), (1, Some("80%")), "one goal, the new figure");
    let once = Invocation::new("objectives_hr.objective.add_to_review", json!({"id": ashas.to_string(), "params": {"appraisal": asha_review.to_string()}}))
        .key("review-1");
    let first = t.k.invoke(&asha, once.clone()).await.expect("through the gate");
    let again = t.k.invoke(&asha, once).await.expect("repeated");
    assert!(!first.repeated && again.repeated, "the same standing again answers what it answered");
    assert_eq!(mine(&t.goals(&hr, asha_review).await, ashas).len(), 1);

    // ───────────── only_into_ones_own_review ─────────────
    let omars = t.objective(&omar, "omar@revs.test", "Omar's own", "3").await;
    let theirs = t.add(&omar, omars, asha_review).await;
    let nowhere = t.add(&omar, omars, Uuid::now_v7()).await;
    for r in [&theirs, &nowhere] {
        assert!(matches!(r, Err(Error::Validation(_))), "an appraisal one may not see: {r:?}");
    }
    assert_eq!(format!("{theirs:?}"), format!("{nowhere:?}"), "the same words for one that is not theirs to read and one that does not exist");
    let across = t.add(&asha, ashas, omar_review).await;
    assert!(matches!(across, Err(Error::Validation(_))), "her objective into someone else's review: {across:?}");
    let by_hr = t.add(&hr, omars, asha_review).await;
    assert!(format!("{by_hr:?}").contains("owner"), "even one who may write the appraisal cannot put another person's objective in: {by_hr:?}");
    assert!(mine(&t.goals(&hr, asha_review).await, omars).is_empty() && mine(&t.goals(&hr, omar_review).await, ashas).is_empty());
    let mut read_only = asha.clone();
    read_only.read_only = true;
    let ro = t.add(&read_only, ashas, asha_review).await;
    assert!(matches!(ro, Err(Error::Forbidden(_))), "one who may only read appraisals: {ro:?}");
    let stranger = t.user("zed@revs.test", &["Objectives Owner"]).await;
    let zeds = t.objective(&stranger, "zed@revs.test", "Zed's", "1").await;
    assert!(t.add(&stranger, zeds, asha_review).await.is_err(), "no HR role at all");
    // A draft is not in anyone's review yet.
    let draft = t
        .insert(
            &asha,
            "Objective",
            json!({"title": "Not yet", "owner": "asha@revs.test", "status": "Draft",
                   "starts_on": (Utc::now().date_naive()).to_string(), "ends_on": (Utc::now().date_naive() + Duration::days(30)).to_string()}),
        )
        .await;
    assert!(t.add(&asha, uid(&draft["id"]), asha_review).await.is_err(), "a draft objective");

    // ───────────── a_submitted_appraisal_takes_nothing ─────────────
    // Each save is made from the appraisal as it stands: the employee changes their scores only, the manager theirs.
    let scores = |ap: &Doc, field: &str, v: &[&str]| {
        let mut goals = ap["goals"].as_array().unwrap().clone();
        for (g, s) in goals.iter_mut().zip(v) {
            g[field] = json!(s);
        }
        obj(json!({"goals": goals}))
    };
    let ap = t.get(&hr, "Appraisal", omar_review).await;
    t.k.update(&omar, "Appraisal", omar_review, scores(&ap, "self_score", &["5", "4"]), None).await.expect("self scores");
    t.k.run_action(&omar, "Appraisal", omar_review, "submit_self_review", json!({})).await.expect("sent on");
    let ap = t.get(&hr, "Appraisal", omar_review).await;
    t.k.update(&maya, "Appraisal", omar_review, scores(&ap, "manager_score", &["4", "3"]), None).await.expect("manager scores");
    t.k.run_action(&maya, "Appraisal", omar_review, "complete_manager_review", json!({})).await.expect("for sign-off");
    k.submit(&hr, "Appraisal", omar_review, None).await.expect("submitted");
    let late = t.add(&omar, omars, omar_review).await;
    assert!(late.is_err(), "a submitted appraisal takes no goal: {late:?}");
    assert!(mine(&t.goals(&hr, omar_review).await, omars).is_empty(), "and nothing was left behind");

    // ───────────── without_the_connector_there_is_no_action ─────────────
    let plain = T::new(&k, "plain", &["objectives", "hr"]).await;
    let o = plain.objective(&plain.admin, "admin@plain.test", "Alone", "2").await;
    let none = plain.add(&plain.admin, o, Uuid::now_v7()).await;
    assert!(matches!(none, Err(Error::NotFound(_) | Error::Invalid(_))), "no such action here: {none:?}");
}

/// HR's records are written only through HR's operation: nothing in this crate's code writes an appraisal or reaches
/// into its tables.
#[test]
fn nothing_of_hrs_is_written_directly() {
    let mut read = 0;
    for entry in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src")).unwrap() {
        let path = entry.unwrap().path();
        let text = std::fs::read_to_string(&path).unwrap();
        read += 1;
        for (n, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            assert!(!code.contains("e_appraisal"), "{}:{}: SQL on an appraisal table", path.display(), n + 1);
            if code.contains("\"Appraisal\"") {
                for write in ["insert_tx", "update_tx", "set_values_tx", "delete_tx", "run_action", ".insert(", ".update(", ".delete("] {
                    assert!(!code.contains(write), "{}:{}: a write of HR's appraisal: {code}", path.display(), n + 1);
                }
            }
        }
    }
    assert!(read > 0);
}
