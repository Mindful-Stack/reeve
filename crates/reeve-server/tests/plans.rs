//! `POST /plans` creates a plan of items, required decisions, blockers, item links and web links in one
//! request: validated whole before anything is written, and idempotent per plan id.
mod common;
use common::*;
use serde_json::json;

async fn post(h: &Harness, path: &str, body: serde_json::Value) -> (u16, serde_json::Value) {
    let (st, b) = call(&h.app, Some(&h.admin_token), "POST", path, Some(body)).await;
    (st, b)
}

async fn get(h: &Harness, path: &str) -> serde_json::Value {
    let (st, b) = call(&h.app, Some(&h.admin_token), "GET", path, None).await;
    assert_eq!(st, 200, "{path}: {b}");
    b["value"].clone()
}

/// How many entries with `action` the activity log has on `key`.
async fn entries(h: &Harness, key: &str, action: &str) -> usize {
    get(h, &format!("/api/v1/activity?entity_key={key}"))
        .await
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["action"] == action)
        .count()
}

/// How many rows `table` has, read from the database itself.
async fn rows(h: &Harness, table: &str) -> i64 {
    sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
        .fetch_one(&h.state.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_plan_is_created_in_one_request_and_reapplying_it_creates_nothing() {
    let h = harness().await;
    // an existing epic the plan refers to by key
    let (_, old) = post(
        &h,
        "/api/v1/epics",
        json!({"idempotency_key":"old","title":"Old epic"}),
    )
    .await;
    let old_key = old["value"]["key"].as_str().unwrap().to_string();
    let plan = json!({
        "id": "refine-hosting",
        "initiatives": [{"name": "leave-old-host", "title": "Leave the old host", "horizon": "Now", "brief": "Why."}],
        "epics": [{"name": "hosting", "title": "Hosting", "initiative": "leave-old-host"}],
        "stories": [
            {"name": "db", "title": "Move the database", "epic": "hosting", "criteria": ["moved"]},
            {"name": "dns", "title": "Point DNS", "kind": "chore", "epic": "hosting", "labels": ["infra"]},
            {"name": "fix", "title": "Fix the old thing", "kind": "bug", "epic": old_key}
        ],
        "decisions": [
            {"name": "host", "on": "hosting", "title": "Pick a host", "decider": "dan@example.com"},
            {"name": "price", "on": "hosting", "title": "Pricing", "decider": "dan@example.com", "reversibility": "one_way"}
        ],
        "blocks": [{"story": "dns", "blocked_by": "db"}, {"story": "fix", "blocked_by": "db"}]
    });
    let (st, b) = post(&h, "/api/v1/plans", plan.clone()).await;
    assert_eq!(st, 200, "{b}");
    let v = &b["value"];
    let key = |name: &str| {
        v["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["name"] == name)
            .unwrap()["key"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert!(
        v["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["created"] == true),
        "{v}"
    );
    assert_eq!(v["items"].as_array().unwrap().len(), 5);
    assert_eq!(v["decisions"][0]["created"], true);
    assert!(
        v["blocks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|b| b["created"] == true),
        "{v}"
    );

    let epic = get(&h, &format!("/api/v1/epics/{}", key("hosting"))).await;
    assert_eq!(epic["initiative"], key("leave-old-host"));
    let dns = get(&h, &format!("/api/v1/stories/{}", key("dns"))).await;
    assert_eq!(dns["kind"], "chore");
    assert_eq!(dns["epic"], key("hosting"));
    assert_eq!(dns["blocked_by"], json!([key("db")]));
    let fix = get(&h, &format!("/api/v1/stories/{}", key("fix"))).await;
    assert_eq!(fix["epic"], old_key.as_str());
    let decisions = get(&h, &format!("/api/v1/decisions?on={}", key("hosting"))).await;
    assert_eq!(decisions.as_array().unwrap().len(), 2);
    // kb/ADR-0013 R1: a plan may classify a decision; one without the field stays unset.
    let decision_id = |name: &str| {
        v["decisions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["name"] == name)
            .unwrap()["id"]
            .clone()
    };
    let price = get(&h, &format!("/api/v1/decisions/{}", decision_id("price"))).await;
    assert_eq!(price["reversibility"], "one_way", "{price}");
    let host = get(&h, &format!("/api/v1/decisions/{}", decision_id("host"))).await;
    assert!(host["reversibility"].is_null(), "{host}");

    // the same plan again: the same keys, nothing created
    let (st, again) = post(&h, "/api/v1/plans", plan).await;
    assert_eq!(st, 200, "{again}");
    let a = &again["value"];
    assert!(
        a["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["created"] == false),
        "{a}"
    );
    assert_eq!(a["decisions"][0]["created"], false);
    assert!(
        a["blocks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|b| b["created"] == false),
        "{a}"
    );
    for i in a["items"].as_array().unwrap() {
        assert_eq!(i["key"], key(i["name"].as_str().unwrap()).as_str());
    }
    assert_eq!(
        get(&h, "/api/v1/stories").await.as_array().unwrap().len(),
        3
    );
}

#[tokio::test]
async fn an_invalid_plan_writes_nothing_and_names_every_problem() {
    let h = harness().await;
    let plan = json!({
        "id": "bad",
        "initiatives": [{"name": "ini", "title": "Ini", "horizon": "Someday"}],
        "epics": [{"name": "e", "title": "E", "initiative": "ini"}],
        "stories": [
            {"name": "s", "title": "S", "epic": "nowhere"},
            {"name": "s", "title": "Twice"},
            {"name": "TST-9", "title": "Looks like a key"}
        ],
        "blocks": [{"story": "s", "blocked_by": "s"}]
    });
    let (st, b) = post(&h, "/api/v1/plans", plan).await;
    assert_eq!(st, 400, "{b}");
    assert_eq!(b["code"], "validation");
    let m = b["message"].as_str().unwrap();
    for want in [
        "initiative \"ini\"",
        "Someday",
        "story \"s\": epic \"nowhere\"",
        "\"s\" is used twice",
        "\"TST-9\"",
        "cannot block itself",
    ] {
        assert!(m.contains(want), "missing {want:?} in {m}");
    }
    for path in ["/api/v1/initiatives", "/api/v1/epics", "/api/v1/stories"] {
        assert_eq!(get(&h, path).await, json!([]), "{path}");
    }
    // a misspelt field is refused, not dropped
    let (st, _) = post(
        &h,
        "/api/v1/plans",
        json!({"id": "typo", "stories": [{"name": "s", "title": "S", "criterion": ["x"]}]}),
    )
    .await;
    assert_eq!(st, 400);
}

/// Codex review on #33: a plan id with ':' could collide with another plan's keys, and a conflicting external
/// reference was only caught mid-write. Keys no longer collide, conflicts are refused up front, and a plan's own
/// reference re-applies.
#[tokio::test]
async fn plan_ids_and_external_references_are_checked_before_writing() {
    let h = harness().await;
    // ids carry ':' (the skills build them like idempotency keys), and never collide
    let (st, x) = post(
        &h,
        "/api/v1/plans",
        json!({"id": "a:b", "stories": [{"name": "c", "title": "C"}]}),
    )
    .await;
    assert_eq!(st, 200, "{x}");
    let (st, y) = post(
        &h,
        "/api/v1/plans",
        json!({"id": "a", "stories": [{"name": "b:c", "title": "C"}]}),
    )
    .await;
    assert_eq!(st, 200, "{y}");
    assert_ne!(x["value"]["items"][0]["key"], y["value"]["items"][0]["key"]);
    assert_eq!(y["value"]["items"][0]["created"], true);

    let (_, held) = post(&h, "/api/v1/stories", json!({"idempotency_key":"h","title":"Held","kind":"chore","criteria":[],"labels":[],"external_ref":"JPD-9"})).await;
    let held = held["value"]["key"].as_str().unwrap().to_string();
    let (st, b) = post(
        &h,
        "/api/v1/plans",
        json!({"id": "refs", "stories": [
            {"name": "one", "title": "One", "external_ref": "JPD-30"},
            {"name": "two", "title": "Two", "external_ref": "JPD-30"},
            {"name": "three", "title": "Three", "external_ref": "JPD-9"}
        ]}),
    )
    .await;
    assert_eq!(st, 400, "{b}");
    let m = b["message"].as_str().unwrap();
    assert!(
        m.contains("JPD-30 is also the external reference of \"one\""),
        "{m}"
    );
    assert!(
        m.contains(&format!(
            "JPD-9 is already the external reference of story {held}"
        )),
        "{m}"
    );
    assert_eq!(
        get(&h, "/api/v1/stories").await.as_array().unwrap().len(),
        3,
        "nothing written beyond the two plans above and the held story"
    );

    // a plan's own reference is not a conflict on a second apply
    let plan =
        json!({"id": "own", "stories": [{"name": "s", "title": "S", "external_ref": "JPD-31"}]});
    let (st, b) = post(&h, "/api/v1/plans", plan.clone()).await;
    assert_eq!(st, 200, "{b}");
    let (st, b) = post(&h, "/api/v1/plans", plan).await;
    assert_eq!(st, 200, "{b}");
    assert_eq!(b["value"]["items"][0]["created"], false);
}

/// A plan story may carry the delivery state of the ticket it migrates. A state other than todo is
/// grandfathered like the importer's: created in that state and logged `imported`, never `override`.
#[tokio::test]
async fn a_plan_story_carries_its_delivery_state_and_is_logged_imported() {
    let h = harness().await;
    let plan = json!({"id": "scrum", "stories": [
        {"name": "a", "title": "A", "external_ref": "SCRUM-1", "delivery": "in_progress"},
        {"name": "b", "title": "B", "external_ref": "SCRUM-2", "delivery": "in_review"},
        {"name": "c", "title": "C", "external_ref": "SCRUM-3", "delivery": "testing"},
        {"name": "d", "title": "D", "external_ref": "SCRUM-4", "delivery": "todo"},
        {"name": "e", "title": "E"}
    ]});
    let (st, b) = post(&h, "/api/v1/plans", plan.clone()).await;
    assert_eq!(st, 200, "{b}");
    let items = b["value"]["items"].as_array().unwrap().clone();
    let want = [
        ("a", "in_progress", "imported"),
        ("b", "in_review", "imported"),
        ("c", "testing", "imported"),
        ("d", "todo", "created"),
        ("e", "todo", "created"),
    ];
    for (name, delivery, action) in want {
        let key = items.iter().find(|i| i["name"] == name).unwrap()["key"]
            .as_str()
            .unwrap()
            .to_string();
        let s = get(&h, &format!("/api/v1/stories/{key}")).await;
        assert_eq!(s["delivery"], delivery, "{name}: {s}");
        let act = get(&h, &format!("/api/v1/activity?entity_key={key}")).await;
        let actions: Vec<&str> = act
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| e["action"].as_str())
            .collect();
        assert_eq!(actions, vec![action], "{name}: {act}");
    }

    // applying it again creates nothing and leaves the states as they are
    let (st, again) = post(&h, "/api/v1/plans", plan).await;
    assert_eq!(st, 200, "{again}");
    assert!(
        again["value"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["created"] == false),
        "{again}"
    );
    let a = &items[0]["key"].as_str().unwrap().to_string();
    assert_eq!(
        get(&h, &format!("/api/v1/stories/{a}")).await["delivery"],
        "in_progress"
    );
}

/// Only migrated work can skip the gate, and done (which needs a resolution) is the importer's alone.
#[tokio::test]
async fn a_plan_delivery_state_needs_an_external_ref_and_is_never_done() {
    let h = harness().await;
    let (st, b) = post(
        &h,
        "/api/v1/plans",
        json!({"id": "bad-delivery", "stories": [
            {"name": "noref", "title": "No ref", "delivery": "in_progress"},
            {"name": "done", "title": "Done", "external_ref": "SCRUM-5", "delivery": "done"},
            {"name": "fine", "title": "Fine", "external_ref": "SCRUM-6", "delivery": "testing"}
        ]}),
    )
    .await;
    assert_eq!(st, 400, "{b}");
    let m = b["message"].as_str().unwrap();
    assert!(
        m.contains("story \"noref\": a delivery state requires an external_ref"),
        "{m}"
    );
    assert!(m.contains("story \"done\": delivery done"), "{m}");
    assert!(!m.contains("\"fine\""), "{m}");
    assert_eq!(get(&h, "/api/v1/stories").await, json!([]));
    // an unknown state is refused too
    let (st, _) = post(
        &h,
        "/api/v1/plans",
        json!({"id": "typo", "stories": [{"name": "s", "title": "S", "external_ref": "SCRUM-7", "delivery": "doing"}]}),
    )
    .await;
    assert_eq!(st, 400);
}

/// kb/ADR-0031 R1, R4, R7 through a plan. A plan links items of any level: two it creates, one it creates to one
/// that exists, and two that exist, one of them named by its external reference. Every link is logged on both of
/// its items, a link that was there before the plan answers `created` false, a `relates_to` is answered as stored,
/// and a second apply creates nothing.
#[tokio::test]
async fn a_plan_links_items_of_any_level_and_reapplying_it_creates_nothing() {
    let h = harness().await;
    let (_, old) = post(
        &h,
        "/api/v1/epics",
        json!({"idempotency_key":"old","title":"Old epic"}),
    )
    .await;
    let old = old["value"]["key"].as_str().unwrap().to_string();
    let (_, held) = post(
        &h,
        "/api/v1/stories",
        json!({"idempotency_key":"h","title":"Held","kind":"chore","criteria":[],"labels":[],"external_ref":"JPD-9"}),
    )
    .await;
    let held = held["value"]["key"].as_str().unwrap().to_string();
    // A link that exists before the plan names it.
    let (st, b) = post(
        &h,
        &format!("/api/v1/items/{old}/links"),
        json!({"type": "relates_to", "to": held}),
    )
    .await;
    assert_eq!(st, 200, "{b}");
    let old_version = get(&h, &format!("/api/v1/epics/{old}")).await["version"].clone();

    let plan = json!({
        "id": "sequence",
        "initiatives": [{"name": "ini", "title": "Ini", "horizon": "Now"}],
        "epics": [{"name": "e", "title": "E", "initiative": "ini"}],
        "stories": [
            {"name": "first", "title": "First", "epic": "e"},
            {"name": "second", "title": "Second", "epic": "e"}
        ],
        "links": [
            {"from": "second", "type": "follows", "to": "first"},
            {"from": "e", "type": "duplicates", "to": old},
            {"from": "second", "type": "relates_to", "to": "ini"},
            {"from": "JPD-9", "type": "relates_to", "to": old}
        ]
    });
    let (st, b) = post(&h, "/api/v1/plans", plan.clone()).await;
    assert_eq!(st, 200, "{b}");
    let v = b["value"].clone();
    let key = |name: &str| {
        v["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["name"] == name)
            .unwrap()["key"]
            .as_str()
            .unwrap()
            .to_string()
    };
    // The control for the two `relates_to` rows below: the plan names the higher key first in both.
    assert!(
        key("ini").as_bytes() < key("second").as_bytes() && old.as_bytes() < held.as_bytes(),
        "the control: {} < {} and {old} < {held}",
        key("ini"),
        key("second")
    );
    let want = |created: [bool; 4]| {
        json!([
            {"from": key("second"), "from_level": "story", "type": "follows",
             "to": key("first"), "to_level": "story", "created": created[0]},
            {"from": key("e"), "from_level": "epic", "type": "duplicates",
             "to": old, "to_level": "epic", "created": created[1]},
            {"from": key("ini"), "from_level": "initiative", "type": "relates_to",
             "to": key("second"), "to_level": "story", "created": created[2]},
            {"from": old, "from_level": "epic", "type": "relates_to",
             "to": held, "to_level": "story", "created": created[3]}
        ])
    };
    assert_eq!(v["links"], want([true, true, true, false]), "{v}");

    // Each end reads its link, with the other item's level and title.
    let on_first = get(&h, &format!("/api/v1/items/{}/links", key("first"))).await;
    assert_eq!(
        on_first["links"],
        json!([{"type": "follows", "direction": "in", "label": "is followed by",
                "item": {"key": key("second"), "level": "story", "title": "Second"}}])
    );
    let on_ini = get(&h, &format!("/api/v1/items/{}/links", key("ini"))).await;
    assert_eq!(
        on_ini["links"],
        json!([{"type": "relates_to", "direction": "out", "label": "relates to",
                "item": {"key": key("second"), "level": "story", "title": "Second"}}])
    );
    // One entry on every item a link names; the link that was there writes none.
    let logged = [
        (key("second"), 2),
        (key("first"), 1),
        (key("e"), 1),
        (key("ini"), 1),
        (old.clone(), 2),
        (held.clone(), 1),
    ];
    for (item, n) in &logged {
        assert_eq!(entries(&h, item, "item_link_added").await, *n, "{item}");
    }
    assert_eq!(rows(&h, "item_links").await, 4);
    // kb/ADR-0031 R3: a link is no field of its item.
    assert_eq!(
        get(&h, &format!("/api/v1/epics/{old}")).await["version"],
        old_version,
        "a plan's link leaves the version of an item it names alone"
    );

    // The same plan again: the same links, none created, nothing logged.
    let (st, again) = post(&h, "/api/v1/plans", plan).await;
    assert_eq!(st, 200, "{again}");
    assert_eq!(again["value"]["links"], want([false; 4]), "{again}");
    for (item, n) in &logged {
        assert_eq!(
            entries(&h, item, "item_link_added").await,
            *n,
            "{item} after the second apply"
        );
    }
    assert_eq!(rows(&h, "item_links").await, 4);
}

/// kb/ADR-0031 R3 for a plan: a `follows` between two stories that a plan adds is no blocker. The plan is applied
/// without the link, then again with it: the follower's `blocked_by` stays empty and its readiness and its version
/// are what they were. The control is the same plan with the relation under `blocks`, which the same reads see.
#[tokio::test]
async fn a_plan_follows_between_two_stories_blocks_nothing_and_leaves_readiness_alone() {
    let h = harness().await;
    let plan = |extra: serde_json::Value| {
        let mut p = json!({
            "id": "r3",
            "stories": [
                {"name": "first", "title": "First", "criteria": ["it works"]},
                {"name": "second", "title": "Second", "criteria": ["it works"]}
            ]
        });
        for (k, v) in extra.as_object().unwrap() {
            p[k] = v.clone();
        }
        p
    };
    let (st, b) = post(&h, "/api/v1/plans", plan(json!({}))).await;
    assert_eq!(st, 200, "{b}");
    let first = b["value"]["items"][0]["key"].as_str().unwrap().to_string();
    let second = b["value"]["items"][1]["key"].as_str().unwrap().to_string();
    // (blocked_by, version, readiness) of the follower.
    let seen = || async {
        let story = get(&h, &format!("/api/v1/stories/{second}")).await;
        let ready = get(&h, &format!("/api/v1/stories/{second}/ready")).await;
        (story["blocked_by"].clone(), story["version"].clone(), ready)
    };
    let before = seen().await;
    assert_eq!(before.0, json!([]), "the control: no blocker yet");

    let (st, b) = post(
        &h,
        "/api/v1/plans",
        plan(json!({"links": [{"from": "second", "type": "follows", "to": "first"}]})),
    )
    .await;
    assert_eq!(st, 200, "{b}");
    assert_eq!(
        b["value"]["links"],
        json!([{"from": second, "from_level": "story", "type": "follows",
                "to": first, "to_level": "story", "created": true}]),
        "the control: the follows was written: {b}"
    );
    assert_eq!(b["value"]["blocks"], json!([]), "{b}");
    assert_eq!(
        seen().await,
        before,
        "the follower has no blocker, and its version and readiness are what they were"
    );
    assert_eq!(rows(&h, "story_blocks").await, 0);

    // The control: the relation under `blocks` is a blocker, and the same reads show it.
    let (st, b) = post(
        &h,
        "/api/v1/plans",
        plan(json!({"blocks": [{"story": "second", "blocked_by": "first"}]})),
    )
    .await;
    assert_eq!(st, 200, "{b}");
    let after = seen().await;
    assert_eq!(after.0, json!([first]), "the control: a blocker is listed");
    assert_ne!(after.2, before.2, "the control: readiness sees a blocker");
}

/// The all-or-nothing check covers item links: an end that names nothing, a link from an item to itself (by one
/// name, and by two spellings of one existing item) and a key that no item has are each reported, and nothing of
/// the plan is written.
#[tokio::test]
async fn a_plan_with_a_bad_link_writes_nothing_and_names_every_problem() {
    let h = harness().await;
    let (_, held) = post(
        &h,
        "/api/v1/stories",
        json!({"idempotency_key":"h","title":"Held","kind":"chore","criteria":[],"labels":[],"external_ref":"JPD-9"}),
    )
    .await;
    let held = held["value"]["key"].as_str().unwrap().to_string();
    let (st, b) = post(
        &h,
        "/api/v1/plans",
        json!({
            "id": "bad-links",
            "stories": [{"name": "a", "title": "A"}, {"name": "b", "title": "B"}],
            "links": [
                {"from": "a", "type": "follows", "to": "nowhere"},
                {"from": "a", "type": "duplicates", "to": "a"},
                {"from": held, "type": "duplicates", "to": "JPD-9"},
                {"from": "TST-999", "type": "relates_to", "to": "b"}
            ]
        }),
    )
    .await;
    assert_eq!(st, 400, "{b}");
    assert_eq!(b["code"], "validation");
    let m = b["message"].as_str().unwrap();
    for want in [
        "item link \"a\" follows \"nowhere\": to \"nowhere\" is neither a name in the plan nor an existing item".to_string(),
        "item link \"a\" duplicates \"a\": an item cannot have an item link to itself".to_string(),
        format!("item link \"{held}\" duplicates \"JPD-9\": an item cannot have an item link to itself"),
        "item link \"TST-999\" relates_to \"b\": from \"TST-999\" is neither a name in the plan nor an existing item".to_string(),
    ] {
        assert!(m.contains(&want), "missing {want:?} in {m}");
    }
    assert_eq!(
        m.matches("an item cannot have an item link to itself")
            .count(),
        2,
        "the two self links and no other: {m}"
    );
    assert_eq!(
        get(&h, "/api/v1/stories").await.as_array().unwrap().len(),
        1,
        "only the story made before the plan"
    );
    assert_eq!(rows(&h, "item_links").await, 0);

    // A name outside the three, and a misspelt field, are refused as the body is read; nothing is written either.
    for bad in [
        json!({"id": "t", "stories": [{"name": "a", "title": "A"}, {"name": "b", "title": "B"}],
               "links": [{"from": "a", "type": "blocks", "to": "b"}]}),
        json!({"id": "t", "stories": [{"name": "a", "title": "A"}, {"name": "b", "title": "B"}],
               "links": [{"from": "a", "kind": "follows", "to": "b"}]}),
    ] {
        let (st, b) = post(&h, "/api/v1/plans", bad).await;
        assert_eq!(st, 400, "{b}");
        assert_eq!(b["code"], "validation");
    }
    assert_eq!(
        get(&h, "/api/v1/stories").await.as_array().unwrap().len(),
        1
    );
}

/// A plan name and the key (or the external reference) of the item an earlier apply of this plan made for that
/// name are one item. A plan applied again with a link between two such spellings is refused by the check, before
/// anything is written: the story the edited plan adds does not exist afterwards. The same two spellings are also
/// one end when they are written: a link named both ways is one link.
#[tokio::test]
async fn a_reapplied_plan_that_links_an_item_to_itself_under_two_spellings_writes_nothing() {
    let h = harness().await;
    let plan = |more: bool, links: serde_json::Value| {
        let mut stories = vec![json!({"name": "s", "title": "S", "external_ref": "JPD-9"})];
        if more {
            stories.push(json!({"name": "t", "title": "T"}));
        }
        json!({"id": "alias", "stories": stories, "links": links})
    };
    let (st, b) = post(&h, "/api/v1/plans", plan(false, json!([]))).await;
    assert_eq!(st, 200, "{b}");
    let s = b["value"]["items"][0]["key"].as_str().unwrap().to_string();

    for (to, name) in [(s.as_str(), "follows"), ("JPD-9", "duplicates")] {
        let (st, b) = post(
            &h,
            "/api/v1/plans",
            plan(true, json!([{"from": "s", "type": name, "to": to}])),
        )
        .await;
        assert_eq!(st, 400, "{to}: {b}");
        assert_eq!(b["code"], "validation");
        let want =
            format!("item link \"s\" {name} \"{to}\": an item cannot have an item link to itself");
        assert!(
            b["message"].as_str().unwrap().contains(&want),
            "missing {want:?} in {b}"
        );
        assert_eq!(
            get(&h, "/api/v1/stories").await.as_array().unwrap().len(),
            1,
            "{to}: the story the edited plan adds was not created"
        );
        assert_eq!(rows(&h, "item_links").await, 0, "{to}");
    }

    // The control: the edited plan is applied when its link joins two items, and the two spellings of `s` are one
    // end there too: the second entry is the first one's link.
    let (st, b) = post(
        &h,
        "/api/v1/plans",
        plan(
            true,
            json!([
                {"from": "t", "type": "follows", "to": s},
                {"from": "t", "type": "follows", "to": "s"}
            ]),
        ),
    )
    .await;
    assert_eq!(st, 200, "{b}");
    let links = b["value"]["links"].as_array().unwrap();
    assert_eq!(
        (&links[0]["to"], &links[1]["to"]),
        (&json!(s), &json!(s)),
        "{b}"
    );
    assert_eq!(
        (&links[0]["created"], &links[1]["created"]),
        (&json!(true), &json!(false)),
        "{b}"
    );
    assert_eq!(rows(&h, "item_links").await, 1);
}

/// kb/ADR-0031 R5, R7 through a plan. A plan attaches web links to an item it creates and to one that exists; each
/// is stored trimmed and in the URL parser's form and logged on its item; the same URL may be on two items; a web
/// link that was there, and one the plan lists twice, answer `created` false; a second apply creates nothing.
#[tokio::test]
async fn a_plan_attaches_web_links_and_reapplying_it_creates_nothing() {
    let h = harness().await;
    let (_, held) = post(
        &h,
        "/api/v1/stories",
        json!({"idempotency_key":"h","title":"Held","kind":"chore","criteria":[],"labels":[]}),
    )
    .await;
    let held = held["value"]["key"].as_str().unwrap().to_string();
    let (st, b) = post(
        &h,
        &format!("/api/v1/items/{held}/web-links"),
        json!({"title": "Board", "url": "https://example.com/board"}),
    )
    .await;
    assert_eq!(st, 200, "{b}");
    let held_version = get(&h, &format!("/api/v1/stories/{held}")).await["version"].clone();
    assert!(
        held_version.is_number(),
        "the control: a story read carries its version"
    );

    let scenario = "https://example.com/wiki/scenario";
    let plan = json!({
        "id": "pages",
        "epics": [{"name": "e", "title": "E"}],
        "stories": [{"name": "s", "title": "S", "epic": "e"}],
        "web_links": [
            {"on": "s", "title": "  Scenario page ", "url": "HTTPS://Example.com/wiki/scenario"},
            {"on": "e", "title": "Scenario page", "url": scenario},
            {"on": held, "title": "Board", "url": "https://EXAMPLE.com/board"},
            {"on": "s", "title": "Scenario page", "url": scenario}
        ]
    });
    let (st, b) = post(&h, "/api/v1/plans", plan.clone()).await;
    assert_eq!(st, 200, "{b}");
    let v = b["value"].clone();
    let key = |name: &str| {
        v["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["name"] == name)
            .unwrap()["key"]
            .as_str()
            .unwrap()
            .to_string()
    };
    // The id each web link has in its item's listing: how one is removed (`DELETE …/web-links/{id}`). The answer
    // carries it for a web link this apply created and for one that was there alike.
    let mut ids = vec![];
    for (item, url) in [
        (key("s"), scenario),
        (key("e"), scenario),
        (held.clone(), "https://example.com/board"),
    ] {
        let listing = get(&h, &format!("/api/v1/items/{item}/links")).await;
        let id = listing["web_links"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["url"] == url)
            .unwrap()["id"]
            .clone();
        assert!(
            id.is_i64(),
            "the control: a listed web link has an id: {listing}"
        );
        ids.push(id);
    }
    assert!(
        ids[0] != ids[1] && ids[1] != ids[2] && ids[0] != ids[2],
        "the control: three web links, three ids: {ids:?}"
    );
    let want = |created: [bool; 4]| {
        json!([
            {"on": key("s"), "level": "story", "id": ids[0], "title": "Scenario page", "url": scenario, "created": created[0]},
            {"on": key("e"), "level": "epic", "id": ids[1], "title": "Scenario page", "url": scenario, "created": created[1]},
            {"on": held, "level": "story", "id": ids[2], "title": "Board", "url": "https://example.com/board", "created": created[2]},
            {"on": key("s"), "level": "story", "id": ids[0], "title": "Scenario page", "url": scenario, "created": created[3]}
        ])
    };
    assert_eq!(v["web_links"], want([true, true, false, false]), "{v}");

    let on_s = get(&h, &format!("/api/v1/items/{}/links", key("s"))).await;
    let listed = on_s["web_links"].as_array().unwrap();
    assert_eq!(listed.len(), 1, "{on_s}");
    assert_eq!(
        (&listed[0]["title"], &listed[0]["url"]),
        (&json!("Scenario page"), &json!(scenario))
    );
    let logged = [(key("s"), 1), (key("e"), 1), (held.clone(), 1)];
    for (item, n) in &logged {
        assert_eq!(entries(&h, item, "web_link_added").await, *n, "{item}");
    }
    assert_eq!(rows(&h, "web_links").await, 3);

    let (st, again) = post(&h, "/api/v1/plans", plan).await;
    assert_eq!(st, 200, "{again}");
    assert_eq!(again["value"]["web_links"], want([false; 4]), "{again}");
    for (item, n) in &logged {
        assert_eq!(
            entries(&h, item, "web_link_added").await,
            *n,
            "{item} after the second apply"
        );
    }
    assert_eq!(rows(&h, "web_links").await, 3);

    // kb/ADR-0031 R3: a web link is no field of its item. The plan above only repeated what `held` had, so another
    // plan attaches a web link to it that is new, and the story's version is where it was.
    let (st, more) = post(
        &h,
        "/api/v1/plans",
        json!({"id": "pages-2", "web_links": [{"on": held, "title": "Notes", "url": "https://example.com/notes"}]}),
    )
    .await;
    assert_eq!(st, 200, "{more}");
    assert_eq!(
        more["value"]["web_links"][0]["created"], true,
        "the control: this one was written: {more}"
    );
    assert_eq!(
        get(&h, &format!("/api/v1/stories/{held}")).await["version"],
        held_version,
        "a plan's web link leaves the version of the item it is on alone"
    );
}

/// The all-or-nothing check covers web links: an `on` that names nothing, a bad title, a URL with a user name and
/// a password, a scheme that is not http or https, one URL under two titles on one item within the plan, and a URL
/// an existing item already has under another title are each reported, and nothing of the plan is written. The
/// same URL under another title on a *different* item is no problem, and no message repeats a refused URL.
#[tokio::test]
async fn a_plan_with_a_bad_web_link_writes_nothing_and_names_every_problem() {
    let h = harness().await;
    let mut made = vec![];
    for (idem, title, page, url) in [
        ("h", "Held", "Board", "https://example.com/board"),
        ("o", "Other", "Roadmap", "https://example.com/roadmap"),
    ] {
        let (_, s) = post(
            &h,
            "/api/v1/stories",
            json!({"idempotency_key": idem, "title": title, "kind": "chore", "criteria": [], "labels": []}),
        )
        .await;
        let k = s["value"]["key"].as_str().unwrap().to_string();
        let (st, b) = post(
            &h,
            &format!("/api/v1/items/{k}/web-links"),
            json!({"title": page, "url": url}),
        )
        .await;
        assert_eq!(st, 200, "{b}");
        made.push(k);
    }
    let (held, other) = (made[0].clone(), made[1].clone());
    let (st, b) = post(
        &h,
        "/api/v1/plans",
        json!({
            "id": "bad-pages",
            "stories": [{"name": "a", "title": "A"}, {"name": "b", "title": "B"}],
            "web_links": [
                {"on": "ghost", "title": "Lost", "url": "https://example.com/"},
                {"on": "a", "title": "  ", "url": "https://example.com/"},
                {"on": "a", "title": "Creds", "url": "https://mia:secret@example.com/wiki"},
                {"on": "a", "title": "Ftp", "url": "ftp://example.com/x"},
                {"on": "b", "title": "One", "url": "https://example.com/page"},
                {"on": "b", "title": "Two", "url": "HTTPS://EXAMPLE.com/page"},
                {"on": held, "title": "Kanban", "url": "https://example.com/board"},
                // Not problems: a repeat of what `other` has, and `other`'s URL on `held` under another title.
                // The repeat is here so that `other`'s stored rows are among those the check reads.
                {"on": other, "title": "Roadmap", "url": "https://example.com/roadmap"},
                {"on": held, "title": "Roadmap 2", "url": "https://example.com/roadmap"}
            ]
        }),
    )
    .await;
    assert_eq!(st, 400, "{b}");
    assert_eq!(b["code"], "validation");
    let m = b["message"].as_str().unwrap();
    for want in [
        "web link \"Lost\" on \"ghost\": on \"ghost\" is neither a name in the plan nor an existing item".to_string(),
        "web link \"\" on \"a\": a web link's title".to_string(),
        "web link \"Creds\" on \"a\": a web link's URL".to_string(),
        "web link \"Ftp\" on \"a\": a web link's URL".to_string(),
        "web link \"Two\" on \"b\": the plan gives \"b\" that URL under two titles (\"One\" and \"Two\")".to_string(),
        format!("web link \"Kanban\" on \"{held}\": this item already has a web link to that URL, titled \"Board\""),
    ] {
        assert!(m.contains(&want), "missing {want:?} in {m}");
    }
    assert!(
        !m.contains("Roadmap 2"),
        "another item's URL is no problem: {m}"
    );
    assert!(
        !m.contains("\"One\" on"),
        "the first title a URL gets is not the problem: {m}"
    );
    assert!(!m.contains("secret"), "a refused URL is not repeated: {m}");
    assert_eq!(
        get(&h, "/api/v1/stories").await.as_array().unwrap().len(),
        2,
        "only the two stories made before the plan"
    );
    assert_eq!(rows(&h, "web_links").await, 2);

    // A misspelt field in an entry is refused as the body is read.
    let (st, _) = post(
        &h,
        "/api/v1/plans",
        json!({"id": "t", "stories": [{"name": "a", "title": "A"}],
               "web_links": [{"on": "a", "title": "T", "link": "https://example.com/"}]}),
    )
    .await;
    assert_eq!(st, 400);
    assert_eq!(
        get(&h, "/api/v1/stories").await.as_array().unwrap().len(),
        2
    );
}

/// "Against what is stored" includes what an earlier apply of this plan stored. A plan edited to give a URL a new
/// title is refused by the check, before anything is written: the message says where in the plan, and the story the
/// edited plan adds is not created.
#[tokio::test]
async fn a_plan_edited_to_retitle_a_web_link_is_refused_before_anything_is_written() {
    let h = harness().await;
    let plan = |title: &str, more: bool| {
        let mut stories = vec![json!({"name": "s", "title": "S"})];
        if more {
            stories.push(json!({"name": "t", "title": "T"}));
        }
        json!({
            "id": "edited",
            "stories": stories,
            "web_links": [{"on": "s", "title": title, "url": "https://example.com/page"}]
        })
    };
    let (st, b) = post(&h, "/api/v1/plans", plan("One", false)).await;
    assert_eq!(st, 200, "{b}");
    assert_eq!(b["value"]["web_links"][0]["created"], true);

    let (st, b) = post(&h, "/api/v1/plans", plan("Two", true)).await;
    assert_eq!(st, 400, "{b}");
    let m = b["message"].as_str().unwrap();
    assert!(
        m.contains("web link \"Two\" on \"s\": this item already has a web link to that URL, titled \"One\""),
        "{m}"
    );
    assert_eq!(
        get(&h, "/api/v1/stories").await.as_array().unwrap().len(),
        1,
        "the story the edited plan adds was not created"
    );
    assert_eq!(rows(&h, "web_links").await, 1);
}

/// "Within the plan" is about the item, not about how the plan spells it. A plan applied again that gives one
/// item one URL under two titles, naming the item by its plan name in one entry and by its key in the other, is
/// refused by the check: nothing is written, and the story the edited plan adds does not exist afterwards.
#[tokio::test]
async fn a_plan_web_link_on_one_item_under_two_spellings_cannot_have_two_titles() {
    let h = harness().await;
    let (st, b) = post(
        &h,
        "/api/v1/plans",
        json!({"id": "two-spellings", "stories": [{"name": "s", "title": "S"}]}),
    )
    .await;
    assert_eq!(st, 200, "{b}");
    let s = b["value"]["items"][0]["key"].as_str().unwrap().to_string();

    let (st, b) = post(
        &h,
        "/api/v1/plans",
        json!({
            "id": "two-spellings",
            "stories": [{"name": "s", "title": "S"}, {"name": "t", "title": "T"}],
            "web_links": [
                {"on": "s", "title": "One", "url": "https://example.com/page"},
                {"on": s, "title": "Two", "url": "https://example.com/page"}
            ]
        }),
    )
    .await;
    assert_eq!(st, 400, "{b}");
    assert_eq!(b["code"], "validation");
    let want = format!(
        "web link \"Two\" on \"{s}\": the plan gives \"{s}\" that URL under two titles (\"One\" and \"Two\")"
    );
    assert!(
        b["message"].as_str().unwrap().contains(&want),
        "missing {want:?} in {b}"
    );
    assert_eq!(
        get(&h, "/api/v1/stories").await.as_array().unwrap().len(),
        1,
        "the story the edited plan adds was not created"
    );
    assert_eq!(rows(&h, "web_links").await, 0, "neither title was written");
    assert_eq!(entries(&h, &s, "web_link_added").await, 0);

    // The control: the same two spellings with one title are one web link, listed twice.
    let (st, b) = post(
        &h,
        "/api/v1/plans",
        json!({
            "id": "two-spellings",
            "stories": [{"name": "s", "title": "S"}],
            "web_links": [
                {"on": "s", "title": "One", "url": "https://example.com/page"},
                {"on": s, "title": "One", "url": "https://example.com/page"}
            ]
        }),
    )
    .await;
    assert_eq!(st, 200, "{b}");
    let created: Vec<_> = b["value"]["web_links"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["created"].clone())
        .collect();
    assert_eq!(created, vec![json!(true), json!(false)], "{b}");
    assert_eq!(rows(&h, "web_links").await, 1);
}

/// A name keeps its level across applies of one plan id. An item is found again by its plan id, its name and its
/// level, so a name moved from `stories` to `epics` would miss the story an earlier apply made, create an epic
/// beside it and attach the plan's links to the epic. The plan is refused before anything is written, naming the
/// name, the level it had and the key it has.
#[tokio::test]
async fn a_plan_name_moved_to_another_level_is_refused_before_anything_is_written() {
    let h = harness().await;
    let (st, b) = post(
        &h,
        "/api/v1/plans",
        json!({
            "id": "p",
            "epics": [{"name": "e", "title": "E"}],
            "stories": [{"name": "s", "title": "S", "epic": "e"}]
        }),
    )
    .await;
    assert_eq!(st, 200, "{b}");
    let key = |name: &str| {
        b["value"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["name"] == name)
            .unwrap()["key"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let (e, s) = (key("e"), key("s"));

    // `s` is now listed under `epics`, `e` under `initiatives`, and the plan links and adds to both.
    let (st, b) = post(
        &h,
        "/api/v1/plans",
        json!({
            "id": "p",
            "initiatives": [{"name": "e", "title": "E", "horizon": "Now"}],
            "epics": [{"name": "s", "title": "S"}],
            "stories": [{"name": "new", "title": "New"}],
            "links": [{"from": "s", "type": "relates_to", "to": "new"}],
            "web_links": [{"on": "s", "title": "Page", "url": "https://example.com/"}]
        }),
    )
    .await;
    assert_eq!(st, 400, "{b}");
    assert_eq!(b["code"], "validation");
    let m = b["message"].as_str().unwrap();
    for want in [
        format!("\"s\" was a story ({s}) in an earlier apply of this plan; a name keeps its level"),
        format!("\"e\" was an epic ({e}) in an earlier apply of this plan; a name keeps its level"),
    ] {
        assert!(m.contains(&want), "missing {want:?} in {m}");
    }
    assert_eq!(
        (
            rows(&h, "initiatives").await,
            rows(&h, "epics").await,
            rows(&h, "stories").await,
            rows(&h, "item_links").await,
            rows(&h, "web_links").await
        ),
        (0, 1, 1, 0, 0),
        "nothing of the edited plan was written"
    );

    // The control: the same names under another plan id are other items, at whatever level.
    let (st, b) = post(
        &h,
        "/api/v1/plans",
        json!({"id": "q", "epics": [{"name": "s", "title": "S"}]}),
    )
    .await;
    assert_eq!(st, 200, "{b}");
    assert_eq!(b["value"]["items"][0]["created"], true, "{b}");
}

/// A plan holds at most 500 item links and 500 web links. One more of either is a validation error, reported with
/// the plan's other problems, and nothing is written. Exactly 500 of each is applied.
#[tokio::test]
async fn a_plan_holds_at_most_500_item_links_and_500_web_links() {
    let h = harness().await;
    // 33 stories give 528 pairs, so 500 item links between distinct pairs; web link `n` is on story `n % 33`.
    let stories: Vec<_> = (0..33)
        .map(|n| json!({"name": format!("s{n}"), "title": format!("S{n}")}))
        .collect();
    let pairs: Vec<(usize, usize)> = (0..33)
        .flat_map(|a| (a + 1..33).map(move |b| (a, b)))
        .collect();
    let links = |n: usize| -> Vec<_> {
        pairs[..n]
            .iter()
            .map(|(a, b)| json!({"from": format!("s{a}"), "type": "relates_to", "to": format!("s{b}")}))
            .collect()
    };
    let web_links = |n: usize| -> Vec<_> {
        (0..n)
            .map(|i| {
                json!({"on": format!("s{}", i % 33), "title": format!("Page {i}"),
                       "url": format!("https://example.com/{i}")})
            })
            .collect()
    };

    let mut too_many = stories.clone();
    too_many.push(json!({"name": "lost", "title": "Lost", "epic": "nowhere"}));
    let (st, b) = post(
        &h,
        "/api/v1/plans",
        json!({"id": "big", "stories": too_many, "links": links(501), "web_links": web_links(502)}),
    )
    .await;
    assert_eq!(st, 400, "{b}");
    assert_eq!(b["code"], "validation");
    let m = b["message"].as_str().unwrap();
    for want in [
        "a plan holds at most 500 item links; this one has 501",
        "a plan holds at most 500 web links; this one has 502",
        "story \"lost\": epic \"nowhere\"",
    ] {
        assert!(m.contains(want), "missing {want:?} in {m}");
    }
    assert_eq!(
        (
            rows(&h, "stories").await,
            rows(&h, "item_links").await,
            rows(&h, "web_links").await
        ),
        (0, 0, 0),
        "nothing was written"
    );

    let (st, b) = post(
        &h,
        "/api/v1/plans",
        json!({"id": "big", "stories": stories, "links": links(500), "web_links": web_links(500)}),
    )
    .await;
    assert_eq!(st, 200, "{b}");
    assert_eq!(
        (rows(&h, "item_links").await, rows(&h, "web_links").await),
        (500, 500)
    );
}

/// A plan is how agents create initiatives, and it runs the month rule the API runs. A month that is not YYYY-MM
/// fails the plan's check with the API's words after the initiative's name, before anything is written; a month
/// in the shape, and none, apply. Catches: `reeve apply` storing a month the Now ranking then counts as none; a
/// message that does not say which initiative; a refusal that repeats thousands of characters.
#[tokio::test]
async fn a_plan_with_a_malformed_target_month_writes_nothing_and_names_the_initiative() {
    let h = harness().await;
    let plan = |id: &str, month: serde_json::Value| {
        json!({
            "id": id,
            "initiatives": [
                {"name": "ok", "title": "Fine", "horizon": "Now"},
                {"name": "q3", "title": "Dated", "horizon": "Now", "target_month": month}
            ],
            "epics": [{"name": "e", "title": "E", "initiative": "q3"}]
        })
    };
    let (st, b) = post(&h, "/api/v1/plans", plan("m-bad", json!("soon"))).await;
    assert_eq!(st, 400, "{b}");
    assert_eq!(b["code"], "validation");
    assert_eq!(
        b["message"],
        "initiative \"q3\": target month must be YYYY-MM, for example 2027-03, not \"soon\""
    );
    assert_eq!(
        (rows(&h, "initiatives").await, rows(&h, "epics").await),
        (0, 0),
        "the check runs before anything is written"
    );

    // A second refusal beside the month's: the joined message holds both, each after its initiative's name, and
    // still nothing is written.
    let (st, b) = post(
        &h,
        "/api/v1/plans",
        json!({
            "id": "m-two",
            "initiatives": [
                {"name": "ok", "title": "", "horizon": "Now"},
                {"name": "q3", "title": "Dated", "horizon": "Now", "target_month": "soon"}
            ]
        }),
    )
    .await;
    assert_eq!(st, 400, "{b}");
    assert_eq!(
        b["message"],
        "initiative \"ok\": title must be 1..=200 characters; initiative \"q3\": target month must be YYYY-MM, for example 2027-03, not \"soon\""
    );
    assert_eq!(
        rows(&h, "initiatives").await,
        0,
        "two refusals write nothing either"
    );

    let (st, b) = post(
        &h,
        "/api/v1/plans",
        plan("m-long", json!("x".repeat(5_000))),
    )
    .await;
    assert_eq!(st, 400, "{b}");
    let m = b["message"].as_str().unwrap();
    assert_eq!(
        m,
        format!(
            "initiative \"q3\": target month must be YYYY-MM, for example 2027-03, not \"{}[cut: 4800 more characters]\"",
            "x".repeat(200)
        )
    );

    let (st, b) = post(&h, "/api/v1/plans", plan("m-ok", json!("2027-03"))).await;
    assert_eq!(st, 200, "{b}");
    let q3 = b["value"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["name"] == "q3")
        .unwrap()["key"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        get(&h, &format!("/api/v1/initiatives/{q3}")).await["target_month"],
        "2027-03"
    );
    assert_eq!(
        rows(&h, "initiatives").await,
        2,
        "the one without a month too"
    );
}

/// A plan's initiative whose owner is not an allowed user is refused before anything is written, naming the
/// initiative and the owner; an allowed owner (any case) and a blank one still apply. Catches: `reeve apply`
/// storing an owner nobody can sign in as, which the API refuses (GRA-995).
#[tokio::test]
async fn a_plan_whose_initiative_owner_is_not_an_allowed_user_writes_nothing() {
    let h = harness().await;
    let (st, b) = post(
        &h,
        "/api/v1/plans",
        json!({
            "id": "o-bad",
            "initiatives": [
                {"name": "ok", "title": "Fine", "horizon": "Now", "owner": "Anna@Example.com"},
                {"name": "eve", "title": "Not ours", "horizon": "Now", "owner": "eve@elsewhere.org"}
            ],
            "epics": [{"name": "e", "title": "E", "initiative": "eve"}]
        }),
    )
    .await;
    assert_eq!(st, 400, "{b}");
    assert_eq!(b["code"], "validation");
    assert_eq!(
        b["message"],
        "initiative \"eve\": eve@elsewhere.org is not an allowed user"
    );
    assert_eq!(
        (rows(&h, "initiatives").await, rows(&h, "epics").await),
        (0, 0),
        "the check runs before anything is written"
    );

    let (st, b) = post(
        &h,
        "/api/v1/plans",
        json!({
            "id": "o-ok",
            "initiatives": [
                {"name": "a", "title": "A", "horizon": "Now", "owner": "Anna@Example.com"},
                {"name": "b", "title": "B", "horizon": "Now", "owner": "  "}
            ]
        }),
    )
    .await;
    assert_eq!(st, 200, "{b}");
    assert_eq!(rows(&h, "initiatives").await, 2);
    // A blank owner is no owner: stored as NULL, not as an empty string that reads as owned.
    let stored: Vec<Option<String>> =
        sqlx::query_scalar("SELECT owner FROM initiatives ORDER BY title")
            .fetch_all(&h.state.pool)
            .await
            .unwrap();
    assert_eq!(stored, vec![Some("anna@example.com".to_string()), None]);
}

/// An owner who is not allowed is one problem among the plan's others: every problem is reported at once, each
/// after its item's name. Catches: the owner check replacing the list `validate_plan` promises.
#[tokio::test]
async fn an_owner_problem_joins_the_plans_other_validation_problems() {
    let h = harness().await;
    let (st, b) = post(
        &h,
        "/api/v1/plans",
        json!({
            "id": "o-many",
            "initiatives": [
                {"name": "eve", "title": "Not ours", "horizon": "Now", "owner": "eve@elsewhere.org"},
                {"name": "q3", "title": "Dated", "horizon": "Now", "target_month": "soon"},
                {"name": "t", "title": "", "horizon": "Now"}
            ]
        }),
    )
    .await;
    assert_eq!(st, 400, "{b}");
    assert_eq!(
        b["message"],
        "initiative \"eve\": eve@elsewhere.org is not an allowed user; initiative \"q3\": target month must be YYYY-MM, for example 2027-03, not \"soon\"; initiative \"t\": title must be 1..=200 characters"
    );
    assert_eq!(rows(&h, "initiatives").await, 0);
}

/// An owner on an allowed domain that is not an email address (here a NUL in the local part) is refused before
/// anything is written. Catches: the allowlist check passing any local part on an allowed domain, so PostgreSQL
/// refuses the NUL with a 500 after the plan's first initiative has committed.
#[tokio::test]
async fn a_plan_whose_initiative_owner_is_not_an_email_address_writes_nothing() {
    let h = harness().await;
    let (st, b) = post(
        &h,
        "/api/v1/plans",
        json!({
            "id": "o-nul",
            "initiatives": [
                {"name": "ok", "title": "Fine", "horizon": "Now", "owner": "anna@example.com"},
                {"name": "nul", "title": "Malformed", "horizon": "Now", "owner": "bad\u{0000}@example.com"}
            ]
        }),
    )
    .await;
    assert_eq!(st, 400, "{b}");
    assert_eq!(b["code"], "validation");
    assert!(
        b["message"]
            .as_str()
            .unwrap()
            .starts_with("initiative \"nul\": "),
        "{b}"
    );
    assert_eq!(rows(&h, "initiatives").await, 0, "nothing is written");
}

/// A same-id replay resumes after the owner of an initiative it already created lost their grant: only an
/// initiative the plan still has to create has its owner judged, and the stored owner is left as it was.
/// Catches: the owner check refusing the replay of a plan whose initiative the earlier apply already made.
#[tokio::test]
async fn a_replay_resumes_after_an_initiative_owners_grant_is_removed() {
    let h = harness().await;
    let (st, b) = post(
        &h,
        "/api/v1/access/entries",
        json!({"kind": "email", "value": "ada@partner.org"}),
    )
    .await;
    assert_eq!(st, 200, "{b}");
    let plan = json!({
        "id": "o-replay",
        "initiatives": [{"name": "ada", "title": "Ada's", "horizon": "Now", "owner": "ada@partner.org"}]
    });
    let (st, b) = post(&h, "/api/v1/plans", plan.clone()).await;
    assert_eq!(st, 200, "{b}");
    assert_eq!(b["value"]["items"][0]["created"], true);

    let (st, b) = call(
        &h.app,
        Some(&h.admin_token),
        "DELETE",
        "/api/v1/access/entries/email/ada@partner.org",
        None,
    )
    .await;
    assert_eq!(st, 200, "{b}");
    let (st, b) = post(&h, "/api/v1/plans", plan).await;
    assert_eq!(st, 200, "the replay resumes: {b}");
    assert_eq!(b["value"]["items"][0]["created"], false);
    let stored: Vec<Option<String>> = sqlx::query_scalar("SELECT owner FROM initiatives")
        .fetch_all(&h.state.pool)
        .await
        .unwrap();
    assert_eq!(stored, vec![Some("ada@partner.org".to_string())]);

    // A new initiative in the same plan still has its owner judged.
    let (st, b) = post(
        &h,
        "/api/v1/plans",
        json!({
            "id": "o-replay",
            "initiatives": [
                {"name": "ada", "title": "Ada's", "horizon": "Now", "owner": "ada@partner.org"},
                {"name": "new", "title": "New", "horizon": "Now", "owner": "ada@partner.org"}
            ]
        }),
    )
    .await;
    assert_eq!(st, 400, "{b}");
    assert_eq!(
        b["message"],
        "initiative \"new\": ada@partner.org is not an allowed user"
    );
}

/// A replay that also names an epic `ada` reports the duplicate name and the level clash alone: the initiative `ada` was made by the
/// earlier apply, so its owner (whose grant was removed) is not judged and no owner refusal is added. Catches: the
/// duplicate overwriting the initiative's level in the plan's names, so the replay lookup was skipped and a
/// spurious "not an allowed user" joined the real problems.
#[tokio::test]
async fn a_duplicate_name_on_a_replay_does_not_add_an_owner_refusal() {
    let h = harness().await;
    let (st, b) = post(
        &h,
        "/api/v1/access/entries",
        json!({"kind": "email", "value": "ada@partner.org"}),
    )
    .await;
    assert_eq!(st, 200, "{b}");
    let (st, b) = post(
        &h,
        "/api/v1/plans",
        json!({
            "id": "o-dup",
            "initiatives": [{"name": "ada", "title": "Ada's", "horizon": "Now", "owner": "ada@partner.org"}]
        }),
    )
    .await;
    assert_eq!(st, 200, "{b}");
    let (st, b) = call(
        &h.app,
        Some(&h.admin_token),
        "DELETE",
        "/api/v1/access/entries/email/ada@partner.org",
        None,
    )
    .await;
    assert_eq!(st, 200, "{b}");

    let (st, b) = post(
        &h,
        "/api/v1/plans",
        json!({
            "id": "o-dup",
            "initiatives": [{"name": "ada", "title": "Ada's", "horizon": "Now", "owner": "ada@partner.org"}],
            "epics": [{"name": "ada", "title": "Also ada"}]
        }),
    )
    .await;
    assert_eq!(st, 400, "{b}");
    assert_eq!(
        b["message"],
        "\"ada\" is used twice; every name in a plan names one item; \"ada\" was an initiative (TST-1) in an earlier apply of this plan; a name keeps its level"
    );
}

/// A name the plan already refuses is not looked up for a replay: its owner is still judged, and both problems are
/// reported. Catches: the replay lookup binding a NUL-bearing idempotency key, which PostgreSQL refuses with a 500
/// in place of the plan's two validation problems.
#[tokio::test]
async fn a_refused_name_with_a_refused_owner_reports_both_problems() {
    let h = harness().await;
    let (st, b) = post(
        &h,
        "/api/v1/plans",
        json!({
            "id": "o-badname",
            "initiatives": [{"name": " bad\u{0000}", "title": "Bad", "horizon": "Now", "owner": "eve@elsewhere.org"}]
        }),
    )
    .await;
    assert_eq!(st, 400, "{b}");
    assert_eq!(
        b["message"],
        "initiative name \" bad\\0\" must be non-empty with no surrounding spaces; initiative \" bad\\0\": eve@elsewhere.org is not an allowed user"
    );
    assert_eq!(rows(&h, "initiatives").await, 0);
}

/// A malformed owner on an allowed domain is repeated bounded, as every refusal's echo is: at most 200 characters
/// and how many were left out. Catches: the "not an email address" refusal repeating the whole address.
#[tokio::test]
async fn a_malformed_owner_is_repeated_bounded() {
    let h = harness().await;
    let owner = format!("a b{}@example.com", "x".repeat(205));
    assert_eq!(owner.chars().count(), 220);
    let (st, b) = post(
        &h,
        "/api/v1/plans",
        json!({
            "id": "o-long",
            "initiatives": [{"name": "long", "title": "Long", "horizon": "Now", "owner": owner}]
        }),
    )
    .await;
    assert_eq!(st, 400, "{b}");
    assert_eq!(
        b["message"],
        format!(
            "initiative \"long\": \"{}[cut: 20 more characters]\" is not an email address",
            &owner[..200]
        )
    );
}
