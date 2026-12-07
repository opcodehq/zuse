use zuse_usage::{TokenCounts, pricing::Catalogue};

fn catalogue(json: &str) -> Catalogue {
    Catalogue::parse(json.as_bytes()).unwrap()
}
fn input(count: u64) -> TokenCounts {
    TokenCounts {
        input_tokens: count,
        ..Default::default()
    }
}
fn close(actual: Option<f64>, expected: f64) {
    assert!(
        (actual.unwrap() - expected).abs() < 1e-9,
        "{actual:?} != {expected}"
    );
}

#[test]
fn prices_exclusive_token_categories_marginal_tiers_and_fast_mode() {
    let table = catalogue(
        r#"{"model":{
        "input_cost_per_token":0.000001,"output_cost_per_token":0.000002,
        "cache_creation_input_token_cost":0.000003,"cache_read_input_token_cost":0.000004,
        "input_cost_per_token_above_200k_tokens":0.000002,
        "output_cost_per_token_above_200k_tokens":0.000004,
        "cache_creation_input_token_cost_above_200k_tokens":0.000006,
        "cache_read_input_token_cost_above_200k_tokens":0.000008,
        "provider_specific_entry":{"fast":6}
    }}"#,
    );
    let counts = |n| TokenCounts {
        input_tokens: n,
        output_tokens: n,
        cache_creation_tokens: n,
        cache_read_tokens: n,
        reasoning_tokens: 99_000_000,
    };
    close(table.estimate("model", &counts(200_000), false), 2.);
    close(table.estimate("model", &counts(300_000), false), 4.);
    close(table.estimate("model", &counts(300_000), true), 24.);
    let base_only = catalogue(r#"{"model":{"input_cost_per_token":0.000001}}"#);
    close(base_only.estimate("model", &input(300_000), true), 0.3);
    let tier_only = catalogue(r#"{"model":{"input_cost_per_token_above_200k_tokens":0.000002}}"#);
    close(tier_only.estimate("model", &input(300_000), false), 0.2);
}
