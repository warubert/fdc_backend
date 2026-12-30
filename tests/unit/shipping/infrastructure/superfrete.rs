use super::{SuperFreteAuthorizer, SuperFreteGateway};
use crate::{
    config::{SuperFreteConfig, SuperFreteEndpoints, SuperFreteOAuth},
    shipping::{
        PostalCode,
        carrier::{CarrierRate, PackageDimensions, PackageItem},
        carrier_service::{CarrierAuthorizer, CarrierGateway, CarrierGatewayError, CarrierToken},
    },
};
use axum::{
    Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::IntoResponse,
    routing::post,
};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

const TOKEN: &str = "store-token";

#[derive(Clone)]
struct Provider {
    status: StatusCode,
    body: String,
    delay: Duration,
    seen: Arc<Mutex<Vec<(HeaderMap, Value)>>>,
}

async fn answer(
    State(provider): State<Provider>,
    headers: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
    provider
        .seen
        .lock()
        .unwrap_or_else(|_| panic!("test double must not be poisoned"))
        .push((headers, body));
    tokio::time::sleep(provider.delay).await;
    let location = [(header::LOCATION, "/elsewhere")];
    (provider.status, location, provider.body)
}

/// Um SuperFrete local que responde sempre o mesmo.
struct Fake {
    gateway: SuperFreteGateway,
    authorizer: SuperFreteAuthorizer,
    provider: Provider,
}

async fn fake(status: StatusCode, body: impl Into<String>, delay: Duration) -> Fake {
    let provider = Provider {
        status,
        body: body.into(),
        delay,
        seen: Arc::default(),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap_or_else(|error| panic!("local port: {error}"));
    let address = listener
        .local_addr()
        .unwrap_or_else(|error| panic!("local address: {error}"));
    let app = Router::new()
        .route("/token", post(answer))
        .route("/calculator", post(answer))
        .with_state(provider.clone());
    tokio::spawn(async move { axum::serve(listener, app).await });
    let base = format!("http://{address}");
    Fake {
        gateway: gateway(&base),
        authorizer: authorizer(&base),
        provider,
    }
}

fn config(base: &str) -> SuperFreteConfig {
    SuperFreteConfig {
        oauth: Some(SuperFreteOAuth {
            client_id: "client 1".to_owned(),
            client_secret: "platform-secret".to_owned().into(),
            redirect_uri: "https://admin.test/frete?x=1".to_owned(),
        }),
        user_agent: "FDC (contato@example.test)".to_owned(),
        credentials_key: "00".repeat(32).into(),
        endpoints: SuperFreteEndpoints {
            authorize_url: "https://carrier.test/#/auth/authorize".to_owned(),
            token_url: format!("{base}/token"),
            calculator_url: format!("{base}/calculator"),
        },
    }
}

const TIMEOUT: Duration = Duration::from_millis(300);

fn gateway(base: &str) -> SuperFreteGateway {
    SuperFreteGateway::new(&config(base), TIMEOUT)
        .unwrap_or_else(|error| panic!("gateway: {error}"))
}

fn authorizer(base: &str) -> SuperFreteAuthorizer {
    SuperFreteAuthorizer::new(&config(base), TIMEOUT)
        .unwrap_or_else(|error| panic!("authorizer: {error}"))
        .unwrap_or_else(|| panic!("oauth is configured"))
}

#[test]
fn without_oauth_credentials_there_is_no_authorizer() {
    let config = SuperFreteConfig {
        oauth: None,
        ..config("http://127.0.0.1:1")
    };
    assert!(matches!(
        SuperFreteAuthorizer::new(&config, TIMEOUT),
        Ok(None)
    ));
}

impl Fake {
    fn seen(&self) -> (HeaderMap, Value) {
        let seen = self
            .provider
            .seen
            .lock()
            .unwrap_or_else(|_| panic!("test double must not be poisoned"));
        assert_eq!(seen.len(), 1);
        seen[0].clone()
    }

    async fn rates(&self) -> Result<Vec<CarrierRate>, CarrierGatewayError> {
        rates(&self.gateway).await
    }
}

async fn rates(gateway: &SuperFreteGateway) -> Result<Vec<CarrierRate>, CarrierGatewayError> {
    let postal_code = |value| {
        PostalCode::parse(value).unwrap_or_else(|error| panic!("postal code {value}: {error}"))
    };
    let item = |quantity, weight_grams| PackageItem {
        quantity,
        dimensions: PackageDimensions {
            weight_grams,
            height_cm: 4,
            width_cm: 25,
            length_cm: 30,
        },
    };
    gateway
        .rates(
            &CarrierToken::new(TOKEN.to_owned()),
            &postal_code("50000123"),
            &postal_code("01310100"),
            &[item(2, 300), item(1, 1_005)],
        )
        .await
}

fn header_text(headers: &HeaderMap, name: header::HeaderName) -> &str {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
}

#[tokio::test]
async fn the_quote_sends_every_product_and_no_extra_service() {
    let fake = fake(StatusCode::OK, "[]", Duration::ZERO).await;
    assert_eq!(fake.rates().await, Ok(Vec::new()));
    let (headers, body) = fake.seen();
    assert_eq!(
        header_text(&headers, header::AUTHORIZATION),
        "Bearer store-token"
    );
    assert_eq!(
        header_text(&headers, header::USER_AGENT),
        "FDC (contato@example.test)"
    );
    assert_eq!(
        body,
        json!({
            "from": {"postal_code": "50000123"},
            "to": {"postal_code": "01310100"},
            "services": "1,2,17,3,31,33",
            "options": {
                "own_hand": false,
                "receipt": false,
                "insurance_value": 0,
                "use_insurance_value": false
            },
            "products": [
                {"quantity": 2, "height": 4, "width": 25, "length": 30, "weight": 0.3},
                {"quantity": 1, "height": 4, "width": 25, "length": 30, "weight": 1.005}
            ]
        })
    );
}

#[tokio::test]
async fn rates_are_read_as_exact_decimals_and_bad_entries_are_skipped() {
    // Texto literal: `json!` já converteria os números para ponto flutuante.
    let body = r#"[
        {"id": 1, "name": "PAC", "price": 18.61, "discount": "5.59", "delivery_time": 7,
         "delivery_range": {"min": 5, "max": 7}, "company": {"id": 1, "name": "Correios"},
         "has_error": false},
        {"id": 2, "name": "SEDEX", "price": "32.10", "delivery_time": 2,
         "company": {"name": "Correios"}},
        {"id": 3, "name": "Jadlog .Package", "price": 1e1, "delivery_time": 3,
         "company": {"name": "Jadlog"}},
        {"id": 17, "name": "Mini Envios", "price": 9.9, "delivery_time": 9, "has_error": true},
        {"id": 31, "name": "Loggi", "has_error": false},
        {"id": 33, "name": "J&T", "price": "grátis", "delivery_time": 1},
        "texto"
    ]"#;
    let fake = fake(StatusCode::OK, body, Duration::ZERO).await;
    let rates = fake
        .rates()
        .await
        .unwrap_or_else(|error| panic!("rates: {error}"));
    let shown: Vec<_> = rates
        .iter()
        .map(|rate| {
            (
                rate.name.as_str(),
                rate.fee.normalize().to_string(),
                rate.min_days,
                rate.max_days,
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            ("Correios PAC", "18.61".to_owned(), 5, 7),
            ("Correios SEDEX", "32.1".to_owned(), 2, 2),
            ("Jadlog .Package", "10".to_owned(), 3, 3)
        ]
    );
}

#[tokio::test]
async fn every_provider_failure_has_its_own_meaning() {
    for (status, body, expected) in [
        (
            StatusCode::UNAUTHORIZED,
            "{}",
            CarrierGatewayError::Unauthorized,
        ),
        (StatusCode::BAD_REQUEST, "{}", CarrierGatewayError::Rejected),
        (
            StatusCode::BAD_REQUEST,
            "<html>",
            CarrierGatewayError::Rejected,
        ),
        // Respostas reais do sandbox, em 30/12/2026.
        (
            StatusCode::BAD_REQUEST,
            r#"{"errors": {"correios.origin_postcode": ["CEP de origem não encontrado."],
                "ms-freight-calculator.no_result": ["Nenhum frete válido encontrado."]},
                "message": "Ocorreu um ou mais erros."}"#,
            CarrierGatewayError::UnknownOrigin,
        ),
        (
            StatusCode::BAD_REQUEST,
            r#"{"errors": {"correios.destination_postcode": ["CEP de destino não encontrado."],
                "ms-freight-calculator.no_result": ["Nenhum frete válido encontrado."]},
                "message": "Ocorreu um ou mais erros."}"#,
            CarrierGatewayError::Rejected,
        ),
        (StatusCode::FORBIDDEN, "{}", CarrierGatewayError::Rejected),
        (
            StatusCode::TOO_MANY_REQUESTS,
            "{}",
            CarrierGatewayError::Unavailable,
        ),
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "[]",
            CarrierGatewayError::Unavailable,
        ),
        // Não segue redirecionamento: a credencial não vai para outro endereço.
        (
            StatusCode::TEMPORARY_REDIRECT,
            "[]",
            CarrierGatewayError::Unavailable,
        ),
        (StatusCode::OK, "<html>", CarrierGatewayError::Unavailable),
        (
            StatusCode::OK,
            r#"{"error": "x"}"#,
            CarrierGatewayError::Unavailable,
        ),
    ] {
        let fake = fake(status, body, Duration::ZERO).await;
        assert_eq!(fake.rates().await, Err(expected), "{status} {body}");
        fake.seen();
    }
    let unavailable = Err(CarrierGatewayError::Unavailable);
    let oversized = format!("[{}]", " ".repeat(300 * 1024));
    let fake_large = fake(StatusCode::OK, oversized, Duration::ZERO).await;
    assert_eq!(fake_large.rates().await, unavailable);
    let slow = fake(StatusCode::OK, "[]", Duration::from_secs(5)).await;
    let started = std::time::Instant::now();
    assert_eq!(slow.rates().await, unavailable);
    assert!(started.elapsed() < Duration::from_secs(2));
    // Porta fechada.
    assert_eq!(rates(&gateway("http://127.0.0.1:1")).await, unavailable);
}

#[tokio::test]
async fn the_code_is_exchanged_on_the_server_for_the_token_of_the_store() {
    let body = r#"{"access_token": "abc", "token_type": "Bearer", "expires_in": "never"}"#;
    let ok = fake(StatusCode::OK, body, Duration::ZERO).await;
    let token = ok
        .authorizer
        .exchange_code("the-code", "the-state")
        .await
        .unwrap_or_else(|error| panic!("token: {error}"));
    assert_eq!(token.expose(), "abc");
    let (headers, sent) = ok.seen();
    assert_eq!(header_text(&headers, header::AUTHORIZATION), "");
    assert_eq!(
        sent,
        json!({
            "grant_type": "authorization_code",
            "client_id": "client 1",
            "client_secret": "platform-secret",
            "code": "the-code",
            "state": "the-state",
            "redirect_uri": "https://admin.test/frete?x=1"
        })
    );
    for (status, body, expected) in [
        (StatusCode::BAD_REQUEST, "{}", CarrierGatewayError::Rejected),
        (
            StatusCode::UNAUTHORIZED,
            "{}",
            CarrierGatewayError::Unauthorized,
        ),
        (StatusCode::OK, "{}", CarrierGatewayError::Unavailable),
        (
            StatusCode::OK,
            r#"{"access_token": ""}"#,
            CarrierGatewayError::Unavailable,
        ),
    ] {
        let fake = fake(status, body, Duration::ZERO).await;
        assert_eq!(
            fake.authorizer.exchange_code("c", "s").await.map(|_| ()),
            Err(expected),
            "{status} {body}"
        );
    }
}

#[test]
fn the_authorization_url_encodes_its_parameters_and_hides_the_secret() {
    let url = authorizer("http://127.0.0.1:1").authorization_url("abc123");
    assert_eq!(
        url,
        "https://carrier.test/#/auth/authorize?client_id=client%201\
         &redirect_uri=https%3A%2F%2Fadmin.test%2Ffrete%3Fx%3D1&state=abc123"
    );
}
