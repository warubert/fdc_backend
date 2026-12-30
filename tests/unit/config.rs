use super::{
    AppEnvironment, ConfigError, DEFAULT_AUTH_RATE_LIMIT_PER_MINUTE,
    DEFAULT_STORE_READ_RATE_LIMIT_PER_MINUTE, DEFAULT_STORE_WRITE_RATE_LIMIT_PER_MINUTE, IpNetwork,
    Secret, SuperFreteVariables, local_smtp_config, parse_admin_app_url, parse_auth_rate_limit,
    parse_cors_origins, parse_store_rate_limit, parse_superfrete, parse_trusted_proxies,
    validate_secrets,
};
use std::{net::IpAddr, str::FromStr};

const JWT: &str = "jwt-signing-secret-that-is-long-enough-000";
const RATE: &str = "rate-limit-secret-that-is-long-enough-0000";
const READY: &str = "readiness-token-that-is-long-enough-000000";

fn ip(value: &str) -> IpAddr {
    value
        .parse()
        .unwrap_or_else(|error| panic!("test IP must parse: {error}"))
}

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

#[test]
fn valid_secrets_are_accepted_in_every_environment() {
    for environment in [
        AppEnvironment::Local,
        AppEnvironment::Staging,
        AppEnvironment::Production,
    ] {
        assert!(validate_secrets(environment, JWT, RATE, Some(READY)).is_ok());
    }
    assert!(validate_secrets(AppEnvironment::Local, JWT, RATE, None).is_ok());
}

#[test]
fn example_secrets_are_rejected_outside_local() {
    let example_jwt = "replace-this-local-signing-secret-with-at-least-32-bytes";
    let example_rate = "replace-this-local-rate-limit-secret-with-at-least-32-bytes";
    let example_ready = "replace-this-local-readiness-token-with-at-least-32-bytes";
    assert!(validate_secrets(AppEnvironment::Local, example_jwt, example_rate, None).is_ok());
    for environment in [AppEnvironment::Staging, AppEnvironment::Production] {
        assert!(matches!(
            validate_secrets(environment, example_jwt, RATE, Some(READY)),
            Err(ConfigError::ExampleSecret("JWT_SECRET"))
        ));
        assert!(matches!(
            validate_secrets(environment, JWT, example_rate, Some(READY)),
            Err(ConfigError::ExampleSecret("RATE_LIMIT_SECRET"))
        ));
        assert!(matches!(
            validate_secrets(environment, JWT, RATE, Some(example_ready)),
            Err(ConfigError::ExampleSecret("HEALTH_READY_TOKEN"))
        ));
    }
}

#[test]
fn rate_limit_secret_must_be_long_and_distinct_from_jwt_secret() {
    assert!(matches!(
        validate_secrets(AppEnvironment::Local, JWT, "short", None),
        Err(ConfigError::InvalidRateLimitSecret)
    ));
    assert!(matches!(
        validate_secrets(AppEnvironment::Local, JWT, JWT, None),
        Err(ConfigError::InvalidRateLimitSecret)
    ));
    assert!(matches!(
        validate_secrets(AppEnvironment::Local, "short", RATE, None),
        Err(ConfigError::InvalidJwtSecret)
    ));
}

#[test]
fn readiness_token_is_required_outside_local_and_must_be_long() {
    for environment in [AppEnvironment::Staging, AppEnvironment::Production] {
        assert!(matches!(
            validate_secrets(environment, JWT, RATE, None),
            Err(ConfigError::InvalidHealthReadyToken)
        ));
    }
    assert!(matches!(
        validate_secrets(AppEnvironment::Local, JWT, RATE, Some("short")),
        Err(ConfigError::InvalidHealthReadyToken)
    ));
}

#[test]
fn trusted_proxies_accept_addresses_and_cidr_blocks() {
    let proxies = parse_trusted_proxies(" 10.0.0.0/8, 192.168.1.10 ,2001:db8::/32 ")
        .unwrap_or_else(|error| panic!("valid proxies must parse: {error}"));
    assert_eq!(proxies.len(), 3);
    let contains = |value: &str| proxies.iter().any(|proxy| proxy.contains(ip(value)));
    assert!(contains("10.200.3.4"));
    assert!(contains("192.168.1.10"));
    assert!(!contains("192.168.1.11"));
    assert!(contains("2001:db8::1"));
    assert!(!contains("2001:db9::1"));
    assert!(!contains("11.0.0.1"));
    assert!(
        contains("::ffff:10.1.2.3"),
        "IPv4-mapped IPv6 peers are canonicalized"
    );
    assert!(matches!(parse_trusted_proxies(""), Ok(proxies) if proxies.is_empty()));
}

#[test]
fn trusted_proxies_reject_invalid_entries() {
    for invalid in [
        "10.0.0.0/33",
        "2001:db8::/129",
        "not-an-ip",
        "10.0.0.0/",
        "/8",
        "0.0.0.0/0",
    ] {
        assert!(
            matches!(
                parse_trusted_proxies(invalid),
                Err(ConfigError::InvalidTrustedProxy)
            ),
            "{invalid}"
        );
    }
    let single = IpNetwork::from_str("::1").unwrap_or_else(|error| panic!("{error}"));
    assert!(single.contains(ip("::1")));
}

#[test]
fn auth_rate_limit_defaults_to_thirty_when_absent_or_empty() {
    assert_eq!(DEFAULT_AUTH_RATE_LIMIT_PER_MINUTE, 30);
    for environment in [
        AppEnvironment::Local,
        AppEnvironment::Staging,
        AppEnvironment::Production,
    ] {
        assert!(matches!(parse_auth_rate_limit(environment, None), Ok(30)));
        assert!(matches!(
            parse_auth_rate_limit(environment, Some("")),
            Ok(30)
        ));
        assert!(matches!(
            parse_auth_rate_limit(environment, Some("  ")),
            Ok(30)
        ));
    }
}

#[test]
fn auth_rate_limit_can_only_be_raised_in_local() {
    assert!(matches!(
        parse_auth_rate_limit(AppEnvironment::Local, Some("1000")),
        Ok(1000)
    ));
    assert!(matches!(
        parse_auth_rate_limit(AppEnvironment::Local, Some("100000")),
        Ok(100_000)
    ));
    for environment in [AppEnvironment::Staging, AppEnvironment::Production] {
        assert!(matches!(
            parse_auth_rate_limit(environment, Some("30")),
            Ok(30)
        ));
        assert!(matches!(
            parse_auth_rate_limit(environment, Some("5")),
            Ok(5)
        ));
        assert!(matches!(
            parse_auth_rate_limit(environment, Some("31")),
            Err(ConfigError::InvalidAuthRateLimit)
        ));
    }
}

#[test]
fn auth_rate_limit_rejects_values_out_of_range_or_not_numeric() {
    for invalid in ["0", "-1", "100001", "abc", "1.5", "30 requests"] {
        assert!(
            matches!(
                parse_auth_rate_limit(AppEnvironment::Local, Some(invalid)),
                Err(ConfigError::InvalidAuthRateLimit)
            ),
            "{invalid}"
        );
    }
}

#[test]
fn admin_app_url_is_optional_and_normalized_without_trailing_slash() {
    for absent in [None, Some(""), Some("   ")] {
        assert!(matches!(
            parse_admin_app_url(AppEnvironment::Local, absent),
            Ok(None)
        ));
    }
    for (environment, value, expected) in [
        (
            AppEnvironment::Local,
            "http://localhost:5173",
            "http://localhost:5173",
        ),
        (
            AppEnvironment::Local,
            " http://localhost:5173/ ",
            "http://localhost:5173",
        ),
        (
            AppEnvironment::Production,
            "https://admin.example.com/",
            "https://admin.example.com",
        ),
        (
            AppEnvironment::Staging,
            "https://example.com/painel/",
            "https://example.com/painel",
        ),
    ] {
        assert!(
            matches!(
                parse_admin_app_url(environment, Some(value)),
                Ok(Some(ref url)) if url == expected
            ),
            "{value}"
        );
    }
}

#[test]
fn admin_app_url_rejects_non_http_urls_and_plain_http_outside_local() {
    for invalid in [
        "localhost:5173",
        "ftp://admin.example.com",
        "javascript:alert(1)",
        "https://",
        "https:///painel",
        "https://admin.example.com?next=1",
        "https://admin.example.com#top",
        "https://user@admin.example.com",
        "https://admin example.com",
        "https://*.example.com",
    ] {
        assert!(
            matches!(
                parse_admin_app_url(AppEnvironment::Local, Some(invalid)),
                Err(ConfigError::InvalidAdminAppUrl)
            ),
            "{invalid}"
        );
    }
    for environment in [AppEnvironment::Staging, AppEnvironment::Production] {
        assert!(matches!(
            parse_admin_app_url(environment, Some("http://admin.example.com")),
            Err(ConfigError::InvalidAdminAppUrl)
        ));
    }
}

#[test]
fn store_rate_limits_default_when_absent_or_empty() {
    assert_eq!(DEFAULT_STORE_READ_RATE_LIMIT_PER_MINUTE, 600);
    assert_eq!(DEFAULT_STORE_WRITE_RATE_LIMIT_PER_MINUTE, 120);
    for environment in [
        AppEnvironment::Local,
        AppEnvironment::Staging,
        AppEnvironment::Production,
    ] {
        for value in [None, Some(""), Some("  ")] {
            for default in [600, 120] {
                assert!(matches!(
                    parse_store_rate_limit("STORE_X", environment, value, default),
                    Ok(limit) if limit == default
                ));
            }
        }
    }
}

#[test]
fn store_rate_limits_can_only_be_raised_above_the_default_in_local() {
    for default in [600_u32, 120] {
        let above = (default + 1).to_string();
        assert!(matches!(
            parse_store_rate_limit("STORE_X", AppEnvironment::Local, Some("100000"), default),
            Ok(100_000)
        ));
        for environment in [AppEnvironment::Staging, AppEnvironment::Production] {
            assert!(matches!(
                parse_store_rate_limit("STORE_X", environment, Some("5"), default),
                Ok(5)
            ));
            assert!(matches!(
                parse_store_rate_limit("STORE_X", environment, Some(&default.to_string()), default),
                Ok(limit) if limit == default
            ));
            assert!(matches!(
                parse_store_rate_limit("STORE_X", environment, Some(&above), default),
                Err(ConfigError::InvalidStoreRateLimit("STORE_X"))
            ));
        }
        for invalid in ["0", "-1", "100001", "abc", "1.5"] {
            assert!(
                matches!(
                    parse_store_rate_limit(
                        "STORE_X",
                        AppEnvironment::Local,
                        Some(invalid),
                        default
                    ),
                    Err(ConfigError::InvalidStoreRateLimit("STORE_X"))
                ),
                "{invalid}"
            );
        }
    }
}

fn superfrete(change: impl FnOnce(&mut SuperFreteVariables)) -> SuperFreteVariables {
    let mut variables = SuperFreteVariables {
        client_id: Some("client".to_owned()),
        client_secret: Some("secret".to_owned()),
        redirect_uri: Some("https://admin.example.com/frete/retorno".to_owned()),
        user_agent: Some("FDC (contato@example.com)".to_owned()),
        credentials_key: Some("0a".repeat(32)),
    };
    change(&mut variables);
    variables
}

#[test]
fn superfrete_is_off_without_any_variable_and_refuses_a_partial_configuration() {
    let production = AppEnvironment::Production;
    for blank in [None, Some("  ".to_owned())] {
        let variables = SuperFreteVariables {
            client_id: blank.clone(),
            client_secret: blank.clone(),
            redirect_uri: blank.clone(),
            user_agent: blank.clone(),
            credentials_key: blank,
        };
        assert!(matches!(parse_superfrete(production, variables), Ok(None)));
    }
    type Change = fn(&mut SuperFreteVariables);
    let changes: [(&str, Change); 10] = [
        ("SUPERFRETE_CLIENT_ID", |all| all.client_id = None),
        ("SUPERFRETE_CLIENT_SECRET", |all| all.client_secret = None),
        ("SUPERFRETE_CLIENT_SECRET", |all| {
            all.client_secret = Some("replace-this-secret".to_owned());
        }),
        ("SUPERFRETE_REDIRECT_URI", |all| all.redirect_uri = None),
        ("SUPERFRETE_REDIRECT_URI", |all| {
            all.redirect_uri = Some("http://admin.example.com".to_owned());
        }),
        ("SUPERFRETE_USER_AGENT", |all| all.user_agent = None),
        ("SUPERFRETE_USER_AGENT", |all| {
            all.user_agent = Some("FDC\ncontato".to_owned());
        }),
        ("SUPERFRETE_CREDENTIALS_KEY", |all| {
            all.credentials_key = None;
        }),
        ("SUPERFRETE_CREDENTIALS_KEY", |all| {
            all.credentials_key = Some("0a".repeat(31));
        }),
        ("SUPERFRETE_CREDENTIALS_KEY", |all| {
            all.credentials_key = Some("zz".repeat(32));
        }),
    ];
    for (name, change) in changes {
        assert!(
            matches!(
                parse_superfrete(production, superfrete(change)),
                Err(ConfigError::InvalidSuperFrete(invalid)) if invalid == name
            ),
            "{name}"
        );
    }
}

#[test]
fn only_production_talks_to_the_real_superfrete() {
    for (environment, production) in [
        (AppEnvironment::Local, false),
        (AppEnvironment::Staging, false),
        (AppEnvironment::Production, true),
    ] {
        let Ok(Some(config)) = parse_superfrete(environment, superfrete(|_| {})) else {
            panic!("valid configuration");
        };
        for url in [
            &config.endpoints.authorize_url,
            &config.endpoints.token_url,
            &config.endpoints.calculator_url,
        ] {
            assert!(url.starts_with("https://"), "{url}");
            assert_eq!(!url.contains("sandbox"), production, "{url}");
        }
    }
    let local = superfrete(|all| all.redirect_uri = Some("http://localhost:5173/frete".to_owned()));
    assert!(matches!(
        parse_superfrete(AppEnvironment::Local, local),
        Ok(Some(_))
    ));
}

#[test]
fn superfrete_works_without_the_optional_oauth_credentials() {
    let without_oauth = superfrete(|all| {
        all.client_id = None;
        all.client_secret = Some("  ".to_owned());
        all.redirect_uri = None;
    });
    for (variables, oauth) in [(without_oauth, false), (superfrete(|_| {}), true)] {
        let Ok(Some(config)) = parse_superfrete(AppEnvironment::Production, variables) else {
            panic!("configuration must be accepted");
        };
        assert_eq!(config.oauth.is_some(), oauth);
    }
}
