#![cfg(not(feature = "python"))]

use std::fs;
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use tempfile::TempDir;

fn run_startup(yaml: &str, secrets: Option<&str>, env: &[(&str, &str)]) -> Output {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("configuration.yaml"), yaml).unwrap();
    if let Some(secrets) = secrets {
        fs::write(dir.path().join("secrets.yaml"), secrets).unwrap();
    }

    let mut child = Command::new(env!("CARGO_BIN_EXE_homeassistant"))
        .current_dir(dir.path())
        .env_clear()
        .env("HOME", dir.path())
        .env("HA_CONFIG_DIR", dir.path())
        // Prevent listening if a regression lets invalid config reach the API.
        .env("HA_PORT", "not-a-port")
        .envs(env.iter().copied())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(10);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            child.kill().expect("kill startup test process");
            child.wait().expect("reap startup test process");
            panic!("invalid configuration did not stop startup before the deadline");
        }
        thread::sleep(Duration::from_millis(10));
    }
    child.wait_with_output().unwrap()
}

fn assert_private_radius_error(output: Output, marker: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        !stderr.contains(marker) && !stdout.contains(marker),
        "startup exposed the resolved radius value"
    );
    assert!(
        stderr.contains("homeassistant.radius"),
        "missing radius field in the startup error"
    );
    assert!(
        stderr.contains("integer"),
        "missing expected radius type in the startup error"
    );
}

#[test]
fn invalid_secret_radius_reports_the_field_without_the_resolved_value() {
    let marker = "SYNTHETIC_PRIVATE_SECRET_RADIUS";
    let output = run_startup(
        "homeassistant:\n  radius: !secret test_radius\n",
        Some(&format!("test_radius: {marker}\n")),
        &[],
    );
    assert_private_radius_error(output, marker);
}

#[test]
fn invalid_environment_radius_reports_the_field_without_the_resolved_value() {
    let marker = "SYNTHETIC_PRIVATE_ENV_RADIUS";
    let output = run_startup(
        "homeassistant:\n  radius: !env_var HA_TEST_RADIUS\n",
        None,
        &[("HA_TEST_RADIUS", marker)],
    );
    assert_private_radius_error(output, marker);
}
