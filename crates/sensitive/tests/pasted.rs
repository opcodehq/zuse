//! What a paste is split into.

use zuse_sensitive::{Part, split};

const KEY: &str = "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6";

/// `marked` has each key as `«NAME|text»`. Asserts that a paste of the texts
/// is split that way, and that nothing of it is lost.
fn expect(marked: &str) {
    let marked = marked.replace('#', KEY);
    let mut paste = String::new();
    for (at, piece) in marked.split(['«', '»']).enumerate() {
        paste += if at % 2 == 0 {
            piece
        } else {
            piece.split_once('|').unwrap().1
        };
    }
    let parts = split(&paste);
    let shown: String = parts
        .iter()
        .map(|part| match part {
            Part::Text(text) => (*text).to_owned(),
            Part::Key(key) => format!("«{}|{}»", key.name, key.text),
        })
        .collect();
    assert_eq!(shown, marked);
}

fn values(paste: &str) -> Vec<String> {
    split(&paste.replace('#', KEY))
        .into_iter()
        .filter_map(|part| match part {
            Part::Key(key) => Some(key.value.to_owned()),
            Part::Text(_) => None,
        })
        .collect()
}

#[test]
fn a_key_alone_is_named_after_its_service() {
    for (name, start) in [
        ("ANTHROPIC_API_KEY", "sk-ant-api03-"),
        ("OPENAI_API_KEY", "sk-proj-"),
        ("OPENROUTER_API_KEY", "sk-or-v1-"),
        ("GITHUB_TOKEN", "ghp_"),
        ("GITHUB_TOKEN", "github_pat_"),
        ("GITLAB_TOKEN", "glpat-"),
        ("SLACK_TOKEN", "xoxb-"),
        ("STRIPE_SECRET_KEY", "sk_live_"),
        ("GOOGLE_API_KEY", "AIza"),
        // Several services give out keys that start like this.
        ("SECRET", "sk-"),
    ] {
        expect(&format!("«{name}|{start}#»"));
    }
}

#[test]
fn an_assignment_becomes_one_key_with_its_own_name() {
    expect("«MY_BOT|MY_BOT=ghp_#»");
    expect("«FAL_KEY|export FAL_KEY=\"#\"» # for pictures");
    assert_eq!(values("export FAL_KEY='#'"), [KEY]);
}

#[test]
fn several_keys_keep_their_lines() {
    expect("; models\n«OPENAI_API_KEY|OPENAI_API_KEY=sk-proj-#»\nPORT=3000\n«GROQ|GROQ=gsk_#»\n");
}

#[test]
fn text_around_a_key_stays() {
    expect("Use «GITHUB_TOKEN|ghp_#», then open a pull request.");
    expect("curl -H 'Authorization: Bearer «XAI_API_KEY|xai-#»' https://api.example");
    expect("{\"apiKey\": \"«SECRET|#»\"}");
}

#[test]
fn an_address_with_a_password_is_one_key() {
    expect("«DATABASE_URL|postgres://app:hunter22@db.example:5432/shop» is the database");
    expect("«SHOP_DB|SHOP_DB=postgres://app:hunter22@db.example/shop»");
    expect("post to «SLACK_WEBHOOK_URL|https://hooks.slack.com/services/T0A1B2C3D/B0A1B2C3D/#»");
}

#[test]
fn a_private_key_is_one_key_with_its_markers() {
    let key = format!("-----BEGIN PRIVATE KEY-----\n{KEY}{KEY}\n{KEY}\n-----END PRIVATE KEY-----");
    expect(&format!("deploy with\n«PRIVATE_KEY|{key}»\nplease"));
    assert_eq!(values(&format!("{key}\n{key}")), [key.clone(), key]);
}

#[test]
fn ordinary_and_public_values_stay_text() {
    for text in [
        "",
        "Rename sk-circle to sk-round",
        "NEXT_PUBLIC_API_KEY=#",
        "VITE_TOKEN=#",
        "pk_live_#",
        "the key ending in sk-ant-api03-x1…Qz9A",
        "OPENAI_API_KEY=$OPENAI_API_KEY",
        "OPENAI_API_KEY=op://Work/OpenAI/key",
        "write to someone@example.com",
    ] {
        expect(text);
    }
}
