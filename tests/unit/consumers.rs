use super::{ConsumerEmail, ConsumerError, RegistrationName, SessionToken};

#[test]
fn email_is_trimmed_and_lowercased() -> Result<(), ConsumerError> {
    assert_eq!(
        ConsumerEmail::parse("  Ana@Example.TEST ")?.as_str(),
        "ana@example.test"
    );
    Ok(())
}

#[test]
fn invalid_emails_are_rejected() {
    let long = format!("{}@example.test", "a".repeat(250));
    for email in [
        "",
        "   ",
        "ana",
        "@example.test",
        "ana@",
        "ana@a@example.test",
        "ana@.example.test",
        "ana@example.test.",
        "an\0a@example.test",
        long.as_str(),
    ] {
        assert_eq!(
            ConsumerEmail::parse(email),
            Err(ConsumerError::Validation),
            "{email:?}"
        );
    }
}

#[test]
fn registration_name_is_trimmed_and_bounded() -> Result<(), ConsumerError> {
    assert_eq!(
        RegistrationName::parse("  Ana Souza ")?.as_str(),
        "Ana Souza"
    );
    assert!(RegistrationName::parse(&"á".repeat(160)).is_ok());
    for name in ["", "   ", "Ana\nSouza", &"a".repeat(161)] {
        assert_eq!(
            RegistrationName::parse(name),
            Err(ConsumerError::Validation)
        );
    }
    Ok(())
}

#[test]
fn session_token_is_redacted_in_debug_output() {
    let token = SessionToken::new("super-secret-token".to_owned());

    assert_eq!(token.expose(), "super-secret-token");
    assert!(!format!("{token:?}").contains("super-secret-token"));
}
