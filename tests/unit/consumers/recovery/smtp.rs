use super::consumer_password_reset_email;

#[test]
fn reset_email_is_in_portuguese_with_the_token_on_its_own_line() {
    let token = "a1".repeat(32);

    let email = consumer_password_reset_email("moda-da-ana", &token);

    assert_eq!(email.subject, "Redefinição de senha da sua conta");
    assert!(email.body.contains("moda-da-ana"));
    assert!(email.body.lines().any(|line| line == token));
    assert!(email.body.contains("uma hora"));
    assert!(email.body.contains("uma única vez"));
    assert!(email.body.contains("deixa de valer"));
    assert!(email.body.contains("ignore este e-mail"));
    assert!(!email.body.contains("http"));
}
