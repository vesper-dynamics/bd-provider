//! Unprivileged callers can validate a profile without creating local state.
use bd_provider::settings::Profile;

#[test]
fn caller_retains_control_of_external_routing() {
    let profile = br#"{"default":"cloud","providers":{"cloud":{
        "model":"demo","url":"https://example.org/v1"
    }}}"#;

    assert!(Profile::from_json(profile, false).is_err());
    assert!(
        Profile::from_json(profile, true)
            .unwrap()
            .primary
            .external()
    );
    assert!(Profile::from_json(&vec![b' '; 65537], true).is_err());
}

#[test]
fn operation_limits_survive_edits_and_stay_on_loopback() {
    use bd_provider::settings::Operation;
    let raw = br#"{"default":"local","providers":{"local":{
        "model":"demo","url":"http://127.0.0.1:11434/v1",
        "operations":{"plan":{"output_tokens":768,"reasoning_effort":"low"}}
    }}}"#;
    let mut profile = Profile::from_json(raw, true).unwrap();
    profile.set_field(false, "output_tokens", "1024").unwrap();
    assert!(
        profile
            .set_field(false, "url", "https://example.org/v1")
            .is_err()
    );
    assert!(!profile.primary.external());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("local.json");
    profile.save(&path).unwrap();
    let primary = Profile::load(Some(&path), false).unwrap().primary;
    assert_eq!(primary.budget.output_tokens, 1024);
    let effective = primary.for_operation(Operation::Plan);
    assert_eq!(effective.budget.output_tokens, 768);
    assert_eq!(effective.budget.reasoning_effort.unwrap().as_str(), "low");
}

#[test]
fn worker_diagnostic_grant_is_explicit_and_destination_scoped() {
    let input =
        br#"{"default":"p","providers":{"p":{"url":"http://127.0.0.1:11434/v1","model":"a"}},
      "evidence_worker":{"url":"http://127.0.0.1:18974/v1","model":"b","diagnostics":true}}"#;
    let mut profile = Profile::from_json(input, false).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("worker.json");
    profile.save(&file).unwrap();
    let saved = Profile::load(Some(&file), false).unwrap();
    assert!(saved.worker.unwrap().diagnostics);

    let mut invalid: serde_json::Value = serde_json::from_slice(input).unwrap();
    invalid["evidence_worker"]["diagnostics"] = serde_json::json!("yes");
    assert!(Profile::from_json(&serde_json::to_vec(&invalid).unwrap(), false).is_err());
    invalid["evidence_worker"]["diagnostics"] = serde_json::json!(false);
    invalid["providers"]["p"]["diagnostics"] = serde_json::json!(true);
    assert!(Profile::from_json(&serde_json::to_vec(&invalid).unwrap(), false).is_err());

    profile.set_field(true, "output_tokens", "512").unwrap();
    assert!(profile.worker.as_ref().unwrap().diagnostics);
    profile.set_field(true, "model", "other").unwrap();
    assert!(!profile.worker.unwrap().diagnostics);
    let mut profile = Profile::from_json(input, false).unwrap();
    profile
        .set_field(true, "url", "http://127.0.0.1:11333/v1")
        .unwrap();
    assert!(!profile.worker.unwrap().diagnostics);
}
