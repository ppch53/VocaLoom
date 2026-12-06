use super::*;

fn tempdir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "openless-diagnostic-{name}-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn record(id: &str) -> DiagnosticRecord {
    DiagnosticRecord::Dictation(Box::new(DictationRecord {
        base: DiagnosticBase {
            kind: DiagnosticKind::Dictation,
            id: id.into(),
            timestamp: "2026-12-06T13:16:46.917Z".into(),
            platform: "macos".into(),
        },
        source: Some("desktop".into()),
        asr_raw: Some(format!("raw-{id}")),
        ..Default::default()
    }))
}

fn lines(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("diagnostic-logs.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

#[test]
fn append_writes_one_json_line_and_entries_are_newest_first() {
    let dir = tempdir("append");
    let log = DiagnosticLog::new(Some(dir.clone()));
    log.append(&record("first"));
    log.append(&record("second"));
    let entries = log.entries();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["id"], "second");
    assert_eq!(entries[1]["id"], "first");
    assert_eq!(entries[0]["kind"], "dictation");
    assert_eq!(entries[0]["source"], "desktop");
    assert_eq!(entries[0]["timestamp"], "2026-12-06T13:16:46.917Z");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn missing_dir_disables_everything_and_none_dir_is_a_noop() {
    let log = DiagnosticLog::new(None);
    assert!(!log.is_enabled());
    assert_eq!(log.file_path(), None);
    log.append(&record("x"));
    assert!(log.entries().is_empty());
}

#[test]
fn rolling_eviction_by_count_keeps_the_newest_200() {
    let dir = tempdir("count");
    let log = DiagnosticLog::new(Some(dir.clone()));
    for index in 0..201 {
        log.append(&record(&format!("r{index:03}")));
    }
    let entries = log.entries();
    assert_eq!(entries.len(), MAX_RECORDS);
    assert_eq!(entries[0]["id"], "r200");
    assert_eq!(entries.last().unwrap()["id"], "r001");
    assert!(!lines(&dir).iter().any(|line| line.contains("\"r000\"")));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn rolling_eviction_by_size_keeps_the_file_under_2_mib() {
    let dir = tempdir("size");
    let log = DiagnosticLog::new(Some(dir.clone()));
    let bulky = |index: usize| {
        DiagnosticRecord::Dictation(Box::new(DictationRecord {
            base: DiagnosticBase {
                kind: DiagnosticKind::Dictation,
                id: format!("s{index}"),
                timestamp: "2026-12-06T13:16:46.917Z".into(),
                platform: "macos".into(),
            },
            polished: Some("x".repeat(60_000)),
            ..Default::default()
        }))
    };
    for index in 0..40 {
        log.append(&bulky(index));
    }
    let path = log.file_path().unwrap();
    assert!(std::fs::metadata(&path).unwrap().len() <= MAX_BYTES);
    let entries = log.entries();
    assert_eq!(entries[0]["id"], "s39");
    assert!(!entries.iter().any(|entry| entry["id"] == "s0"));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn disabled_stops_writes_immediately_and_reenable_resumes() {
    let dir = tempdir("toggle");
    let log = DiagnosticLog::new(Some(dir.clone()));
    assert!(log.is_enabled());
    log.set_enabled(false);
    assert!(!log.is_enabled());
    log.append(&record("off"));
    assert!(lines(&dir).is_empty());
    log.set_enabled(true);
    log.append(&record("on"));
    assert_eq!(lines(&dir).len(), 1);
    // A second writer on the same directory observes the same switch.
    let other = DiagnosticLog::new(Some(dir.clone()));
    other.set_enabled(false);
    assert!(!log.is_enabled());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn clear_removes_the_file_and_malformed_lines_are_skipped() {
    let dir = tempdir("clear");
    let log = DiagnosticLog::new(Some(dir.clone()));
    log.append(&record("good"));
    let path = log.file_path().unwrap();
    let mut file = OpenOptions::new().append(true).open(&path).unwrap();
    file.write_all(b"not-json\n{\"partial\":\n").unwrap();
    drop(file);
    let entries = log.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["id"], "good");
    log.clear();
    assert!(!path.exists());
    assert!(log.entries().is_empty());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn truncation_never_splits_a_redaction_label() {
    let label = "⟪密钥⟫";
    let text = format!("{}{}tail", "a".repeat(3_995), label);
    let clipped = truncate_field(&text, MAX_TEXT_CHARS);
    assert!(clipped.chars().count() <= MAX_TEXT_CHARS);
    assert!(!clipped.ends_with('⟪'));
    assert!(clipped.contains(label));
    let dangling = format!("{}{}", "b".repeat(3_998), label);
    let clipped = truncate_field(&dangling, 4_000);
    assert!(!clipped.contains('⟪'), "dangling label must be dropped: {clipped}");
    let short = "short text";
    assert_eq!(truncate_field(short, MAX_TEXT_CHARS), short);
}

#[test]
fn signal_meter_golden_vectors() {
    // 1 kHz-ish full-scale-half sine, amplitude 16384 -> ~ -9.0 dBFS average.
    let mut pcm = Vec::new();
    let frames = 50;
    for frame in 0..frames {
        for sample in 0..SignalMeter::FRAME_SAMPLES {
            let t = ((frame * SignalMeter::FRAME_SAMPLES + sample) as f64) / 16_000.0;
            let value = (16384.0 * (2.0 * std::f64::consts::PI * 1_000.0 * t).sin()) as i16;
            pcm.extend_from_slice(&value.to_le_bytes());
        }
    }
    let (avg, peak) = SignalMeter::measure(&pcm).unwrap();
    assert!((avg - -9.0).abs() < 0.11, "avg={avg}");
    assert!((peak - -9.0).abs() < 0.11, "peak={peak}");

    // All-zero input floors at -120.
    let (avg, peak) = SignalMeter::measure(&vec![0u8; SignalMeter::FRAME_SAMPLES * 2 * 4]).unwrap();
    assert_eq!(avg, -120.0);
    assert_eq!(peak, -120.0);

    // Split feeds across chunk boundaries equal one-shot measurement.
    let mut incremental = SignalMeter::default();
    for chunk in pcm.chunks(777) {
        incremental.feed(chunk);
    }
    assert_eq!(incremental.stats(), SignalMeter::measure(&pcm));

    // Less than one complete frame yields no stats.
    assert!(SignalMeter::measure(&pcm[..100]).is_none());
}

#[test]
fn three_kinds_serialize_with_exact_camel_case_keys() {
    let dictation = DictationRecord {
        base: DiagnosticBase {
            kind: DiagnosticKind::Dictation,
            id: "dict-1".into(),
            timestamp: "2026-12-06T13:16:46.917Z".into(),
            platform: "ios".into(),
        },
        source: Some("keyboardDirect".into()),
        asr_provider: Some("openai".into()),
        asr_model: Some("whisper-1".into()),
        llm_provider: Some("openai".into()),
        llm_model: Some("gpt-5".into()),
        style: Some("builtin.polish".into()),
        duration_ms: Some(1_250),
        avg_rms_db: Some(-21.4),
        peak_rms_db: Some(-9.8),
        context: Some(DiagnosticContext {
            cursor_before: Some("before".into()),
            cursor_after: Some("after".into()),
            cursor_skipped_reason: None,
            window_raw_chars: Some(2_000),
            window_visible: Some("visible".into()),
            clipboard: Some("call ⟪电话号码⟫ about ⟪验证码⟫".into()),
            clipboard_item_count: Some(2),
            dictionary_count: Some(7),
        }),
        asr_raw: Some("raw transcript".into()),
        polished: Some("polished transcript".into()),
        fallback_or_error: Some("polishFailed".into()),
    };
    let value: serde_json::Value =
        serde_json::from_str(&DiagnosticRecord::Dictation(Box::new(dictation)).to_json().unwrap()).unwrap();
    let mut keys = value.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    keys.sort();
    assert_eq!(
        keys,
        vec![
            "asrModel",
            "asrProvider",
            "asrRaw",
            "avgRmsDb",
            "context",
            "durationMs",
            "fallbackOrError",
            "id",
            "kind",
            "llmModel",
            "llmProvider",
            "peakRmsDb",
            "platform",
            "polished",
            "source",
            "style",
            "timestamp",
        ]
    );
    let mut context_keys = value["context"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect::<Vec<_>>();
    context_keys.sort();
    assert_eq!(
        context_keys,
        vec![
            "clipboard",
            "clipboardItemCount",
            "cursorAfter",
            "cursorBefore",
            "dictionaryCount",
            "windowRawChars",
            "windowVisible",
        ]
    );

    let edit = ReturnEditRecord {
        base: DiagnosticBase {
            kind: DiagnosticKind::ReturnEdit,
            id: "edit-1".into(),
            timestamp: "2026-12-06T13:16:46.917Z".into(),
            platform: "macos".into(),
        },
        before: Some("use Vocalum".into()),
        after: Some("use VocaLoom".into()),
        diff_summary: Some("\"Vocalum\" → \"VocaLoom\"".into()),
        skipped_reason: None,
    };
    let value: serde_json::Value =
        serde_json::from_str(&DiagnosticRecord::ReturnEdit(edit).to_json().unwrap()).unwrap();
    let mut keys = value.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    keys.sort();
    assert_eq!(
        keys,
        vec!["after", "before", "diffSummary", "id", "kind", "platform", "timestamp"]
    );

    let decision = DecisionRecord {
        base: DiagnosticBase {
            kind: DiagnosticKind::Decision,
            id: "dec-1".into(),
            timestamp: "2026-12-06T13:16:46.917Z".into(),
            platform: "macos".into(),
        },
        provider: Some("openai".into()),
        model: Some("gpt-5".into()),
        input_summary: Some("\"Vocalum\" → \"VocaLoom\"".into()),
        raw_output: Some("{\"route\":\"permanent\"}".into()),
        accepted_terms: Some(vec!["VocaLoom".into()]),
        rejected_reason: None,
        latency_ms: Some(321),
        error: None,
    };
    let value: serde_json::Value =
        serde_json::from_str(&DiagnosticRecord::Decision(decision).to_json().unwrap()).unwrap();
    let mut keys = value.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    keys.sort();
    assert_eq!(
        keys,
        vec![
            "acceptedTerms",
            "id",
            "inputSummary",
            "kind",
            "latencyMs",
            "model",
            "platform",
            "provider",
            "rawOutput",
            "timestamp",
        ]
    );
}

/// The exact JSONL line is mirrored in the OpenLessShared Swift tests
/// (`DiagnosticLogTests.rustFixtureLine`) to pin cross-platform key parity.
const SWIFT_PARITY_FIXTURE: &str = concat!(
    r#"{"kind":"return_edit","id":"edit-parity","timestamp":"2026-12-06T13:16:46.917Z","#,
    r#""platform":"ios","before":"use Vocalum","after":"use VocaLoom","#,
    r#""diffSummary":"\"Vocalum\" → \"VocaLoom\"","skippedReason":null}"#,
);

#[test]
fn serialization_matches_the_swift_parity_fixture() {
    // The fixture asserts exact key order on the Rust side; Swift decodes the
    // same line and verifies every field value.
    let record = ReturnEditRecord {
        base: DiagnosticBase {
            kind: DiagnosticKind::ReturnEdit,
            id: "edit-parity".into(),
            timestamp: "2026-12-06T13:16:46.917Z".into(),
            platform: "ios".into(),
        },
        before: Some("use Vocalum".into()),
        after: Some("use VocaLoom".into()),
        diff_summary: Some("\"Vocalum\" → \"VocaLoom\"".into()),
        skipped_reason: None,
    };
    assert_eq!(
        DiagnosticRecord::ReturnEdit(record).to_json().unwrap(),
        // Option fields serialize as omitted, not null.
        SWIFT_PARITY_FIXTURE.replace(",\"skippedReason\":null", "")
    );
}
