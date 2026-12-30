//! Casos de uso do frete por transportadora (ADR-039): configuração e conexão da loja, e as
//! modalidades de uma cotação. As portas não conhecem o provedor.

use super::{
    PostalCode, ShippingMethodRule,
    application::{
        CartQuoteItem, ShippingApplicationError, ShippingStorageError, map_storage_error,
        require_permission,
    },
    carrier::{CarrierRate, CarrierSettings, PackageDimensions, PackageItem, carrier_methods},
};
use crate::{
    application::Clock,
    credentials,
    identity::{
        Permission, TenantId, UserId,
        application::{AuthenticatedSession, IdentityService},
    },
};
use async_trait::async_trait;
use std::{collections::HashMap, fmt, sync::Arc};
use thiserror::Error;
use uuid::Uuid;

/// Prazo para o lojista autorizar e voltar.
const AUTHORIZATION_TTL_SECONDS: i64 = 10 * 60;
const MAX_CODE_BYTES: usize = 2048;
const MAX_TOKEN_BYTES: usize = 4096;
/// Pedido fixo que prova um token ou uma origem: um pacote comum entre duas capitais. Sem a origem
/// da loja, vale `PROBE_ORIGIN`.
const PROBE_ORIGIN: &str = "01310100";
const PROBE_DESTINATION: &str = "20040002";
const PROBE_ITEM: PackageItem = PackageItem {
    quantity: 1,
    dimensions: PackageDimensions {
        weight_grams: 300,
        height_cm: 4,
        width_cm: 25,
        length_cm: 30,
    },
};

/// Token de acesso à conta da loja; `Debug` nunca o mostra.
#[derive(Clone, Eq, PartialEq)]
pub struct CarrierToken(String);

impl CarrierToken {
    pub fn new(token: String) -> Self {
        Self(token)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for CarrierToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("CarrierToken([REDACTED])")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum CarrierGatewayError {
    /// Credencial recusada: o token da loja ou, na troca do código, a da plataforma.
    #[error("carrier refused the credentials")]
    Unauthorized,
    #[error("carrier does not know the origin postal code")]
    UnknownOrigin,
    #[error("carrier refused the request")]
    Rejected,
    /// Rede, tempo esgotado, erro do provedor ou resposta ilegível.
    #[error("carrier is unavailable")]
    Unavailable,
}

/// Porta para a conexão pela página da transportadora (OAuth); opcional na plataforma.
#[async_trait]
pub trait CarrierAuthorizer: Send + Sync {
    /// Página em que o lojista autoriza o acesso à conta dele.
    fn authorization_url(&self, state: &str) -> String;

    async fn exchange_code(
        &self,
        code: &str,
        state: &str,
    ) -> Result<CarrierToken, CarrierGatewayError>;
}

/// Porta para a cotação da transportadora. Nenhuma chamada é feita dentro de transação.
#[async_trait]
pub trait CarrierGateway: Send + Sync {
    async fn rates(
        &self,
        token: &CarrierToken,
        origin: &PostalCode,
        destination: &PostalCode,
        items: &[PackageItem],
    ) -> Result<Vec<CarrierRate>, CarrierGatewayError>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CarrierConnection {
    pub connected_at: i64,
    /// A transportadora recusou o token; a loja precisa reconectar.
    pub rejected: bool,
}

#[derive(Clone, Debug)]
pub struct ActiveConnection {
    pub id: Uuid,
    pub token: CarrierToken,
}

/// Autorização em andamento; do estado só o hash.
#[derive(Clone, Debug)]
pub struct AuthorizationRequest {
    pub tenant_id: TenantId,
    pub user_id: UserId,
    pub state_hash: Vec<u8>,
    pub expires_at: i64,
}

#[async_trait]
pub trait CarrierRepository: Send + Sync {
    async fn settings(&self, tenant_id: TenantId) -> Result<CarrierSettings, ShippingStorageError>;

    /// Só mudança efetiva sobe a versão das regras de entrega e audita.
    async fn replace_settings(
        &self,
        tenant_id: TenantId,
        actor: UserId,
        now_unix: i64,
        settings: &CarrierSettings,
    ) -> Result<(), ShippingStorageError>;

    async fn connection(
        &self,
        tenant_id: TenantId,
    ) -> Result<Option<CarrierConnection>, ShippingStorageError>;

    /// `None` sem conexão ou com ela recusada.
    async fn active_connection(
        &self,
        tenant_id: TenantId,
    ) -> Result<Option<ActiveConnection>, ShippingStorageError>;

    /// Substitui a autorização anterior do mesmo usuário na loja.
    async fn save_authorization(
        &self,
        request: &AuthorizationRequest,
    ) -> Result<(), ShippingStorageError>;

    /// Gasta a autorização: `true` uma única vez, dentro do prazo, para a loja e o usuário dela.
    async fn consume_authorization(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        state_hash: &[u8],
        now_unix: i64,
    ) -> Result<bool, ShippingStorageError>;

    /// Guarda o token cifrado, no lugar do anterior, e audita.
    async fn connect(
        &self,
        tenant_id: TenantId,
        actor: UserId,
        now_unix: i64,
        token: &CarrierToken,
    ) -> Result<(), ShippingStorageError>;

    /// Apaga o token e audita; sem conexão não faz nada.
    async fn disconnect(
        &self,
        tenant_id: TenantId,
        actor: UserId,
    ) -> Result<(), ShippingStorageError>;

    /// Só a conexão informada: uma reconexão concorrente não é afetada.
    async fn mark_rejected(
        &self,
        tenant_id: TenantId,
        connection_id: Uuid,
        now_unix: i64,
    ) -> Result<(), ShippingStorageError>;
}

/// Porta implementada pelo Catalog, dono de peso e medidas. Variante sem medidas fica de fora.
#[async_trait]
pub trait VariantPackageReader: Send + Sync {
    async fn variant_packages(
        &self,
        tenant_id: TenantId,
        variant_ids: &[Uuid],
    ) -> Result<HashMap<Uuid, PackageDimensions>, ShippingStorageError>;
}

/// Motivo para a cotação usar a tabela por região.
#[derive(Debug, Error)]
enum Fallback {
    #[error("the store does not use the carrier")]
    Disabled,
    #[error("the store is not connected")]
    NotConnected,
    #[error("a product has no weight and dimensions")]
    MissingPackage,
    #[error("shipping storage is unavailable")]
    Storage,
    #[error(transparent)]
    Gateway(#[from] CarrierGatewayError),
}

impl From<ShippingStorageError> for Fallback {
    fn from(_: ShippingStorageError) -> Self {
        Self::Storage
    }
}

/// Modalidades da transportadora para uma cotação.
#[derive(Clone)]
pub struct CarrierQuoter {
    repository: Arc<dyn CarrierRepository>,
    gateway: Arc<dyn CarrierGateway>,
    packages: Arc<dyn VariantPackageReader>,
    clock: Arc<dyn Clock>,
}

impl CarrierQuoter {
    pub fn new(
        repository: Arc<dyn CarrierRepository>,
        gateway: Arc<dyn CarrierGateway>,
        packages: Arc<dyn VariantPackageReader>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            repository,
            gateway,
            packages,
            clock,
        }
    }

    /// Vazio quando a cotação deve usar a tabela por região; o motivo só vai para o log.
    pub async fn methods(
        &self,
        tenant_id: TenantId,
        destination: &PostalCode,
        items: &[CartQuoteItem],
    ) -> Vec<ShippingMethodRule> {
        match self.request(tenant_id, destination, items).await {
            Ok(methods) => {
                if methods.is_empty() {
                    tracing::warn!(
                        tenant_id = %tenant_id.0,
                        "carrier returned no usable rate; using the regional table"
                    );
                }
                methods
            }
            Err(Fallback::Disabled) => Vec::new(),
            Err(reason) => {
                tracing::warn!(
                    tenant_id = %tenant_id.0,
                    reason = %reason,
                    "carrier quote unavailable; using the regional table"
                );
                Vec::new()
            }
        }
    }

    async fn request(
        &self,
        tenant_id: TenantId,
        destination: &PostalCode,
        items: &[CartQuoteItem],
    ) -> Result<Vec<ShippingMethodRule>, Fallback> {
        let settings = self.repository.settings(tenant_id).await?;
        let (true, Some(origin)) = (settings.enabled, settings.origin_postal_code) else {
            return Err(Fallback::Disabled);
        };
        let connection = self
            .repository
            .active_connection(tenant_id)
            .await?
            .ok_or(Fallback::NotConnected)?;
        let items = self.package_items(tenant_id, items).await?;
        let rates = match self
            .gateway
            .rates(&connection.token, &origin, destination, &items)
            .await
        {
            Err(CarrierGatewayError::Unauthorized) => {
                self.repository
                    .mark_rejected(tenant_id, connection.id, self.clock.now_unix())
                    .await?;
                return Err(CarrierGatewayError::Unauthorized.into());
            }
            other => other?,
        };
        Ok(carrier_methods(rates, settings.free_shipping_min_subtotal))
    }

    async fn package_items(
        &self,
        tenant_id: TenantId,
        items: &[CartQuoteItem],
    ) -> Result<Vec<PackageItem>, Fallback> {
        let variant_ids: Vec<Uuid> = items.iter().map(|item| item.variant_id).collect();
        let packages = self
            .packages
            .variant_packages(tenant_id, &variant_ids)
            .await?;
        let items = items
            .iter()
            .map(|item| {
                packages
                    .get(&item.variant_id)
                    .map(|dimensions| PackageItem {
                        quantity: item.quantity,
                        dimensions: *dimensions,
                    })
            })
            .collect::<Option<Vec<_>>>()
            .filter(|items| !items.is_empty());
        items.ok_or(Fallback::MissingPackage)
    }
}

fn place(postal_code: &str) -> Result<PostalCode, ShippingApplicationError> {
    PostalCode::parse(postal_code).map_err(|_| ShippingApplicationError::Internal)
}

/// Cota o pacote fixo; o erro de fora é nosso, o de dentro, da transportadora.
async fn probe(
    gateway: &dyn CarrierGateway,
    token: &CarrierToken,
    origin: &PostalCode,
) -> Result<Result<Vec<CarrierRate>, CarrierGatewayError>, ShippingApplicationError> {
    let destination = place(PROBE_DESTINATION)?;
    Ok(gateway
        .rates(token, origin, &destination, &[PROBE_ITEM])
        .await)
}

/// O que o Admin mostra da integração.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CarrierStatus {
    /// A plataforma está configurada para falar com a transportadora.
    pub available: bool,
    /// A loja também pode se conectar pela página da transportadora, sem colar o token.
    pub oauth_available: bool,
    pub settings: CarrierSettings,
    pub connection: Option<CarrierConnection>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StartedConnection {
    pub authorization_url: String,
    pub expires_at: i64,
}

/// Configuração e conexão da loja no Admin.
#[derive(Clone)]
pub struct CarrierService {
    identity: IdentityService,
    repository: Arc<dyn CarrierRepository>,
    gateway: Option<Arc<dyn CarrierGateway>>,
    authorizer: Option<Arc<dyn CarrierAuthorizer>>,
    clock: Arc<dyn Clock>,
}

impl CarrierService {
    pub fn new(
        identity: IdentityService,
        repository: Arc<dyn CarrierRepository>,
        gateway: Option<Arc<dyn CarrierGateway>>,
        authorizer: Option<Arc<dyn CarrierAuthorizer>>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            identity,
            repository,
            gateway,
            authorizer,
            clock,
        }
    }

    pub async fn status(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<CarrierStatus, ShippingApplicationError> {
        let tenant_id = require_permission(&self.identity, actor, Permission::ShippingRead).await?;
        self.current(tenant_id).await
    }

    pub async fn replace_settings(
        &self,
        actor: &AuthenticatedSession,
        settings: CarrierSettings,
    ) -> Result<CarrierStatus, ShippingApplicationError> {
        let tenant_id = self.manage(actor).await?;
        self.check_origin(tenant_id, &settings).await?;
        self.repository
            .replace_settings(tenant_id, actor.user_id, self.clock.now_unix(), &settings)
            .await
            .map_err(map_storage_error)?;
        self.current(tenant_id).await
    }

    /// Recusa a origem que a transportadora não conhece: com ela, toda cotação cairia na tabela.
    /// Só confere o que a loja vai usar, e outra falha da transportadora não impede de salvar.
    async fn check_origin(
        &self,
        tenant_id: TenantId,
        settings: &CarrierSettings,
    ) -> Result<(), ShippingApplicationError> {
        let (Some(gateway), true, Some(origin)) = (
            &self.gateway,
            settings.enabled,
            &settings.origin_postal_code,
        ) else {
            return Ok(());
        };
        let Some(connection) = self
            .repository
            .active_connection(tenant_id)
            .await
            .map_err(map_storage_error)?
        else {
            return Ok(());
        };
        match probe(gateway.as_ref(), &connection.token, origin).await? {
            Err(CarrierGatewayError::UnknownOrigin) => {
                Err(ShippingApplicationError::CarrierOriginNotFound)
            }
            Err(CarrierGatewayError::Unauthorized) => self
                .repository
                .mark_rejected(tenant_id, connection.id, self.clock.now_unix())
                .await
                .map_err(map_storage_error),
            Err(error) => {
                tracing::warn!(
                    tenant_id = %tenant_id.0,
                    reason = %error,
                    "carrier origin could not be checked"
                );
                Ok(())
            }
            Ok(_) => Ok(()),
        }
    }

    pub async fn start_connection(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<StartedConnection, ShippingApplicationError> {
        let tenant_id = self.manage(actor).await?;
        let authorizer = self.authorizer()?;
        let state =
            credentials::random_token_hex().map_err(|_| ShippingApplicationError::Internal)?;
        let expires_at = self
            .clock
            .now_unix()
            .saturating_add(AUTHORIZATION_TTL_SECONDS);
        self.repository
            .save_authorization(&AuthorizationRequest {
                tenant_id,
                user_id: actor.user_id,
                state_hash: credentials::token_hash(&state),
                expires_at,
            })
            .await
            .map_err(map_storage_error)?;
        Ok(StartedConnection {
            authorization_url: authorizer.authorization_url(&state),
            expires_at,
        })
    }

    /// Troca o código pelo token. A autorização é gasta antes da chamada: se ela falhar, o
    /// lojista recomeça.
    pub async fn complete_connection(
        &self,
        actor: &AuthenticatedSession,
        code: &str,
        state: &str,
    ) -> Result<(), ShippingApplicationError> {
        let tenant_id = self.manage(actor).await?;
        let authorizer = self.authorizer()?;
        let invalid = ShippingApplicationError::CarrierAuthorizationInvalid;
        if code.is_empty() || code.len() > MAX_CODE_BYTES {
            return Err(invalid);
        }
        let authorized = self
            .repository
            .consume_authorization(
                tenant_id,
                actor.user_id,
                &credentials::token_hash(state),
                self.clock.now_unix(),
            )
            .await
            .map_err(map_storage_error)?;
        if !authorized {
            return Err(invalid);
        }
        let token = authorizer
            .exchange_code(code, state)
            .await
            .map_err(|error| match error {
                CarrierGatewayError::Rejected | CarrierGatewayError::UnknownOrigin => invalid,
                CarrierGatewayError::Unauthorized | CarrierGatewayError::Unavailable => {
                    tracing::error!(
                        tenant_id = %tenant_id.0,
                        reason = %error,
                        "carrier authorization code could not be exchanged"
                    );
                    ShippingApplicationError::CarrierUnavailable
                }
            })?;
        self.repository
            .connect(tenant_id, actor.user_id, self.clock.now_unix(), &token)
            .await
            .map_err(map_storage_error)
    }

    /// Conecta com o token que o lojista gerou na conta dele. Só guarda um token que cota.
    pub async fn connect_token(
        &self,
        actor: &AuthenticatedSession,
        token: &str,
    ) -> Result<(), ShippingApplicationError> {
        let tenant_id = self.manage(actor).await?;
        let gateway = self
            .gateway
            .as_ref()
            .ok_or(ShippingApplicationError::CarrierNotConfigured)?;
        let token = token.trim();
        // Vai em um cabeçalho HTTP: só ASCII visível.
        if token.is_empty()
            || token.len() > MAX_TOKEN_BYTES
            || !token.bytes().all(|byte| byte.is_ascii_graphic())
        {
            return Err(ShippingApplicationError::CarrierTokenInvalid);
        }
        let token = CarrierToken::new(token.to_owned());
        let settings = self
            .repository
            .settings(tenant_id)
            .await
            .map_err(map_storage_error)?;
        let origin = match settings.origin_postal_code {
            Some(origin) if settings.enabled => origin,
            _ => place(PROBE_ORIGIN)?,
        };
        let rates =
            probe(gateway.as_ref(), &token, &origin)
                .await?
                .map_err(|error| match error {
                    CarrierGatewayError::UnknownOrigin => {
                        ShippingApplicationError::CarrierOriginNotFound
                    }
                    // O resto do pedido é fixo e válido: outra recusa é do token.
                    CarrierGatewayError::Unauthorized | CarrierGatewayError::Rejected => {
                        ShippingApplicationError::CarrierTokenInvalid
                    }
                    CarrierGatewayError::Unavailable => {
                        ShippingApplicationError::CarrierUnavailable
                    }
                })?;
        if rates.is_empty() {
            tracing::warn!(
                tenant_id = %tenant_id.0,
                "carrier returned no usable rate for the token check"
            );
            return Err(ShippingApplicationError::CarrierUnavailable);
        }
        self.repository
            .connect(tenant_id, actor.user_id, self.clock.now_unix(), &token)
            .await
            .map_err(map_storage_error)
    }

    pub async fn disconnect(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<(), ShippingApplicationError> {
        let tenant_id = self.manage(actor).await?;
        self.repository
            .disconnect(tenant_id, actor.user_id)
            .await
            .map_err(map_storage_error)
    }

    async fn manage(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<TenantId, ShippingApplicationError> {
        require_permission(&self.identity, actor, Permission::ShippingManage).await
    }

    fn authorizer(&self) -> Result<&Arc<dyn CarrierAuthorizer>, ShippingApplicationError> {
        self.authorizer
            .as_ref()
            .ok_or(ShippingApplicationError::CarrierNotConfigured)
    }

    async fn current(
        &self,
        tenant_id: TenantId,
    ) -> Result<CarrierStatus, ShippingApplicationError> {
        Ok(CarrierStatus {
            available: self.gateway.is_some(),
            oauth_available: self.authorizer.is_some(),
            settings: self
                .repository
                .settings(tenant_id)
                .await
                .map_err(map_storage_error)?,
            connection: self
                .repository
                .connection(tenant_id)
                .await
                .map_err(map_storage_error)?,
        })
    }
}

#[cfg(test)]
#[path = "../../tests/unit/shipping/carrier_service.rs"]
pub(crate) mod tests;
