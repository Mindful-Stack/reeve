/// The web's fallback copy of the item link name table, generated from `ItemLinkType::table`, the one definition. The
/// web client uses it only when a server's `GET /config` has no `item_link_names` (a server from before GRA-883). A
/// change here is a deliberate change of the table: run with UPDATE_SNAPSHOTS=1 to rewrite
/// `web/src/lib/itemLinkNames.json`.
#[test]
fn web_fallback_link_names_match_the_protocol_table() {
    let doc = serde_json::to_string_pretty(&reeve_protocol::ItemLinkType::table()).unwrap() + "\n";
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../web/src/lib/itemLinkNames.json");
    if std::env::var("UPDATE_SNAPSHOTS").is_ok() {
        std::fs::write(&path, &doc).unwrap();
        return;
    }
    let stored = std::fs::read_to_string(&path)
        .expect("itemLinkNames.json exists; run with UPDATE_SNAPSHOTS=1 once");
    assert_eq!(
        stored, doc,
        "the item link name table changed; if intended, rerun with UPDATE_SNAPSHOTS=1"
    );
}
