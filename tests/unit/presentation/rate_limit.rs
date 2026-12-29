//! Classificação pura da cota de cada requisição (contracts/public-hardening.md, ADR-036).

use super::{Limit, classify};
use axum::http::Method;

const STORE: &str = "/api/v1/public/stores/loja";
const ORDER: &str = "7b0d9a3e-4b8c-4f0e-9f57-0d3a3c6f2a11";

/// Operação, origem do limite, operação por conta e loja da conta.
type Expected = (
    &'static str,
    Limit,
    Option<&'static str>,
    Option<&'static str>,
);

fn check(method: Method, path: &str, token: bool, expected: Option<Expected>) {
    let quota = classify(&method, path, token);
    let got = quota.as_ref().map(|quota| {
        (
            quota.operation,
            quota.limit,
            quota.account.as_ref().map(|account| account.operation),
            quota
                .account
                .as_ref()
                .and_then(|account| account.store_slug.as_deref()),
        )
    });
    assert_eq!(got, expected, "{method} {path} token={token}");
}

fn own(operation: &'static str) -> Option<Expected> {
    Some((operation, Limit::Credential, None, None))
}

const READ: Option<Expected> = Some(("store_read", Limit::StoreRead, None, None));
const WRITE: Option<Expected> = Some(("store_write", Limit::StoreWrite, None, None));

#[test]
fn administrative_credentials_keep_their_own_quota() {
    for (path, operation, account) in [
        ("/api/v1/auth/login", "login", Some("login_account")),
        (
            "/api/v1/auth/password-reset",
            "password_reset",
            Some("password_reset_account"),
        ),
        (
            "/api/v1/auth/password-reset/confirm",
            "password_reset_confirm",
            None,
        ),
        (
            "/api/v1/identity/invitations/accept",
            "invitation_accept",
            None,
        ),
    ] {
        check(
            Method::POST,
            path,
            false,
            Some((operation, Limit::Credential, account, None)),
        );
    }
}

#[test]
fn consumer_credentials_keep_their_own_quota_per_store() {
    for (action, operation, account) in [
        (
            "register",
            "consumer_register",
            Some("consumer_register_account"),
        ),
        ("login", "consumer_login", Some("consumer_login_account")),
        (
            "password-reset",
            "consumer_password_reset",
            Some("consumer_password_reset_account"),
        ),
        (
            "password-reset/confirm",
            "consumer_password_reset_confirm",
            None,
        ),
    ] {
        check(
            Method::POST,
            &format!("/api/v1/public/stores/L%6Fja/account/{action}"),
            false,
            Some((
                operation,
                Limit::Credential,
                account,
                account.map(|_| "loja"),
            )),
        );
    }
}

#[test]
fn cart_checkout_and_guest_order_keep_their_own_quota() {
    for (method, action, operation) in [
        (Method::POST, "cart", "cart_create"),
        (Method::PUT, "cart/coupon", "cart_coupon"),
        (Method::POST, "cart/shipping-quote", "shipping_quote"),
        (Method::POST, "checkout", "checkout"),
    ] {
        check(method, &format!("{STORE}/{action}"), false, own(operation));
    }
    let order = format!("{STORE}/orders/{ORDER}");
    for method in [Method::GET, Method::HEAD] {
        check(method, &order, true, own("order_access"));
    }
    check(
        Method::POST,
        &format!("{order}/cancel"),
        true,
        own("order_access"),
    );
    // Sem o cabeçalho do convidado a rota cai nas cotas gerais.
    check(Method::GET, &order, false, READ);
    check(Method::HEAD, &order, false, READ);
    check(Method::POST, &format!("{order}/cancel"), false, WRITE);
}

#[test]
fn every_other_store_request_shares_the_general_quotas() {
    for path in [
        "",
        "/products",
        "/cart",
        "/account",
        "/account/addresses",
        "/orders",
        "/variant-photos/x",
        "/nada",
    ] {
        check(Method::GET, &format!("{STORE}{path}"), false, READ);
        check(Method::HEAD, &format!("{STORE}{path}"), false, READ);
    }
    for (method, path) in [
        (Method::POST, "/cart/items"),
        (Method::PUT, "/cart/items/x"),
        (Method::DELETE, "/cart/items/x"),
        (Method::DELETE, "/cart/coupon"),
        (Method::POST, "/cart/merge"),
        (Method::PUT, "/account/profile"),
        (Method::POST, "/account/addresses"),
        (Method::POST, "/account/logout"),
        (Method::PATCH, "/cart"),
        (Method::POST, "/nada"),
    ] {
        check(method, &format!("{STORE}{path}"), false, WRITE);
    }
}

#[test]
fn alternative_spellings_never_escape_every_quota() {
    for (method, path, expected) in [
        (Method::POST, "/c%61rt", WRITE),
        (Method::POST, "/cart/", WRITE),
        (Method::POST, "//cart", WRITE),
        (Method::POST, "/checkout/", WRITE),
        (Method::PUT, "/cart/coupon/", WRITE),
        (Method::GET, "/orders/", READ),
    ] {
        check(method, &format!("{STORE}{path}"), true, expected);
    }
    check(Method::GET, "/api/v1/public/stores/", false, READ);
}

#[test]
fn routes_outside_the_public_store_have_no_general_quota() {
    for path in [
        "/api/v1/health/live",
        "/api/v1/admin/orders",
        "/api/v1/admin/catalog/products",
        "/api/v1/auth/refresh",
        "/api/v1/public/storesx",
    ] {
        for method in [Method::GET, Method::POST, Method::HEAD, Method::DELETE] {
            check(method, path, true, None);
        }
    }
}
