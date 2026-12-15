use super::{REFRESH_COOKIE_NAME, RefreshCookiePolicy, refresh_cookie};
use axum::http::{HeaderMap, HeaderValue, header};

fn headers(pairs: &[(header::HeaderName, &str)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (name, value) in pairs {
        map.append(
            name.clone(),
            HeaderValue::from_str(value).unwrap_or_else(|error| panic!("header: {error}")),
        );
    }
    map
}

fn policy(secure: bool) -> RefreshCookiePolicy {
    RefreshCookiePolicy::new(secure, &["http://localhost:5173".to_owned()])
}

fn text(value: &HeaderValue) -> &str {
    value
        .to_str()
        .unwrap_or_else(|error| panic!("cookie header must be ASCII: {error}"))
}

#[test]
fn reads_the_refresh_cookie_among_others_and_across_headers() {
    let map = headers(&[
        (header::COOKIE, "theme=dark"),
        (
            header::COOKIE,
            &format!("a=1; {REFRESH_COOKIE_NAME}=abc123 ; b=2"),
        ),
    ]);
    assert_eq!(refresh_cookie(&map), Some("abc123"));
    assert_eq!(refresh_cookie(&headers(&[(header::COOKIE, "a=1")])), None);
    assert_eq!(
        refresh_cookie(&headers(&[(
            header::COOKIE,
            &format!("{REFRESH_COOKIE_NAME}=")
        )])),
        None
    );
    assert_eq!(
        refresh_cookie(&headers(&[(
            header::COOKIE,
            &format!("x{REFRESH_COOKIE_NAME}=nope")
        )])),
        None
    );
}

#[test]
fn origin_must_be_present_and_exactly_allowed() {
    let policy = policy(false);
    assert!(policy.origin_allowed(&headers(&[(header::ORIGIN, "http://localhost:5173")])));
    assert!(!policy.origin_allowed(&headers(&[(header::ORIGIN, "http://localhost:5174")])));
    assert!(!policy.origin_allowed(&headers(&[(header::ORIGIN, "null")])));
    assert!(!policy.origin_allowed(&HeaderMap::new()));
}

fn issued(policy: &RefreshCookiePolicy, token: &str, max_age: i64) -> String {
    let value = policy
        .issue(token, max_age)
        .unwrap_or_else(|| panic!("a hexadecimal token must produce a cookie"));
    text(&value).to_owned()
}

#[test]
fn issued_cookie_is_http_only_strict_scoped_and_lives_as_long_as_the_session() {
    assert_eq!(
        issued(&policy(false), "tok", 3_600),
        format!(
            "{REFRESH_COOKIE_NAME}=tok; HttpOnly; SameSite=Strict; Path=/api/v1/auth; Max-Age=3600"
        )
    );
    assert!(issued(&policy(true), "tok", -500).ends_with("; Max-Age=0; Secure"));
}

#[test]
fn a_token_that_cannot_be_a_header_value_produces_no_cookie() {
    assert!(policy(false).issue("tok\nSet-Cookie: x=1", 60).is_none());
}

#[test]
fn cleared_cookie_expires_immediately_with_the_same_scope() {
    assert_eq!(
        text(&policy(false).clear()),
        format!("{REFRESH_COOKIE_NAME}=; HttpOnly; SameSite=Strict; Path=/api/v1/auth; Max-Age=0")
    );
    assert!(text(&policy(true).clear()).ends_with("; Secure"));
}
