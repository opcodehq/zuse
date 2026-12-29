use super::*;

#[test]
fn the_sandbox_has_no_io_and_bounds_time_and_memory() {
    for script in [
        "return os.execute('true')",
        "return io.open('/etc/passwd')",
        "return require('x')",
    ] {
        assert!(Visual::load(script, 1).is_err(), "{script}");
    }
    let started = Instant::now();
    let err = Visual::load("while true do end", 1).err().unwrap();
    assert!(err.message.contains("time budget"), "{}", err.message);
    assert!(started.elapsed() < Duration::from_secs(2));

    let err = Visual::load(
        "local t = {} for i = 1, 1e9 do t[i] = string.rep('x', 1024) .. i end",
        1,
    )
    .err()
    .unwrap();
    assert!(
        err.message.contains("MB") || err.message.contains("time budget"),
        "{}",
        err.message
    );
    // The ui library can't be replaced by a script.
    assert!(Visual::load("ui.text = nil return ui.text 'x'", 1).is_err());
}

/// The phone apps draw this tree and test against the same file. Run with
/// `UPDATE_FIXTURES=1` after changing what a node serializes to.
#[test]
fn the_tree_phones_test_against_is_the_one_sent() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../protocol/fixtures/visuals");
    let script = std::fs::read_to_string(format!("{dir}/every-element.luau")).unwrap();
    let mut png = std::io::Cursor::new(Vec::new());
    ::image::RgbImage::new(4, 3)
        .write_to(&mut png, ::image::ImageFormat::Png)
        .unwrap();
    let png: std::sync::Arc<[u8]> = png.into_inner().into();
    let assets = crate::Assets::new(std::collections::HashMap::from([
        ("light.png".to_owned(), png.clone()),
        ("dark.png".to_owned(), png),
    ]));
    let mut visual = crate::Visual::load(&script, 7).unwrap().with_assets(assets);
    let opened = visual.render().unwrap();
    let dark = crate::children(&opened)
        .find_map(|node| match &node.kind {
            crate::NodeKind::Tabs { on_change, .. } => Some(*on_change),
            _ => None,
        })
        .unwrap();
    visual
        .call(dark, crate::HandlerArg::Text("Dark".into()))
        .unwrap();
    let sent = serde_json::json!({ "opened": opened, "dark": visual.render().unwrap() });
    let path = format!("{dir}/every-element.json");
    if std::env::var_os("UPDATE_FIXTURES").is_some() {
        let text = serde_json::to_string_pretty(&sent).unwrap() + "\n";
        std::fs::write(&path, text).unwrap();
    }
    let stored: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    // Through text, as it travels: floats keep their shortest form there.
    let sent: serde_json::Value = serde_json::from_str(&sent.to_string()).unwrap();
    assert_eq!(sent, stored);
}
