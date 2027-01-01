use super::load_automations;
use std::fs;
use tempfile::TempDir;
use tracing::Level;
use tracing_subscriber::FmtSubscriber;

// Synthetic startup config based on the existing state trigger and timed condition fixtures.
// The IDs deliberately sort in the opposite order from the YAML.
const MIXED_AUTOMATIONS: &str = r#"- id: z_first
  trigger:
    - platform: state
      entity_id: sensor.first
- id: rejected_timed
  trigger:
    - platform: state
      entity_id: sensor.timer
  condition:
    - condition: state
      entity_id: light.test
      state: "on"
      for:
        seconds: 1
  action:
    - event: test_timed_rule_ran
- id: a_last
  trigger:
    - platform: state
      entity_id: sensor.last
"#;

fn load_with_logs(dir: &TempDir) -> (Vec<super::AutomationConfig>, String) {
    let log_path = dir.path().join("startup.log");
    let subscriber = FmtSubscriber::builder()
        .with_max_level(Level::TRACE)
        .with_ansi(false)
        .without_time()
        .with_target(false)
        .with_writer(fs::File::create(&log_path).unwrap())
        .finish();

    let loaded = tracing::subscriber::with_default(subscriber, || load_automations(dir.path()));
    (loaded, fs::read_to_string(log_path).unwrap())
}

fn warnings(logs: &str) -> impl Iterator<Item = &str> {
    logs.lines()
        .filter_map(|line| line.trim_start().strip_prefix("WARN "))
}

#[test]
fn startup_keeps_valid_siblings_in_order_and_excludes_the_timed_rule() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("configuration.yaml"),
        format!("automation:\n{MIXED_AUTOMATIONS}"),
    )
    .unwrap();

    let loaded = load_automations(dir.path());
    let ids: Vec<_> = loaded.iter().map(|config| config.id.as_deref()).collect();
    assert_eq!(ids, [Some("z_first"), Some("a_last")]);
}

#[test]
fn startup_warns_at_the_original_index_of_a_timed_rule_in_an_include() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("configuration.yaml"),
        "automation: !include automations.yaml\n",
    )
    .unwrap();
    fs::write(dir.path().join("automations.yaml"), MIXED_AUTOMATIONS).unwrap();

    let (loaded, logs) = load_with_logs(&dir);
    let diagnostics: Vec<_> = warnings(&logs).collect();
    assert_eq!(diagnostics.len(), 1, "one warning for the skipped rule");
    assert!(
        diagnostics[0].contains("automation[1]") && diagnostics[0].contains("state duration"),
        "warning must name the position before filtering and the unsupported feature: {diagnostics:?}"
    );
    let ids: Vec<_> = loaded.iter().map(|config| config.id.as_deref()).collect();
    assert_eq!(ids, [Some("z_first"), Some("a_last")]);
}

#[test]
fn startup_loads_a_valid_single_mapping_without_warning() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("configuration.yaml"),
        "automation:\n  id: single_valid\n  enabled: false\n",
    )
    .unwrap();

    let (loaded, logs) = load_with_logs(&dir);
    let [only] = loaded.as_slice() else {
        panic!("startup should load the single automation");
    };
    assert_eq!(only.id.as_deref(), Some("single_valid"));
    assert!(!only.enabled);
    assert_eq!(warnings(&logs).count(), 0);
}

#[test]
fn startup_rejects_a_malformed_only_rule_with_an_index_and_no_secret_in_logs() {
    const SENTINEL: &str = "SYNTHETIC_PRIVATE_ENABLED_VALUE";
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("configuration.yaml"),
        "automation:\n  id: malformed_only\n  enabled: !secret invalid_enabled\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("secrets.yaml"),
        format!("invalid_enabled: {SENTINEL}\n"),
    )
    .unwrap();

    let (loaded, logs) = load_with_logs(&dir);
    assert!(loaded.is_empty(), "the malformed rule must not be loaded");
    assert!(
        !logs.contains(SENTINEL),
        "startup logged the substituted value"
    );
    let diagnostics: Vec<_> = warnings(&logs).collect();
    assert_eq!(diagnostics.len(), 1, "one warning even if nothing loads");
    assert!(
        diagnostics[0].contains("automation[0]"),
        "warning must locate a rejected single mapping as the first entry"
    );
}

#[test]
fn startup_rejects_a_bad_environment_default_without_logging_its_value_at_trace() {
    const NAME: &str = "HA_SYNTHETIC_AUTOMATION_TEST_MISSING_ENABLED";
    const DEFAULT: &str = "SYNTHETIC_PRIVATE_ENABLED_DEFAULT";
    assert!(
        std::env::var_os(NAME).is_none(),
        "this fixture needs a missing setting"
    );
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("configuration.yaml"),
        format!("automation:\n  id: malformed_only\n  enabled: !env_var {NAME} {DEFAULT}\n"),
    )
    .unwrap();

    let (loaded, logs) = load_with_logs(&dir);
    assert!(loaded.is_empty(), "the malformed rule must not be loaded");
    let diagnostics: Vec<_> = warnings(&logs).collect();
    let [diagnostic] = diagnostics.as_slice() else {
        panic!("expected one warning for the rejected rule");
    };
    assert!(diagnostic.contains("automation[0]") && diagnostic.contains("invalid"));
    assert!(
        !logs.contains(DEFAULT),
        "startup logged the fallback setting"
    );
}
