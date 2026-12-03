//! A quarter of objectives (FERRUM-ECOSYSTEM-011) against a real PostgreSQL
//! (`FERRUM_OBJECTIVES_TEST_DATABASE_URL`, default `postgres://ferrum:ferrum@localhost:5432/ferrum_objectives_test`;
//! reset first), with Projects installed: a company objective with team objectives aligned under
//! it, inside its period and never in a loop; key results that increase, decrease or are done,
//! moved by their latest check-in by day; progress rolled up the tree; check-ins only within the
//! period and not ahead of today; weights on key results and objectives, a weight of 0 counting
//! for nothing; a closed objective keeping its score, told on the workspace's scale and graded,
//! each of its key results with it,
//! and taking nothing more;
//! the projects and portfolio behind them; key results measured from the records with their
//! owner's rights, each day and at each check-in; reminders to check in; and who may do what.

use chrono::{Duration, NaiveDate, Timelike, Utc};
use ferrum_kernel::connections::ConnectionInput;
use ferrum_kernel::tenant::NewTenant;
use ferrum_kernel::{Ctx, Db, DbConfig, Doc, Error, HookRegistry, Kernel, KernelSettings, ListQuery};
use ferrum_meta::Catalog;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

fn obj(v: Value) -> Doc {
    v.as_object().cloned().unwrap()
}

fn uid(v: &Value) -> Uuid {
    v.as_str().unwrap_or_else(|| panic!("not an id: {v}")).parse().unwrap()
}

fn dec(v: &Value) -> f64 {
    v.as_str().map(|s| s.parse().unwrap()).or_else(|| v.as_f64()).unwrap_or_else(|| panic!("not a number: {v}"))
}

struct T {
    k: Arc<Kernel>,
    tenant: Uuid,
    admin: Ctx,
}

impl T {
    async fn insert(&self, ctx: &Ctx, entity: &str, v: Value) -> Doc {
        self.k.insert(ctx, entity, obj(v)).await.unwrap_or_else(|e| panic!("insert {entity}: {e:?}"))
    }
    async fn get(&self, entity: &str, id: Uuid) -> Doc {
        self.k.get(&self.admin, entity, id, false).await.unwrap_or_else(|e| panic!("get {entity}: {e:?}"))
    }
    async fn user(&self, email: &str, roles: &[&str]) -> Ctx {
        let roles: Vec<String> = roles.iter().map(|r| r.to_string()).collect();
        let id = self.k.create_user(&self.admin, email, email, Some("Correct-Horse-9"), &roles, false).await.expect("user");
        let s = self.k.login("goals", email, "Correct-Horse-9").await.expect("login");
        self.k.load_ctx(self.tenant, id, Some(s.token_version), "it".into()).await.expect("ctx")
    }
    async fn progress(&self, entity: &str, id: Uuid) -> f64 {
        dec(&self.get(entity, id).await["progress"])
    }
    async fn check_ins(&self, kr: Uuid) -> Vec<Doc> {
        let filters = ferrum_kernel::query::parse_filters(&json!({"key_result": kr.to_string()})).unwrap();
        self.k.list(&self.admin, "CheckIn", &ListQuery { filters, ..Default::default() }).await.unwrap().rows
    }
    /// As if the key result's last check-in were the day before `today`: the next day, for its upkeep.
    async fn next_day(&self, kr: Uuid, today: NaiveDate) {
        let yesterday = (today - Duration::days(1)).to_string();
        let mut tx = self.k.db.tenant_tx(self.tenant).await.unwrap();
        let system = ferrum_domain::util::elevated(&self.admin);
        self.k.set_values_tx(&system, &mut tx, "KeyResult", kr, obj(json!({"last_check_in": yesterday}))).await.unwrap();
        tx.commit().await.unwrap();
    }
    /// The reminders to check in on a key result.
    async fn reminders(&self, kr: Uuid) -> i64 {
        let mut tx = self.k.db.tenant_tx(self.tenant).await.unwrap();
        sqlx::query_scalar("select count(*) from notification where tenant_id = $1 and record_id = $2 and kind = 'objectives.check_in'")
            .bind(self.tenant)
            .bind(kr)
            .fetch_one(&mut *tx)
            .await
            .unwrap()
    }
}

async fn kr_of(t: &T, who: &Ctx, objective: Uuid, title: &str) -> Uuid {
    uid(&t.insert(who, "KeyResult", json!({"objective": objective.to_string(), "title": title, "start_value": "0", "target_value": "10"})).await["id"])
}

fn refused<V: std::fmt::Debug>(r: Result<V, Error>, kind: &str, says: &str) {
    let msg = format!("{r:?}");
    let ok = matches!(
        (&r, kind),
        (Err(Error::Invalid(_) | Error::Validation(_)), "invalid") | (Err(Error::Forbidden(_)), "forbidden") | (Err(Error::NotFound(_)), "not found")
    );
    assert!(ok && msg.contains(says), "expected {kind} saying {says:?}, got {msg}");
}

/// The suite's database is reset by each scenario: they take turns.
static DB: Mutex<()> = Mutex::new(());

#[test]
fn a_quarter_of_objectives() {
    let _db = DB.lock().unwrap_or_else(|e| e.into_inner());
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().thread_stack_size(16 << 20).build().unwrap();
    rt.block_on(async { tokio::spawn(scenario()).await.unwrap() });
}

async fn scenario() {
    // A workspace whose day is not UTC's, whatever the hour, and an hour or more from its midnight:
    // a day behind until 11:00 UTC, a day ahead from then. Its dates are its own.
    let now = Utc::now();
    let (zone, hours) = if now.hour() < 11 { ("Etc/GMT+12", -12) } else { ("Etc/GMT-14", 14) };
    let today = (now + Duration::hours(hours)).date_naive();
    let url = std::env::var("FERRUM_OBJECTIVES_TEST_DATABASE_URL").unwrap_or_else(|_| "postgres://ferrum:ferrum@localhost:5432/ferrum_objectives_test".into());
    let db = Db::connect(DbConfig { url, max_connections: 16, ..Default::default() }).await.expect("connect");
    sqlx::raw_sql("drop schema if exists public cascade; create schema public;").execute(&db.pool).await.expect("reset");
    let mut packages = ferrum_domain::packages().expect("platform packages");
    // Projects' roles reach ERP's records, so ERP comes too.
    packages.extend(ferrum_app_erp::packages().expect("ERP's packages"));
    packages.extend(ferrum_app_projects::packages().expect("Projects' packages"));
    // Objectives alone: its connector with Metrics needs Metrics' packages (tests/metrics_it.rs).
    packages.extend(
        ferrum_app_objectives::packages()
            .expect("app packages")
            .into_iter()
            .filter(|p| ![ferrum_app_objectives::CONNECTOR_PACKAGE, ferrum_app_objectives::HR_CONNECTOR_PACKAGE].contains(&p.name())),
    );
    let catalog = Catalog::from_packages(packages).expect("catalog");
    let mut hooks = HookRegistry::default();
    ferrum_domain::register(&mut hooks);
    hooks.app("erp", &[], ferrum_app_erp::register);
    ferrum_app_projects::register(&mut hooks);
    let own: Vec<String> =
        ferrum_app_objectives::packages().expect("app packages").iter().map(|p| p.name().to_string()).filter(|p| p == "objectives").collect();
    hooks.app("objectives", &[], ferrum_app_objectives::register);
    hooks.own("objectives", &own);
    let k = Kernel::boot(db, catalog, hooks, KernelSettings::default(), None).await.expect("boot");
    ferrum_domain::maintenance(&k).await.expect("partitions");
    let tenant = k
        .create_tenant(NewTenant {
            slug: "goals".into(),
            name: "Goal Co".into(),
            admin_email: "admin@goals.test".into(),
            admin_password: "Correct-Horse-9".into(),
            admin_name: None,
            packages: vec!["objectives".into()],
            settings: Some(json!({"timezone": zone})),
        })
        .await
        .expect("tenant");
    let session = k.login("goals", "admin@goals.test", "Correct-Horse-9").await.expect("login");
    let admin = k.load_ctx(tenant, session.user, Some(session.token_version), "it".into()).await.expect("ctx");
    let t = T { k: k.clone(), tenant, admin };
    let a = t.admin.clone();
    let owner = t.user("ceo@goals.test", &["Objectives Owner"]).await;
    let viewer = t.user("staff@goals.test", &["Objectives Viewer"]).await;
    let (q_start, q_end) = (today - Duration::days(30), today + Duration::days(60));

    // ───────────── the work behind it ─────────────
    let inr =
        t.k.list(&t.admin, "Currency", &ListQuery { filters: ferrum_kernel::query::parse_filters(&json!({"code": "INR"})).unwrap(), ..Default::default() })
            .await
            .unwrap()
            .rows;
    let company = uid(&t.insert(&a, "Company", json!({"company_name": "Goal Co", "abbr": "GC", "default_currency": inr[0]["id"]})).await["id"]);
    let launch = uid(&t.insert(&a, "Project", json!({"project_name": "Launch the app", "company": company.to_string()})).await["id"]);
    let portfolio = uid(&t.insert(&a, "Portfolio", json!({"portfolio_name": "Growth", "projects": [{"project": launch.to_string()}]})).await["id"]);

    // ───────────── objectives ─────────────
    let objective = |title: &str, parent: Option<Uuid>, from: chrono::NaiveDate, to: chrono::NaiveDate| json!({"title": title, "owner": "ceo@goals.test", "parent": parent.map(|p| p.to_string()), "portfolio": portfolio.to_string(), "starts_on": from.to_string(), "ends_on": to.to_string()});
    refused(t.k.insert(&owner, "Objective", obj(objective("Backwards", None, q_end, q_start))).await, "invalid", "after the objective starts");
    let grow = uid(&t.insert(&owner, "Objective", objective("Grow the business", None, q_start, q_end)).await["id"]);
    let mut unnamed = objective("Whose is it", None, q_start, q_end);
    unnamed.as_object_mut().unwrap().remove("owner");
    let whose = t.insert(&owner, "Objective", unnamed).await;
    assert_eq!(whose["owner"], "ceo@goals.test", "whoever records it, unless they name someone");
    t.k.delete(&t.admin, "Objective", uid(&whose["id"]), None).await.unwrap();
    refused(
        t.k.insert(&owner, "Objective", obj(objective("Too long", Some(grow), q_start, q_end + Duration::days(1)))).await,
        "invalid",
        "falls within the objective it is aligned to",
    );
    let sales = uid(&t.insert(&owner, "Objective", objective("Win customers", Some(grow), q_start, q_end)).await["id"]);
    let ops = uid(&t.insert(&owner, "Objective", objective("Run lean", Some(grow), q_start, q_end)).await["id"]);
    refused(t.k.update(&owner, "Objective", grow, obj(json!({"parent": sales.to_string()})), None).await, "invalid", "cycle");
    refused(t.k.update(&owner, "Objective", grow, obj(json!({"parent": grow.to_string()})), None).await, "invalid", "");

    // ───────────── key results ─────────────
    let kr = |objective: Uuid, title: &str, kind: &str, start: &str, target: &str| json!({"objective": objective.to_string(), "title": title, "kind": kind, "start_value": start, "target_value": target, "projects": [{"project": launch.to_string()}]});
    refused(t.k.insert(&owner, "KeyResult", obj(kr(sales, "Fewer", "Increase", "100", "50"))).await, "invalid", "aims above where it starts");
    refused(t.k.insert(&owner, "KeyResult", obj(kr(ops, "More", "Decrease", "10", "20"))).await, "invalid", "aims below where it starts");
    let customers = t.insert(&owner, "KeyResult", kr(sales, "Customers", "Increase", "100", "200")).await;
    assert_eq!((dec(&customers["current_value"]), dec(&customers["progress"])), (100.0, 0.0), "it starts where it starts");
    let customers = uid(&customers["id"]);
    let cost = uid(&t.insert(&owner, "KeyResult", kr(ops, "Cost per order", "Decrease", "40", "20")).await["id"]);
    let ship = uid(&t.insert(&owner, "KeyResult", kr(ops, "Ship the warehouse move", "Milestone", "0", "1")).await["id"]);

    // ───────────── check-ins ─────────────
    let check = |kr: Uuid, on: chrono::NaiveDate, value: &str, confidence: &str| json!({"key_result": kr.to_string(), "date": on.to_string(), "value": value, "confidence": confidence});
    refused(t.k.insert(&owner, "CheckIn", obj(check(customers, today + Duration::days(1), "150", "On Track"))).await, "invalid", "today or before");
    refused(
        t.k.insert(&owner, "CheckIn", obj(check(customers, q_start - Duration::days(1), "150", "On Track"))).await,
        "invalid",
        "falls within the objective's period",
    );
    let c1 = t.insert(&owner, "CheckIn", check(customers, today - Duration::days(7), "150", "At Risk")).await;
    assert_eq!(c1["author"], "ceo@goals.test");
    let r = t.get("KeyResult", customers).await;
    assert_eq!((dec(&r["current_value"]), dec(&r["progress"]), r["confidence"].as_str()), (150.0, 50.0, Some("At Risk")));
    // A check-in dated earlier, entered later, is not the latest.
    t.insert(&owner, "CheckIn", check(customers, today - Duration::days(14), "120", "Off Track")).await;
    assert_eq!(t.progress("KeyResult", customers).await, 50.0, "the latest by day stands");
    t.insert(&owner, "CheckIn", check(customers, today, "250", "On Track")).await;
    assert_eq!(t.progress("KeyResult", customers).await, 100.0, "past the target is done");
    t.insert(&owner, "CheckIn", check(cost, today, "30", "On Track")).await;
    assert_eq!(t.progress("KeyResult", cost).await, 50.0, "from 40 down to 30 of the way to 20");
    assert_eq!(t.progress("Objective", sales).await, 100.0);
    assert_eq!(t.progress("Objective", ops).await, 25.0, "50 and a milestone not yet done");
    assert_eq!(t.progress("Objective", grow).await, 62.5, "its two objectives, on average");
    t.insert(&owner, "CheckIn", check(ship, today, "1", "On Track")).await;
    assert_eq!((t.progress("Objective", ops).await, t.progress("Objective", grow).await), (75.0, 87.5), "rolled up the tree");
    // Moved under another, an objective takes its progress with it.
    let other = uid(&t.insert(&owner, "Objective", objective("Delight people", None, q_start, q_end)).await["id"]);
    t.k.update(&owner, "Objective", ops, obj(json!({"parent": other.to_string()})), None).await.unwrap();
    assert_eq!((t.progress("Objective", grow).await, t.progress("Objective", other).await), (100.0, 75.0));

    // ───────────── weights ─────────────
    refused(t.k.update(&owner, "KeyResult", cost, obj(json!({"weight": "-1"})), None).await, "invalid", "is 0 or more");
    t.k.update(&owner, "KeyResult", cost, obj(json!({"weight": "4"})), None).await.unwrap();
    assert_eq!((t.progress("Objective", ops).await, t.progress("Objective", other).await), (60.0, 60.0), "50 four times and 100 once, rolled up");
    let mut aside = objective("Explore", Some(grow), q_start, q_end);
    aside["weight"] = json!("0");
    aside.as_object_mut().unwrap().remove("portfolio");
    let explore = uid(&t.insert(&owner, "Objective", aside).await["id"]);
    assert_eq!(t.progress("Objective", grow).await, 100.0, "a weight of 0 counts for nothing");
    t.k.update(&owner, "Objective", explore, obj(json!({"weight": "1"})), None).await.unwrap();
    assert_eq!(t.progress("Objective", grow).await, 50.0, "now it counts as much as the other");

    // ───────────── closing ─────────────
    // Scored on 0.0 to 1.0, and graded by the bands from 40 and 70.
    t.insert(&a, "ObjectivesSettings", json!({"scale": "0.0 to 1.0"})).await;
    t.k.run_action(&owner, "Objective", sales, "close_objective", Value::Null).await.expect("closed");
    let closed = t.get("Objective", sales).await;
    assert_eq!(
        (closed["status"].as_str(), dec(&closed["score"]), closed["score_on_scale"].as_str(), closed["grade"].as_str()),
        (Some("Closed"), 100.0, Some("1 of 1.0"), Some("Achieved"))
    );
    for (o, shown, grade) in [(ops, "0.6 of 1.0", "Progress Made"), (explore, "0 of 1.0", "Missed")] {
        t.k.run_action(&owner, "Objective", o, "close_objective", Value::Null).await.expect("closed");
        let c = t.get("Objective", o).await;
        assert_eq!((c["score_on_scale"].as_str(), c["grade"].as_str()), (Some(shown), Some(grade)));
    }
    // Each key result scored and graded with its objective, by its own progress.
    for (result, score, shown, grade) in [(customers, 100.0, "1 of 1.0", "Achieved"), (cost, 50.0, "0.5 of 1.0", "Progress Made")] {
        let r = t.get("KeyResult", result).await;
        assert_eq!((dec(&r["score"]), r["score_on_scale"].as_str(), r["grade"].as_str()), (score, Some(shown), Some(grade)), "{r:?}");
    }
    refused(t.k.insert(&owner, "CheckIn", obj(check(customers, today, "260", "On Track"))).await, "invalid", "takes no more check-ins");
    refused(t.k.insert(&owner, "KeyResult", obj(kr(sales, "Late one", "Increase", "0", "1"))).await, "invalid", "takes no more key results");
    refused(t.k.update(&owner, "Objective", sales, obj(json!({"title": "Renamed"})), None).await, "invalid", "kept as it closed");

    // ───────────── the portfolio behind them ─────────────
    let in_growth =
        t.k.list(
            &t.admin,
            "Objective",
            &ListQuery { filters: ferrum_kernel::query::parse_filters(&json!({"portfolio": portfolio.to_string()})).unwrap(), ..Default::default() },
        )
        .await
        .unwrap()
        .rows;
    assert_eq!(in_growth.len(), 4);
    assert_eq!(t.get("KeyResult", customers).await["projects"][0]["project"], launch.to_string());

    // ───────────── measured from the records ─────────────
    let projects = json!({"entity": "Project", "measures": [{"fn": "count"}]});
    let measured = |title: &str, measure: &Value| json!({"objective": other.to_string(), "title": title, "kind": "Increase", "start_value": "0", "target_value": "4", "measure": measure});
    refused(
        t.k.insert(&owner, "KeyResult", obj(measured("Two numbers", &json!({"entity": "Project", "measures": [{"fn": "count"}, {"fn": "count"}]})))).await,
        "invalid",
        "one measure, ungrouped",
    );
    refused(
        t.k.insert(&owner, "KeyResult", obj(measured("Of nothing", &json!({"entity": "Nothing", "measures": [{"fn": "count"}]})))).await,
        "invalid",
        "does not run",
    );
    let started = t.insert(&owner, "KeyResult", measured("Projects started", &projects)).await;
    assert_eq!(started["owner"], "ceo@goals.test", "its objective's owner, unless someone is named");
    let started = uid(&started["id"]);
    let r = t.get("KeyResult", started).await;
    assert_eq!((dec(&r["current_value"]), dec(&r["progress"])), (1.0, 25.0), "measured as it is saved: one project so far");
    let first = t.check_ins(started).await;
    assert_eq!(
        (first.len(), first[0]["measured"].as_bool(), first[0]["author"].as_str()),
        (1, Some(true), Some("ceo@goals.test")),
        "its owner's rights read it"
    );
    // Someone checking in says how confident they are; the value is measured, not typed.
    t.insert(&a, "Project", json!({"project_name": "Open a second shop", "company": company.to_string()})).await;
    refused(t.k.insert(&owner, "CheckIn", obj(check(started, today, "3", "On Track"))).await, "invalid", "is measured from the records");
    let c = t.insert(&owner, "CheckIn", json!({"key_result": started.to_string(), "date": today.to_string(), "confidence": "At Risk", "note": "Slow"})).await;
    assert_eq!((dec(&c["value"]), c["measured"].as_bool()), (2.0, Some(true)));
    let r = t.get("KeyResult", started).await;
    assert_eq!((dec(&r["progress"]), r["confidence"].as_str(), r["last_check_in"].as_str()), (50.0, Some("At Risk"), Some(today.to_string().as_str())));
    let edited = t.k.update(&owner, "CheckIn", uid(&c["id"]), obj(json!({"note": "Faster now"})), None).await.expect("a kept check-in's note");
    assert_eq!(dec(&edited["value"]), 2.0, "kept as it was measured");
    refused(
        t.k.insert(&owner, "CheckIn", obj(json!({"key_result": cost.to_string(), "date": today.to_string(), "confidence": "On Track"}))).await,
        "invalid",
        "is required",
    );
    // Its owner's rights read it: someone who cannot read projects cannot own it.
    let mut theirs = measured("Staff's count", &projects);
    theirs["owner"] = json!("staff@goals.test");
    refused(t.k.insert(&owner, "KeyResult", obj(theirs)).await, "invalid", "its owner cannot read it");
    // Each day by itself, once, its confidence the last check-in's.
    t.insert(&a, "Project", json!({"project_name": "Open a third shop", "company": company.to_string()})).await;
    t.next_day(started, today).await;
    ferrum_app_objectives::maintenance(&t.k, t.tenant).await.expect("upkeep");
    let r = t.get("KeyResult", started).await;
    assert_eq!((dec(&r["current_value"]), dec(&r["progress"]), r["confidence"].as_str()), (3.0, 75.0, Some("At Risk")), "the day's measure");
    assert_eq!(t.check_ins(started).await.len(), 3);
    t.next_day(started, today).await;
    ferrum_app_objectives::maintenance(&t.k, t.tenant).await.expect("upkeep");
    assert_eq!(t.check_ins(started).await.len(), 3, "tried once a day");
    // One that cannot be measured keeps why, and leaves the others measured.
    let analyst = t.user("analyst@goals.test", &["Objectives Owner"]).await;
    let mut theirs = measured("Analyst's count", &projects);
    theirs["owner"] = json!("analyst@goals.test");
    let counted = uid(&t.insert(&owner, "KeyResult", theirs).await["id"]);
    t.k.set_user_active(&t.admin, analyst.user, false).await.expect("deactivated");
    t.next_day(counted, today).await;
    ferrum_app_objectives::maintenance(&t.k, t.tenant).await.expect("upkeep");
    let r = t.get("KeyResult", counted).await;
    assert!(r["measure_error"].as_str().is_some_and(|e| e.contains("not an active person here")), "{r:?}");
    assert_eq!((r["measured_on"].as_str(), t.check_ins(counted).await.len()), (Some(today.to_string().as_str()), 1));

    // ───────────── reminders to check in ─────────────
    let survey = |title: &str, every: i64| json!({"objective": other.to_string(), "title": title, "kind": "Increase", "start_value": "0", "target_value": "10", "check_in_every": every});
    let nps = uid(&t.insert(&owner, "KeyResult", survey("Promoter score", 7)).await["id"]);
    let quiet = uid(&t.insert(&owner, "KeyResult", survey("Never reminded", 0)).await["id"]);
    let fresh = uid(&t.insert(&owner, "KeyResult", survey("Just set", 7)).await["id"]);
    t.insert(&owner, "CheckIn", check(nps, today - Duration::days(8), "4", "On Track")).await;
    t.insert(&owner, "CheckIn", check(quiet, today - Duration::days(30), "4", "On Track")).await;
    ferrum_app_objectives::maintenance(&t.k, t.tenant).await.expect("upkeep");
    assert_eq!(t.reminders(nps).await, 1, "eight days since its last check-in, of every seven");
    assert_eq!(t.get("KeyResult", nps).await["reminded_on"].as_str(), Some(today.to_string().as_str()));
    assert_eq!((t.reminders(quiet).await, t.reminders(fresh).await, t.reminders(started).await), (0, 0, 0), "never asked, not yet due, measured");
    ferrum_app_objectives::maintenance(&t.k, t.tenant).await.expect("upkeep");
    assert_eq!(t.reminders(nps).await, 1, "once until another check-in is due");
    t.insert(&owner, "CheckIn", check(nps, today, "5", "On Track")).await;
    assert_eq!(t.get("KeyResult", nps).await["last_check_in"].as_str(), Some(today.to_string().as_str()));

    // ───────────── who may do what ─────────────
    refused(t.k.insert(&viewer, "Objective", obj(objective("Mine", None, q_start, q_end))).await, "forbidden", "");
    refused(t.k.insert(&viewer, "CheckIn", obj(check(cost, today, "25", "On Track"))).await, "forbidden", "");
    assert_eq!(t.k.list(&viewer, "KeyResult", &ListQuery::default()).await.unwrap().rows.len(), 8, "the viewer follows them");

    // ───────────── cycles, privacy, drafts and levels (PJ-70) ─────────────
    let default =
        t.k.list(&a, "OkrCycle", &ListQuery { filters: ferrum_kernel::query::parse_filters(&json!({"is_default": true})).unwrap(), ..Default::default() })
            .await
            .unwrap()
            .rows;
    assert_eq!(t.get("Objective", grow).await["cycle"], default[0]["id"], "an objective naming no cycle is in the default one");
    let q =
        uid(&t.insert(&owner, "OkrCycle", json!({"cycle_name": "This quarter", "starts_on": q_start.to_string(), "ends_on": q_end.to_string()})).await["id"]);
    assert_eq!(t.get("OkrCycle", q).await["status"], "Planning");
    t.k.run_action(&owner, "OkrCycle", q, "start_cycle", Value::Null).await.expect("started");
    let with = |title: &str, extra: Value| {
        let mut v = objective(title, None, q_start, q_end);
        v.as_object_mut().unwrap().extend(obj(extra));
        v.as_object_mut().unwrap().insert("cycle".into(), json!(q.to_string()));
        v
    };
    // Levels: a team objective aligns to the company's, never the other way.
    let company_goal = uid(&t.insert(&owner, "Objective", with("Be the best", json!({"level": "Company"}))).await["id"]);
    let team_goal = uid(&t.insert(&owner, "Objective", with("Ship weekly", json!({"level": "Team", "parent": company_goal.to_string()}))).await["id"]);
    refused(
        t.k.insert(&owner, "Objective", obj(with("Upside down", json!({"level": "Company", "parent": team_goal.to_string()})))).await,
        "invalid",
        "aligns to one of a higher level",
    );
    // A draft takes no check-ins until it is active, and an active one does not go back.
    let draft = uid(&t.insert(&owner, "Objective", with("Still thinking", json!({"status": "Draft"}))).await["id"]);
    let draft_kr =
        uid(&t.insert(&owner, "KeyResult", json!({"objective": draft.to_string(), "title": "Ideas", "start_value": "0", "target_value": "10"})).await["id"]);
    refused(t.k.insert(&owner, "CheckIn", obj(check(draft_kr, today, "1", "On Track"))).await, "invalid", "is a draft");
    t.k.update(&owner, "Objective", draft, obj(json!({"status": "Active"})), None).await.expect("active");
    t.insert(&owner, "CheckIn", check(draft_kr, today, "5", "On Track")).await;
    refused(t.k.update(&owner, "Objective", draft, obj(json!({"status": "Draft"})), None).await, "invalid", "does not go back to draft");
    refused(t.k.update(&owner, "Objective", draft, obj(json!({"status": "Closed"})), None).await, "invalid", "closes by Close It");
    // Private: its owner and its people see it, its key results and check-ins; nobody else does.
    let insider = t.user("insider@goals.test", &["Objectives Viewer"]).await;
    let other_owner = t.user("cfo@goals.test", &["Objectives Owner"]).await;
    let secret = uid(&t.insert(&owner, "Objective", with("Buy a rival", json!({"private": true, "people": [{"person": "insider@goals.test"}]}))).await["id"]);
    let secret_kr = uid(&t
        .insert(&owner, "KeyResult", json!({"objective": secret.to_string(), "title": "Talks held", "start_value": "0", "target_value": "3"}))
        .await["id"]);
    t.insert(&owner, "CheckIn", check(secret_kr, today, "1", "On Track")).await;
    for who in [&insider, &owner] {
        t.k.get(who, "Objective", secret, false).await.expect("theirs to see");
        t.k.get(who, "KeyResult", secret_kr, false).await.expect("and its key results");
        assert_eq!(
            t.k.list(
                who,
                "CheckIn",
                &ListQuery { filters: ferrum_kernel::query::parse_filters(&json!({"key_result": secret_kr.to_string()})).unwrap(), ..Default::default() }
            )
            .await
            .unwrap()
            .rows
            .len(),
            1
        );
    }
    for who in [&viewer, &other_owner] {
        refused(t.k.get(who, "Objective", secret, false).await, "not found", "");
        refused(t.k.get(who, "KeyResult", secret_kr, false).await, "not found", "");
        assert!(t.k.list(who, "CheckIn", &ListQuery::default()).await.unwrap().rows.iter().all(|c| c["key_result"] != json!(secret_kr.to_string())));
    }
    refused(t.k.update(&insider, "Objective", secret, obj(json!({"notes": "mine"})), None).await, "forbidden", "");
    t.k.get(&viewer, "Objective", team_goal, false).await.expect("an open one is everyone's to follow");
    t.k.update(&owner, "Objective", secret, obj(json!({"private": false})), None).await.expect("opened");
    t.k.get(&viewer, "KeyResult", secret_kr, false).await.expect("opened, its key results with it");
    // What a private objective leaves in the open. A person with a role but no place on it cannot add key results or
    // check-ins to it, and its progress takes no part in the objective above it, whose figure everyone reads.
    let rolled = uid(&t.insert(&owner, "Objective", objective("Open parent", None, q_start, q_end)).await["id"]);
    let open_kr =
        uid(&t.insert(&owner, "KeyResult", json!({"objective": rolled.to_string(), "title": "Open", "start_value": "0", "target_value": "10"})).await["id"]);
    t.insert(&owner, "CheckIn", check(open_kr, today, "10", "On Track")).await;
    let mut hidden_doc = objective("Private child", Some(rolled), q_start, q_end);
    hidden_doc.as_object_mut().unwrap().extend(obj(json!({"private": true, "people": [{"person": "insider@goals.test"}]})));
    let hidden = uid(&t.insert(&owner, "Objective", hidden_doc).await["id"]);
    let hidden_kr =
        uid(&t.insert(&owner, "KeyResult", json!({"objective": hidden.to_string(), "title": "Quiet", "start_value": "0", "target_value": "10"})).await["id"]);
    t.insert(&owner, "CheckIn", check(hidden_kr, today, "5", "On Track")).await;
    assert_eq!(t.progress("Objective", hidden).await, 50.0, "its own owner still reads its own figure");
    assert_eq!(t.progress("Objective", rolled).await, 100.0, "a private child's progress is not in the open parent's figure");
    let key_result_by_outsider =
        t.k.insert(&other_owner, "KeyResult", obj(json!({"objective": hidden.to_string(), "title": "Planted", "start_value": "0", "target_value": "1"}))).await;
    assert!(key_result_by_outsider.is_err(), "no key result on a private objective by someone with no place on it: {key_result_by_outsider:?}");
    let check_in_by_outsider = t.k.insert(&other_owner, "CheckIn", obj(check(hidden_kr, today, "9", "At Risk"))).await;
    assert!(check_in_by_outsider.is_err(), "no check-in on a private key result by someone with no place on it: {check_in_by_outsider:?}");
    t.k.update(&owner, "Objective", hidden, obj(json!({"private": false})), None).await.expect("opened");
    assert_eq!(t.progress("Objective", rolled).await, 75.0, "opened, it counts: (100 + 50) / 2");
    t.k.update(&owner, "Objective", hidden, obj(json!({"private": true})), None).await.expect("private again");
    assert_eq!(t.progress("Objective", rolled).await, 100.0, "private again, it leaves the figure");
    // Who may close and grade: those who may write the objective. A viewer, one who is on it as a person only, and an
    // owner with no place on it cannot; nobody sets a grade or a score by hand.
    for (who, name) in [(&viewer, "a viewer"), (&insider, "a person on it who only reads"), (&other_owner, "an owner with no place on it")] {
        let closed = t.k.run_action(who, "Objective", hidden, "close_objective", Value::Null).await;
        assert!(closed.is_err(), "{name} cannot close a private objective: {closed:?}");
    }
    let by_hand = t.k.update(&owner, "Objective", hidden, obj(json!({"grade": "Achieved", "score": "100"})), None).await;
    let still = t.get("Objective", hidden).await;
    assert!(still["grade"].is_null() && still["status"] == "Active", "a grade is given by closing, not typed: {by_hand:?} {still:?}");
    // Key results that hold a level: all or nothing by the latest check-in.
    let level = uid(&t.insert(&owner, "Objective", objective("Stay up", None, q_start, q_end)).await["id"]);
    let uptime = uid(&t
        .insert(
            &owner,
            "KeyResult",
            json!({"objective": level.to_string(), "title": "Uptime", "kind": "Keep Above", "start_value": "0", "target_value": "99.9"}),
        )
        .await["id"]);
    assert_eq!(t.progress("KeyResult", uptime).await, 0.0, "a level not yet held");
    t.insert(&owner, "CheckIn", check(uptime, today, "99.95", "On Track")).await;
    assert_eq!((t.progress("KeyResult", uptime).await, t.progress("Objective", level).await), (100.0, 100.0));
    t.insert(&owner, "CheckIn", check(uptime, today, "99.8", "At Risk")).await;
    assert_eq!((t.progress("KeyResult", uptime).await, t.progress("Objective", level).await), (0.0, 0.0), "the latest check-in no longer holds it");
    let band =
        t.k.insert(
            &owner,
            "KeyResult",
            obj(json!({"objective": level.to_string(), "title": "Band", "kind": "Stay Within", "start_value": "25", "target_value": "20"})),
        )
        .await;
    refused(band, "invalid", "the highest value allowed is above the lowest");
    let defects = uid(&t
        .insert(&owner, "KeyResult", json!({"objective": level.to_string(), "title": "Defects", "kind": "Keep Below", "start_value": "0", "target_value": "5"}))
        .await["id"]);
    assert_eq!(t.progress("KeyResult", defects).await, 100.0, "a Keep Below that starts under its level holds it");
    // Closing grades each held-or-lost key result by its progress (uptime lost: 0, defects held: 100).
    let band_kr = uid(&t
        .insert(
            &owner,
            "KeyResult",
            json!({"objective": level.to_string(), "title": "Temperature", "kind": "Stay Within", "start_value": "20", "target_value": "25"}),
        )
        .await["id"]);
    t.insert(&owner, "CheckIn", check(band_kr, today, "22", "On Track")).await;
    t.k.run_action(&owner, "Objective", level, "close_objective", Value::Null).await.expect("closed");
    let mut got = vec![];
    for kr in [uptime, defects, band_kr] {
        let r = t.get("KeyResult", kr).await;
        got.push((dec(&r["score"]), r["grade"].as_str().unwrap_or_default().to_string()));
    }
    assert_eq!(got, vec![(0.0, "Missed".to_string()), (100.0, "Achieved".to_string()), (100.0, "Achieved".to_string())]);
    // An objective that supports several others: its progress counts towards each, by the weight it names there.
    let aligned = |title: &str, level: &str, parent: Option<Uuid>| {
        let mut v = objective(title, parent, q_start, q_end);
        v.as_object_mut().unwrap().insert("level".into(), json!(level));
        v
    };
    let comp_a = uid(&t.insert(&owner, "Objective", aligned("Company A", "Company", None)).await["id"]);
    let comp_b = uid(&t.insert(&owner, "Objective", aligned("Company B", "Company", None)).await["id"]);
    let kr_a = kr_of(&t, &owner, comp_a, "A's own").await;
    kr_of(&t, &owner, comp_b, "B's own").await;
    t.insert(&owner, "CheckIn", check(kr_a, today, "10", "On Track")).await;
    let team = uid(&t.insert(&owner, "Objective", aligned("Team", "Team", Some(comp_a))).await["id"]);
    let kr_team = kr_of(&t, &owner, team, "Team's").await;
    t.insert(&owner, "CheckIn", check(kr_team, today, "5", "On Track")).await;
    assert_eq!((t.progress("Objective", comp_a).await, t.progress("Objective", comp_b).await), (75.0, 0.0));
    t.k.update(&owner, "Objective", team, obj(json!({"supports": [{"objective": comp_b.to_string(), "weight": "2"}]})), None).await.expect("supports B");
    assert_eq!((t.progress("Objective", comp_a).await, t.progress("Objective", comp_b).await), (75.0, 33.3), "B: (0 x 1 + 50 x 2) / 3");
    t.insert(&owner, "CheckIn", check(kr_team, today, "10", "On Track")).await;
    assert_eq!((t.progress("Objective", comp_a).await, t.progress("Objective", comp_b).await), (100.0, 66.7));
    t.k.update(&owner, "Objective", team, obj(json!({"supports": []})), None).await.expect("dropped");
    assert_eq!((t.progress("Objective", comp_a).await, t.progress("Objective", comp_b).await), (100.0, 0.0), "dropping a support takes its progress back");
    // A diamond: C is aligned to A2 and supports B2, both aligned to T2: T2 is worked out once, after both.
    let top = uid(&t.insert(&owner, "Objective", aligned("T2", "Company", None)).await["id"]);
    let a2 = uid(&t.insert(&owner, "Objective", aligned("A2", "Team", Some(top))).await["id"]);
    let b2 = uid(&t.insert(&owner, "Objective", aligned("B2", "Team", Some(top))).await["id"]);
    kr_of(&t, &owner, b2, "B2's own").await;
    let mut c2_doc = aligned("C2", "Person", Some(a2));
    c2_doc.as_object_mut().unwrap().insert("supports".into(), json!([{"objective": b2.to_string(), "weight": "1"}]));
    let c2 = uid(&t.insert(&owner, "Objective", c2_doc).await["id"]);
    let kr_c2 = kr_of(&t, &owner, c2, "C2's").await;
    t.insert(&owner, "CheckIn", check(kr_c2, today, "6", "On Track")).await;
    let mut got = vec![];
    for o in [a2, b2, top] {
        got.push(t.progress("Objective", o).await);
    }
    assert_eq!(got, vec![60.0, 30.0, 45.0], "A2 = C2; B2 = (0 + 60) / 2; T2 = (60 + 30) / 2");
    // No loop, through supports alone or through a parent and a supports together.
    let x = uid(&t.insert(&owner, "Objective", objective("Loop X", None, q_start, q_end)).await["id"]);
    let mut y_doc = objective("Loop Y", None, q_start, q_end);
    y_doc.as_object_mut().unwrap().insert("supports".into(), json!([{"objective": x.to_string()}]));
    let y = uid(&t.insert(&owner, "Objective", y_doc).await["id"]);
    refused(t.k.update(&owner, "Objective", x, obj(json!({"supports": [{"objective": y.to_string()}]})), None).await, "invalid", "loop");
    let kid = uid(&t.insert(&owner, "Objective", objective("Loop kid", Some(x), q_start, q_end)).await["id"]);
    refused(t.k.update(&owner, "Objective", x, obj(json!({"supports": [{"objective": kid.to_string()}]})), None).await, "invalid", "loop");
    // Two people closing a loop from both ends at once: exactly one is refused, and the graph has no loop.
    let (u, v) = (
        uid(&t.insert(&owner, "Objective", objective("Race U", None, q_start, q_end)).await["id"]),
        uid(&t.insert(&owner, "Objective", objective("Race V", None, q_start, q_end)).await["id"]),
    );
    let save = |from: Uuid, to: Uuid| {
        let (k, who) = (t.k.clone(), owner.clone());
        async move { k.update(&who, "Objective", from, obj(json!({"supports": [{"objective": to.to_string()}]})), None).await }
    };
    // The alignment lock held by someone else: a save that changes alignment waits for it (seen blocked, not slept on).
    let mut held = t.k.db.tenant_tx(t.tenant).await.unwrap();
    sqlx::query("select pg_advisory_xact_lock(hashtextextended('objectives.alignment:' || $1::text, 0))").bind(t.tenant).execute(&mut *held).await.unwrap();
    let waiting = tokio::spawn(save(u, v));
    loop {
        let blocked: i64 =
            sqlx::query_scalar("select count(*) from pg_locks where locktype = 'advisory' and not granted").fetch_one(&t.k.db.pool).await.unwrap();
        if blocked > 0 {
            break;
        }
        assert!(!waiting.is_finished(), "a save that changes alignment must wait for the alignment lock");
        tokio::task::yield_now().await;
    }
    held.commit().await.unwrap();
    waiting.await.unwrap().expect("U supports V, once the lock is free");
    refused(save(v, u).await, "invalid", "loop");
    let (p, q2) = (
        uid(&t.insert(&owner, "Objective", objective("Race P", None, q_start, q_end)).await["id"]),
        uid(&t.insert(&owner, "Objective", objective("Race Q", None, q_start, q_end)).await["id"]),
    );
    let (r1, r2) = tokio::join!(save(p, q2), save(q2, p));
    assert_eq!([r1.is_ok(), r2.is_ok()].iter().filter(|ok| **ok).count(), 1, "one of two crossing saves is refused: {r1:?} {r2:?}");
    // The rules of alignment hold for supports as for the parent.
    let team2 = uid(&t.insert(&owner, "Objective", aligned("Team 2", "Team", Some(comp_a))).await["id"]);
    let person = uid(&t.insert(&owner, "Objective", aligned("Person", "Person", None)).await["id"]);
    let short = uid(&t
        .insert(&owner, "Objective", {
            let mut v = aligned("Short", "Company", None);
            v["ends_on"] = json!((q_end - Duration::days(30)).to_string());
            v
        })
        .await["id"]);
    let cfo_private = uid(&t
        .insert(&other_owner, "Objective", {
            let mut v = aligned("CFO's own", "Company", None);
            v.as_object_mut().unwrap().extend(obj(json!({"private": true, "owner": "cfo@goals.test"})));
            v
        })
        .await["id"]);
    let supports = |rows: Value| obj(json!({"supports": rows}));
    let row = |o: Uuid| json!({"objective": o.to_string()});
    refused(t.k.update(&owner, "Objective", team2, supports(json!([row(person)])), None).await, "invalid", "higher level");
    refused(t.k.update(&owner, "Objective", team2, supports(json!([row(short)])), None).await, "invalid", "falls within");
    refused(t.k.update(&owner, "Objective", team2, supports(json!([row(team2)])), None).await, "invalid", "another objective");
    refused(t.k.update(&owner, "Objective", team2, supports(json!([row(comp_a)])), None).await, "invalid", "aligned to");
    refused(t.k.update(&owner, "Objective", team2, supports(json!([row(comp_b), row(comp_b)])), None).await, "invalid", "listed twice");
    refused(t.k.update(&owner, "Objective", team2, supports(json!([row(cfo_private)])), None).await, "invalid", "does not exist");
    // A private supporter stays private: it is left out of what it supports, and not shown to those who cannot read it.
    let before = t.progress("Objective", comp_b).await;
    let mut shy = aligned("Shy team", "Team", None);
    shy.as_object_mut().unwrap().extend(obj(json!({"private": true, "supports": [row(comp_b)]})));
    let shy = uid(&t.insert(&owner, "Objective", shy).await["id"]);
    let shy_kr = kr_of(&t, &owner, shy, "Shy's").await;
    t.insert(&owner, "CheckIn", check(shy_kr, today, "10", "On Track")).await;
    assert_eq!(t.progress("Objective", comp_b).await, before, "a private objective takes no part in what it supports");
    t.k.get(&viewer, "Objective", comp_b, false).await.expect("the supported objective is open");
    refused(t.k.get(&viewer, "Objective", shy, false).await, "not found", "");
    // Closing the cycle closes and scores what is in it, and nothing in it changes after.
    assert!(t.k.run_action(&viewer, "OkrCycle", q, "close_cycle", Value::Null).await.is_err(), "a viewer cannot close a cycle");
    let out = t.k.run_action(&owner, "OkrCycle", q, "close_cycle", Value::Null).await.expect("closed");
    assert_eq!(out["objectives_closed"], json!(4), "{out}");
    let scored = t.get("Objective", draft).await;
    assert_eq!((scored["status"].as_str(), dec(&scored["score"])), (Some("Closed"), 50.0));
    refused(t.k.insert(&owner, "Objective", obj(with("Too late", json!({})))).await, "invalid", "is closed");

    // ───────────── objectives-5: a key result measured by its projects ─────────────
    let manual = |name: &str, percent: &str| json!({"project_name": name, "company": company.to_string(), "proj_percent_complete_method": "Manual", "proj_percent_complete": percent});
    let (p40, p80) = (uid(&t.insert(&a, "Project", manual("Forty", "40")).await["id"]), uid(&t.insert(&a, "Project", manual("Eighty", "80")).await["id"]));
    let pobj = uid(&t.insert(&owner, "Objective", objective("Projects move it", None, q_start, q_end)).await["id"]);
    let by_projects = |objective: Uuid, ps: &[Uuid]| {
        json!({"objective": objective.to_string(), "title": "By projects", "start_value": "0", "target_value": "100", "measure_by_projects": true,
               "projects": ps.iter().map(|p| json!({"project": p.to_string()})).collect::<Vec<_>>()})
    };
    let pkr = uid(&t.insert(&owner, "KeyResult", by_projects(pobj, &[p40, p80])).await["id"]);
    let r = t.get("KeyResult", pkr).await;
    assert_eq!((dec(&r["current_value"]), dec(&r["progress"])), (60.0, 60.0), "the average of 40 and 80");
    assert_eq!(t.reminders(pkr).await, 0);
    t.k.update(&a, "Project", p40, obj(json!({"proj_percent_complete": "60"})), None).await.expect("raised");
    {
        let mut tx = t.k.db.tenant_tx(t.tenant).await.unwrap();
        let system = ferrum_domain::util::elevated(&t.admin);
        let yesterday = (today - Duration::days(1)).to_string();
        t.k.set_values_tx(&system, &mut tx, "KeyResult", pkr, obj(json!({"last_check_in": yesterday, "measured_on": yesterday}))).await.unwrap();
        tx.commit().await.unwrap();
    }
    ferrum_app_objectives::maintenance(&t.k, t.tenant).await.expect("upkeep");
    assert_eq!(dec(&t.get("KeyResult", pkr).await["current_value"]), 70.0, "the next day's upkeep: (60 + 80) / 2");
    t.next_day(pkr, today).await;
    refused(t.k.insert(&owner, "KeyResult", obj(by_projects(pobj, &[]))).await, "invalid", "list the projects");
    let mut both = by_projects(pobj, &[p40]);
    both["measure"] = json!({"entity": "Project", "measures": [{"fn": "count"}]});
    refused(t.k.insert(&owner, "KeyResult", obj(both)).await, "invalid", "measured one way");
    let mut theirs = by_projects(pobj, &[p40]);
    theirs["owner"] = json!("staff@goals.test");
    refused(t.k.insert(&owner, "KeyResult", obj(theirs)).await, "invalid", "its owner cannot read it");

    // ───────────── objectives-4: the library ─────────────
    let templates = t.k.list(&t.admin, "ObjectiveTemplate", &ListQuery { limit: Some(100), ..Default::default() }).await.unwrap().rows;
    assert_eq!(templates.len(), 8, "a new workspace has the library");
    let happy = uid(&templates.iter().find(|r| r["template_name"] == "Keep customers happy").expect("seeded")["id"]);
    let dates = json!({"starts_on": q_start.to_string(), "ends_on": q_end.to_string()});
    refused(t.k.run_action(&owner, "ObjectiveTemplate", happy, "use_template", Value::Null).await, "invalid", "give a date");
    assert!(t.k.run_action(&viewer, "ObjectiveTemplate", happy, "use_template", dates.clone()).await.is_err(), "a viewer cannot use a template");
    assert!(t.k.update(&viewer, "ObjectiveTemplate", happy, obj(json!({"about": "mine"})), None).await.is_err(), "nor change one");
    t.k.get(&viewer, "ObjectiveTemplate", happy, false).await.expect("but reads it");
    let out = t.k.run_action(&owner, "ObjectiveTemplate", happy, "use_template", dates.clone()).await.expect("used");
    let draft_of_template = uid(&out["objective"]);
    assert_eq!(out["key_results"], json!(3));
    let made = t.get("Objective", draft_of_template).await;
    assert_eq!(
        (made["title"].as_str(), made["status"].as_str(), made["owner"].as_str()),
        (Some("Keep customers happy"), Some("Draft"), Some("ceo@goals.test"))
    );
    let kinds: Vec<String> = {
        let filters = ferrum_kernel::query::parse_filters(&json!({"objective": draft_of_template.to_string()})).unwrap();
        let mut rows = t.k.list(&t.admin, "KeyResult", &ListQuery { filters, ..Default::default() }).await.unwrap().rows;
        rows.sort_by_key(|r| r["title"].as_str().unwrap_or_default().to_string());
        rows.iter().map(|r| r["kind"].as_str().unwrap_or_default().to_string()).collect()
    };
    assert_eq!(kinds, ["Keep Below", "Milestone", "Increase"], "the template's kinds: first replies, help centre, satisfaction");
    // It fits where it is put: under a parent whose period does not hold it, with the objective's own words.
    let short_parent = uid(&t
        .insert(&owner, "Objective", {
            let mut v = objective("Short parent", None, q_start, q_start + Duration::days(10));
            v["level"] = json!("Company");
            v
        })
        .await["id"]);
    let before = t.k.list(&t.admin, "Objective", &ListQuery { limit: Some(500), ..Default::default() }).await.unwrap().rows.len();
    let team_template = uid(&templates.iter().find(|r| r["template_name"] == "Ship what was promised").expect("seeded")["id"]);
    let unfit =
        t.k.run_action(
            &owner,
            "ObjectiveTemplate",
            team_template,
            "use_template",
            json!({"starts_on": q_start.to_string(), "ends_on": q_end.to_string(), "parent": short_parent.to_string()}),
        )
        .await;
    refused(unfit, "invalid", "falls within");
    assert_eq!(t.k.list(&t.admin, "Objective", &ListQuery { limit: Some(500), ..Default::default() }).await.unwrap().rows.len(), before, "nothing is left");
    // One key: a repeat makes nothing.
    let once =
        ferrum_kernel::capability::Invocation::new("objectives.objective_template.use_template", json!({"id": happy.to_string(), "params": dates.clone()}))
            .key("use-1");
    let first = t.k.invoke(&owner, once.clone()).await.expect("used through the gate");
    let again = t.k.invoke(&owner, once).await.expect("repeated");
    assert!(!first.repeated && again.repeated);
    assert_eq!(first.result["objective"], again.result["objective"]);
    // An edited seed survives the package being installed again.
    t.k.update(&a, "ObjectiveTemplate", happy, obj(json!({"about": "Edited here"})), None).await.expect("edited");
    t.k.install_packages(tenant, &["objectives".into()]).await.expect("installed again");
    assert_eq!(t.get("ObjectiveTemplate", happy).await["about"], "Edited here");
    assert_eq!(t.k.list(&t.admin, "ObjectiveTemplate", &ListQuery { limit: Some(100), ..Default::default() }).await.unwrap().rows.len(), 8);

    // ───────────── objectives-3: carry what was not achieved into the next cycle ─────────────
    let new_cycle = |name: &str, from: Option<NaiveDate>, to: Option<NaiveDate>| json!({"cycle_name": name, "starts_on": from.map(|d| d.to_string()), "ends_on": to.map(|d| d.to_string())});
    let c1 = uid(&t.insert(&owner, "OkrCycle", new_cycle("Carry from", Some(q_start), Some(q_end))).await["id"]);
    let c2 = uid(&t.insert(&owner, "OkrCycle", new_cycle("Carry into", Some(today + Duration::days(61)), Some(today + Duration::days(150)))).await["id"]);
    let year = uid(&t
        .insert(&owner, "Objective", {
            let mut v = aligned("Year", "Company", None);
            v["starts_on"] = json!((today - Duration::days(30)).to_string());
            v["ends_on"] = json!((today + Duration::days(200)).to_string());
            v
        })
        .await["id"]);
    let in_c1 = |title: &str, level: &str, parent: Option<Uuid>, extra: Value| {
        let mut v = aligned(title, level, parent);
        v["cycle"] = json!(c1.to_string());
        v.as_object_mut().unwrap().extend(obj(extra));
        v
    };
    let missed = uid(&t.insert(&owner, "Objective", in_c1("Carry me", "Company", None, json!({}))).await["id"]);
    let kr_inc = kr_of(&t, &owner, missed, "Sixty of a hundred").await;
    t.k.update(&owner, "KeyResult", kr_inc, obj(json!({"target_value": "100"})), None).await.unwrap();
    t.insert(&owner, "CheckIn", check(kr_inc, today, "60", "On Track")).await;
    let kr_done = kr_of(&t, &owner, missed, "Done already").await;
    t.insert(&owner, "CheckIn", check(kr_done, today, "10", "On Track")).await;
    t.insert(&owner, "KeyResult", json!({"objective": missed.to_string(), "title": "Not yet", "kind": "Milestone"})).await;
    t.insert(&owner, "KeyResult", json!({"objective": missed.to_string(), "title": "Hold it", "kind": "Keep Above", "start_value": "0", "target_value": "5"}))
        .await;
    let achieved = uid(&t.insert(&owner, "Objective", in_c1("Done", "Company", None, json!({}))).await["id"]);
    let kr_z = kr_of(&t, &owner, achieved, "All of it").await;
    t.insert(&owner, "CheckIn", check(kr_z, today, "10", "On Track")).await;
    let below = uid(&t.insert(&owner, "Objective", in_c1("Below", "Team", Some(missed), json!({"weight": "0"}))).await["id"]);
    let sideways = uid(&t
        .insert(
            &owner,
            "Objective",
            in_c1("Sideways", "Team", Some(missed), json!({"weight": "0", "supports": [{"objective": achieved.to_string(), "weight": "0"}]})),
        )
        .await["id"]);
    let under_year = uid(&t.insert(&owner, "Objective", in_c1("Under the year", "Team", Some(year), json!({}))).await["id"]);
    let secret_one = uid(&t
        .insert(&owner, "Objective", in_c1("Quiet one", "Person", None, json!({"private": true, "people": [{"person": "insider@goals.test"}]})))
        .await["id"]);
    t.k.run_action(&owner, "OkrCycle", c1, "start_cycle", Value::Null).await.expect("started");
    t.k.run_action(&owner, "OkrCycle", c1, "close_cycle", Value::Null).await.expect("closed");
    assert_eq!(t.get("Objective", achieved).await["grade"], "Achieved");
    assert_eq!(t.get("Objective", missed).await["grade"], "Progress Made");
    // Refused: not closed, into itself, into a closed or a dateless cycle, by a viewer.
    let c3 = uid(&t.insert(&owner, "OkrCycle", new_cycle("No dates", None, None)).await["id"]);
    let c_old = uid(&t.insert(&owner, "OkrCycle", new_cycle("Old", Some(q_start), Some(q_end))).await["id"]);
    t.k.run_action(&owner, "OkrCycle", c_old, "close_cycle", Value::Null).await.expect("closed empty");
    for (from, into, who) in [(c2, c3, &owner), (c1, c1, &owner), (c1, c_old, &owner), (c1, c3, &owner), (c1, c2, &viewer)] {
        let r = t.k.run_action(who, "OkrCycle", from, "carry_forward", json!({"into": into.to_string()})).await;
        assert!(r.is_err(), "refused: {from} into {into}: {r:?}");
    }
    // The closed cycle's records, to compare after.
    let in_cycle = |entity: &'static str, ids: Vec<Uuid>| {
        let t = &t;
        async move {
            let mut out = vec![];
            for id in ids {
                out.push(t.get(entity, id).await);
            }
            out
        }
    };
    let c1_objectives = [missed, achieved, below, sideways, under_year, secret_one].to_vec();
    let frozen = in_cycle("Objective", c1_objectives.clone()).await;
    let frozen_krs = in_cycle("KeyResult", vec![kr_inc, kr_done, kr_z]).await;
    // Two runs at once, by someone who reads none of the private ones: the cycle's lock makes one of them carry.
    let other = other_owner.clone();
    let (r1, r2) = tokio::join!(
        {
            let (k, who) = (t.k.clone(), other.clone());
            async move { k.run_action(&who, "OkrCycle", c1, "carry_forward", json!({"into": c2.to_string()})).await }
        },
        {
            let (k, who) = (t.k.clone(), other.clone());
            async move { k.run_action(&who, "OkrCycle", c1, "carry_forward", json!({"into": c2.to_string()})).await }
        },
    );
    let (r1, r2) = (r1.expect("first"), r2.expect("second"));
    let count = |r: &Value, k: &str| r[k].as_i64().unwrap();
    assert_eq!((count(&r1, "objectives") + count(&r2, "objectives"), count(&r1, "already_carried") + count(&r2, "already_carried")), (5, 5), "{r1} {r2}");
    assert_eq!(count(&r1, "key_results") + count(&r2, "key_results"), 3, "the unfinished ones: sixty of a hundred, the milestone, the level");
    let again = t.k.run_action(&owner, "OkrCycle", c1, "carry_forward", json!({"into": c2.to_string()})).await.expect("again");
    assert_eq!((again["objectives"].as_i64(), again["already_carried"].as_i64()), (Some(0), Some(5)));
    let one =
        ferrum_kernel::capability::Invocation::new("objectives.okr_cycle.carry_forward", json!({"id": c1.to_string(), "params": {"into": c2.to_string()}}))
            .key("cf-1");
    let g1 = t.k.invoke(&owner, one.clone()).await.expect("through the gate");
    assert!(!g1.repeated && t.k.invoke(&owner, one).await.expect("repeat").repeated);
    assert_eq!(in_cycle("Objective", c1_objectives.clone()).await, frozen, "the closed cycle's objectives are as they were");
    assert_eq!(in_cycle("KeyResult", vec![kr_inc, kr_done, kr_z]).await, frozen_krs, "and its key results");
    // What was made.
    let continuation = |of: Uuid| {
        let filters = ferrum_kernel::query::parse_filters(&json!({"continues": of.to_string()})).unwrap();
        let k = t.k.clone();
        let admin = t.admin.clone();
        async move { k.list(&admin, "Objective", &ListQuery { filters, ..Default::default() }).await.unwrap().rows }
    };
    let made = continuation(missed).await;
    assert_eq!(made.len(), 1);
    let (made_id, made) = (uid(&made[0]["id"]), made[0].clone());
    assert_eq!((made["status"].as_str(), made["cycle"].as_str().map(str::to_string), made["parent"].is_null()), (Some("Draft"), Some(c2.to_string()), true));
    assert_eq!(made["starts_on"].as_str().map(|d| &d[..10]), Some((today + Duration::days(61)).to_string().as_str()));
    assert!(continuation(achieved).await.is_empty(), "an achieved one is not carried");
    assert_eq!(continuation(below).await[0]["parent"], json!(made_id.to_string()), "aligned to its parent's continuation");
    let sideways_c = continuation(sideways).await;
    let sideways_full = t.get("Objective", uid(&sideways_c[0]["id"])).await;
    assert!(sideways_full.get("supports").and_then(Value::as_array).is_none_or(|a| a.is_empty()), "what was achieved is not supported again");
    assert_eq!(continuation(under_year).await[0]["parent"], json!(year.to_string()), "a parent still open that holds the new dates is kept");
    let filters = ferrum_kernel::query::parse_filters(&json!({"objective": made_id.to_string()})).unwrap();
    let mut kr_c = t.k.list(&t.admin, "KeyResult", &ListQuery { filters, ..Default::default() }).await.unwrap().rows;
    kr_c.sort_by_key(|r| r["title"].as_str().unwrap_or_default().to_string());
    let shape: Vec<(String, f64, f64)> =
        kr_c.iter().map(|r| (r["title"].as_str().unwrap().to_string(), dec(&r["start_value"]), dec(&r["target_value"]))).collect();
    assert_eq!(shape, vec![("Hold it".to_string(), 0.0, 5.0), ("Not yet".to_string(), 0.0, 1.0), ("Sixty of a hundred".to_string(), 60.0, 100.0)]);
    // A private objective stays private: whoever carried it cannot read it; its owner can.
    let quiet = uid(&continuation(secret_one).await[0]["id"]);
    refused(t.k.get(&other_owner, "Objective", quiet, false).await, "not found", "");
    let seen = t.k.get(&owner, "Objective", quiet, false).await.expect("its owner's");
    assert_eq!((seen["private"].as_bool(), seen["people"][0]["person"].as_str()), (Some(true), Some("insider@goals.test")));

    // ───────────── S14-7: a check-in as an action (from chat, or an agent) ─────────────
    let chat_obj = uid(&t.insert(&owner, "Objective", objective("Check in by action", None, q_start, q_end)).await["id"]);
    let chat_kr = kr_of(&t, &owner, chat_obj, "By action").await;
    let said =
        t.k.run_action(&owner, "KeyResult", chat_kr, "check_in", json!({"value": "4", "confidence": "At Risk", "note": "from chat"}))
            .await
            .expect("checked in");
    assert!(said["check_in"].is_string(), "{said}");
    let r = t.get("KeyResult", chat_kr).await;
    assert_eq!((dec(&r["progress"]), r["confidence"].as_str()), (40.0, Some("At Risk")));
    assert_eq!(t.check_ins(chat_kr).await[0]["author"], "ceo@goals.test");
    assert!(
        t.k.run_action(&viewer, "KeyResult", chat_kr, "check_in", json!({"value": "9", "confidence": "On Track"})).await.is_err(),
        "a viewer cannot check in"
    );
    assert!(
        t.k.run_action(&other_owner, "KeyResult", hidden_kr, "check_in", json!({"value": "9", "confidence": "On Track"})).await.is_err(),
        "nor can one with no place on a private objective"
    );
}

// ───────────── S14-7-chat: a reminder in chat, answered with a button ─────────────

const SIGNING: &str = "slack-signing-secret";
const PASSWORD: &str = "Correct-Horse-9";

/// What the stand-in chat service was sent: each message's JSON body.
type Sent = Arc<Mutex<Vec<Value>>>;

/// A stand-in chat service on 127.0.0.1 (the platform's `chat_act_it.rs` has the same): a sign-in's code names who it is
/// (`ana`: the workspace's own `W_ANA`, a person's identity-only link `U_ANA`); any other call is kept and echoed.
async fn chat_service() -> (u16, Sent) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let sent: Sent = Arc::default();
    let kept = sent.clone();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let kept = kept.clone();
            tokio::spawn(async move {
                let (mut buf, mut chunk) = (Vec::new(), [0u8; 8192]);
                let (path, length) = loop {
                    let n = socket.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..end]).to_lowercase();
                        let path = head.split_whitespace().nth(1).unwrap_or_default().to_string();
                        let length = head.lines().find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0))).unwrap_or(0);
                        buf.drain(..end + 4);
                        break (path, length);
                    }
                };
                while buf.len() < length {
                    let n = socket.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                if path == "/token" || path == "/identify" {
                    let form = String::from_utf8_lossy(&buf).to_string();
                    let code = form.split('&').find_map(|p| p.strip_prefix("code=")).unwrap_or_default().to_uppercase();
                    let body = match path.as_str() {
                        "/token" => json!({"access_token": format!("AT-{code}"), "expires_in": 3600, "authed_user": {"id": format!("W_{code}")}}),
                        _ => json!({"access_token": format!("ID-{code}"), "user_id": format!("U_{code}")}),
                    }
                    .to_string();
                    let reply =
                        format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                    let _ = socket.write_all(reply.as_bytes()).await;
                    return;
                }
                kept.lock().unwrap().push(serde_json::from_slice(&buf).unwrap_or(Value::Null));
                let reply = format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", buf.len());
                let _ = socket.write_all(reply.as_bytes()).await;
                let _ = socket.write_all(&buf).await;
            });
        }
    });
    (port, sent)
}

/// `v0=<hex HMAC-SHA256 of "v0:{timestamp}:{body}">`, as Slack signs.
fn slack_sign(ts: i64, body: &str) -> String {
    use hmac::Mac;
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(SIGNING.as_bytes()).unwrap();
    mac.update(format!("v0:{ts}:{body}").as_bytes());
    format!("v0={}", mac.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect::<String>())
}

/// A Slack-style answer: a form whose `payload` is the JSON of a block action, signed. `nonce` makes each one its own.
fn answer(token: &str, who: &str, choice: &str, nonce: u32) -> (BTreeMap<String, String>, String) {
    let payload = json!({"type": "block_actions", "user": {"id": who}, "n": nonce,
        "message": {"blocks": [{"elements": [{"value": token}]}]},
        "actions": [{"value": token, "block_id": "", "selected_option": {"value": choice}}]});
    let encoded: String = payload
        .to_string()
        .bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect();
    let body = format!("payload={encoded}");
    let ts = Utc::now().timestamp();
    let headers = [
        ("content-type", "application/x-www-form-urlencoded".to_string()),
        ("x-slack-request-timestamp", ts.to_string()),
        ("x-slack-signature", slack_sign(ts, &body)),
    ];
    (headers.into_iter().map(|(k, v)| (k.to_string(), v)).collect(), body)
}

async fn jobs(k: &Kernel) {
    while k.run_jobs_once(4).await.unwrap() > 0 {}
}

async fn drain(k: &Kernel) {
    while k.dispatch_outbox_once().await.unwrap() > 0 {}
}

/// S14-7-chat: with chat on in Objectives Settings, the day the upkeep reminds a key result's owner in the app the same
/// reminder goes to their own Slack account with three buttons; a button runs Check In as them, once, within seven days,
/// from their own account only, and only while they may still write the key result.
#[test]
fn reminder_automation_mints_token_for_owner() {
    let _db = DB.lock().unwrap_or_else(|e| e.into_inner());
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().thread_stack_size(16 << 20).build().unwrap();
    rt.block_on(async { tokio::spawn(chat_scenario()).await.unwrap() });
}

async fn chat_scenario() {
    let url = std::env::var("FERRUM_OBJECTIVES_TEST_DATABASE_URL").unwrap_or_else(|_| "postgres://ferrum:ferrum@localhost:5432/ferrum_objectives_test".into());
    let db = Db::connect(DbConfig { url: url.clone(), max_connections: 16, ..Default::default() }).await.expect("connect");
    sqlx::raw_sql("drop schema if exists public cascade; drop schema if exists vault cascade; create schema public;").execute(&db.pool).await.expect("reset");
    let opener = ferrum_kernel::vault::Opener {
        database_url: url,
        file: "/nonexistent/root.key".into(),
        kdf: ferrum_kernel::vault::Kdf { m_kib: 64, t: 1, p: 1 },
        ..Default::default()
    };
    ferrum_kernel::vault::open(&db, opener, false).await.expect("the vault");
    let mut packages = ferrum_domain::packages().expect("platform packages");
    packages.extend(ferrum_app_erp::packages().expect("ERP's packages"));
    packages.extend(ferrum_app_projects::packages().expect("Projects' packages"));
    let ours: Vec<_> = ferrum_app_objectives::packages()
        .expect("app packages")
        .into_iter()
        .filter(|p| ![ferrum_app_objectives::CONNECTOR_PACKAGE, ferrum_app_objectives::HR_CONNECTOR_PACKAGE].contains(&p.name()))
        .collect();
    let own: Vec<String> = ours.iter().map(|p| p.name().to_string()).collect();
    packages.extend(ours);
    let catalog = Catalog::from_packages(packages).expect("catalog");
    let mut hooks = HookRegistry::default();
    ferrum_domain::register(&mut hooks);
    hooks.app("erp", &[], ferrum_app_erp::register);
    ferrum_app_projects::register(&mut hooks);
    hooks.app("objectives", &[], ferrum_app_objectives::register);
    hooks.own("objectives", &own);
    // The chat service is on this machine; a sign-in returns to the server's public address.
    let settings = KernelSettings { connection_hosts: vec!["127.0.0.1".into()], public_url: Some("https://ferrum.example.test".into()), ..Default::default() };
    let k = Kernel::boot(db, catalog, hooks, settings, None).await.expect("boot");
    ferrum_domain::maintenance(&k).await.expect("partitions");
    let tenant = k
        .create_tenant(NewTenant {
            slug: "chatco".into(),
            name: "Chat Co".into(),
            admin_email: "admin@chatco.test".into(),
            admin_password: PASSWORD.into(),
            admin_name: None,
            packages: vec!["objectives".into()],
            settings: Some(json!({"timezone": "UTC"})),
        })
        .await
        .expect("tenant");
    let session = k.login("chatco", "admin@chatco.test", PASSWORD).await.expect("login");
    let admin = k.load_ctx(tenant, session.user, Some(session.token_version), "it".into()).await.expect("ctx");
    let today = Utc::now().date_naive();
    let mut people = BTreeMap::new();
    for who in ["ana", "ben", "cara"] {
        let id = k.create_user(&admin, &format!("{who}@chatco.test"), who, Some(PASSWORD), &["Objectives Owner".to_string()], false).await.unwrap();
        people.insert(who, id);
    }
    let as_user = |who: &'static str| {
        let (k, id) = (k.clone(), people[who]);
        async move { k.load_ctx(tenant, id, None, "it".into()).await.unwrap() }
    };
    let (ana, cara) = (as_user("ana").await, as_user("cara").await);

    // ───────────── the chat connection: Comms' `chat_slack`'s shape, on a stand-in service ─────────────
    let (port, sent) = chat_service().await;
    let base = format!("http://127.0.0.1:{port}");
    let verify = json!({"type": "signature", "header": "x-slack-signature", "prefix": "v0=", "secret": "signing",
        "timestamp_header": "x-slack-request-timestamp", "base": "v0:{timestamp}:{body}"});
    let identify = json!({"authorize_url": "https://slack.test/openid/connect/authorize", "token_url": format!("{base}/identify"),
        "scopes": ["openid"], "account_at": "/user_id"});
    let act = json!({"token_at": "/actions/0/value", "who_at": "/user/id", "accounts": "chat_slack", "send": "post_to_person", "identify": identify,
        "params": {"params.confidence": "/actions/0/selected_option/value"}});
    let provider = json!({"authorize_url": "https://slack.test/oauth/authorize", "token_url": format!("{base}/token"), "client_id": "ferrum",
        "client_secret": "client", "account_at": "/authed_user/id"});
    let operations = json!({"post_to_person": {"method": "POST", "path": "/post", "inputs": ["account", "token", "text", "options"],
        "body": "{\"to\": {{ inputs.account | json }}, \"value\": {{ inputs.token | json }}, \"text\": {{ inputs.text | json }}}"}});
    let description = json!({"base": base, "auth": {"type": "oauth", "owner": "workspace", "provider": provider}, "roles": ["Objectives Owner"],
        "inbound": {"verify": verify, "json_in": "payload", "act": act}, "operations": operations});
    let def: ConnectionInput = serde_json::from_value(
        json!({"name": "chat_slack", "label": "chat_slack", "description": description, "secrets": {"signing": SIGNING, "client": "client"}, "enabled": true}),
    )
    .unwrap();
    let chat = k.save_connection_def(&admin, None, &def).await.expect("the connection");
    // The workspace's own sign-in by an administrator; then each person links their own account, themselves.
    let start = Uuid::now_v7();
    let url = k.connect_start(&admin, chat, start).await.unwrap();
    let state = reqwest_free_state(&url);
    k.connect_finish(&admin, start, &state, Some("bot"), None).await.expect("the workspace's sign-in");
    for who in ["ana", "ben", "cara"] {
        let me = k.load_ctx(tenant, people[who], None, "it".into()).await.unwrap();
        let session = Uuid::now_v7();
        let url = k.link_start_on(&me, chat, session, None).await.unwrap();
        k.connect_finish(&me, session, &reqwest_free_state(&url), Some(who), None).await.expect("linked");
    }

    // ───────────── a key result of Ana's, eight days without a check-in ─────────────
    let objective = |who: &Ctx, owner: &str, title: &str| {
        let (k, who) = (k.clone(), who.clone());
        let v =
            json!({"title": title, "owner": owner, "starts_on": (today - Duration::days(30)).to_string(), "ends_on": (today + Duration::days(60)).to_string()});
        async move { uid(&k.insert(&who, "Objective", obj(v)).await.unwrap()["id"]) }
    };
    let key_result = |who: &Ctx, objective: Uuid, title: &str, owner: Option<&str>| {
        let (k, who) = (k.clone(), who.clone());
        let mut v = json!({"objective": objective.to_string(), "title": title, "start_value": "0", "target_value": "10"});
        if let Some(o) = owner {
            v["owner"] = json!(o);
        }
        async move { uid(&k.insert(&who, "KeyResult", obj(v)).await.unwrap()["id"]) }
    };
    // As if its last check-in, its last reminder and its last chat reminder were eight days ago (a day earlier for a check-in made).
    let late = |kr: Uuid| {
        let k = k.clone();
        async move {
            let mut tx = k.db.tenant_tx(tenant).await.unwrap();
            sqlx::query(
                "update e_key_result set last_check_in = $3::date - 8, reminded_on = reminded_on - 8, chat_reminded_on = chat_reminded_on - 8 \
                 where tenant_id = $1 and id = $2",
            )
            .bind(tenant)
            .bind(kr)
            .bind(today)
            .execute(&mut *tx)
            .await
            .unwrap();
            sqlx::query("update e_check_in set \"date\" = \"date\" - 1 where tenant_id = $1 and key_result = $2 and \"date\" = $3")
                .bind(tenant)
                .bind(kr)
                .bind(today)
                .execute(&mut *tx)
                .await
                .unwrap();
            tx.commit().await.unwrap();
        }
    };
    let set_chat = |value: &'static str| {
        let (k, admin) = (k.clone(), admin.clone());
        async move {
            let rows = k.list(&admin, "ObjectivesSettings", &ListQuery::default()).await.unwrap().rows;
            match rows.first() {
                Some(r) => drop(k.update(&admin, "ObjectivesSettings", uid(&r["id"]), obj(json!({"chat": value})), None).await.unwrap()),
                None => drop(k.insert(&admin, "ObjectivesSettings", obj(json!({"chat": value}))).await.unwrap()),
            }
        }
    };
    let upkeep = || {
        let k = k.clone();
        async move {
            ferrum_app_objectives::maintenance(&k, tenant).await.expect("upkeep");
            drain(&k).await;
            jobs(&k).await;
        }
    };
    let posts = || sent.lock().unwrap().len();
    let tokens = || {
        let k = k.clone();
        async move {
            let mut tx = k.db.system_tx().await.unwrap();
            let rows: Vec<Uuid> =
                sqlx::query_scalar("select for_user from action_token where capability = 'objectives.key_result.check_in'").fetch_all(&mut *tx).await.unwrap();
            tx.commit().await.unwrap();
            rows
        }
    };
    let check_ins = |kr: Uuid| {
        let k = k.clone();
        let admin = admin.clone();
        async move {
            let filters = ferrum_kernel::query::parse_filters(&json!({"key_result": kr.to_string()})).unwrap();
            let mut rows = k.list(&admin, "CheckIn", &ListQuery { filters, ..Default::default() }).await.unwrap().rows;
            rows.sort_by_key(|r| r["created_at"].as_str().unwrap_or_default().to_string());
            rows
        }
    };
    let reminders = |kr: Uuid| {
        let k = k.clone();
        async move {
            let mut tx = k.db.tenant_tx(tenant).await.unwrap();
            sqlx::query_scalar::<_, i64>("select count(*) from notification where tenant_id = $1 and record_id = $2 and kind = 'objectives.check_in'")
                .bind(tenant)
                .bind(kr)
                .fetch_one(&mut *tx)
                .await
                .unwrap()
        }
    };
    let answered = |token: String, who: &'static str, choice: &'static str, nonce: u32| {
        let k = k.clone();
        async move {
            let (h, body) = answer(&token, who, choice, nonce);
            k.connection_inbound(chat, &h, &BTreeMap::new(), body.as_bytes()).await.unwrap();
            jobs(&k).await;
        }
    };
    let ana_objective = objective(&ana, "ana@chatco.test", "Keep the pipeline healthy").await;
    let kr = key_result(&ana, ana_objective, "Calls made", Some("ana@chatco.test")).await;
    // Backdated by the engine's own hand: `last_check_in` is not typed.
    {
        let mut tx = k.db.tenant_tx(tenant).await.unwrap();
        sqlx::query("update e_key_result set last_check_in = $3::date - 8 where tenant_id = $1 and id = $2")
            .bind(tenant)
            .bind(kr)
            .bind(today)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    // 1. Chat on: one post to Ana's own account, one token made for her, the day and whom kept on the key result.
    set_chat("Slack").await;
    upkeep().await;
    assert_eq!(posts(), 1, "one reminder in chat");
    let post = sent.lock().unwrap()[0].clone();
    assert_eq!((post["to"].as_str(), post["text"].as_str()), (Some("U_ANA"), Some("Time to check in on Calls made")), "{post}");
    let token = post["value"].as_str().unwrap_or_default().to_string();
    assert!(!token.is_empty() && token != kr.to_string(), "a token, not the key result's id");
    assert_eq!(tokens().await, vec![people["ana"]], "one token, for Ana");
    let r = k.get(&admin, "KeyResult", kr, false).await.unwrap();
    assert_eq!((r["chat_reminded_on"].as_str(), r["chat_remind_to"].as_str()), (Some(today.to_string().as_str()), Some("ana@chatco.test")));
    assert_eq!(reminders(kr).await, 1, "and the reminder in the app, as before");

    // 2. The upkeep again the same day, and an ordinary save of the key result between: still one post, one token.
    k.update(&ana, "KeyResult", kr, obj(json!({"title": "Calls made today"})), None).await.expect("a plain save");
    upkeep().await;
    assert_eq!((posts(), tokens().await.len()), (1, 1), "the same day is one reminder; a save that changes nothing of it sends nothing");

    // 3. Ana's answer: one check-in of today, made by her, with the confidence she pressed.
    answered(token.clone(), "U_ANA", "At Risk", 0).await;
    let made = check_ins(kr).await;
    assert_eq!(made.len(), 1, "{made:?}");
    assert_eq!(
        (made[0]["confidence"].as_str(), made[0]["author"].as_str(), made[0]["date"].as_str()),
        (Some("At Risk"), Some("ana@chatco.test"), Some(today.to_string().as_str()))
    );
    assert_eq!(k.get(&admin, "KeyResult", kr, false).await.unwrap()["confidence"], json!("At Risk"));

    // 4. The same answer again does nothing: a button works once.
    answered(token, "U_ANA", "At Risk", 1).await;
    assert_eq!(check_ins(kr).await.len(), 1);

    // 5. A fresh reminder; Ben answers with Ana's token from his own account: nothing; then Ana: one more, Off Track.
    late(kr).await;
    upkeep().await;
    assert_eq!((posts(), tokens().await.len()), (2, 2), "a new day's reminder is a new token");
    let second = sent.lock().unwrap()[1]["value"].as_str().unwrap_or_default().to_string();
    answered(second.clone(), "U_BEN", "Off Track", 2).await;
    assert_eq!(check_ins(kr).await.len(), 1, "another account's answer does nothing");
    answered(second, "U_ANA", "Off Track", 3).await;
    let made = check_ins(kr).await;
    assert_eq!((made.len(), made[1]["confidence"].as_str()), (2, Some("Off Track")));
    assert_eq!(k.get(&admin, "KeyResult", kr, false).await.unwrap()["confidence"], json!("Off Track"));

    // 6. Chat off: the reminder in the app, no post, the chat day unchanged.
    late(kr).await;
    let (before_posts, before_in_app, chat_day) =
        (posts(), reminders(kr).await, k.get(&admin, "KeyResult", kr, false).await.unwrap()["chat_reminded_on"].clone());
    set_chat("").await;
    upkeep().await;
    assert_eq!((posts(), reminders(kr).await), (before_posts, before_in_app + 1), "reminded in the app only");
    assert_eq!(k.get(&admin, "KeyResult", kr, false).await.unwrap()["chat_reminded_on"], json!((today - Duration::days(8)).to_string()));

    // 7. A reminder, then Ana loses her right to write the key result: her answer is refused and nothing is written.
    set_chat("Slack").await;
    late(kr).await;
    upkeep().await;
    assert_eq!(posts(), before_posts + 1);
    let third = sent.lock().unwrap().last().unwrap()["value"].as_str().unwrap_or_default().to_string();
    let checked = check_ins(kr).await.len();
    k.update(&admin, "KeyResult", kr, obj(json!({"owner": "ben@chatco.test"})), None).await.expect("another owner");
    k.set_user_roles(&admin, people["ana"], &["Objectives Viewer".to_string()]).await.unwrap();
    answered(third, "U_ANA", "On Track", 4).await;
    assert_eq!(check_ins(kr).await.len(), checked, "a person who lost the right since the reminder is refused");

    // 8. A key result with no owner of its own: its objective's owner, Cara, is reminded.
    let cara_objective = objective(&cara, "cara@chatco.test", "Open the new office").await;
    let kr2 = key_result(&cara, cara_objective, "Desks fitted", None).await;
    {
        let mut tx = k.db.tenant_tx(tenant).await.unwrap();
        sqlx::query("update e_key_result set last_check_in = $3::date - 8 where tenant_id = $1 and id = $2")
            .bind(tenant)
            .bind(kr2)
            .bind(today)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    let before = posts();
    upkeep().await;
    assert_eq!(posts(), before + 1);
    let post = sent.lock().unwrap().last().unwrap().clone();
    assert_eq!(post["to"], json!("U_CARA"), "{post}");
    assert_eq!(k.get(&admin, "KeyResult", kr2, false).await.unwrap()["chat_remind_to"], json!("cara@chatco.test"));
}

/// The `state` of a sign-in address the platform made.
fn reqwest_free_state(url: &str) -> String {
    url.split(['?', '&']).find_map(|p| p.strip_prefix("state=")).unwrap_or_default().to_string()
}
