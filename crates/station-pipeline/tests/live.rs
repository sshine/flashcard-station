//! The live gateway test: a real key, the real OpenCode Go subscription, and
//! the exact model the chart deploys. `#[ignore]`d so no ordinary test run and
//! no CI build ever needs either — `just live-test` is the only door in, and
//! it is the pair the deployment uses or the test is worth nothing.

use station_pipeline::Llm;

/// One question through the gateway, with the model the chart ships. A model
/// name the subscription does not include answers with the 400 the paste
/// screen would relay to a user; a dead key answers with anything but text.
/// Either way this fails before the release, which is the point.
#[tokio::test]
#[ignore = "live: needs the OpenCode Go key and the gateway; run with `just live-test`"]
async fn the_gateway_answers_with_the_model_the_chart_deploys() {
    let model = match std::env::var("STATION_LIVE_MODEL") {
        Ok(model) => model,
        Err(_) => panic!("STATION_LIVE_MODEL must name the model the chart deploys"),
    };
    // The key arrives as OPENCODE_API_KEY, which is what the gateway client
    // reads on its own.
    let llm = match Llm::from_env(&model) {
        Ok(llm) => llm,
        Err(err) => panic!("no gateway key in OPENCODE_API_KEY: {err}"),
    };
    let answer = match llm
        .ask(
            "You are a connectivity probe. Reply with the single word: ok",
            "ping",
        )
        .await
    {
        Ok(answer) => answer,
        Err(err) => panic!("the gateway refused the pair the chart deploys: {err}"),
    };
    assert!(
        !answer.trim().is_empty(),
        "the gateway answered nothing, which no deployment should plan around"
    );
}

/// The enrichment path is a lookup, not a puzzle. Measured on the deployed
/// model: a batch of 27 words spent ~11k reasoning tokens and took 113s with
/// deliberation on, and 8s with `reasoning_effort: "none"`. The pipeline asks
/// for the second; this is the guard that it keeps asking.
#[tokio::test]
#[ignore = "live: needs the OpenCode Go key; run with `just live-test`"]
async fn a_dictionary_batch_answers_without_deliberation() {
    use station_pipeline::prompts;
    use std::time::{Duration, Instant};

    let model = match std::env::var("STATION_LIVE_MODEL") {
        Ok(model) => model,
        Err(_) => panic!("STATION_LIVE_MODEL must name the model the chart deploys"),
    };
    let llm = match Llm::from_env(&model) {
        Ok(llm) => llm,
        Err(err) => panic!("no gateway key in OPENCODE_API_KEY: {err}"),
    };

    // The shape the enrichment phase sends: one word per line, in order.
    let words = [
        "正在", "尝试", "各种", "方法", "对话", "以及", "阅读", "目前", "难度", "过高", "文本",
        "转化", "学习", "卡片", "只需", "复制", "系统", "便会", "转换", "将", "想要", "我", "的",
        "为", "了", "中", "文",
    ]
    .join("\n");

    let started = Instant::now();
    let answer = match llm.ask(prompts::DICTIONARY, &words).await {
        Ok(answer) => answer,
        Err(err) => panic!("the dictionary batch failed: {err}"),
    };
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(45),
        "the batch took {elapsed:?}; the model is deliberating on a lookup"
    );
    let entries: Vec<serde_json::Value> = serde_json::from_str(answer.trim())
        .unwrap_or_else(|err| panic!("the reply was not the JSON asked for: {err}\n{answer}"));
    assert_eq!(entries.len(), 27, "one entry per word, none invented");
}
