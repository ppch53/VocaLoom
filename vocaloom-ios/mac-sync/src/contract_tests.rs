use crate::{
    merge::{Envelope, merge},
    r2::Config,
};
use serde_json::Value;
use std::collections::BTreeMap;

#[test]
fn shared_vectors() {
    let f: Value = serde_json::from_str(include_str!("../../fixtures/contracts.json")).unwrap();
    let rows = |key: &str| serde_json::from_value(f["merge"][key].clone()).unwrap();
    let base = Envelope {
        items: rows("base"),
        ..Envelope::default()
    };
    let remote = Envelope {
        items: rows("remote"),
        ..Envelope::default()
    };
    let result = merge(&base, &rows("local"), &remote, "phone", true).unwrap();
    assert_eq!(result.items, rows("expected"));
    let cfg = Config {
        endpoint: "https://unit.r2.cloudflarestorage.com".into(),
        bucket: "words".into(),
        prefix: "vocaloom/sync/v2".into(),
        direct: true,
        access_key: "EXAMPLE".into(),
        secret: "example-not-a-secret".into(),
    };
    let h = cfg
        .headers(
            &cfg.url("dictionary.json").unwrap(),
            "PUT",
            b"{}",
            BTreeMap::from([("if-none-match".into(), "*".into())]),
            "20261121T040000Z",
        )
        .unwrap();
    assert_eq!(h["authorization"], f["sigv4"]["authorization"]);
}
