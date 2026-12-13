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
    let llm = match Llm::from_env(&model, station_pipeline::DEFAULT_LLM_MAX_TOKENS) {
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
    let llm = match Llm::from_env(&model, station_pipeline::DEFAULT_LLM_MAX_TOKENS) {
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

/// A drive transcript is English narration around traditional Chinese. Before
/// the fix, the English-only chunk made the model answer
/// `contains_chinese: false`, which the repair path read as a truncated reply
/// and halved until the whole paste failed. The chunk is now skipped and the
/// traditional sentences survive with their original characters.
#[tokio::test]
#[ignore = "live: needs the OpenCode Go key; run with `just live-test`"]
async fn a_mixed_paste_skips_an_english_chunk_and_keeps_traditional_chinese() {
    use station_pipeline::{SliceOutcome, slice_and_dice};

    let model = match std::env::var("STATION_LIVE_MODEL") {
        Ok(model) => model,
        Err(_) => panic!("STATION_LIVE_MODEL must name the model the chart deploys"),
    };
    let llm = match Llm::from_env(&model, station_pipeline::DEFAULT_LLM_MAX_TOKENS) {
        Ok(llm) => llm,
        Err(err) => panic!("no gateway key in OPENCODE_API_KEY: {err}"),
    };

    let traditional = include_str!("fixtures/traditional.txt").trim();
    // Longer than one slice chunk, so the first chunk is English-only.
    let english = "word ".repeat(600);
    let text = format!("{english}\n{traditional}");
    let SliceOutcome::Chinese(dump) = slice_and_dice(&llm, &text)
        .await
        .unwrap_or_else(|err| panic!("the mixed paste should slice: {err}"))
    else {
        panic!("the fixture is Chinese");
    };

    let joined: String = dump.sentences.iter().map(|s| s.text.as_str()).collect();
    assert!(
        !joined.contains("word"),
        "English narration was indexed: {joined:?}"
    );
    for line in traditional.lines() {
        assert!(joined.contains(line), "lost {line:?} from {joined:?}");
    }
    for sentence in &dump.sentences {
        for word in &sentence.words {
            assert!(
                sentence.text.contains(word.as_str()),
                "{word:?} is not in {:?}; the reply changed script",
                sentence.text
            );
        }
    }
}

/// A paste of distinct lines, each one sentence, no punctuation inside.
fn a_chinese_paste(lines: usize) -> String {
    (1..=lines)
        .map(|n| format!("這是第{n}個句子今天天氣很好"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Measures the growth the chunk budget is built on. The chunk size assumes
/// ~3.25 output tokens per input character; this prints the live ratio and
/// fails if it has moved far enough to make that budget unsafe.
#[tokio::test]
#[ignore = "live: needs the OpenCode Go key; run with `just live-test`"]
async fn a_slice_reply_grows_at_the_rate_the_chunk_budget_assumes() {
    use rig_core::completion::CompletionRequest;
    use rig_core::providers::opencode;
    use station_pipeline::prompts;

    let model = match std::env::var("STATION_LIVE_MODEL") {
        Ok(model) => model,
        Err(_) => panic!("STATION_LIVE_MODEL must name the model the chart deploys"),
    };
    let client = match opencode::go_from_env() {
        Ok(client) => client,
        Err(err) => panic!("no gateway key in OPENCODE_API_KEY: {err}"),
    };

    for lines in [32usize, 64, 128] {
        let text = a_chinese_paste(lines);
        let chars = text.chars().count();
        let model = client.chat(&model);
        let mut request = CompletionRequest::new(&text)
            .preamble(prompts::slice_and_dice(station_pipeline::Script::Any))
            .temperature(0.0)
            .max_tokens(station_pipeline::DEFAULT_LLM_MAX_TOKENS)
            .additional_params(serde_json::json!({ "reasoning_effort": "none" }));
        request.options.cache_key = Some(uuid::Uuid::new_v4().to_string());
        let response = model
            .call(request)
            .await
            .unwrap_or_else(|err| panic!("the measurement call failed: {err}"));
        let output = response.usage.output_tokens.unwrap_or(0);
        let ratio = output as f64 / chars as f64;
        eprintln!("lines={lines} chars={chars} output_tokens={output} ratio={ratio:.2}");
        assert!(
            ratio <= 4.0,
            "output grew to {ratio:.2} tokens per character on {chars} characters; \
             the chunk budget's 3.25 is no longer a safe estimate"
        );
    }
}

/// The failing paste was 3,170 characters, which is two chunks at the budget.
/// The replies must merge into the original sentences, in order.
#[tokio::test]
#[ignore = "live: needs the OpenCode Go key; run with `just live-test`"]
async fn a_paste_longer_than_one_chunk_is_sliced_and_merged() {
    use station_pipeline::{SliceOutcome, slice_and_dice};

    let model = match std::env::var("STATION_LIVE_MODEL") {
        Ok(model) => model,
        Err(_) => panic!("STATION_LIVE_MODEL must name the model the chart deploys"),
    };
    let llm = match Llm::from_env(&model, station_pipeline::DEFAULT_LLM_MAX_TOKENS) {
        Ok(llm) => llm,
        Err(err) => panic!("no gateway key in OPENCODE_API_KEY: {err}"),
    };

    let text = a_chinese_paste(220);
    let SliceOutcome::Chinese(dump) = slice_and_dice(&llm, &text)
        .await
        .unwrap_or_else(|err| panic!("the chunked paste should slice: {err}"))
    else {
        panic!("the generated paste is Chinese");
    };
    let expected: Vec<&str> = text.lines().collect();
    let actual: Vec<&str> = dump.sentences.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(actual, expected, "chunk order and content are preserved");
}

/// A deliberately tiny output cap makes the model truncate. The repair path
/// must keep the complete sentence objects, discard the partial one, and ask
/// again for the uncovered tail until the whole paste is there.
#[tokio::test]
#[ignore = "live: needs the OpenCode Go key; run with `just live-test`"]
async fn a_truncated_slice_is_repaired_and_the_tail_reasked() {
    use station_pipeline::{SliceOutcome, slice_and_dice};

    let model = match std::env::var("STATION_LIVE_MODEL") {
        Ok(model) => model,
        Err(_) => panic!("STATION_LIVE_MODEL must name the model the chart deploys"),
    };
    // Enough for roughly half of this text, so the first reply is cut off
    // mid-object and the remainder needs a second call.
    let llm = match Llm::from_env(&model, 3_000) {
        Ok(llm) => llm,
        Err(err) => panic!("no gateway key in OPENCODE_API_KEY: {err}"),
    };

    let text = a_chinese_paste(120);
    let SliceOutcome::Chinese(dump) = slice_and_dice(&llm, &text)
        .await
        .unwrap_or_else(|err| panic!("the repaired paste should slice: {err}"))
    else {
        panic!("the generated paste is Chinese");
    };
    let expected: Vec<&str> = text.lines().collect();
    let actual: Vec<&str> = dump.sentences.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(actual, expected, "repair loses no sentence and keeps order");
}
