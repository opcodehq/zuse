use super::draw::Layer;
use super::*;
use crate::interns::{InternConfig, avatar_image_ok};
use serde_json::json;
use std::fmt::Write;
use std::path::Path;

const ACTS: [(Act, &str); 15] = [
    (Act::Idle, "idle"),
    (Act::Resting, "resting"),
    (Act::Offline, "offline"),
    (Act::Thinking, "thinking"),
    (Act::Replying, "replying"),
    (Act::Reading, "reading"),
    (Act::Searching, "searching"),
    (Act::Editing, "editing"),
    (Act::Command, "command"),
    (Act::Building, "building"),
    (Act::Delegating, "delegating"),
    (Act::Waiting, "waiting"),
    (Act::NeedsYou, "needsYou"),
    (Act::Blocked, "blocked"),
    (Act::Done, "done"),
];
const CENTRE: (f64, f64) = (0., 0.);

/// Left, top, right and bottom of a layer.
fn bounds(layer: &Layer) -> [f64; 4] {
    layer.points.iter().fold(
        [f64::MAX, f64::MAX, f64::MIN, f64::MIN],
        |[l, t, r, b], p| [l.min(p.0), t.min(p.1), r.max(p.0), b.max(p.1)],
    )
}

/// The same text, allowing for the last digit of a coordinate to round either
/// way on another machine. Everything else, like opacity, has to match.
fn same(a: &str, b: &str) -> bool {
    fn tokens(text: &str) -> Vec<&str> {
        let number = |c: char| c.is_ascii_digit() || c == '.' || c == '-';
        let mut out = Vec::new();
        let mut rest = text;
        while let Some(first) = rest.chars().next() {
            let end = rest
                .find(|c| number(c) != number(first))
                .unwrap_or(rest.len());
            out.push(&rest[..end]);
            rest = &rest[end..];
        }
        out
    }
    // Between quotes, coordinates are an SVG path or the fixture's layers.
    let (a, b): (Vec<_>, Vec<_>) = (a.split('"').collect(), b.split('"').collect());
    a.len() == b.len()
        && a.iter().zip(&b).all(|(a, b)| {
            let near = if a.starts_with('M') || a.starts_with(":[[") {
                0.11
            } else {
                1e-9
            };
            let (a, b) = (tokens(a), tokens(b));
            a.len() == b.len()
                && a.iter().zip(&b).all(|(a, b)| {
                    a == b
                        || matches!((a.parse::<f64>(), b.parse::<f64>()), (Ok(a), Ok(b)) if (a - b).abs() < near)
                })
        })
}

#[test]
fn only_coordinates_may_round_differently() {
    let art = r#".init(0xfafafa, 0.6, "M-8.9 41L3 4Z"),"#;
    assert!(same(art, &art.replace("-8.9", "-9")));
    assert!(!same(art, &art.replace("-8.9", "-9.1")));
    assert!(!same(art, &art.replace("0.6", "0.5")));
    let fixture = r#"{"at":0.1,"layers":[[164,-101.5,9.0]],"look":[0.5,0.0]}"#;
    assert!(same(fixture, &fixture.replace("101.5", "101.6")));
    assert!(!same(fixture, &fixture.replace("0.1", "0.2")));
    assert!(!same(fixture, &fixture.replace("164", "165")));
}

/// Writes a file another client needs, or checks the one there is current.
fn generated(path: &str, text: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path);
    if std::env::var_os("UPDATE_MASCOTS").is_some() {
        std::fs::write(&path, text).unwrap();
    }
    let found = std::fs::read_to_string(&path)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    assert!(
        same(&found, text),
        "{} is stale: run UPDATE_MASCOTS=1 cargo test -p zuse-protocol mascots",
        path.display()
    );
}
const NOTE: &str =
    "// Written by crates/protocol/src/presentation/intern_mascots/tests.rs. Do not edit.\n";

#[test]
fn the_web_catalogue_is_current() {
    let mut out = format!(
        "{NOTE}import type {{ Mascot }} from \"./mascot-motion\";\n\n\
         /** New Interns start with one of the first this many mascots and colours. */\n\
         export const DEFAULT_MASCOTS = {DEFAULT_MASCOTS};\n\
         export const DEFAULT_COLORS = {DEFAULT_COLORS};\n\
         export const mascots: Mascot[] = [\n"
    );
    for m in MASCOTS {
        let body = format!("{:?}", m.body).to_lowercase();
        let look = format!("{:?}", m.look).to_lowercase();
        let _ = writeln!(
            out,
            "  {{ id: {:?}, name: {:?}, about: {:?}, body: {body:?}, look: {look:?} }},",
            m.id, m.name, m.about
        );
    }
    out += "];\nexport const colors = [\n";
    for c in COLORS {
        let _ = writeln!(out, "  {{ id: {:?}, body: 0x{:06x} }},", c.id, c.body);
    }
    out += "];\n";
    generated("apps/web-solid/src/features/interns/mascots.ts", &out);
}

/// Shapes the web client's port must also draw.
#[test]
fn the_parity_fixture_is_current() {
    const TIMES: [f64; 11] = [0.1, 0.2, 0.45, 0.7, 1., 1.6, 2.1, 2.9, 4.3, 5.9, 10.3];
    let mut cases = Vec::new();
    for n in 0..MASCOTS.len() * 4 {
        let mascot = &MASCOTS[n % MASCOTS.len()];
        // The last round shows each expression's own movement.
        let (from, to, at) = if n < MASCOTS.len() * 3 {
            (ACTS[(n * 7 + 3) % 15], ACTS[n % 15], TIMES[n % 11])
        } else {
            (ACTS[1], ACTS[0], 6.4)
        };
        let look = ((n % 5) as f64 / 2. - 1., (n % 3) as f64 - 1.);
        let mut animator = Animator::new(mascot, from.0, 90.);
        animator.set(to.0, 100., look, CENTRE);
        let layers: Vec<_> = draw(&animator.pose(100. + at, look, look), COLORS[n % 9].body)
            .iter()
            .map(|layer| {
                let [l, t, r, b] = bounds(layer).map(|v| (v * 10.).round() / 10. + 0.);
                json!([layer.color, l, t, r, b])
            })
            .collect();
        // In alphabetical order, as other crates may turn on serde_json's
        // `preserve_order`, and it sorts without.
        cases.push(json!({
            "at": at, "color": COLORS[n % 9].id, "from": from.1, "layers": layers,
            "look": [look.0, look.1], "mascot": mascot.id, "to": to.1,
        }));
    }
    let lines: Vec<_> = cases.iter().map(|c| c.to_string()).collect();
    generated(
        "apps/web-solid/src/features/interns/mascot-parity.json",
        &format!("[\n{}\n]\n", lines.join(",\n")),
    );
}

/// The side of the square phones draw in. They clip to it, so it has room for
/// the tips of every body.
const PHONE_SIDE: f64 = 230.;

/// The still faces phones show, as SVG paths.
#[test]
fn the_phone_art_is_current() {
    let still = |mascot: &Mascot, act: Act| -> Vec<(u32, f64, String)> {
        draw(&still_pose(mascot, act), COLORS[0].body)
            .into_iter()
            .map(|mut layer| {
                // Half the points still draw the same curve at a phone's sizes.
                if layer.smooth && layer.points.len() == shape::SAMPLES {
                    layer.points = layer.points.into_iter().step_by(2).collect();
                }
                let reach = bounds(&layer).map(f64::abs).into_iter().fold(0., f64::max);
                assert!(reach <= PHONE_SIDE / 2., "{} is clipped", mascot.id);
                (layer.color, layer.alpha, layer.svg())
            })
            .collect()
    };
    let mut swift = format!(
        "{NOTE}// swift-format-ignore-file\n\nextension InternMascots {{\n  \
         static let defaultMascots = {DEFAULT_MASCOTS}\n  \
         static let defaultColors = {DEFAULT_COLORS}\n  \
         /// The side of the square every path is drawn in, centred on 0.\n  \
         public static let side = {PHONE_SIDE:?}\n  public static let colors: [Color] = [\n"
    );
    let mut kotlin = format!(
        "{NOTE}package sh.zuse.core\n\ninternal object InternMascotArt {{\n    \
         const val DEFAULT_MASCOTS = {DEFAULT_MASCOTS}\n    \
         const val DEFAULT_COLORS = {DEFAULT_COLORS}\n\n    \
         /** The side of the square every path is drawn in, centred on 0. */\n    \
         const val SIDE = {PHONE_SIDE:?}f\n\n    val colors =\n        listOf(\n"
    );
    for c in COLORS {
        let _ = writeln!(swift, "    Color(id: {:?}, body: 0x{:06x}),", c.id, c.body);
        let _ = writeln!(
            kotlin,
            "            InternMascots.Color({:?}, 0x{:06x}),",
            c.id, c.body
        );
    }
    swift += "  ]\n  public static let mascots: [Mascot] = [\n";
    kotlin += "        )\n\n    val mascots =\n        listOf(\n";
    for m in MASCOTS {
        let faces = [("awake", Act::Idle), ("resting", Act::Resting)];
        let _ = writeln!(
            swift,
            "    Mascot(\n      id: {:?}, name: {:?},",
            m.id, m.name
        );
        let _ = writeln!(
            kotlin,
            "            InternMascots.Mascot(\n                {:?},\n                {:?},",
            m.id, m.name
        );
        for (i, (name, act)) in faces.into_iter().enumerate() {
            let _ = writeln!(swift, "      {name}: [");
            let _ = writeln!(
                kotlin,
                "                {name} =\n                    listOf("
            );
            for (color, alpha, path) in still(m, act) {
                // No colour is the mascot's own.
                let own = color == COLORS[0].body;
                let [nil, null] = ["nil", "null"].map(|none| {
                    if own {
                        none.into()
                    } else {
                        format!("0x{color:06x}")
                    }
                });
                let _ = writeln!(swift, "        .init({nil}, {alpha:?}, {path:?}),");
                let _ = writeln!(
                    kotlin,
                    "                        InternMascots.Layer({null}, {alpha:?}f, {path:?}),"
                );
            }
            swift += if i == 0 { "      ],\n" } else { "      ]),\n" };
            kotlin += "                    ),\n";
        }
        kotlin += "            ),\n";
    }
    swift += "  ]\n}\n";
    kotlin += "        )\n}\n";
    generated("apps/ios/Sources/ZuseCore/InternMascotArt.swift", &swift);
    generated(
        "apps/android/core/src/main/kotlin/sh/zuse/core/InternMascotArt.kt",
        &kotlin,
    );
}

#[test]
fn saved_ids_and_defaults_never_move() {
    let ids: Vec<_> = MASCOTS.iter().map(|m| m.id).collect();
    assert_eq!(
        ids[..DEFAULT_MASCOTS],
        [
            "bolt", "ace", "brawler", "hex", "squire", "shade", "rogue", "viking", "bones"
        ]
    );
    let colors: Vec<_> = COLORS.iter().map(|c| c.id).collect();
    assert_eq!(
        colors[..DEFAULT_COLORS],
        [
            "coral", "yellow", "green", "lime", "violet", "teal", "blue", "pink"
        ]
    );
    for (i, m) in MASCOTS.iter().enumerate() {
        assert!(crate::chat_bridges::avatar_id_ok(m.id), "{}", m.id);
        assert!(!ids[..i].contains(&m.id), "{} is there twice", m.id);
        let twin = MASCOTS[..i]
            .iter()
            .find(|o| (o.body, o.look) == (m.body, m.look));
        assert_eq!(twin, None, "{} has a twin", m.id);
    }
    // The offset basis of FNV-1a, for an empty seed.
    let value = 0x811c_9dc5_u32;
    let avatar = default_avatar("");
    assert_eq!(avatar.mascot, ids[value as usize % 9]);
    assert_eq!(avatar.color, colors[(value >> 8) as usize % 8]);
    let unknown = InternAvatar {
        mascot: "newer".into(),
        color: "newer".into(),
    };
    let (mascot, color) = resolve(&unknown);
    assert_eq!((mascot.id, color.id), ("bolt", "coral"));
}

#[test]
fn every_frame_is_drawable() {
    for (n, mascot) in MASCOTS.iter().enumerate() {
        let mut animator = Animator::new(mascot, Act::Idle, 0.);
        let mut now = 0.;
        for step in 0..60 {
            let look = ((step as f64).sin(), (step as f64).cos());
            animator.set(ACTS[(step * 7 + n) % 15].0, now, look, look);
            for _ in 0..8 {
                now += 0.11;
                let pose = animator.pose(now, look, look);
                let layers = draw(&pose, COLORS[0].body);
                assert!(layers.len() < 120, "{} layers", layers.len());
                for layer in &layers {
                    let reach = bounds(layer);
                    assert!(
                        reach.iter().all(|v| v.abs() < 190.),
                        "{} at {now}: {reach:?}",
                        mascot.id
                    );
                    assert!((0. ..=1.).contains(&layer.alpha));
                }
            }
        }
    }
}

#[test]
fn quick_changes_do_not_pile_up() {
    let mut animator = Animator::new(&MASCOTS[0], Act::Idle, 0.);
    let mut most = 0;
    for step in 0..400 {
        let now = f64::from(step) * 0.1;
        animator.set(ACTS[step as usize * 7 % 15].0, now, CENTRE, CENTRE);
        let pose = animator.pose(now + 0.05, CENTRE, CENTRE);
        most = most.max(pose.dots.len() + pose.arcs.len() + pose.marks.len());
    }
    assert!(most < 60, "{most} things to draw");
}

#[test]
fn pruning_changes_nothing_drawn() {
    for (act, name) in ACTS {
        for ms in (0..6_000).step_by(50) {
            let pose = act_pose(&MASCOTS[0], act, f64::from(ms) / 1000.);
            let mut pruned = pose.clone();
            pruned.prune();
            let next = act_pose(&MASCOTS[0], Act::Idle, 0.);
            for t in [0., 0.1, 0.5, 0.9] {
                let [a, b] = [&pose, &pruned].map(|p| draw(&p.mix(&next, t, false), 0));
                assert!(a == b, "{name} at {ms} ms, {t} of the way");
            }
        }
    }
}

#[test]
fn a_new_act_starts_where_the_old_one_was() {
    for (from, name) in ACTS {
        let mut animator = Animator::new(&MASCOTS[0], from, 0.);
        let before = animator.pose(7., CENTRE, CENTRE);
        let next = if from == Act::Reading {
            Act::Idle
        } else {
            Act::Reading
        };
        animator.set(next, 7., CENTRE, CENTRE);
        let after = animator.pose(7., CENTRE, CENTRE);
        for (a, b) in before.radii.iter().zip(&after.radii) {
            assert!((a - b).abs() < 1e-9, "{name} jumps");
        }
        // The old face is only swapped for the new one behind shut eyes.
        for ms in 0..1_000 {
            let since = f64::from(ms) / 1000.;
            let pose = animator.pose(7. + since, CENTRE, CENTRE);
            if (0.09..0.1).contains(&since) {
                assert!(pose.eyes.iter().all(|e| e.shut > 0.99), "{name} at {since}");
            }
        }
    }
}

#[test]
fn idle_and_asleep_mascots_hold_still() {
    for mascot in MASCOTS {
        // Between its moments only a blink or a glance moves an idle one.
        let a = act_pose(mascot, Act::Idle, 3.5);
        let b = act_pose(mascot, Act::Idle, 5.4);
        assert_eq!(a, b, "{}", mascot.id);
        for act in [Act::Resting, Act::Offline] {
            assert_eq!(act_pose(mascot, act, 4.), act_pose(mascot, act, 11.));
        }
    }
}

#[test]
fn configs_saved_before_custom_images_still_load() {
    let old = r#"{"name":"Ops","purpose":"","homeDeviceId":"d","repositories":[],
        "coordinatorModel":{"harness":"claude-code","model":null},"workerDeviceId":"d",
        "maxConcurrentWorkers":4,"maxFollowups":3,"avatar":{"mascot":"hex","color":"pink"}}"#;
    let config: InternConfig = serde_json::from_str(old).unwrap();
    assert_eq!(config.avatar_image, None);
    assert_eq!(resolve(config.avatar.as_ref().unwrap()).0.name, "Hex");
    // Without an image the saved shape is unchanged, so older clients
    // and engines read what newer ones write.
    let saved = serde_json::to_value(&config).unwrap();
    assert!(saved.get("avatarImage").is_none());
    assert_eq!(
        saved["avatar"],
        serde_json::json!({"mascot":"hex","color":"pink"})
    );
    let image = "data:image/png;base64,iVBORw0KGgo=";
    let with = InternConfig {
        avatar_image: Some(image.into()),
        ..config
    };
    let text = serde_json::to_string(&with).unwrap();
    assert!(text.contains(r#""avatarImage":"data:image/png;base64,iVBORw0KGgo=""#));
    assert_eq!(serde_json::from_str::<InternConfig>(&text).unwrap(), with);
    // The avatar itself never gains fields, so personas stay small.
    let avatar: InternAvatar =
        serde_json::from_str(r#"{"mascot":"bolt","color":"teal","future":1}"#).unwrap();
    assert_eq!(
        serde_json::to_string(&avatar).unwrap(),
        r#"{"mascot":"bolt","color":"teal"}"#
    );

    assert!(avatar_image_ok(image));
    assert!(avatar_image_ok("data:image/jpeg;base64,/9j/4AAQ"));
    for bad in [
        "",
        "data:image/png;base64,",
        "data:image/svg+xml;base64,PHN2Zz4=",
        "https://example.com/a.png",
        "data:image/png;base64,abc\"<x>",
    ] {
        assert!(!avatar_image_ok(bad), "{bad}");
    }
    let huge = format!(
        "data:image/png;base64,{}",
        "A".repeat(crate::interns::AVATAR_IMAGE_MAX_LEN)
    );
    assert!(!avatar_image_ok(&huge));
}

#[test]
fn shading_stays_on_the_body() {
    for mascot in MASCOTS {
        for seconds in 0..12 {
            for (act, name) in ACTS {
                for layer in draw(&act_pose(mascot, act, f64::from(seconds)), 0x108dfb) {
                    let [l, t, r, b] = bounds(&layer);
                    let lit = layer.lit;
                    let shaded = layer.shaded();
                    assert_eq!(shaded.len() > 1, lit);
                    for ring in &shaded {
                        let [x, y, w, h] = bounds(ring);
                        let inside = x > l - 0.01 && y > t - 0.01 && w < r + 0.01 && h < b + 0.01;
                        assert!(inside, "{} {name}", mascot.id);
                    }
                }
            }
        }
    }
}
