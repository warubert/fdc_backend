use super::{AppEnvironment, Secret, local_smtp_config, parse_cors_origins};
use std::str::FromStr;

#[test]
fn parses_supported_environments_case_insensitively() {
    assert!(matches!(
        AppEnvironment::from_str("local"),
        Ok(AppEnvironment::Local)
    ));
    assert!(matches!(
        AppEnvironment::from_str("STAGING"),
        Ok(AppEnvironment::Staging)
    ));
    assert!(matches!(
        AppEnvironment::from_str("Production"),
        Ok(AppEnvironment::Production)
    ));
}

#[test]
fn rejects_unknown_environment() {
    assert!(AppEnvironment::from_str("development").is_err());
}

#[test]
fn secret_debug_output_is_redacted() {
    let secret = Secret("do-not-log-this".to_owned());

    assert_eq!(format!("{secret:?}"), "[REDACTED]");
    assert_eq!(secret.expose(), "do-not-log-this");
}

#[test]
fn smtp_sender_configuration_is_local_only() {
    assert!(matches!(
        local_smtp_config(
            AppEnvironment::Production,
            Some("smtp.example.com".to_owned()),
            Some("587".to_owned()),
            Some("sender@example.com".to_owned()),
        ),
        Ok(None)
    ));
    assert!(matches!(
        local_smtp_config(AppEnvironment::Local, None, None, None),
        Ok(Some(config))
            if config.host == "127.0.0.1"
                && config.port == 1025
                && config.from == "fdc-local@example.test"
    ));
    assert!(local_smtp_config(AppEnvironment::Local, None, Some("0".to_owned()), None,).is_err());
}

#[test]
fn cors_origins_require_explicit_http_origins_without_wildcards() {
    assert!(matches!(
        parse_cors_origins("https://admin.example.com, http://localhost:5173"),
        Ok(origins)
            if origins == [
                "https://admin.example.com".to_owned(),
                "http://localhost:5173".to_owned()
            ]
    ));
    for invalid in [
        "*",
        "null",
        "ftp://example.com",
        "https://admin.example.com/path",
    ] {
        assert!(parse_cors_origins(invalid).is_err());
    }
    assert!(matches!(parse_cors_origins(""), Ok(origins) if origins.is_empty()));
}
