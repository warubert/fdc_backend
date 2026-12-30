//! Casos de uso de Shipping (ADR-033): regras de entrega da loja e cotação de frete.

use super::{
    PostalCode, QuoteComputation, QuoteConditions, QuoteInput, QuoteOption, RevalidationReason,
    ShippingError, ShippingMethodRule, ShippingRules, carrier_service::CarrierQuoter,
    compute_carrier_quote, compute_quote, revalidation_reason,
};
use crate::{
    application::Clock,
    identity::{
        Permission, TenantId, UserId,
        application::{AuthenticatedSession, IdentityError, IdentityService},
    },
    sales::application::CartCredential,
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum ShippingApplicationError {
    #[error("shipping input is invalid")]
    Validation,
    #[error("authentication is required")]
    Unauthenticated,
    #[error("shipping permission is required")]
    Forbidden,
    #[error("resource was not found")]
    NotFound,
    #[error("shipping regions overlap")]
    RegionsOverlap,
    #[error("the cart has nothing to quote")]
    CartNotQuotable,
    #[error("the postal code is not served")]
    NotAvailable,
    #[error("the platform has no carrier credentials")]
    CarrierNotConfigured,
    #[error("the carrier authorization is invalid or expired")]
    CarrierAuthorizationInvalid,
    #[error("the carrier does not know the origin postal code")]
    CarrierOriginNotFound,
    #[error("the carrier refused the access token")]
    CarrierTokenInvalid,
    #[error("the carrier is unavailable")]
    CarrierUnavailable,
    #[error("shipping storage is unavailable")]
    Storage,
    #[error("shipping operation failed")]
    Internal,
}

/// Falha ao ler ou gravar regras ou cotações.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
#[error("shipping storage is unavailable")]
pub struct ShippingStorageError;

/// Configuração vigente. Versão 0 e sem autor quando a loja nunca gravou uma.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ShippingSettings {
    pub version: i64,
    pub rules: ShippingRules,
    pub updated_at: Option<i64>,
    pub updated_by: Option<UserId>,
}

/// Decide, sobre a configuração bloqueada, as regras a gravar; `None` não muda nada.
pub type RulesChange = Box<dyn FnOnce(&ShippingSettings) -> Option<ShippingRules> + Send>;

#[async_trait]
pub trait ShippingRulesRepository: Send + Sync {
    async fn current(&self, tenant_id: TenantId) -> Result<ShippingSettings, ShippingStorageError>;

    /// Como [`Self::current`], mas só com a região que contém o CEP, se houver.
    async fn applicable(
        &self,
        tenant_id: TenantId,
        postal_code: &PostalCode,
    ) -> Result<ShippingSettings, ShippingStorageError>;

    /// Atomicamente: bloqueia a configuração, aplica `change` e, havendo mudança, substitui as
    /// regras, sobe a versão e audita o ator. Devolve a configuração resultante.
    async fn replace(
        &self,
        tenant_id: TenantId,
        actor: UserId,
        now_unix: i64,
        change: RulesChange,
    ) -> Result<ShippingSettings, ShippingStorageError>;
}

#[derive(Clone)]
pub struct ShippingRulesService {
    identity: IdentityService,
    repository: Arc<dyn ShippingRulesRepository>,
    clock: Arc<dyn Clock>,
}

impl ShippingRulesService {
    pub fn new(
        identity: IdentityService,
        repository: Arc<dyn ShippingRulesRepository>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            identity,
            repository,
            clock,
        }
    }

    pub async fn get(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<ShippingSettings, ShippingApplicationError> {
        let tenant_id = self.require(actor, Permission::ShippingRead).await?;
        self.repository
            .current(tenant_id)
            .await
            .map_err(map_storage_error)
    }

    /// Usado antes de olhar o corpo, para quem não pode gravar não receber erro de validação.
    pub async fn authorize_manage(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<(), ShippingApplicationError> {
        self.require(actor, Permission::ShippingManage)
            .await
            .map(|_| ())
    }

    /// Substitui a configuração inteira; conteúdo igual ao vigente não cria versão.
    pub async fn replace(
        &self,
        actor: &AuthenticatedSession,
        rules: ShippingRules,
    ) -> Result<ShippingSettings, ShippingApplicationError> {
        let tenant_id = self.require(actor, Permission::ShippingManage).await?;
        rules.validate().map_err(|error| match error {
            ShippingError::Validation { .. } => ShippingApplicationError::Validation,
            ShippingError::Overlap { first, second } => {
                tracing::info!(
                    tenant_id = %tenant_id.0,
                    first_region = %first,
                    second_region = %second,
                    "shipping rules rejected: overlapping regions"
                );
                ShippingApplicationError::RegionsOverlap
            }
        })?;
        self.repository
            .replace(
                tenant_id,
                actor.user_id,
                self.clock.now_unix(),
                Box::new(move |current| (current.rules != rules).then_some(rules)),
            )
            .await
            .map_err(map_storage_error)
    }

    async fn require(
        &self,
        actor: &AuthenticatedSession,
        permission: Permission,
    ) -> Result<TenantId, ShippingApplicationError> {
        require_permission(&self.identity, actor, permission).await
    }
}

pub(super) async fn require_permission(
    identity: &IdentityService,
    actor: &AuthenticatedSession,
    permission: Permission,
) -> Result<TenantId, ShippingApplicationError> {
    identity
        .require_permission(actor, permission)
        .await
        .map_err(|error| match error {
            IdentityError::Unauthenticated => ShippingApplicationError::Unauthenticated,
            IdentityError::Forbidden => ShippingApplicationError::Forbidden,
            IdentityError::Unavailable => ShippingApplicationError::Storage,
            IdentityError::Validation | IdentityError::Conflict | IdentityError::Internal => {
                ShippingApplicationError::Internal
            }
        })
}

/// Uma linha comprável do carrinho.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CartQuoteItem {
    pub variant_id: Uuid,
    pub quantity: u32,
}

/// O carrinho como Sales o recalculou agora.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CartQuoteBasis {
    pub tenant_id: TenantId,
    pub cart_id: Uuid,
    /// Impressão do conteúdo (variantes, quantidades e cupom), 32 bytes.
    pub fingerprint: Vec<u8>,
    pub subtotal_after_discount: Decimal,
    pub has_purchasable_line: bool,
    /// Só as linhas compráveis.
    pub items: Vec<CartQuoteItem>,
}

/// Porta sobre o Sales: resolve a loja, autentica e localiza o carrinho da credencial.
#[async_trait]
pub trait CartQuoteSource: Send + Sync {
    async fn quote_basis(
        &self,
        store_slug: &str,
        credential: &CartCredential,
    ) -> Result<CartQuoteBasis, ShippingApplicationError>;
}

/// Porta implementada pelo Storefront, dono do fuso da loja.
#[async_trait]
pub trait StoreTimezoneReader: Send + Sync {
    async fn store_timezone(&self, tenant_id: TenantId) -> Result<String, ShippingStorageError>;
}

/// Porta sobre o Consumers: CEP de um endereço do próprio consumidor autenticado. Endereço de
/// outra conta ou loja é `NotFound`.
#[async_trait]
pub trait ConsumerPostalCodeReader: Send + Sync {
    async fn postal_code(
        &self,
        store_slug: &str,
        bearer: &str,
        address_id: Uuid,
    ) -> Result<String, ShippingApplicationError>;
}

/// Cotação emitida: o snapshot e o carrinho a que pertence.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShippingQuote {
    pub id: Uuid,
    pub tenant_id: TenantId,
    pub cart_id: Uuid,
    pub cart_fingerprint: Vec<u8>,
    pub computation: QuoteComputation,
}

/// Cotações só são inseridas e lidas: nenhuma operação reescreve uma.
#[async_trait]
pub trait ShippingQuoteRepository: Send + Sync {
    async fn insert(&self, quote: &ShippingQuote) -> Result<(), ShippingStorageError>;

    async fn find(
        &self,
        tenant_id: TenantId,
        cart_id: Uuid,
        quote_id: Uuid,
    ) -> Result<Option<ShippingQuote>, ShippingStorageError>;
}

/// Destino pedido: exatamente um dos dois.
#[derive(Clone, Debug, Default)]
pub struct QuoteDestination {
    pub postal_code: Option<String>,
    pub address_id: Option<Uuid>,
}

/// Resultado da revalidação que o checkout usa (sem rota pública).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Revalidation {
    /// A cotação vale e nada relevante mudou.
    Current {
        quote: ShippingQuote,
        option: QuoteOption,
    },
    /// Uma cotação nova foi registrada; a anterior permanece como estava.
    Requoted {
        reason: RevalidationReason,
        previous_quote_id: Uuid,
        quote: ShippingQuote,
        /// A modalidade escolhida, reencontrada pelo nome; `None` se deixou de existir.
        option: Option<QuoteOption>,
        fee_changed: bool,
        window_changed: bool,
    },
    /// O código não existe na cotação informada; nada é registrado.
    MethodUnavailable { quote: ShippingQuote },
    /// Cotação inexistente, de outra loja ou de outro carrinho.
    NotFound,
    /// O CEP não é mais atendido.
    NotAvailable,
    /// O carrinho não tem item comprável.
    NotQuotable,
}

#[derive(Clone)]
pub struct ShippingQuoteService {
    carts: Arc<dyn CartQuoteSource>,
    timezones: Arc<dyn StoreTimezoneReader>,
    addresses: Arc<dyn ConsumerPostalCodeReader>,
    rules: Arc<dyn ShippingRulesRepository>,
    quotes: Arc<dyn ShippingQuoteRepository>,
    clock: Arc<dyn Clock>,
    carrier: Option<CarrierQuoter>,
}

impl ShippingQuoteService {
    pub fn new(
        carts: Arc<dyn CartQuoteSource>,
        timezones: Arc<dyn StoreTimezoneReader>,
        addresses: Arc<dyn ConsumerPostalCodeReader>,
        rules: Arc<dyn ShippingRulesRepository>,
        quotes: Arc<dyn ShippingQuoteRepository>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            carts,
            timezones,
            addresses,
            rules,
            quotes,
            clock,
            carrier: None,
        }
    }

    /// Prefere a transportadora nas lojas que a ligaram, com a tabela por região de reserva.
    pub fn with_carrier(mut self, carrier: CarrierQuoter) -> Self {
        self.carrier = Some(carrier);
        self
    }

    /// Cota o carrinho da credencial para o destino e registra o snapshot. Cada chamada cria
    /// uma cotação nova.
    pub async fn quote(
        &self,
        store_slug: &str,
        credential: &CartCredential,
        destination: QuoteDestination,
    ) -> Result<ShippingQuote, ShippingApplicationError> {
        // Loja e carrinho primeiro: sem acesso a eles a resposta não depende do destino.
        let basis = self.carts.quote_basis(store_slug, credential).await?;
        let postal_code = self
            .destination(store_slug, credential, destination)
            .await?;
        if !basis.has_purchasable_line {
            return Err(ShippingApplicationError::CartNotQuotable);
        }
        let conditions = self.conditions(basis.tenant_id, &postal_code).await?;
        let Some(quote) = self.compute(&conditions, &basis, &postal_code).await else {
            tracing::info!(
                tenant_id = %basis.tenant_id.0,
                postal_code_prefix = postal_code.prefix(),
                "shipping quote refused: postal code not served"
            );
            return Err(ShippingApplicationError::NotAvailable);
        };
        self.quotes
            .insert(&quote)
            .await
            .map_err(map_storage_error)?;
        tracing::info!(
            tenant_id = %basis.tenant_id.0,
            postal_code_prefix = postal_code.prefix(),
            "shipping quote issued"
        );
        Ok(quote)
    }

    /// Confere a cotação contra o carrinho, o CEP e as regras atuais. `basis` é o carrinho
    /// recalculado agora por quem chama.
    pub async fn revalidate(
        &self,
        tenant_id: TenantId,
        basis: &CartQuoteBasis,
        postal_code: &str,
        quote_id: Uuid,
        method_code: &str,
    ) -> Result<Revalidation, ShippingApplicationError> {
        let postal_code =
            PostalCode::parse(postal_code).map_err(|_| ShippingApplicationError::Validation)?;
        if basis.tenant_id != tenant_id {
            return Ok(Revalidation::NotFound);
        }
        let Some(issued) = self
            .quotes
            .find(tenant_id, basis.cart_id, quote_id)
            .await
            .map_err(map_storage_error)?
        else {
            return Ok(Revalidation::NotFound);
        };
        let Some(chosen) = issued
            .computation
            .options
            .iter()
            .find(|option| option.code.to_string() == method_code)
            .cloned()
        else {
            return Ok(Revalidation::MethodUnavailable { quote: issued });
        };
        if !basis.has_purchasable_line {
            return Ok(Revalidation::NotQuotable);
        }
        let conditions = self.conditions(tenant_id, &postal_code).await?;
        let reason = revalidation_reason(
            &issued.computation,
            &issued.cart_fingerprint,
            QuoteConditions {
                now_unix: self.clock.now_unix(),
                postal_code: &postal_code,
                cart_fingerprint: &basis.fingerprint,
                subtotal_after_discount: basis.subtotal_after_discount,
                rules_version: conditions.settings.version,
            },
        );
        let Some(reason) = reason else {
            return Ok(Revalidation::Current {
                quote: issued,
                option: chosen,
            });
        };
        let Some(quote) = self.compute(&conditions, basis, &postal_code).await else {
            return Ok(Revalidation::NotAvailable);
        };
        self.quotes
            .insert(&quote)
            .await
            .map_err(map_storage_error)?;
        let option = quote
            .computation
            .options
            .iter()
            .find(|option| option.name == chosen.name)
            .cloned();
        let fee_changed = option
            .as_ref()
            .is_some_and(|option| option.fee != chosen.fee);
        let window_changed = option.as_ref().is_some_and(|option| {
            (option.earliest_date, option.latest_date) != (chosen.earliest_date, chosen.latest_date)
        });
        Ok(Revalidation::Requoted {
            reason,
            previous_quote_id: quote_id,
            quote,
            option,
            fee_changed,
            window_changed,
        })
    }

    async fn destination(
        &self,
        store_slug: &str,
        credential: &CartCredential,
        destination: QuoteDestination,
    ) -> Result<PostalCode, ShippingApplicationError> {
        let raw = match (destination.postal_code, destination.address_id) {
            (Some(postal_code), None) => postal_code,
            (None, Some(address_id)) => {
                let CartCredential::Consumer(Some(bearer)) = credential else {
                    return Err(ShippingApplicationError::Unauthenticated);
                };
                self.addresses
                    .postal_code(store_slug, bearer, address_id)
                    .await?
            }
            (None, None) | (Some(_), Some(_)) => return Err(ShippingApplicationError::Validation),
        };
        PostalCode::parse(&raw).map_err(|_| ShippingApplicationError::Validation)
    }

    /// Cotação nova para o carrinho; `None` quando ninguém atende o CEP. A versão das regras foi
    /// lida antes da configuração da transportadora: uma mudança no meio é vista na revalidação.
    async fn compute(
        &self,
        conditions: &StoreConditions,
        basis: &CartQuoteBasis,
        postal_code: &PostalCode,
    ) -> Option<ShippingQuote> {
        let methods = match &self.carrier {
            Some(carrier) => {
                carrier
                    .methods(basis.tenant_id, postal_code, &basis.items)
                    .await
            }
            None => Vec::new(),
        };
        conditions.quote(basis, postal_code, self.clock.now_unix(), &methods)
    }

    /// Fuso e regras vigentes da loja para o CEP.
    async fn conditions(
        &self,
        tenant_id: TenantId,
        postal_code: &PostalCode,
    ) -> Result<StoreConditions, ShippingApplicationError> {
        let timezone = self
            .timezones
            .store_timezone(tenant_id)
            .await
            .map_err(map_storage_error)?;
        let settings = self
            .rules
            .applicable(tenant_id, postal_code)
            .await
            .map_err(map_storage_error)?;
        Ok(StoreConditions { timezone, settings })
    }
}

struct StoreConditions {
    timezone: String,
    settings: ShippingSettings,
}

impl StoreConditions {
    fn quote(
        &self,
        basis: &CartQuoteBasis,
        postal_code: &PostalCode,
        now_unix: i64,
        carrier_methods: &[ShippingMethodRule],
    ) -> Option<ShippingQuote> {
        let input = QuoteInput {
            rules: &self.settings.rules,
            rules_version: self.settings.version,
            postal_code,
            subtotal_after_discount: basis.subtotal_after_discount,
            timezone: &self.timezone,
            now_unix,
        };
        compute_carrier_quote(input, carrier_methods)
            .or_else(|| compute_quote(input))
            .map(|computation| ShippingQuote {
                id: Uuid::new_v4(),
                tenant_id: basis.tenant_id,
                cart_id: basis.cart_id,
                cart_fingerprint: basis.fingerprint.clone(),
                computation,
            })
    }
}

pub(super) fn map_storage_error(_: ShippingStorageError) -> ShippingApplicationError {
    ShippingApplicationError::Storage
}

#[cfg(test)]
#[path = "../../tests/unit/shipping/application.rs"]
mod tests;
