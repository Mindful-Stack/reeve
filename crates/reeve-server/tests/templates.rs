//! Brief templates over the API (GRA-903): who may read and who may write, each route's happy path and each error,
//! which brief a new initiative or epic gets, and that a brief never follows its template afterwards.
mod common;
use common::*;
use serde_json::{Value, json};

const SCENARIO: &str = "# Scenario\n\n| Step | Who |\n|---|---|\n| 1 | |\n";
const DEBT: &str = "## Debt\n\nWhat it costs us today.\n";
const LIST: &str = "/api/v1/brief-templates";

/// Creates a brief template as the admin and answers it.
async fn template(h: &Harness, level: &str, name: &str, body: &str) -> Value {
    post(h, LIST, json!({"level": level, "name": name, "body": body})).await
}

fn one(t: &Value) -> String {
    format!("{LIST}/{}", t["id"])
}

/// The admin's request: its status and its whole answer.
async fn admin(h: &Harness, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
    call(&h.app, Some(&h.admin_token), method, path, body).await
}

/// A request that must be refused as a validation error whose message contains `says`.
async fn refused(h: &Harness, method: &str, path: &str, body: Value, says: &str) {
    let (st, b) = admin(h, method, path, Some(body.clone())).await;
    assert_eq!(st, 400, "{method} {path} {body}: {b}");
    assert_eq!(b["code"], "validation", "{b}");
    assert!(
        b["message"].as_str().unwrap().contains(says),
        "{method} {path} {body}: wanted {says:?} in {b}"
    );
}

#[tokio::test]
async fn a_member_reads_brief_templates_and_only_an_admin_writes_them() {
    let h = harness().await;
    let t = template(&h, "initiative", "Scenario", SCENARIO).await;
    let mark = format!("{}/default", one(&t));
    let member = Some(h.victim_token.as_str());

    // Every member lists and reads.
    let (st, list) = call(&h.app, member, "GET", LIST, None).await;
    assert_eq!((st, &list["value"]), (200, &json!([t])), "{list}");
    let (st, got) = call(&h.app, member, "GET", &one(&t), None).await;
    assert_eq!((st, &got["value"]), (200, &t), "{got}");

    // No member writes, by any of the five writing routes, and the refusal comes before anything is read: the
    // bodies are valid and the template exists, so only the role can be the reason.
    let writes = [
        (
            "POST",
            LIST.to_string(),
            Some(json!({"level": "epic", "name": "Mine", "body": "x"})),
        ),
        (
            "PATCH",
            one(&t),
            Some(json!({"version": 1, "name": "Mine"})),
        ),
        ("POST", mark.clone(), None),
        ("DELETE", mark.clone(), None),
        ("DELETE", one(&t), None),
    ];
    // The refusal says why, so a member is not told to sign in again (GRA-914).
    for (method, path, body) in &writes {
        let (st, b) = call(&h.app, member, method, path, body.clone()).await;
        assert_eq!(st, 403, "{method} {path}: {b}");
        assert_eq!(b["code"], "forbidden", "{method} {path}: {b}");
        assert_eq!(
            b["message"], "only an admin can change brief templates",
            "{method} {path}: {b}"
        );
    }
    assert_eq!(
        api(&h, &h.admin_token, LIST).await,
        json!([t]),
        "a refused write changed nothing"
    );

    // Nobody reads without signing in.
    let (st, b) = call(&h.app, None, "GET", LIST, None).await;
    assert_eq!((st, &b["code"]), (401, &json!("unauthenticated")));

    // An admin writes with either kind of token: the bot token is the admin's automation token.
    let (st, b) = call(
        &h.app,
        Some(&h.bot_token),
        "POST",
        LIST,
        Some(json!({"level": "epic", "name": "Tech debt", "body": DEBT})),
    )
    .await;
    assert_eq!(st, 200, "{b}");
    let (st, b) = call(&h.app, Some(&h.bot_token), "POST", &mark, None).await;
    assert_eq!((st, &b["value"]["is_default"]), (200, &json!(true)), "{b}");
}

#[tokio::test]
async fn a_brief_template_is_created_edited_marked_and_removed() {
    let h = harness().await;

    let t = template(&h, "initiative", "  Scenario ", SCENARIO).await;
    let id = t["id"].as_i64().unwrap();
    assert_eq!(
        t,
        json!({"id": id, "level": "initiative", "name": "Scenario", "body": SCENARIO, "is_default": false, "version": 1})
    );
    // The same content again answers the same template; the same name with another body is refused.
    assert_eq!(template(&h, "initiative", "scenario", SCENARIO).await, t);
    refused(
        &h,
        "POST",
        LIST,
        json!({"level": "initiative", "name": "SCENARIO", "body": "other"}),
        "is already named",
    )
    .await;
    assert_eq!(api(&h, &h.admin_token, LIST).await, json!([t]));

    // What a create refuses.
    let long = "n".repeat(101);
    for (body, says) in [
        (json!({"level": "story", "name": "S", "body": "b"}), "story"),
        (
            json!({"level": "epic", "name": " ", "body": "b"}),
            "name must be 1 to 100",
        ),
        (
            json!({"level": "epic", "name": long, "body": "b"}),
            "name must be 1 to 100",
        ),
        (
            json!({"level": "epic", "name": "two\nlines", "body": "b"}),
            "name must be 1 to 100",
        ),
        (
            json!({"level": "epic", "name": "S", "body": " \n"}),
            "a brief template's text must not be blank",
        ),
        (
            json!({"level": "epic", "name": "S", "body": "b", "is_default": true}),
            "is_default",
        ),
    ] {
        refused(&h, "POST", LIST, body, says).await;
    }

    // An id nobody has is not found, by every route that takes one but the removal (below: removing what is not
    // there answers ok); a word where the id goes is a validation error.
    for (method, path, body) in [
        ("GET", format!("{LIST}/999999"), None),
        (
            "PATCH",
            format!("{LIST}/999999"),
            Some(json!({"version": 1, "name": "X"})),
        ),
        ("POST", format!("{LIST}/999999/default"), None),
        ("DELETE", format!("{LIST}/999999/default"), None),
    ] {
        let (st, b) = admin(&h, method, &path, body).await;
        assert_eq!(
            (st, &b["code"]),
            (404, &json!("not_found")),
            "{method} {path}: {b}"
        );
    }
    let (st, _) = admin(&h, "GET", &format!("{LIST}/scenario"), None).await;
    assert_eq!(st, 400);

    // An edit names the version it read, and changes only what it names.
    let (st, b) = admin(
        &h,
        "PATCH",
        &one(&t),
        Some(json!({"version": 9, "body": "x"})),
    )
    .await;
    assert_eq!(
        (st, &b["code"], &b["current"]),
        (409, &json!("conflict"), &json!(1)),
        "{b}"
    );
    let (st, b) = admin(
        &h,
        "PATCH",
        &one(&t),
        Some(json!({"version": 1, "body": "# New\n"})),
    )
    .await;
    assert_eq!(st, 200, "{b}");
    assert_eq!(
        b["value"],
        json!({"id": id, "level": "initiative", "name": "Scenario", "body": "# New\n", "is_default": false, "version": 2})
    );
    refused(
        &h,
        "PATCH",
        &one(&t),
        json!({"version": 2, "level": "epic"}),
        "level",
    )
    .await;

    // A rename onto a name the level has is refused; the other level's names are its own.
    let debt = template(&h, "initiative", "Tech debt", DEBT).await;
    let epic = template(&h, "epic", "Scenario", "E").await;
    refused(
        &h,
        "PATCH",
        &one(&debt),
        json!({"version": 1, "name": " scenario"}),
        "is already named",
    )
    .await;

    // The mark: one per level, moved by marking another, cleared by DELETE; both are no-ops when nothing changes.
    let defaults = |list: &Value| -> Vec<(String, String)> {
        list.as_array()
            .unwrap()
            .iter()
            .filter(|t| t["is_default"] == true)
            .map(|t| {
                (
                    t["level"].as_str().unwrap().into(),
                    t["name"].as_str().unwrap().into(),
                )
            })
            .collect()
    };
    let level = |l: &str, n: &str| (l.to_string(), n.to_string());
    for marked in [&t, &epic, &debt] {
        let (st, b) = admin(&h, "POST", &format!("{}/default", one(marked)), None).await;
        assert_eq!((st, &b["value"]["is_default"]), (200, &json!(true)), "{b}");
    }
    assert_eq!(
        defaults(&api(&h, &h.admin_token, LIST).await),
        vec![level("initiative", "Tech debt"), level("epic", "Scenario")]
    );
    let (st, b) = admin(&h, "POST", &format!("{}/default", one(&debt)), None).await;
    assert_eq!(
        (st, &b["value"]["version"]),
        (200, &json!(1)),
        "the mark changes no version: {b}"
    );
    let (st, b) = admin(&h, "DELETE", &format!("{}/default", one(&debt)), None).await;
    assert_eq!((st, &b["value"]["is_default"]), (200, &json!(false)), "{b}");
    let (st, _) = admin(&h, "DELETE", &format!("{}/default", one(&debt)), None).await;
    assert_eq!(st, 200, "clearing a mark that is not set changes nothing");
    assert_eq!(
        defaults(&api(&h, &h.admin_token, LIST).await),
        vec![level("epic", "Scenario")]
    );

    // The list: initiative first, then by name; one level on request; an unknown level is a validation error.
    let names = |list: &Value| -> Vec<String> {
        list.as_array()
            .unwrap()
            .iter()
            .map(|t| {
                format!(
                    "{} {}",
                    t["level"].as_str().unwrap(),
                    t["name"].as_str().unwrap()
                )
            })
            .collect()
    };
    assert_eq!(
        names(&api(&h, &h.admin_token, LIST).await),
        [
            "initiative Scenario",
            "initiative Tech debt",
            "epic Scenario"
        ]
    );
    assert_eq!(
        names(&api(&h, &h.admin_token, &format!("{LIST}?level=epic")).await),
        ["epic Scenario"]
    );
    let (st, _) = admin(&h, "GET", &format!("{LIST}?level=story"), None).await;
    assert_eq!(st, 400);

    // Removing: gone for every later request.
    let (st, b) = admin(&h, "DELETE", &one(&epic), None).await;
    assert_eq!(st, 200, "{b}");
    let (st, _) = admin(&h, "GET", &one(&epic), None).await;
    assert_eq!(st, 404);
    // Removing it again answers ok and logs nothing (the log below has one removal), as removing an item link that is
    // gone does (GRA-915); so does an id that never was.
    let (st, b) = admin(&h, "DELETE", &one(&epic), None).await;
    assert_eq!((st, &b["outcome"]), (200, &json!("ok")), "{b}");
    let (st, b) = admin(&h, "DELETE", &format!("{LIST}/999999"), None).await;
    assert_eq!((st, &b["outcome"]), (200, &json!("ok")), "{b}");

    // Every change is in the activity log, on the template's id, and no entry holds a body.
    let mut log = api(
        &h,
        &h.admin_token,
        "/api/v1/activity?entity_type=brief_template&limit=500",
    )
    .await
    .as_array()
    .unwrap()
    .clone();
    log.sort_by_key(|e| e["id"].as_i64());
    let of = |key: &Value| -> Vec<String> {
        // The entry's key is the id as text.
        let key = key.to_string();
        log.iter()
            .filter(|e| e["entity_key"] == key)
            .map(|e| e["action"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(
        of(&t["id"]),
        [
            "brief_template_created",
            "brief_template_edited",
            "brief_template_default_set"
        ]
    );
    assert_eq!(
        of(&debt["id"]),
        [
            "brief_template_created",
            "brief_template_default_set",
            "brief_template_default_cleared"
        ]
    );
    assert_eq!(
        of(&epic["id"]),
        [
            "brief_template_created",
            "brief_template_default_set",
            "brief_template_removed"
        ]
    );
    let text = serde_json::to_string(&log).unwrap();
    assert!(
        !text.contains("| Step |") && !text.contains("What it costs"),
        "{text}"
    );
}

/// Creates an initiative or an epic as the admin with `fields` over a title and the idempotency key `idem`.
async fn create(h: &Harness, level: &str, idem: &str, fields: Value) -> (u16, Value) {
    let mut body = json!({"idempotency_key": idem, "title": format!("T {idem}")});
    if level == "initiative" {
        body["horizon"] = json!("Now");
    }
    body.as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    admin(h, "POST", &format!("/api/v1/{level}s"), Some(body)).await
}

/// The brief of the item such a create answers.
async fn brief_of(h: &Harness, level: &str, idem: &str, fields: Value) -> String {
    let (st, b) = create(h, level, idem, fields).await;
    assert_eq!(st, 200, "{idem}: {b}");
    b["value"]["brief"].as_str().unwrap().to_string()
}

async fn mark(h: &Harness, t: &Value) {
    post(h, &format!("{}/default", one(t)), json!({})).await;
}

/// How many initiatives or epics there are.
async fn items(h: &Harness, level: &str) -> usize {
    api(h, &h.admin_token, &format!("/api/v1/{level}s"))
        .await
        .as_array()
        .unwrap()
        .len()
}

#[tokio::test]
async fn a_new_brief_starts_from_a_template_only_when_the_create_asks() {
    let h = harness().await;
    for (level, other) in [("initiative", "epic"), ("epic", "initiative")] {
        let k = |n: &str| format!("{level}-{n}");
        let ask = || json!({"default_template": true});
        // No template at all: asking for the default gives an empty brief, not a refusal.
        assert_eq!(brief_of(&h, level, &k("none"), ask()).await, "");
        let scenario = template(&h, level, "Scenario", SCENARIO).await;
        let debt = template(&h, level, "Tech debt", DEBT).await;
        let elsewhere = format!("Only for {other}s");
        template(&h, other, &elsewhere, "OTHER").await;
        // Templates, but none marked: asking for the default still gives nothing.
        assert_eq!(brief_of(&h, level, &k("unmarked"), ask()).await, "");

        mark(&h, &scenario).await;
        // The control for everything below: the default is live for a create that asks.
        assert_eq!(brief_of(&h, level, &k("asked"), ask()).await, SCENARIO);
        // A caller that says nothing gets what it got before templates existed, in each way of saying nothing.
        for (n, fields) in [
            ("absent", json!({})),
            ("null", json!({"brief": null})),
            ("empty", json!({"brief": ""})),
            ("false", json!({"default_template": false})),
        ] {
            assert_eq!(brief_of(&h, level, &k(n), fields).await, "", "{level} {n}");
        }
        // Asked for, with "no brief" said in each way: the default. A blank brief counts as none given.
        for (n, fields) in [
            ("ask-null", json!({"brief": null, "default_template": true})),
            ("ask-empty", json!({"brief": "", "default_template": true})),
            (
                "ask-blank",
                json!({"brief": " \n", "default_template": true}),
            ),
        ] {
            assert_eq!(
                brief_of(&h, level, &k(n), fields).await,
                SCENARIO,
                "{level} {n}"
            );
        }
        // A named template, compared as names are, with a blank brief beside it or none.
        assert_eq!(
            brief_of(&h, level, &k("named"), json!({"template": " tech DEBT"})).await,
            DEBT
        );
        assert_eq!(
            brief_of(
                &h,
                level,
                &k("named-blank"),
                json!({"template": "Tech debt", "brief": " "})
            )
            .await,
            DEBT
        );
        // A brief the caller gives is the brief.
        assert_eq!(
            brief_of(&h, level, &k("mine"), json!({"brief": "Mine"})).await,
            "Mine"
        );

        // What is refused, and that a refusal creates nothing.
        let before = items(&h, level).await;
        for (n, fields, says) in [
            (
                "both",
                json!({"brief": "Mine", "template": "Scenario"}),
                "not both".to_string(),
            ),
            (
                "mine-default",
                json!({"brief": "Mine", "default_template": true}),
                "not both".to_string(),
            ),
            (
                "name-default",
                json!({"template": "Scenario", "default_template": true}),
                "exclude each other".to_string(),
            ),
            (
                "other-level",
                json!({"template": elsewhere}),
                format!("no {level} brief template is named"),
            ),
            (
                "nobody",
                json!({"template": "Nobody"}),
                format!("no {level} brief template is named"),
            ),
            // The lookup trims the name, and so does the refusal's echo of it (GRA-915).
            (
                "padded",
                json!({"template": " Nobody "}),
                format!("no {level} brief template is named \"Nobody\":"),
            ),
        ] {
            let (st, b) = create(&h, level, &k(n), fields).await;
            assert_eq!(
                (st, &b["code"]),
                (400, &json!("validation")),
                "{level} {n}: {b}"
            );
            assert!(
                b["message"].as_str().unwrap().contains(&says),
                "{level} {n}: {b}"
            );
        }
        assert_eq!(
            items(&h, level).await,
            before,
            "a refused create made nothing"
        );

        // A retry answers the item its key already has, whatever the default is now.
        assert_eq!(brief_of(&h, level, &k("retry"), ask()).await, SCENARIO);
        mark(&h, &debt).await;
        assert_eq!(brief_of(&h, level, &k("retry"), ask()).await, SCENARIO);
        assert_eq!(
            brief_of(&h, level, &k("after"), ask()).await,
            DEBT,
            "the control: the default moved"
        );
    }
}

/// A retry is answered the item its key already has, also when it names a template removed or renamed since the
/// first attempt: the same request again answers the first attempt's item (key, brief and version) and writes
/// nothing. Catches a create that looks the template up and refuses before it asks whether its idempotency key
/// already made an item, for each level and each way a name stops naming a template. The control beside it: the
/// same gone name under a fresh key is still refused and makes nothing, so the replay is not a refusal relaxed.
#[tokio::test]
async fn a_retry_that_names_a_template_gone_since_answers_the_item_its_key_made() {
    let h = harness().await;
    for level in ["initiative", "epic"] {
        for how in ["removed", "renamed"] {
            let t = template(&h, level, "Scenario", SCENARIO).await;
            let idem = format!("{level}-{how}");
            let (st, first) = create(&h, level, &idem, json!({"template": "Scenario"})).await;
            assert_eq!(st, 200, "{level} {how}: {first}");
            let first = first["value"].clone();
            assert_eq!(
                first["brief"], SCENARIO,
                "the control: the first attempt started from the template"
            );

            let (st, b) = if how == "removed" {
                admin(&h, "DELETE", &one(&t), None).await
            } else {
                admin(
                    &h,
                    "PATCH",
                    &one(&t),
                    Some(json!({"version": 1, "name": format!("Story map {level}")})),
                )
                .await
            };
            assert_eq!(st, 200, "{level} {how}: {b}");
            let before = items(&h, level).await;

            // The same request again: the first attempt's item, as it was.
            let (st, again) = create(&h, level, &idem, json!({"template": "Scenario"})).await;
            assert_eq!(st, 200, "{level} {how}: the retry is answered: {again}");
            assert_eq!(
                again["value"], first,
                "{level} {how}: the first item, brief and version intact"
            );

            // The control: the name is nobody's now, so a fresh key is refused.
            let (st, b) = create(
                &h,
                level,
                &format!("{idem}-fresh"),
                json!({"template": "Scenario"}),
            )
            .await;
            assert_eq!(
                (st, &b["code"]),
                (400, &json!("validation")),
                "{level} {how}: {b}"
            );
            assert!(
                b["message"]
                    .as_str()
                    .unwrap()
                    .contains(&format!("no {level} brief template is named")),
                "{level} {how}: {b}"
            );
            assert_eq!(
                items(&h, level).await,
                before,
                "{level} {how}: neither the retry nor the refusal made an item"
            );
            let log = api(
                &h,
                &h.admin_token,
                &format!("/api/v1/activity?entity_key={}", key(&first)),
            )
            .await;
            let actions: Vec<&str> = log
                .as_array()
                .unwrap()
                .iter()
                .map(|e| e["action"].as_str().unwrap())
                .collect();
            assert_eq!(
                actions,
                ["created"],
                "{level} {how}: the retry wrote nothing: {log}"
            );
        }
    }
}

#[tokio::test]
async fn a_brief_outlives_the_edit_and_the_removal_of_its_template() {
    let h = harness().await;
    let t = template(&h, "initiative", "Scenario", SCENARIO).await;
    mark(&h, &t).await;
    let (st, made) = create(
        &h,
        "initiative",
        "from-default",
        json!({"default_template": true}),
    )
    .await;
    assert_eq!(st, 200, "{made}");
    let ini = made["value"].clone();
    assert_eq!(
        ini["brief"], SCENARIO,
        "the control: the brief came from the template"
    );
    assert!(
        !ini.as_object()
            .unwrap()
            .keys()
            .any(|k| k.contains("template")),
        "the item names no template: {ini}"
    );
    let item = format!("/api/v1/initiatives/{}", key(&ini));

    let (st, b) = admin(
        &h,
        "PATCH",
        &one(&t),
        Some(json!({"version": 1, "body": "# Rewritten\n"})),
    )
    .await;
    assert_eq!(st, 200, "{b}");
    assert_eq!(
        api(&h, &h.admin_token, &item).await,
        ini,
        "editing the template changes no brief and no version"
    );
    let (st, b) = admin(&h, "DELETE", &one(&t), None).await;
    assert_eq!(st, 200, "{b}");
    assert_eq!(
        api(&h, &h.admin_token, &item).await,
        ini,
        "removing it changes none either"
    );

    // The item's own log holds its creation and nothing about a template.
    let log = api(
        &h,
        &h.admin_token,
        &format!("/api/v1/activity?entity_key={}", key(&ini)),
    )
    .await;
    let actions: Vec<&str> = log
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["action"].as_str().unwrap())
        .collect();
    assert_eq!(actions, ["created"], "{log}");
    assert!(
        !log.to_string().contains("Scenario\""),
        "the entry names no template: {log}"
    );
}

/// A template changes what the advisory finding `empty_brief` sees, and that is accepted (the spec's section 1):
/// a brief that was started from a template and never filled in is not empty, so the finding no longer says that
/// nobody wrote it.
#[tokio::test]
async fn a_brief_started_from_a_template_is_not_found_empty() {
    let h = harness().await;
    for level in ["initiative", "epic"] {
        let t = template(&h, level, "Scenario", SCENARIO).await;
        mark(&h, &t).await;
        let findings = |made: &Value| format!("/api/v1/{level}s/{}/findings", key(&made["value"]));

        let (st, bare) = create(&h, level, &format!("{level}-bare"), json!({})).await;
        assert_eq!(st, 200, "{bare}");
        assert_eq!(
            api(&h, &h.admin_token, &findings(&bare)).await,
            json!([{"finding": "empty_brief"}]),
            "{level}: the control: a create that asks for no template is found empty"
        );

        let (st, started) = create(
            &h,
            level,
            &format!("{level}-started"),
            json!({"default_template": true}),
        )
        .await;
        assert_eq!(st, 200, "{started}");
        assert_eq!(started["value"]["brief"], SCENARIO);
        assert_eq!(
            api(&h, &h.admin_token, &findings(&started)).await,
            json!([]),
            "{level}: the template's text counts as a brief, although nobody has filled it in"
        );
    }
}

#[tokio::test]
async fn a_plan_and_an_import_apply_no_template() {
    let h = harness_with(|cfg| format!("{cfg}\n[import]\nenabled = true")).await;
    for level in ["initiative", "epic"] {
        let t = template(&h, level, "Default", "FROM THE DEFAULT").await;
        mark(&h, &t).await;
        // The control: the default is live for a create that asks.
        assert_eq!(
            brief_of(
                &h,
                level,
                &format!("control-{level}"),
                json!({"default_template": true})
            )
            .await,
            "FROM THE DEFAULT"
        );
    }
    post(
        &h,
        "/api/v1/plans",
        json!({
            "id": "p",
            "initiatives": [{"name": "i", "title": "Planned initiative", "horizon": "Now"}],
            "epics": [{"name": "e", "title": "Planned epic", "initiative": "i"}]
        }),
    )
    .await;
    post(
        &h,
        "/api/v1/import/initiatives",
        json!({"external_ref": "JPD-1", "title": "Imported initiative", "brief": null, "horizon": "Now",
               "target_month": null, "owner": null, "discovery_complete": false}),
    )
    .await;
    post(
        &h,
        "/api/v1/import/epics",
        json!({"external_ref": "JPD-2", "title": "Imported epic", "initiative": null, "brief": null,
               "discovery_complete": false}),
    )
    .await;
    for (path, titles) in [
        (
            "/api/v1/initiatives",
            ["Planned initiative", "Imported initiative"],
        ),
        ("/api/v1/epics", ["Planned epic", "Imported epic"]),
    ] {
        let list = api(&h, &h.admin_token, path).await;
        for title in titles {
            let item = list
                .as_array()
                .unwrap()
                .iter()
                .find(|i| i["title"] == title)
                .unwrap_or_else(|| panic!("{title} was not created: {list}"));
            assert_eq!(item["brief"], "", "{title} took a template");
        }
    }
}

#[tokio::test]
async fn the_export_holds_every_brief_template_in_list_order() {
    let h = harness().await;
    let (st, empty) = admin(&h, "GET", "/api/v1/export", None).await;
    assert_eq!(st, 200, "{empty}");
    assert_eq!(
        empty["value"]["brief_templates"],
        json!([]),
        "the control: present and empty"
    );

    // Created in the reverse of the list's order: the epic template first, then "Zulu", then "alpha".
    let epic = template(&h, "epic", "Tech debt", DEBT).await;
    let zulu = template(&h, "initiative", "Zulu", "Z").await;
    let alpha = template(&h, "initiative", "alpha", SCENARIO).await;
    mark(&h, &alpha).await;
    assert!(
        epic["id"].as_i64() < zulu["id"].as_i64() && zulu["id"].as_i64() < alpha["id"].as_i64(),
        "the control: ids rise in the order of creation"
    );

    let (st, b) = admin(&h, "GET", "/api/v1/export", None).await;
    assert_eq!(st, 200, "{b}");
    let id = |t: &Value| t["id"].clone();
    assert_eq!(
        b["value"]["brief_templates"],
        json!([
            {"id": id(&alpha), "level": "initiative", "name": "alpha", "body": SCENARIO, "is_default": true, "version": 1},
            {"id": id(&zulu), "level": "initiative", "name": "Zulu", "body": "Z", "is_default": false, "version": 1},
            {"id": id(&epic), "level": "epic", "name": "Tech debt", "body": DEBT, "is_default": false, "version": 1}
        ]),
        "{b}"
    );
    // The export is what the list shows.
    assert_eq!(
        b["value"]["brief_templates"],
        api(&h, &h.admin_token, LIST).await
    );
}

/// An edit that names a template (GRA-917) fills a blank brief from it, by the create's rule: a brief the item has
/// is never replaced, a brief the edit gives beside a template is refused, a name no template of the level has is
/// refused, and a story, which has no template, refuses the field. Catches an edit that drops `template` without a
/// word (the brief stays empty and the call answers ok), one that overwrites a brief the author wrote, and one that
/// writes anything (a new version, the title it carried, an activity entry) before it refuses.
#[tokio::test]
async fn an_edit_fills_a_blank_brief_from_a_template_and_never_replaces_one() {
    let h = harness().await;
    for (level, other) in [("initiative", "epic"), ("epic", "initiative")] {
        template(&h, level, "Tech debt", DEBT).await;
        let elsewhere = format!("Only for {other}s");
        template(&h, other, &elsewhere, "OTHER").await;
        let path = |made: &Value| format!("/api/v1/{level}s/{}", key(made));
        let made = |n: &str| {
            let h = &h;
            let n = format!("{level}-edit-{n}");
            async move {
                let (st, b) = create(h, level, &n, json!({})).await;
                assert_eq!(st, 200, "{b}");
                b["value"].clone()
            }
        };

        // A blank brief takes the template, named as names compare, together with the other fields of the edit.
        let blank = made("blank").await;
        let (st, b) = admin(
            &h,
            "PATCH",
            &path(&blank),
            Some(
                json!({"version": blank["version"], "title": "Renamed", "template": " tech DEBT"}),
            ),
        )
        .await;
        assert_eq!(st, 200, "{level}: {b}");
        assert_eq!(b["value"]["brief"], DEBT, "{level}: {b}");
        assert_eq!(b["value"]["title"], "Renamed", "{level}: {b}");

        // A brief that is blank only after trimming (stored before GRA-883 kept it empty) is blank, and a blank
        // brief sent beside the template is none given, as on a create.
        let spaces = made("spaces").await;
        sqlx::query(&format!("UPDATE {level}s SET brief = ' \n' WHERE key = $1"))
            .bind(key(&spaces))
            .execute(&h.state.pool)
            .await
            .unwrap();
        let (st, b) = admin(
            &h,
            "PATCH",
            &path(&spaces),
            Some(json!({"version": spaces["version"], "brief": "  ", "template": "Tech debt"})),
        )
        .await;
        assert_eq!(
            (st, &b["value"]["brief"]),
            (200, &json!(DEBT)),
            "{level}: {b}"
        );

        // What is refused, and that a refusal writes nothing: not the title it carried, not a version, no entry.
        let mine = made("mine").await;
        let (st, b) = admin(
            &h,
            "PATCH",
            &path(&mine),
            Some(json!({"version": mine["version"], "brief": "Mine"})),
        )
        .await;
        assert_eq!(st, 200, "{b}");
        let mine = b["value"].clone();
        let fresh = made("fresh").await;
        for (item, fields, says) in [
            (
                &blank,
                json!({"template": "Tech debt"}),
                format!(
                    "the brief of {} is not blank: a template only fills a blank brief",
                    key(&blank)
                ),
            ),
            (
                &mine,
                json!({"template": "Tech debt"}),
                format!(
                    "the brief of {} is not blank: a template only fills a blank brief",
                    key(&mine)
                ),
            ),
            (
                &fresh,
                json!({"brief": "Mine", "template": "Tech debt"}),
                "give a brief or a template, not both".to_string(),
            ),
            (
                &fresh,
                json!({"template": elsewhere}),
                format!("no {level} brief template is named"),
            ),
            (
                &fresh,
                json!({"template": " Nobody "}),
                format!("no {level} brief template is named \"Nobody\":"),
            ),
        ] {
            let now = api(&h, &h.admin_token, &path(item)).await;
            let before = entries(&h, &key(item)).await.len();
            let mut body = json!({"version": now["version"], "title": "Not written"});
            body.as_object_mut()
                .unwrap()
                .extend(fields.as_object().unwrap().clone());
            let (st, b) = admin(&h, "PATCH", &path(item), Some(body.clone())).await;
            assert_eq!(
                (st, &b["code"]),
                (400, &json!("validation")),
                "{level} {body}: {b}"
            );
            assert!(
                b["message"].as_str().unwrap().contains(&says),
                "{level} {body}: wanted {says:?} in {b}"
            );
            let after = api(&h, &h.admin_token, &path(item)).await;
            assert_eq!(
                (&after["version"], &after["title"], &after["brief"]),
                (&now["version"], &now["title"], &now["brief"]),
                "{level} {body}: a refused edit wrote nothing"
            );
            assert_eq!(
                entries(&h, &key(item)).await.len(),
                before,
                "{level} {body}"
            );
        }
    }

    // A story has no brief template, so an edit of one that names a template is refused, not ignored.
    let epic = ready_epic(&h, "story-home").await;
    let story = post(
        &h,
        "/api/v1/stories",
        json!({"idempotency_key": "story-t", "title": "S", "epic": epic, "kind": "story", "criteria": [], "labels": []}),
    )
    .await;
    let (st, b) = admin(
        &h,
        "PATCH",
        &format!("/api/v1/stories/{}", key(&story)),
        Some(json!({"version": story["version"], "template": "Tech debt"})),
    )
    .await;
    assert_eq!((st, &b["code"]), (400, &json!("validation")), "{b}");
    assert!(
        b["message"]
            .as_str()
            .unwrap()
            .contains("a story has no brief template"),
        "{b}"
    );
}

/// A blank brief at version 1. An edit names a template under version 2, which the item does not have yet: the
/// action reads the blank brief at version 1, and while it looks the template up (held on a lock the test takes on
/// `brief_templates`), another writer saves a brief, which makes version 2. The edit must not then fill the brief
/// from the template over that writer's text: the blank brief it judged was not the version it names, so it is
/// refused with Conflict at its read. Goes red if `edited_brief` stops comparing the version it read with the one
/// the edit names: the handler then rereads version 2, finds it is the edit's version and writes the template.
#[tokio::test]
async fn a_template_never_fills_over_a_brief_written_after_it_judged_the_brief_blank() {
    let h = harness().await;
    for level in ["initiative", "epic"] {
        template(&h, level, "Tech debt", DEBT).await;
        let (st, made) = create(&h, level, &format!("{level}-race"), json!({})).await;
        assert_eq!(st, 200, "{made}");
        let made = made["value"].clone();
        let (path, version) = (
            format!("/api/v1/{level}s/{}", key(&made)),
            made["version"].as_i64().unwrap(),
        );
        let mut hold = h.state.pool.begin().await.unwrap();
        sqlx::query("LOCK TABLE brief_templates IN ACCESS EXCLUSIVE MODE")
            .execute(&mut *hold)
            .await
            .unwrap();
        let edit = tokio::spawn({
            let (app, token, path) = (h.app.clone(), h.admin_token.clone(), path.clone());
            async move {
                call(
                    &app,
                    Some(&token),
                    "PATCH",
                    &path,
                    Some(json!({"version": version + 1, "template": "Tech debt"})),
                )
                .await
            }
        });
        // The edit has answered (refused at its read) or waits on the lock, past its read of the brief.
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                let waiting: i64 = sqlx::query_scalar(
                    "SELECT count(*) FROM pg_stat_activity WHERE wait_event_type = 'Lock' AND datname = current_database()",
                )
                .fetch_one(&h.state.pool)
                .await
                .unwrap();
                if edit.is_finished() || waiting == 1 {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the edit neither answered nor waited on the lock");
        // The other writer's brief, as an edit writes it.
        sqlx::query(&format!(
            "UPDATE {level}s SET brief = 'Theirs', version = version + 1 WHERE key = $1 AND version = $2"
        ))
        .bind(key(&made))
        .bind(version)
        .execute(&mut *hold)
        .await
        .unwrap();
        hold.commit().await.unwrap();
        let (st, b) = edit.await.unwrap();
        let after = api(&h, &h.admin_token, &path).await;
        assert_eq!(
            after["brief"], "Theirs",
            "{level}: the template overwrote it: {b}"
        );
        assert_eq!(
            (st, &b["code"], &b["current"]),
            (409, &json!("conflict"), &json!(version)),
            "{level}: {b}"
        );
    }
}
