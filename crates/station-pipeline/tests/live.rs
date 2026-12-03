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
