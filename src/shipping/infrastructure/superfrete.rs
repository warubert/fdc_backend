//! Adapter HTTP do SuperFrete (ADR-039). Contrato consultado em 30/12/2026 em
//! <https://superfrete.readme.io/reference>. Nenhum outro módulo conhece estes formatos.

use crate::{
    config::SuperFreteConfig,
    shipping::{
        PostalCode,
        carrier::{CarrierRate, PackageItem},
        carrier_service::{CarrierAuthorizer, CarrierGateway, CarrierGatewayError, CarrierToken},
    },
};
use async_trait::async_trait;
use reqwest::{Client, RequestBuilder, Response, StatusCode, redirect};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::{collections::HashMap, fmt::Write, time::Duration};

/// Prazo total de uma chamada; depois dele a cotação usa a tabela por região.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(4);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_RESPONSE_BYTES: usize = 256 * 1024;
/// PAC, SEDEX, Mini Envios, Jadlog, Loggi e J&T.
const SERVICES: &str = "1,2,17,3,31,33";

#[derive(Clone)]
pub struct SuperFreteGateway {
    client: Client,
    calculator_url: String,
}

/// Conexão por OAuth; só existe com as credenciais da plataforma.
#[derive(Clone)]
pub struct SuperFreteAuthorizer {
    client: Client,
    client_id: String,
    client_secret: String,
    redirect_uri: String,
    authorize_url: String,
    token_url: String,
}

#[derive(Serialize)]
struct TokenRequest<'a> {
    grant_type: &'static str,
    client_id: &'a str,
    client_secret: &'a str,
    code: &'a str,
    state: &'a str,
    redirect_uri: &'a str,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
}

#[derive(Serialize)]
struct Place<'a> {
    postal_code: &'a str,
}

/// Sem serviço adicional: nenhum é contratado (ADR-039).
#[derive(Serialize)]
struct Options {
    own_hand: bool,
    receipt: bool,
    insurance_value: u32,
    use_insurance_value: bool,
}

/// Medidas em centímetros e peso em quilos.
#[derive(Serialize)]
struct Product {
    quantity: u32,
    height: u16,
    width: u16,
    length: u16,
    weight: f64,
}

#[derive(Serialize)]
struct RatesRequest<'a> {
    from: Place<'a>,
    to: Place<'a>,
    services: &'static str,
    options: Options,
    products: Vec<Product>,
}

#[derive(Deserialize)]
struct RateEntry<'a> {
    name: String,
    /// Texto original do número, para não passar por ponto flutuante.
    #[serde(borrow)]
    price: &'a RawValue,
    delivery_time: Option<i64>,
    delivery_range: Option<DeliveryRange>,
    company: Option<Company>,
    #[serde(default)]
    has_error: bool,
}

#[derive(Deserialize)]
struct DeliveryRange {
    min: i64,
    max: i64,
}

#[derive(Deserialize)]
struct Company {
    name: String,
}

/// Corpo de um `400`: motivos por campo.
#[derive(Deserialize)]
struct Refusal {
    errors: HashMap<String, serde::de::IgnoredAny>,
}

/// O sandbox usa `correios.origin_postcode`; o prefixo é da transportadora.
fn refusal(body: &[u8]) -> CarrierGatewayError {
    let unknown_origin = serde_json::from_slice::<Refusal>(body).is_ok_and(|refusal| {
        refusal
            .errors
            .keys()
            .any(|field| field.ends_with("origin_postcode"))
    });
    if unknown_origin {
        CarrierGatewayError::UnknownOrigin
    } else {
        CarrierGatewayError::Rejected
    }
}

impl RateEntry<'_> {
    fn into_rate(self) -> Option<CarrierRate> {
        if self.has_error {
            return None;
        }
        let price = self.price.get().trim_matches('"');
        let fee = Decimal::from_str_exact(price)
            .or_else(|_| Decimal::from_scientific(price))
            .ok()?;
        let (min_days, max_days) = match (self.delivery_range, self.delivery_time) {
            (Some(range), _) => (range.min, range.max),
            (None, Some(days)) => (days, days),
            (None, None) => return None,
        };
        let name = match self.company {
            Some(company) if !self.name.starts_with(&company.name) => {
                format!("{} {}", company.name, self.name)
            }
            _ => self.name,
        };
        Some(CarrierRate {
            name,
            fee,
            min_days,
            max_days,
        })
    }
}

/// Codificação de componente de URL (RFC 3986).
fn encoded(value: &str) -> String {
    value.bytes().fold(String::new(), |mut output, byte| {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            output.push(char::from(byte));
        } else {
            // Escrever em `String` não falha.
            let _ = write!(output, "%{byte:02X}");
        }
        output
    })
}

fn unavailable(error: reqwest::Error) -> CarrierGatewayError {
    tracing::warn!(error = %error.without_url(), "superfrete request failed");
    CarrierGatewayError::Unavailable
}

fn unreadable(_: serde_json::Error) -> CarrierGatewayError {
    // O erro do serde pode citar o conteúdo; fica fora do log.
    tracing::warn!("superfrete answered an unknown format");
    CarrierGatewayError::Unavailable
}

/// Envia e lê a resposta, limitada em tamanho; situação diferente de sucesso vira erro.
async fn send(request: RequestBuilder) -> Result<Vec<u8>, CarrierGatewayError> {
    let response = request.send().await.map_err(unavailable)?;
    let status = response.status();
    if !status.is_success() {
        tracing::warn!(status = status.as_u16(), "superfrete refused the request");
        return Err(match status {
            StatusCode::BAD_REQUEST => refusal(&read(response).await?),
            StatusCode::UNAUTHORIZED => CarrierGatewayError::Unauthorized,
            StatusCode::TOO_MANY_REQUESTS => CarrierGatewayError::Unavailable,
            status if status.is_client_error() => CarrierGatewayError::Rejected,
            _ => CarrierGatewayError::Unavailable,
        });
    }
    read(response).await
}

async fn read(mut response: Response) -> Result<Vec<u8>, CarrierGatewayError> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(unavailable)? {
        if body.len() + chunk.len() > MAX_RESPONSE_BYTES {
            tracing::warn!("superfrete answer is too large");
            return Err(CarrierGatewayError::Unavailable);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn client(config: &SuperFreteConfig, timeout: Duration) -> Result<Client, reqwest::Error> {
    Client::builder()
        .user_agent(&config.user_agent)
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(timeout)
        .redirect(redirect::Policy::none())
        .build()
}

impl SuperFreteGateway {
    pub fn new(config: &SuperFreteConfig, timeout: Duration) -> Result<Self, reqwest::Error> {
        Ok(Self {
            client: client(config, timeout)?,
            calculator_url: config.endpoints.calculator_url.clone(),
        })
    }
}

impl SuperFreteAuthorizer {
    /// `None` sem as credenciais do OAuth.
    pub fn new(
        config: &SuperFreteConfig,
        timeout: Duration,
    ) -> Result<Option<Self>, reqwest::Error> {
        let Some(oauth) = &config.oauth else {
            return Ok(None);
        };
        Ok(Some(Self {
            client: client(config, timeout)?,
            client_id: oauth.client_id.clone(),
            client_secret: oauth.client_secret.expose().to_owned(),
            redirect_uri: oauth.redirect_uri.clone(),
            authorize_url: config.endpoints.authorize_url.clone(),
            token_url: config.endpoints.token_url.clone(),
        }))
    }
}

#[async_trait]
impl CarrierAuthorizer for SuperFreteAuthorizer {
    fn authorization_url(&self, state: &str) -> String {
        format!(
            "{}?client_id={}&redirect_uri={}&state={}",
            self.authorize_url,
            encoded(&self.client_id),
            encoded(&self.redirect_uri),
            encoded(state)
        )
    }

    async fn exchange_code(
        &self,
        code: &str,
        state: &str,
    ) -> Result<CarrierToken, CarrierGatewayError> {
        let body = send(self.client.post(&self.token_url).json(&TokenRequest {
            grant_type: "authorization_code",
            client_id: &self.client_id,
            client_secret: &self.client_secret,
            code,
            state,
            redirect_uri: &self.redirect_uri,
        }))
        .await?;
        let response: TokenResponse = serde_json::from_slice(&body).map_err(unreadable)?;
        if response.access_token.is_empty() {
            return Err(CarrierGatewayError::Unavailable);
        }
        Ok(CarrierToken::new(response.access_token))
    }
}

#[async_trait]
impl CarrierGateway for SuperFreteGateway {
    async fn rates(
        &self,
        token: &CarrierToken,
        origin: &PostalCode,
        destination: &PostalCode,
        items: &[PackageItem],
    ) -> Result<Vec<CarrierRate>, CarrierGatewayError> {
        let products = items
            .iter()
            .map(|item| Product {
                quantity: item.quantity,
                height: item.dimensions.height_cm,
                width: item.dimensions.width_cm,
                length: item.dimensions.length_cm,
                weight: f64::from(item.dimensions.weight_grams) / 1000.0,
            })
            .collect();
        let request = self
            .client
            .post(&self.calculator_url)
            .bearer_auth(token.expose())
            .json(&RatesRequest {
                from: Place {
                    postal_code: origin.as_str(),
                },
                to: Place {
                    postal_code: destination.as_str(),
                },
                services: SERVICES,
                options: Options {
                    own_hand: false,
                    receipt: false,
                    insurance_value: 0,
                    use_insurance_value: false,
                },
                products,
            });
        let body = send(request).await?;
        let entries: Vec<&RawValue> = serde_json::from_slice(&body).map_err(unreadable)?;
        // Cada item é lido sozinho: um fora do formato não derruba os outros.
        Ok(entries
            .into_iter()
            .filter_map(|entry| serde_json::from_str::<RateEntry<'_>>(entry.get()).ok())
            .filter_map(RateEntry::into_rate)
            .collect())
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/shipping/infrastructure/superfrete.rs"]
mod tests;
