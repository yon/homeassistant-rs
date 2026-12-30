use super::create_test_state;
use crate::{create_router, websocket, AppState};
use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
};
use ha_config::CoreConfig;
use serde_json::{json, Value};
use std::{fs, sync::Arc};
use tokio::sync::mpsc;
use tower::ServiceExt;

const PRIVATE_KEYS: [&str; 6] = [
    "allowlist_external_dirs",
    "allowlist_external_urls",
    "whitelist_external_dirs",
    "internal_url",
    "external_url",
    "auth_providers",
];
const SCALAR_DIR: &str = "/tmp/config-privacy-scalar-dir";
const SCALAR_URL: &str = "https://allow-scalar.invalid/private";
const LIST_DIR: &str = "/tmp/config-privacy-list-dir";
const LIST_URL: &str = "https://allow-list.invalid/private";
const INTERNAL_URL: &str = "http://internal-config.invalid/private";
const EXTERNAL_URL: &str = "https://external-config.invalid/private";
const PROVIDER_SECRET: &str = "synthetic-config-provider-password";

#[derive(Clone, Copy, Debug)]
enum AllowlistShape {
    Scalar,
    List,
}

impl AllowlistShape {
    const CASES: [Self; 2] = [Self::Scalar, Self::List];

    fn checked_config(self) -> CoreConfig {
        // Invented values for the prototype privacy boundary. No household data is used.
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            directory.path().join("secrets.yaml"),
            format!(
                "directory: {SCALAR_DIR}\ninternal: {INTERNAL_URL}\npassword: {PROVIDER_SECRET}\n"
            ),
        )
        .unwrap();
        // Defaults exercise !env_var resolution without changing the test process environment.
        let (dirs, urls, checked_dirs, checked_urls) = match self {
            Self::List => (
                format!("[!env_var HA_TEST_CONFIG_PRIVACY_LIST_DIR {LIST_DIR}, !secret directory]"),
                format!("[{LIST_URL}, !env_var HA_TEST_CONFIG_PRIVACY_SCALAR_URL {SCALAR_URL}]"),
                vec![LIST_DIR, SCALAR_DIR],
                vec![LIST_URL, SCALAR_URL],
            ),
            Self::Scalar => (
                "!secret directory".to_owned(),
                format!("!env_var HA_TEST_CONFIG_PRIVACY_SCALAR_URL {SCALAR_URL}"),
                vec![SCALAR_DIR],
                vec![SCALAR_URL],
            ),
        };
        fs::write(
            directory.path().join("configuration.yaml"),
            format!(
                "\
homeassistant:
  name: Test Home
  latitude: 12.5
  longitude: -42.5
  elevation: 123
  radius: '42'
  time_zone: America/New_York
  currency: USD
  country: US
  language: en-US
  unit_system: us_customary
  allowlist_external_dirs: {dirs}
  allowlist_external_urls: {urls}
  internal_url: !secret internal
  external_url: !env_var HA_TEST_CONFIG_PRIVACY_EXTERNAL_URL {EXTERNAL_URL}
  auth_providers:
    - type: legacy_api_password
      api_password: !secret password
"
            ),
        )
        .unwrap();
        let config = CoreConfig::load(directory.path()).unwrap();
        assert_eq!(config.allowlist_external_dirs, checked_dirs);
        assert_eq!(config.allowlist_external_urls, checked_urls);
        assert_eq!(config.internal_url.as_deref(), Some(INTERNAL_URL));
        assert_eq!(config.external_url.as_deref(), Some(EXTERNAL_URL));
        assert_eq!(config.auth_providers.len(), 1);
        assert_eq!(
            config.auth_providers[0]["api_password"].as_str(),
            Some(PROVIDER_SECRET)
        );
        config
    }

    fn app_state(self) -> AppState {
        let mut state = create_test_state();
        state.config = Arc::new(self.checked_config());
        state.components = Arc::new(vec!["api".to_owned()]);
        state
    }
}

fn check_public_view(
    shape: AllowlistShape,
    response: &Value,
    transport: bool,
    violations: &mut Vec<String>,
) {
    let response = response.as_object().expect("expected a config object");
    // The same exact public settings must reach all callers. Debug is existing wire metadata.
    let mut public = json!({
        "components": ["api"],
        "config_dir": "/config",
        "config_source": "yaml",
        "country": "US",
        "currency": "USD",
        "elevation": 123,
        "language": "en-US",
        "latitude": 12.5,
        "location_name": "Test Home",
        "longitude": -42.5,
        "radius": 42,
        "recovery_mode": false,
        "safe_mode": false,
        "state": "RUNNING",
        "time_zone": "America/New_York",
        "unit_system": {
            "accumulated_precipitation": "in", "area": "ft²", "length": "mi",
            "mass": "lb", "pressure": "psi", "temperature": "°F",
            "volume": "gal", "wind_speed": "mph"
        },
        "version": env!("CARGO_PKG_VERSION"),
    });
    if transport || response.contains_key("debug") {
        public["debug"] = json!(false);
    }
    let public = public.as_object().unwrap();
    for (key, expected) in public {
        if response.get(key) != Some(expected) {
            violations.push(format!("{shape:?}: wrong or missing public field {key}"));
        }
    }
    for key in PRIVATE_KEYS {
        if response.contains_key(key) {
            violations.push(format!("{shape:?}: private key present: {key}"));
        }
    }
    for key in response.keys() {
        if !public.contains_key(key) && !PRIVATE_KEYS.contains(&key.as_str()) {
            violations.push(format!("{shape:?}: unexpected config field"));
        }
    }
    // Check the whole object so moving a value under another key cannot hide a leak.
    let serialized = serde_json::to_string(response).unwrap();
    for (label, sample) in [
        ("scalar path", SCALAR_DIR),
        ("scalar URL", SCALAR_URL),
        ("list path", LIST_DIR),
        ("list URL", LIST_URL),
        ("internal URL", INTERNAL_URL),
        ("external URL", EXTERNAL_URL),
        ("provider secret", PROVIDER_SECRET),
    ] {
        if serialized.contains(sample) {
            violations.push(format!("{shape:?}: private value present: {label}"));
        }
    }
}

#[tokio::test]
async fn rest_config_returns_only_public_settings() {
    let mut violations = Vec::new();
    for shape in AllowlistShape::CASES {
        let request = Request::builder()
            .uri("/api/config")
            .body(Body::empty())
            .unwrap();
        let response = create_router(shape.app_state())
            .oneshot(request)
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), 4096).await.unwrap();
        check_public_view(
            shape,
            &serde_json::from_slice(&body).unwrap(),
            true,
            &mut violations,
        );
    }
    assert!(violations.is_empty(), "{violations:#?}");
}

#[tokio::test]
async fn dispatched_websocket_config_returns_only_public_settings() {
    let mut violations = Vec::new();
    for shape in AllowlistShape::CASES {
        let connection = Arc::new(websocket::ActiveConnection::new(shape.app_state(), None));
        let (tx, mut rx) = mpsc::channel(1);
        websocket::handle_message(&connection, r#"{"id":1,"type":"get_config"}"#, &tx)
            .await
            .unwrap();
        let reply = serde_json::to_value(rx.try_recv().unwrap()).unwrap();
        assert_eq!(reply["id"], 1);
        assert_eq!(reply["type"], "result");
        assert_eq!(reply["success"], true);
        check_public_view(shape, &reply["result"], true, &mut violations);
    }
    assert!(violations.is_empty(), "{violations:#?}");
}

#[test]
fn core_config_api_response_returns_only_public_settings() {
    let mut violations = Vec::new();
    for shape in AllowlistShape::CASES {
        let config = shape.checked_config();
        let response = config.to_api_response(env!("CARGO_PKG_VERSION"), &["api".to_owned()]);
        check_public_view(shape, &response, false, &mut violations);
    }
    assert!(violations.is_empty(), "{violations:#?}");
}
