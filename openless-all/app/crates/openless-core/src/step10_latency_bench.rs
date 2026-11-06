//! Opt-in network measurement; never runs in the ordinary unit suite.
//! Uses the production prompt/body builder, pooled client and SSE parser.
use super::*;
use std::{fs::OpenOptions, io::Write, time::Instant};

#[tokio::test]
#[ignore = "requires explicit Step 10 benchmark credentials and corpus"]
async fn bench_step10_polish_latency() {
    let get = |name| std::env::var(name).expect(name);
    let config = OpenAICompatibleConfig::new(
        "custom_responses",
        "Step 10 isolated benchmark",
        get("OPENLESS_AB_BASE_URL"),
        get("OPENLESS_AB_API_KEY"),
        get("OPENLESS_AB_MODEL"),
    );
    assert_eq!(config.model, "gpt-6-luna", "preserve the selected model");
    let use_proxy = std::env::var("OPENLESS_LATENCY_PROXY").map_or(true, |v| v == "1");
    crate::net::set_use_system_proxy(use_proxy);
    let proxy_provider = OpenAICompatibleLLMProvider::new(config.clone());
    crate::net::set_use_system_proxy(false);
    let direct_provider = OpenAICompatibleLLMProvider::new(config.clone());
    crate::net::set_use_system_proxy(use_proxy);
    let mut chat_config = config;
    chat_config.protocol.format = LlmRequestFormat::ChatCompletions;
    let chat_provider = OpenAICompatibleLLMProvider::new(chat_config);
    crate::net::set_use_system_proxy(use_proxy);
    let variants: Vec<String> = std::env::var("OPENLESS_LATENCY_VARIANTS")
        .unwrap_or_else(|_| "low,low+cache,none+cache".into())
        .split(',')
        .map(str::to_string)
        .collect();
    assert!(variants.iter().all(|v| matches!(
        v.as_str(),
        "low" | "none" | "low+cache" | "none+cache" | "direct:low" | "direct:none" | "chat:low"
    )));
    let corpus: Vec<Value> =
        serde_json::from_slice(&std::fs::read(get("OPENLESS_AB_TRANSCRIPTS")).unwrap()).unwrap();
    let mut output = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(get("OPENLESS_LATENCY_RESULTS"))
        .unwrap();
    let mut pack = crate::style_packs::builtin_style_pack_for_mode(PolishMode::Structured);
    let with_boundary = std::env::var("OPENLESS_LATENCY_WITH_BOUNDARY").map_or(true, |v| v != "0");
    if with_boundary {
        pack.prompt.push_str("\n\n");
        pack.prompt
            .push_str(crate::prompts::polish_output_boundary());
    }
    let hotwords: Vec<String> = [
        "语音输入",
        "语音识别",
        "Codex",
        "CI",
        "PR",
        "beta",
        "Typeless",
        "VS Code",
        "Cursor",
        "New API",
        "issue",
        "优先级",
        "网关",
        "api.ppch.qzz.io",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    let rounds: usize = get("OPENLESS_LATENCY_ROUNDS").parse().unwrap();
    let mut failures = 0;
    for round in 0..rounds {
        for (index, entry) in corpus.iter().enumerate() {
            let raw = entry["text"].as_str().unwrap();
            let prior: Vec<(String, String)> = entry["prior"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| (p[0].as_str().unwrap().into(), p[1].as_str().unwrap().into()))
                .collect();
            let (system, user) = crate::prompt_compose::compose_polish_prompts_for_input(
                raw,
                PolishMode::Structured,
                &hotwords,
                &pack.prompt,
                &[],
                ChineseScriptPreference::Auto,
                OutputLanguagePreference::Auto,
                None,
                None,
                None,
                !prior.is_empty(),
                false,
            );
            let messages = build_polish_history_messages(&system, &prior, &user);
            let order = (0..variants.len())
                .map(|offset| variants[(round + index + offset) % variants.len()].as_str());
            for variant in order {
                let direct = variant.starts_with("direct:");
                let provider = if direct {
                    &direct_provider
                } else if variant.starts_with("chat:") {
                    &chat_provider
                } else {
                    &proxy_provider
                };
                let effort = if variant.trim_start_matches("direct:").starts_with("none") {
                    "none"
                } else {
                    "low"
                };
                // Hold instruction/history bytes, model, stream and store policy fixed.
                // Each selected variant changes only its named request/routing dimension.
                let mut body = provider.chat_body(true, messages.clone());
                let format = provider.config.protocol.format;
                if format == LlmRequestFormat::ChatCompletions {
                    body.as_object_mut().unwrap().remove("reasoning");
                    body["reasoning_effort"] = json!(effort);
                    body["store"] = json!(false);
                } else {
                    body["reasoning"]["effort"] = json!(effort);
                }
                if variant.ends_with("+cache") {
                    // Preserve the complete instruction text. Cache only the
                    // shared system prefix instead of each changing utterance.
                    let text = body["input"][0]["content"].as_str().unwrap().to_string();
                    body["input"][0]["content"] = json!([{"type":"input_text","text":text,"prompt_cache_breakpoint":{"mode":"explicit"}}]);
                    body["prompt_cache_options"] = json!({"mode":"explicit"});
                }
                let started = Instant::now();
                let mut row = json!({"round":round+1,"id":entry["id"],"effort":effort,"variant":variant,"raw":raw,"prompt_chars":system.chars().count()+user.chars().count(),"protocol":format,"system_proxy":use_proxy && !direct,"output_boundary":with_boundary,"started_at":chrono::Utc::now().to_rfc3339()});
                let result = tokio::time::timeout(Duration::from_secs(40), async {
                    let url = provider
                        .config
                        .protocol
                        .format
                        .url(&provider.config.base_url)
                        .unwrap();
                    let mut response = provider
                        .authorize(provider.polish_client.post(url))
                        .header("Content-Type", "application/json")
                        .header("Accept", "text/event-stream")
                        .json(&body)
                        .send()
                        .await
                        .map_err(|_| "network")?;
                    row["http_status"] = json!(response.status().as_u16());
                    row["headers_ms"] = json!(started.elapsed().as_secs_f64() * 1000.);
                    for name in [
                        "x-request-id",
                        "x-new-api-request-id",
                        "x-oneapi-request-id",
                    ] {
                        if let Some(value) =
                            response.headers().get(name).and_then(|v| v.to_str().ok())
                        {
                            row["trace_headers"][name] = json!(value);
                        }
                    }
                    if !response.status().is_success() {
                        return Err("http_status");
                    }
                    let mut events = TextEventStream::new(format);
                    let mut metadata_buffer: Vec<u8> = Vec::new();
                    let mut text = String::new();
                    let mut first_delta = None;
                    let mut chunks = 0;
                    while !events.done {
                        let Some(chunk) = response.chunk().await.map_err(|_| "stream_network")?
                        else {
                            break;
                        };
                        chunks += 1;
                        if chunks == 1 {
                            row["first_body_ms"] = json!(started.elapsed().as_secs_f64() * 1000.);
                        }
                        // The framing/UTF-8 interpretation remains the production parser.
                        events.push(&chunk).map_err(|_| "sse_push")?;
                        metadata_buffer.extend_from_slice(&chunk);
                        while let Some(end) = metadata_buffer.windows(2).position(|v| v == b"\n\n")
                        {
                            let frame =
                                String::from_utf8(metadata_buffer.drain(..end + 2).collect())
                                    .unwrap();
                            for line in frame.lines().filter_map(|l| l.strip_prefix("data:")) {
                                if let Ok(value) = serde_json::from_str::<Value>(line.trim()) {
                                    if let Some(model) = value.get("model") {
                                        row["response_model"] = model.clone();
                                    }
                                    if value["type"] == "response.completed" {
                                        row["response_model"] = value["response"]["model"].clone();
                                        row["effective_reasoning"] =
                                            value["response"]["reasoning"].clone();
                                        row["usage"] = value["response"]["usage"].clone();
                                    }
                                }
                            }
                        }
                        while let Some(event) = events.next().map_err(|_| "sse_event")? {
                            if let StreamEvent::Text(delta) = event {
                                if !delta.is_empty() && first_delta.is_none() {
                                    first_delta = Some(started.elapsed().as_secs_f64() * 1000.);
                                }
                                text.push_str(&delta);
                            }
                        }
                    }
                    events.finish().map_err(|_| "sse_finish")?;
                    let clean = clean_polish_output(&text);
                    if clean.trim().is_empty() {
                        return Err("empty_output");
                    }
                    row["first_delta_ms"] = json!(first_delta);
                    row["output"] = json!(clean);
                    row["chunks"] = json!(chunks);
                    Ok::<(), &str>(())
                })
                .await;
                row["total_ms"] = json!(started.elapsed().as_secs_f64() * 1000.);
                match result {
                    Ok(Ok(())) => row["ok"] = json!(true),
                    other => {
                        failures += 1;
                        row["ok"] = json!(false);
                        row["error"] = json!(format!("{other:?}"));
                    }
                }
                writeln!(output, "{row}").unwrap();
                output.flush().unwrap();
                if direct && row["ok"] != true {
                    panic!("direct route unavailable; retained the first failure without repeated attempts");
                }
                println!(
                    "LATENCY round={} id={} variant={} ok={} first_delta_ms={} total_ms={}",
                    round + 1,
                    entry["id"],
                    variant,
                    row["ok"],
                    row["first_delta_ms"],
                    row["total_ms"]
                );
            }
        }
    }
    assert_eq!(failures, 0, "all attempts are retained in the result file");
}
