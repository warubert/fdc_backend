use super::{password_reset_email, team_invitation_email};

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// O token aparece numa linha própria, para quem preferir copiar e colar.
fn has_token_line(body: &str) -> bool {
    body.lines().any(|line| line.trim() == TOKEN)
}

#[test]
fn password_reset_email_is_in_portuguese_with_link_and_token() {
    let email = password_reset_email(TOKEN, Some("http://localhost:5173"));
    assert_eq!(email.subject, "Redefinição de senha do FDC");
    assert!(
        email
            .body
            .lines()
            .any(|line| line.trim()
                == format!("http://localhost:5173/redefinir-senha?token={TOKEN}")),
        "{}",
        email.body
    );
    assert!(has_token_line(&email.body), "{}", email.body);
    for expected in [
        "uma hora",
        "novo código",
        "deixa de valer",
        "ignore este e-mail",
    ] {
        assert!(email.body.contains(expected), "{expected}: {}", email.body);
    }
    assert!(!email.body.contains("expires"), "{}", email.body);
}

#[test]
fn password_reset_email_without_admin_app_url_carries_only_the_token() {
    let email = password_reset_email(TOKEN, None);
    assert_eq!(email.subject, "Redefinição de senha do FDC");
    assert!(has_token_line(&email.body), "{}", email.body);
    assert!(!email.body.contains("http"), "{}", email.body);
    assert!(!email.body.contains("redefinir-senha?"), "{}", email.body);
    for expected in ["uma hora", "novo código", "deixa de valer"] {
        assert!(email.body.contains(expected), "{expected}: {}", email.body);
    }
}

#[test]
fn team_invitation_email_is_in_portuguese_with_the_token() {
    let email = team_invitation_email(TOKEN);
    assert_eq!(email.subject, "Convite para a equipe no FDC");
    assert!(has_token_line(&email.body), "{}", email.body);
    for expected in ["24 horas", "entre nela antes de aceitar"] {
        assert!(email.body.contains(expected), "{expected}: {}", email.body);
    }
    assert!(!email.body.contains("http"), "{}", email.body);
}
