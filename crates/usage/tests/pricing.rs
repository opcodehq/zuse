use zuse_usage::{Record, TokenCounts, pricing::Catalogue};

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

/// One without a cost in its log.
fn record(model: &str, tokens: TokenCounts) -> Record {
    let now = chrono::Utc::now();
    Record {
        id: "record".into(),
        source_id: "codex".into(),
        source_label: "Codex".into(),
        session_id: Some("s1".into()),
        harness_session_id: Some("s1".into()),
        project_path: None,
        workspace_path: None,
        provider_id: "openai".into(),
        model: model.into(),
        started_at: now,
        ended_at: now,
        tokens,
        cost_usd: None,
        fast: false,
        service_tier_known: None,
        confidence: "exact".into(),
        possible_duplicate: false,
        provenance: "test".into(),
    }
}

#[test]
fn prices_exclusive_token_categories_long_context_tiers_and_fast_mode() {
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
    // Total prompt context = 50k + 50k + 100k = 200k (at threshold -> base rates).
    let at_threshold = TokenCounts {
        input_tokens: 50_000,
        output_tokens: 100_000,
        cache_creation_tokens: 50_000,
        cache_read_tokens: 100_000,
        reasoning_tokens: 99_000_000,
    };
    close(table.estimate("model", &at_threshold, false), 0.8);
    // Total prompt context = 100k + 100k + 100k = 300k (> 200k -> tier rates for whole request).
    let over_threshold = TokenCounts {
        input_tokens: 100_000,
        output_tokens: 100_000,
        cache_creation_tokens: 100_000,
        cache_read_tokens: 100_000,
        reasoning_tokens: 99_000_000,
    };
    close(table.estimate("model", &over_threshold, false), 2.0);
    close(table.estimate("model", &over_threshold, true), 12.0);
    let base_only = catalogue(r#"{"model":{"input_cost_per_token":0.000001}}"#);
    close(base_only.estimate("model", &input(300_000), true), 0.3);
    let tier_only = catalogue(r#"{"model":{"input_cost_per_token_above_200k_tokens":0.000002}}"#);
    close(tier_only.estimate("model", &input(300_000), false), 0.6);
}

#[test]
fn prices_above_272k_tier_and_priority_rates() {
    let table = Catalogue::bundled();
    // Below 272k total prompt: base gpt-6.1-sol rates ($2/M in, $0.10/M cached, $10/M out).
    let under = TokenCounts {
        input_tokens: 10_000,
        cache_read_tokens: 200_000,
        output_tokens: 10_000,
        ..Default::default()
    };
    close(
        table.estimate("gpt-6.1-sol", &under, false),
        10_000. * 2e-6 + 200_000. * 1e-7 + 10_000. * 1e-5,
    );
    // Above 272k total prompt (10k + 300k = 310k): 272k tier rates ($4/M in, $0.20/M cached, $15/M out).
    let over = TokenCounts {
        input_tokens: 10_000,
        cache_read_tokens: 300_000,
        output_tokens: 10_000,
        ..Default::default()
    };
    close(
        table.estimate("gpt-6.1-sol", &over, false),
        10_000. * 4e-6 + 300_000. * 2e-7 + 10_000. * 1.5e-5,
    );
    // Priority / fast mode uses *_priority rates when present.
    close(
        table.estimate("gpt-6.1-sol", &over, true),
        10_000. * 8e-6 + 300_000. * 4e-7 + 10_000. * 3e-5,
    );
}

#[test]
fn resolves_antigravity_orchestrator_and_effort_model_aliases() {
    let table = Catalogue::bundled();
    let sample = input(1_000_000);
    close(
        table.estimate("gemini-pro-orchestrator-neon", &sample, false),
        3.0,
    );
    close(
        table.estimate("gemini-pro-orchestrator-argon", &sample, false),
        4.0,
    );
    close(
        table.estimate("gemini-pro-orchestrator", &sample, false),
        4.0,
    );
    close(
        table.estimate("gemini-4-hydrogen-orchestrator", &sample, false),
        1.5,
    );
    close(
        table.estimate("gemini-3.7-flash-high", &sample, false),
        0.75,
    );
    close(
        table.estimate("gemini-3.8-flash-tiered", &sample, false),
        0.75,
    );
    close(table.estimate("claude-opus-5-5-high", &sample, false), 4.0);
    close(table.estimate("claude-opus-5", &sample, false), 5.0);
    close(table.estimate("claude-sonnet-5", &sample, false), 3.0);
    close(table.estimate("claude-sonnet-5-5", &sample, false), 2.0);
    close(table.estimate("claude-sonnet-5-6", &sample, false), 2.0);
    close(table.estimate("claude-opus-5-6", &sample, false), 4.0);
    close(table.estimate("claude-fable-5-2", &sample, false), 8.0);
}

#[test]
fn prices_terra_and_astra_priority_rates() {
    let table = Catalogue::bundled();
    let under = TokenCounts {
        input_tokens: 10_000,
        cache_read_tokens: 100_000,
        output_tokens: 10_000,
        ..Default::default()
    };
    let over = TokenCounts {
        input_tokens: 10_000,
        cache_read_tokens: 300_000,
        output_tokens: 10_000,
        ..Default::default()
    };

    // gpt-6.1-terra above 272k priority: $4/M in, $0.20/M cached, $15/M out.
    close(
        table.estimate("gpt-6.1-terra", &over, true),
        10_000. * 4e-6 + 300_000. * 2e-7 + 10_000. * 1.5e-5,
    );

    // gpt-6.2-astra short-context priority: $16/M in, $0.80/M cached, $80/M out.
    close(
        table.estimate("gpt-6.2-astra", &under, true),
        10_000. * 1.6e-5 + 100_000. * 8e-7 + 10_000. * 8e-5,
    );
    // gpt-6.2-astra above 272k priority: $32/M in, $1.60/M cached, $120/M out.
    close(
        table.estimate("gpt-6.2-astra", &over, true),
        10_000. * 3.2e-5 + 300_000. * 1.6e-6 + 10_000. * 1.2e-4,
    );
}

#[test]
fn prices_local_codex_gpt_6_3_astra() {
    let table = Catalogue::bundled();
    let model = "local/codex/gpt-6.3-astra";
    let mut tokens = TokenCounts {
        input_tokens: 10_000,
        cache_read_tokens: 100_000,
        output_tokens: 10_000,
        ..Default::default()
    };
    close(table.estimate(model, &tokens, false), 0.52);
    close(table.estimate(model, &tokens, true), 1.04);

    tokens.cache_read_tokens = 300_000;
    close(table.estimate(model, &tokens, false), 1.00);
    close(table.estimate(model, &tokens, true), 2.00);
}

#[test]
fn fuzzy_match_prefers_unstripped_variant_before_stripping_effort_suffix() {
    let table = catalogue(
        r#"{
        "dashscope/qwen3-vl-32b-instruct":{"input_cost_per_token":0.000001},
        "dashscope/qwen3-vl-32b-thinking":{"input_cost_per_token":0.000005}
    }"#,
    );
    close(
        table.estimate("qwen3-vl-32b-thinking", &input(1_000_000), false),
        5.0,
    );
}

#[test]
fn unknown_service_tier_skips_cost_only_for_models_with_distinct_fast_rate() {
    let table = Catalogue::bundled();
    let mut data = zuse_usage::Data::default();
    let make_record = |id: &str, model: &str, known: Option<bool>| Record {
        id: id.into(),
        service_tier_known: known,
        ..record(model, input(100_000))
    };
    data.records.push(make_record(
        "r-unknown-priority",
        "gpt-6.1-sol",
        Some(false),
    ));
    data.records
        .push(make_record("r-known-priority", "gpt-6.1-sol", Some(true)));
    data.records.push(make_record(
        "r-unknown-flat",
        "gemini-4-hydrogen",
        Some(false),
    ));

    table.apply(&mut data, Default::default());
    assert_eq!(data.records[0].cost_usd, None);
    close(data.records[1].cost_usd, 0.2);
    close(data.records[2].cost_usd, 0.15);
}

#[tokio::test]
async fn a_users_own_price_comes_first_and_outlives_the_app() {
    use zuse_usage::{CustomPrice, CustomPrices, Data, SetPrice, TokenPrices, pricing::Pricing};
    let rates = |input, output, cached| {
        CustomPrice::Rates(TokenPrices {
            input,
            output,
            cached,
        })
    };
    let same = |model: &str| CustomPrice::SameAs {
        model: model.into(),
    };
    let cost = |prices: &CustomPrices, model: &str| {
        let table = Catalogue::parse(
            br#"{"known":{"input_cost_per_token":0.001,"output_cost_per_token":0.002,"input_cost_per_token_priority":0.01}}"#,
        )
        .unwrap();
        let mut data = Data::default();
        let tokens = TokenCounts {
            input_tokens: 1_000_000,
            output_tokens: 1_000_000,
            cache_read_tokens: 1_000_000,
            ..Default::default()
        };
        let mut record = record(model, tokens);
        // No telling whether it ran at the fast tier.
        record.service_tier_known = Some(false);
        data.records.push(record);
        table.apply(&mut data, prices.clone());
        assert_eq!(&data.custom_prices, prices);
        data.records[0].cost_usd
    };
    let directory = tempfile::tempdir().unwrap();
    // A fresh catalogue on disk keeps the test off the network.
    std::fs::write(
        directory.path().join("model-prices.json"),
        r#"{"known":{"input_cost_per_token":0.001}}"#,
    )
    .unwrap();
    let pricing = Pricing::cached(directory.path());
    let set = |model: &str, price| {
        let change = SetPrice {
            model: model.into(),
            price,
        };
        pricing.set(change)
    };

    set("new", Some(rates(3., 15., Some(0.3)))).await.unwrap();
    set("uncached", Some(rates(3., 15., None))).await.unwrap();
    set("free", Some(rates(0., 0., None))).await.unwrap();
    set("alias", Some(same("new"))).await.unwrap();
    set("published", Some(same("known"))).await.unwrap();
    let prices = pricing.custom().await.unwrap();
    close(cost(&prices, "new"), 18.3);
    close(cost(&prices, "uncached"), 21.);
    close(cost(&prices, "free"), 0.);
    close(cost(&prices, "alias"), 18.3);
    close(cost(&prices, "published"), 3000.);
    assert_eq!(cost(&prices, "known"), None);

    // Refused changes leave everything as it was.
    for (model, price) in [
        ("other", same("nobody-knows")),
        ("new", same("alias")),
        ("new", same("new")),
        ("new", rates(-1., 0., None)),
        ("new", rates(f64::NAN, 0., None)),
        ("", rates(1., 1., None)),
    ] {
        assert!(set(model, Some(price)).await.is_err(), "{model}");
    }
    let reopened = Pricing::cached(directory.path());
    assert_eq!(reopened.custom().await.unwrap(), prices);

    set("new", None).await.unwrap();
    let prices = pricing.custom().await.unwrap();
    assert_eq!(cost(&prices, "new"), None);
    assert_eq!(cost(&prices, "alias"), None);
}
