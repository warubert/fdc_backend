//! Casos de uso do carrinho (ADR-032). A loja vem sempre do slug resolvido; preço,
//! disponibilidade e cupom chegam por portas dos contextos donos.

use super::{
    CartLine, CartSummary, CartToken, CouponState, Quantity, SalesError, cart_fingerprint_input,
    price_cart, unpriced_cart,
};
use crate::{application::Clock, credentials, identity::TenantId};
use async_trait::async_trait;
use rust_decimal::Decimal;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};
use thiserror::Error;
use uuid::Uuid;

pub use super::{LineOption, PurchasableVariant};

/// Falha ao ler Catalog, publicação ou o próprio carrinho.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
#[error("cart data is unavailable")]
pub struct SalesStorageError;

/// Variantes que podem ser compradas agora (publicadas, ativas e com preço).
#[async_trait]
pub trait PurchasableVariantReader: Send + Sync {
    /// Por `variant_id`; pares `(product_id, variant_id)` que não casam são omitidos.
    async fn purchasable_variants(
        &self,
        tenant_id: TenantId,
        lines: &[(Uuid, Uuid)],
    ) -> Result<HashMap<Uuid, PurchasableVariant>, SalesStorageError>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
#[error("stock availability is unavailable")]
pub struct StockUnavailable;

/// Porta implementada pelo Inventory: só se o saldo cobre a quantidade, nunca quanto há.
#[async_trait]
pub trait StockSufficiencyReader: Send + Sync {
    async fn sufficient_variants(
        &self,
        tenant_id: TenantId,
        lines: &[(Uuid, u32)],
        now_unix: i64,
    ) -> Result<HashSet<Uuid>, StockUnavailable>;
}

/// Tempo máximo de espera pelo Inventory antes de tratar tudo como indisponível.
const AVAILABILITY_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CouponOutcome {
    /// Código normalizado e desconto para o subtotal informado.
    Applicable {
        code: String,
        discount: Decimal,
    },
    NotApplicable,
}

/// Porta implementada pelo Promotions, dono das regras e dos usos do cupom.
#[async_trait]
pub trait CouponEvaluator: Send + Sync {
    async fn evaluate(
        &self,
        tenant_id: TenantId,
        code: &str,
        customer_id: Option<Uuid>,
        subtotal: Decimal,
        now_unix: i64,
    ) -> Result<CouponOutcome, SalesStorageError>;
}

/// Só vitrine aberta resolve.
#[async_trait]
pub trait StoreResolver: Send + Sync {
    async fn resolve_store(&self, slug: &str) -> Result<Option<TenantId>, SalesStorageError>;
}

/// Consumidor autenticado nesta loja.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ConsumerIdentity {
    pub tenant_id: TenantId,
    pub account_id: Uuid,
    pub customer_id: Uuid,
}

/// Sessão do consumidor (ADR-031), validada por quem a emite: inválida é `Unauthenticated`.
#[async_trait]
pub trait ConsumerAuthenticator: Send + Sync {
    async fn authenticate(
        &self,
        store_slug: &str,
        token: Option<&str>,
    ) -> Result<ConsumerIdentity, CartError>;
}

/// O que a junção não conseguiu levar para o carrinho da conta.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MergeReport {
    pub capped: Vec<Uuid>,
    pub dropped: Vec<Uuid>,
}

/// A quem pertence o carrinho procurado.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CartOwner {
    /// SHA-256 do token do convidado; só alcança carrinho sem conta.
    Guest(Vec<u8>),
    /// Carrinho ativo da conta.
    Account(Uuid),
}

/// Carrinho persistido. Não carrega preço nem total.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoredCart {
    pub id: Uuid,
    /// Na ordem de inclusão.
    pub lines: Vec<CartLine>,
    /// Código normalizado, reavaliado a cada leitura.
    pub coupon_code: Option<String>,
    /// Instante RFC 3339 em UTC.
    pub expires_at: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum CartRepositoryError {
    #[error("cart or line was not found")]
    NotFound,
    #[error(transparent)]
    Rule(#[from] SalesError),
    #[error("cart storage is unavailable")]
    Storage,
}

/// Carrinhos ativos: expirado ou mesclado não existe. Toda mutação trava o carrinho, renova a
/// expiração e devolve o estado resultante.
#[async_trait]
pub trait CartRepository: Send + Sync {
    async fn create_guest(
        &self,
        tenant_id: TenantId,
        token_hash: &[u8],
    ) -> Result<StoredCart, CartRepositoryError>;

    /// O carrinho ativo da conta, criado se não existir; o expirado é substituído. `true`
    /// quando foi criado agora.
    async fn open_account(
        &self,
        tenant_id: TenantId,
        account_id: Uuid,
        token_hash: &[u8],
    ) -> Result<(StoredCart, bool), CartRepositoryError>;

    /// Junta o carrinho de convidado ao da conta numa transação. `None` no relatório quando
    /// essa conta já o tinha recebido; de outra conta, `NotFound`.
    async fn merge(
        &self,
        tenant_id: TenantId,
        guest_token_hash: &[u8],
        account_id: Uuid,
    ) -> Result<(StoredCart, Option<MergeReport>), CartRepositoryError>;

    /// Não renova a expiração.
    async fn find(
        &self,
        tenant_id: TenantId,
        owner: &CartOwner,
    ) -> Result<Option<StoredCart>, CartRepositoryError>;

    /// Renova a expiração e devolve o novo instante.
    async fn touch(
        &self,
        tenant_id: TenantId,
        cart_id: Uuid,
    ) -> Result<String, CartRepositoryError>;

    /// Soma na linha da variante ou abre uma, pelas regras de [`super::quantity_after_add`].
    async fn add_item(
        &self,
        tenant_id: TenantId,
        owner: &CartOwner,
        line: CartLine,
    ) -> Result<StoredCart, CartRepositoryError>;

    async fn set_quantity(
        &self,
        tenant_id: TenantId,
        owner: &CartOwner,
        variant_id: Uuid,
        quantity: Quantity,
    ) -> Result<StoredCart, CartRepositoryError>;

    async fn remove_item(
        &self,
        tenant_id: TenantId,
        owner: &CartOwner,
        variant_id: Uuid,
    ) -> Result<StoredCart, CartRepositoryError>;

    /// `None` remove o cupom; repetir não é erro.
    async fn set_coupon(
        &self,
        tenant_id: TenantId,
        owner: &CartOwner,
        code: Option<&str>,
    ) -> Result<StoredCart, CartRepositoryError>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum CartError {
    #[error("cart input is invalid")]
    Validation,
    #[error("authentication is required")]
    Unauthenticated,
    #[error("resource was not found")]
    NotFound,
    #[error("item cannot be purchased")]
    ItemNotPurchasable,
    #[error("cart line limit was reached")]
    LineLimit,
    #[error("coupon is not applicable")]
    CouponNotApplicable,
    #[error("cart storage is unavailable")]
    Storage,
    #[error("cart operation failed")]
    Internal,
}

/// Como a requisição se identificou. `Debug` nunca mostra o token nem o bearer.
#[derive(Clone)]
pub enum CartCredential {
    /// Valor de `X-Cart-Token`, se veio.
    Guest(Option<String>),
    /// Valor do bearer quando há `Authorization`; nunca cai para convidado.
    Consumer(Option<String>),
}

impl std::fmt::Debug for CartCredential {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (kind, value) = match self {
            Self::Guest(value) => ("Guest", value),
            Self::Consumer(value) => ("Consumer", value),
        };
        let shown = value.as_ref().map(|_| "[REDACTED]");
        formatter.debug_tuple(kind).field(&shown).finish()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct AddItem {
    pub product_id: Uuid,
    pub variant_id: Uuid,
    pub quantity: u32,
}

/// Resumo recalculado agora.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CartView {
    pub summary: CartSummary,
    pub expires_at: String,
}

/// O carrinho como base de um cálculo de outro contexto (frete, ADR-033).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QuoteBasis {
    pub tenant_id: TenantId,
    pub cart_id: Uuid,
    pub customer_id: Option<Uuid>,
    /// SHA-256 do conteúdo (variantes, quantidades e cupom).
    pub fingerprint: Vec<u8>,
    /// Total dos itens compráveis depois do cupom.
    pub subtotal_after_discount: Decimal,
    pub has_purchasable_line: bool,
    /// Variante e quantidade das linhas compráveis.
    pub items: Vec<(Uuid, u32)>,
}

#[derive(Debug)]
pub struct CreatedCart {
    pub view: CartView,
    /// Só na criação de carrinho de convidado.
    pub token: Option<CartToken>,
    pub created: bool,
}

#[derive(Debug)]
pub struct MergedCart {
    pub view: CartView,
    pub report: Option<MergeReport>,
}

/// Quem está comprando: o convidado pelo hash do token do carrinho, ou o consumidor.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Buyer {
    /// `None` quando o token não veio ou é malformado.
    Guest {
        token_hash: Option<Vec<u8>>,
    },
    Consumer(ConsumerIdentity),
}

/// O carrinho recalculado agora, como base do checkout (ADR-034).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CheckoutBasis {
    pub cart_id: Uuid,
    /// SHA-256 do conteúdo (variantes, quantidades e cupom).
    pub fingerprint: Vec<u8>,
    pub coupon_code: Option<String>,
    pub summary: CartSummary,
}

/// Loja e dono já verificados.
struct Access {
    tenant_id: TenantId,
    owner: CartOwner,
    /// Cliente do CRM do consumidor autenticado, para o limite por consumidor.
    customer_id: Option<Uuid>,
}

#[derive(Clone)]
pub struct CartService {
    stores: Arc<dyn StoreResolver>,
    repository: Arc<dyn CartRepository>,
    variants: Arc<dyn PurchasableVariantReader>,
    stock: Arc<dyn StockSufficiencyReader>,
    coupons: Arc<dyn CouponEvaluator>,
    clock: Arc<dyn Clock>,
    consumers: Arc<dyn ConsumerAuthenticator>,
    availability_timeout: Duration,
}

impl CartService {
    pub fn new(
        stores: Arc<dyn StoreResolver>,
        repository: Arc<dyn CartRepository>,
        variants: Arc<dyn PurchasableVariantReader>,
        stock: Arc<dyn StockSufficiencyReader>,
        coupons: Arc<dyn CouponEvaluator>,
        clock: Arc<dyn Clock>,
        consumers: Arc<dyn ConsumerAuthenticator>,
    ) -> Self {
        Self {
            stores,
            repository,
            variants,
            stock,
            coupons,
            clock,
            consumers,
            availability_timeout: AVAILABILITY_TIMEOUT,
        }
    }

    pub fn with_availability_timeout(mut self, timeout: Duration) -> Self {
        self.availability_timeout = timeout;
        self
    }

    pub async fn create(
        &self,
        slug: &str,
        credential: &CartCredential,
    ) -> Result<CreatedCart, CartError> {
        let tenant_id = self.store(slug).await?;
        match credential {
            // O token apresentado, se houver, não é reaproveitado.
            CartCredential::Guest(_) => {
                let token = new_token()?;
                let hash = credentials::token_hash(token.expose());
                let cart = self
                    .repository
                    .create_guest(tenant_id, &hash)
                    .await
                    .map_err(map_repository_error)?;
                let access = Access {
                    tenant_id,
                    owner: CartOwner::Guest(hash),
                    customer_id: None,
                };
                Ok(CreatedCart {
                    view: self.committed_view(&access, cart).await,
                    token: Some(token),
                    created: true,
                })
            }
            CartCredential::Consumer(bearer) => {
                let consumer = self.consumers.authenticate(slug, bearer.as_deref()).await?;
                // O carrinho da conta não tem token utilizável: o hash é de um aleatório.
                let token = new_token()?;
                let (cart, created) = self
                    .repository
                    .open_account(
                        consumer.tenant_id,
                        consumer.account_id,
                        &credentials::token_hash(token.expose()),
                    )
                    .await
                    .map_err(map_repository_error)?;
                Ok(CreatedCart {
                    view: self.committed_view(&account_access(consumer), cart).await,
                    token: None,
                    created,
                })
            }
        }
    }

    /// Entrada na conta com um carrinho de convidado.
    pub async fn merge(
        &self,
        slug: &str,
        bearer: Option<&str>,
        cart_token: Option<&str>,
    ) -> Result<MergedCart, CartError> {
        self.store(slug).await?;
        let consumer = self.consumers.authenticate(slug, bearer).await?;
        let token = cart_token
            .and_then(CartToken::parse)
            .ok_or(CartError::NotFound)?;
        let (cart, report) = self
            .repository
            .merge(
                consumer.tenant_id,
                &credentials::token_hash(token.expose()),
                consumer.account_id,
            )
            .await
            .map_err(map_repository_error)?;
        Ok(MergedCart {
            view: self.committed_view(&account_access(consumer), cart).await,
            report,
        })
    }

    /// Loja e carrinho alcançáveis por esta credencial; usado antes de recusar um corpo
    /// inválido.
    pub async fn check_access(
        &self,
        slug: &str,
        credential: &CartCredential,
    ) -> Result<(), CartError> {
        self.open(slug, credential).await.map(|_| ())
    }

    pub async fn get(
        &self,
        slug: &str,
        credential: &CartCredential,
    ) -> Result<CartView, CartError> {
        let (access, mut cart) = self.open(slug, credential).await?;
        cart.expires_at = self
            .repository
            .touch(access.tenant_id, cart.id)
            .await
            .map_err(map_repository_error)?;
        self.view(&access, cart).await
    }

    /// Loja e identidade, sem exigir que o carrinho exista: a repetição de um checkout chega
    /// depois do carrinho ter sido consumido.
    pub async fn identify(
        &self,
        slug: &str,
        credential: &CartCredential,
    ) -> Result<(TenantId, Buyer), CartError> {
        let tenant_id = self.store(slug).await?;
        let buyer = match credential {
            CartCredential::Guest(token) => Buyer::Guest {
                token_hash: token
                    .as_deref()
                    .and_then(CartToken::parse)
                    .map(|token| credentials::token_hash(token.expose())),
            },
            CartCredential::Consumer(bearer) => {
                Buyer::Consumer(self.consumers.authenticate(slug, bearer.as_deref()).await?)
            }
        };
        Ok((tenant_id, buyer))
    }

    /// Recalcula o carrinho do comprador sem renovar a expiração.
    pub async fn checkout_basis(
        &self,
        tenant_id: TenantId,
        buyer: &Buyer,
    ) -> Result<CheckoutBasis, CartError> {
        let access = match buyer {
            Buyer::Guest { token_hash } => Access {
                tenant_id,
                owner: CartOwner::Guest(token_hash.clone().ok_or(CartError::NotFound)?),
                customer_id: None,
            },
            Buyer::Consumer(consumer) => account_access(*consumer),
        };
        let cart = self
            .repository
            .find(access.tenant_id, &access.owner)
            .await
            .map_err(map_repository_error)?
            .ok_or(CartError::NotFound)?;
        let cart_id = cart.id;
        let coupon_code = cart.coupon_code.clone();
        let fingerprint =
            credentials::token_hash(&cart_fingerprint_input(&cart.lines, coupon_code.as_deref()));
        let summary = self.view(&access, cart).await?.summary;
        Ok(CheckoutBasis {
            cart_id,
            fingerprint,
            coupon_code,
            summary,
        })
    }

    /// Recalcula o carrinho sem renovar a expiração.
    pub async fn quote_basis(
        &self,
        slug: &str,
        credential: &CartCredential,
    ) -> Result<QuoteBasis, CartError> {
        let (access, cart) = self.open(slug, credential).await?;
        let cart_id = cart.id;
        let fingerprint = credentials::token_hash(&cart_fingerprint_input(
            &cart.lines,
            cart.coupon_code.as_deref(),
        ));
        let summary = self.view(&access, cart).await?.summary;
        let items = summary.purchasable_items();
        Ok(QuoteBasis {
            tenant_id: access.tenant_id,
            cart_id,
            customer_id: access.customer_id,
            fingerprint,
            subtotal_after_discount: summary.total,
            has_purchasable_line: !items.is_empty(),
            items,
        })
    }

    pub async fn add_item(
        &self,
        slug: &str,
        credential: &CartCredential,
        item: AddItem,
    ) -> Result<CartView, CartError> {
        let (access, _) = self.open(slug, credential).await?;
        let quantity = Quantity::new(item.quantity).map_err(map_sales_error)?;
        // Leitura do Catalog fora da transação de escrita.
        let found = self
            .variants
            .purchasable_variants(access.tenant_id, &[(item.product_id, item.variant_id)])
            .await
            .map_err(|_| CartError::Storage)?;
        if !found.contains_key(&item.variant_id) {
            return Err(CartError::ItemNotPurchasable);
        }
        let line = CartLine {
            product_id: item.product_id,
            variant_id: item.variant_id,
            quantity,
        };
        let cart = self
            .repository
            .add_item(access.tenant_id, &access.owner, line)
            .await
            .map_err(map_repository_error)?;
        Ok(self.committed_view(&access, cart).await)
    }

    pub async fn set_quantity(
        &self,
        slug: &str,
        credential: &CartCredential,
        variant_id: Uuid,
        quantity: u32,
    ) -> Result<CartView, CartError> {
        let (access, _) = self.open(slug, credential).await?;
        let quantity = Quantity::new(quantity).map_err(map_sales_error)?;
        let cart = self
            .repository
            .set_quantity(access.tenant_id, &access.owner, variant_id, quantity)
            .await
            .map_err(map_repository_error)?;
        Ok(self.committed_view(&access, cart).await)
    }

    pub async fn remove_item(
        &self,
        slug: &str,
        credential: &CartCredential,
        variant_id: Uuid,
    ) -> Result<CartView, CartError> {
        let (access, _) = self.open(slug, credential).await?;
        let cart = self
            .repository
            .remove_item(access.tenant_id, &access.owner, variant_id)
            .await
            .map_err(map_repository_error)?;
        Ok(self.committed_view(&access, cart).await)
    }

    /// Só grava o código se ele vale agora para o subtotal comprável; não consome uso.
    pub async fn apply_coupon(
        &self,
        slug: &str,
        credential: &CartCredential,
        code: &str,
    ) -> Result<CartView, CartError> {
        let (access, cart) = self.open(slug, credential).await?;
        let subtotal = self.price(access.tenant_id, &cart).await?.subtotal;
        let code = match self.evaluate(&access, code, subtotal).await? {
            CouponOutcome::Applicable { code, .. } => code,
            CouponOutcome::NotApplicable => return Err(CartError::CouponNotApplicable),
        };
        let cart = self
            .repository
            .set_coupon(access.tenant_id, &access.owner, Some(&code))
            .await
            .map_err(map_repository_error)?;
        Ok(self.committed_view(&access, cart).await)
    }

    pub async fn remove_coupon(
        &self,
        slug: &str,
        credential: &CartCredential,
    ) -> Result<CartView, CartError> {
        let (access, _) = self.open(slug, credential).await?;
        let cart = self
            .repository
            .set_coupon(access.tenant_id, &access.owner, None)
            .await
            .map_err(map_repository_error)?;
        Ok(self.committed_view(&access, cart).await)
    }

    /// Loja ausente, fechada ou pendente é `NotFound`.
    async fn store(&self, slug: &str) -> Result<TenantId, CartError> {
        self.stores
            .resolve_store(slug)
            .await
            .map_err(|_| CartError::Storage)?
            .ok_or(CartError::NotFound)
    }

    /// Loja, depois credencial, depois o carrinho.
    async fn open(
        &self,
        slug: &str,
        credential: &CartCredential,
    ) -> Result<(Access, StoredCart), CartError> {
        let tenant_id = self.store(slug).await?;
        let access = match credential {
            CartCredential::Guest(token) => {
                let token = token
                    .as_deref()
                    .and_then(CartToken::parse)
                    .ok_or(CartError::NotFound)?;
                Access {
                    tenant_id,
                    owner: CartOwner::Guest(credentials::token_hash(token.expose())),
                    customer_id: None,
                }
            }
            CartCredential::Consumer(bearer) => {
                account_access(self.consumers.authenticate(slug, bearer.as_deref()).await?)
            }
        };
        let cart = self
            .repository
            .find(access.tenant_id, &access.owner)
            .await
            .map_err(map_repository_error)?
            .ok_or(CartError::NotFound)?;
        Ok((access, cart))
    }

    /// Preço e estado de cada linha com os dados atuais; nada é lido do cliente.
    async fn price(
        &self,
        tenant_id: TenantId,
        cart: &StoredCart,
    ) -> Result<CartSummary, CartError> {
        let pairs: Vec<(Uuid, Uuid)> = cart
            .lines
            .iter()
            .map(|line| (line.product_id, line.variant_id))
            .collect();
        let variants = if pairs.is_empty() {
            HashMap::new()
        } else {
            self.variants
                .purchasable_variants(tenant_id, &pairs)
                .await
                .map_err(|_| CartError::Storage)?
        };
        let quantities: Vec<(Uuid, u32)> = cart
            .lines
            .iter()
            .filter(|line| variants.contains_key(&line.variant_id))
            .map(|line| (line.variant_id, line.quantity.get()))
            .collect();
        let sufficient = self.sufficient(tenant_id, &quantities).await;
        Ok(price_cart(&cart.lines, &variants, sufficient.as_ref()))
    }

    async fn evaluate(
        &self,
        access: &Access,
        code: &str,
        subtotal: Decimal,
    ) -> Result<CouponOutcome, CartError> {
        self.coupons
            .evaluate(
                access.tenant_id,
                code,
                access.customer_id,
                subtotal,
                self.clock.now_unix(),
            )
            .await
            .map_err(|_| CartError::Storage)
    }

    /// Resumo com o cupom gravado reavaliado agora.
    async fn view(&self, access: &Access, cart: StoredCart) -> Result<CartView, CartError> {
        let mut summary = self.price(access.tenant_id, &cart).await?;
        if let Some(code) = cart.coupon_code {
            let outcome = self.evaluate(access, &code, summary.subtotal).await?;
            summary.apply_coupon(coupon_state(code, outcome));
        }
        Ok(CartView {
            summary,
            expires_at: cart.expires_at,
        })
    }

    /// Resumo depois de um comando já gravado: uma leitura que falha degrada o resumo em vez
    /// de virar erro, porque repetir o comando somaria a mudança de novo.
    async fn committed_view(&self, access: &Access, cart: StoredCart) -> CartView {
        let (mut summary, priced) = match self.price(access.tenant_id, &cart).await {
            Ok(summary) => (summary, true),
            Err(_) => {
                tracing::warn!("cart catalog read failed after a committed change");
                (unpriced_cart(&cart.lines), false)
            }
        };
        if let Some(code) = cart.coupon_code {
            let outcome = if priced {
                self.evaluate(access, &code, summary.subtotal).await.ok()
            } else {
                None
            };
            match outcome {
                Some(outcome) => summary.apply_coupon(coupon_state(code, outcome)),
                None => {
                    if priced {
                        tracing::warn!("cart coupon evaluation failed after a committed change");
                    }
                    summary.coupon_unconfirmed(code);
                }
            }
        }
        CartView {
            summary,
            expires_at: cart.expires_at,
        }
    }

    /// `None` quando a leitura falha ou demora: o carrinho é montado de forma conservadora.
    async fn sufficient(
        &self,
        tenant_id: TenantId,
        lines: &[(Uuid, u32)],
    ) -> Option<HashSet<Uuid>> {
        if lines.is_empty() {
            return Some(HashSet::new());
        }
        let read = self
            .stock
            .sufficient_variants(tenant_id, lines, self.clock.now_unix());
        match tokio::time::timeout(self.availability_timeout, read).await {
            Ok(Ok(sufficient)) => Some(sufficient),
            Ok(Err(_)) => {
                tracing::warn!("cart stock sufficiency read failed");
                None
            }
            Err(_) => {
                tracing::warn!("cart stock sufficiency read timed out");
                None
            }
        }
    }
}

fn coupon_state(code: String, outcome: CouponOutcome) -> CouponState {
    match outcome {
        CouponOutcome::Applicable { discount, .. } => CouponState::Applied { code, discount },
        CouponOutcome::NotApplicable => CouponState::NotApplicable { code },
    }
}

fn account_access(consumer: ConsumerIdentity) -> Access {
    Access {
        tenant_id: consumer.tenant_id,
        owner: CartOwner::Account(consumer.account_id),
        customer_id: Some(consumer.customer_id),
    }
}

fn new_token() -> Result<CartToken, CartError> {
    credentials::random_token_hex()
        .ok()
        .and_then(|token| CartToken::parse(&token))
        .ok_or(CartError::Internal)
}

fn map_sales_error(error: SalesError) -> CartError {
    match error {
        SalesError::Validation => CartError::Validation,
        SalesError::LineLimit => CartError::LineLimit,
    }
}

fn map_repository_error(error: CartRepositoryError) -> CartError {
    match error {
        CartRepositoryError::NotFound => CartError::NotFound,
        CartRepositoryError::Rule(error) => map_sales_error(error),
        CartRepositoryError::Storage => CartError::Storage,
    }
}

#[cfg(test)]
#[path = "../../tests/unit/sales/application.rs"]
mod tests;
