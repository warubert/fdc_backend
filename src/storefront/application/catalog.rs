//! Catálogo público (ADR-030): só produtos publicados na vitrine e `active` no Catalog. A loja
//! vem do slug; busca, preço, ordenação e paginação são limitados.

use super::{PublicStoreAddress, StorefrontApplicationError, StorefrontRepositoryError};
use super::{StorefrontResolver, map_repository_error};
use crate::{
    application::Clock,
    application::MAX_PAGE_OFFSET,
    catalog::{
        VariantOption,
        application::{
            PublicCandidate, PublicCandidateFilter, PublicCategory, PublicCategoryRef,
            PublicDetail, PublicDetailVariant, PublicListPhoto, PublicVariantPhoto,
        },
    },
    identity::TenantId,
    media::{PhotoContent, PhotoFormat, PhotoStorage, StoredPhoto},
    storefront::CURRENCY,
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use std::{collections::HashSet, sync::Arc, time::Duration};
use thiserror::Error;
use uuid::Uuid;

pub const DEFAULT_CATALOG_LIMIT: u32 = 24;
pub const MAX_CATALOG_LIMIT: u32 = 48;
const SEARCH_CHARS: std::ops::RangeInclusive<usize> = 2..=100;
/// Partes inteira e decimal de um preço: até 99999999.99.
const MAX_PRICE_DIGITS: (usize, usize) = (8, 2);

/// Parâmetros como chegaram na URL.
#[derive(Clone, Debug, Default)]
pub struct RawCatalogQuery {
    pub q: Option<String>,
    pub category: Option<String>,
    pub min_price: Option<String>,
    pub max_price: Option<String>,
    pub available_only: Option<String>,
    pub sort: Option<String>,
    pub limit: Option<String>,
    pub offset: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
#[error("catalog query is invalid")]
pub struct InvalidCatalogQuery;

/// Ordenações permitidas; o desempate é sempre pelo ID do produto.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PublicSort {
    /// Publicados na vitrine mais recentemente primeiro.
    #[default]
    Newest,
    NameAsc,
    /// Pelo menor preço do produto, como na listagem.
    PriceAsc,
    PriceDesc,
}

/// Consulta validada e sempre limitada.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublicCatalogQuery {
    pub search: Option<String>,
    pub category_slug: Option<String>,
    pub min_price: Option<Decimal>,
    pub max_price: Option<Decimal>,
    pub available_only: bool,
    pub sort: PublicSort,
    pub limit: u32,
    pub offset: u32,
}

fn bounded(
    value: Option<&str>,
    default: u32,
    range: std::ops::RangeInclusive<u32>,
) -> Result<u32, InvalidCatalogQuery> {
    match value {
        None => Ok(default),
        Some(value) => value
            .parse()
            .ok()
            .filter(|number| range.contains(number))
            .ok_or(InvalidCatalogQuery),
    }
}

fn search_term(value: &str) -> Result<String, InvalidCatalogQuery> {
    let term = value.trim();
    if SEARCH_CHARS.contains(&term.chars().count()) && !term.chars().any(char::is_control) {
        Ok(term.to_owned())
    } else {
        Err(InvalidCatalogQuery)
    }
}

/// Só o formato `[a-z0-9-]` gerado pelo Catalog. Ele não limita o tamanho do slug, então
/// limitar aqui esconderia categorias listadas; o tamanho fica limitado pelo da URL.
fn category_slug(value: &str) -> Result<String, InvalidCatalogQuery> {
    if !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        Ok(value.to_owned())
    } else {
        Err(InvalidCatalogQuery)
    }
}

/// Decimal não negativo escrito só com dígitos e até duas casas.
fn price_bound(value: &str) -> Result<Decimal, InvalidCatalogQuery> {
    let digits = |part: &str, max: usize| {
        (1..=max).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_digit())
    };
    let valid = match value.split_once('.') {
        Some((integer, fraction)) => {
            digits(integer, MAX_PRICE_DIGITS.0) && digits(fraction, MAX_PRICE_DIGITS.1)
        }
        None => digits(value, MAX_PRICE_DIGITS.0),
    };
    if !valid {
        return Err(InvalidCatalogQuery);
    }
    value.parse().map_err(|_| InvalidCatalogQuery)
}

fn sort_key(value: &str) -> Result<PublicSort, InvalidCatalogQuery> {
    match value {
        "newest" => Ok(PublicSort::Newest),
        "name_asc" => Ok(PublicSort::NameAsc),
        "price_asc" => Ok(PublicSort::PriceAsc),
        "price_desc" => Ok(PublicSort::PriceDesc),
        _ => Err(InvalidCatalogQuery),
    }
}

impl PublicCatalogQuery {
    pub fn parse(raw: &RawCatalogQuery) -> Result<Self, InvalidCatalogQuery> {
        let min_price = raw.min_price.as_deref().map(price_bound).transpose()?;
        let max_price = raw.max_price.as_deref().map(price_bound).transpose()?;
        if min_price.zip(max_price).is_some_and(|(min, max)| min > max) {
            return Err(InvalidCatalogQuery);
        }
        let available_only = match raw.available_only.as_deref() {
            None | Some("false") => false,
            Some("true") => true,
            Some(_) => return Err(InvalidCatalogQuery),
        };
        Ok(Self {
            search: raw.q.as_deref().map(search_term).transpose()?,
            category_slug: raw.category.as_deref().map(category_slug).transpose()?,
            min_price,
            max_price,
            available_only,
            sort: raw
                .sort
                .as_deref()
                .map_or(Ok(PublicSort::default()), sort_key)?,
            limit: bounded(
                raw.limit.as_deref(),
                DEFAULT_CATALOG_LIMIT,
                1..=MAX_CATALOG_LIMIT,
            )?,
            offset: bounded(raw.offset.as_deref(), 0, 0..=MAX_PAGE_OFFSET)?,
        })
    }
}

/// Valor em BRL com duas casas exatas; os preços do Catalog nunca têm mais que isso.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Money {
    pub amount: Decimal,
    pub currency: &'static str,
}

impl Money {
    pub fn brl(mut amount: Decimal) -> Self {
        amount.rescale(2);
        Self {
            amount,
            currency: CURRENCY,
        }
    }
}

/// Estado de compra público: nunca uma quantidade.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PurchaseState {
    Purchasable,
    Unavailable,
}

/// Candidato do Catalog com o instante da publicação na vitrine.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProductCandidate {
    pub product: PublicCandidate,
    pub published_at: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublicProductItem {
    pub id: Uuid,
    pub name: String,
    pub slug: String,
    pub price_min: Money,
    pub price_max: Money,
    pub photo: Option<PublicListPhoto>,
    pub purchase_state: PurchaseState,
    pub requires_height: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublicCatalogPage {
    pub items: Vec<PublicProductItem>,
    pub total: u64,
    pub limit: u32,
    pub offset: u32,
}

/// A disponibilidade não pôde ser confirmada.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
#[error("variant availability is unavailable")]
pub struct AvailabilityUnavailable;

/// Porta da vitrine implementada pelo Inventory: só quais variantes têm saldo livre de reservas
/// ativas em `now_unix`, nunca quanto.
#[async_trait]
pub trait VariantAvailabilityReader: Send + Sync {
    async fn purchasable_variants(
        &self,
        tenant_id: TenantId,
        variant_ids: &[Uuid],
        now_unix: i64,
    ) -> Result<HashSet<Uuid>, AvailabilityUnavailable>;
}

/// Tempo máximo de espera pelo Inventory antes de tratar tudo como indisponível.
const AVAILABILITY_TIMEOUT: Duration = Duration::from_secs(2);

/// Leitura da disponibilidade com limite de tempo, comum às leituras públicas da vitrine.
#[derive(Clone)]
pub(super) struct AvailabilityCheck {
    reader: Arc<dyn VariantAvailabilityReader>,
    timeout: Duration,
}

impl AvailabilityCheck {
    pub(super) fn new(reader: Arc<dyn VariantAvailabilityReader>) -> Self {
        Self {
            reader,
            timeout: AVAILABILITY_TIMEOUT,
        }
    }

    /// Variantes compráveis e se a leitura foi confirmada. Falha ou demora do Inventory não
    /// derruba a vitrine: tudo vira indisponível e a resposta não pode ficar em cache.
    pub(super) async fn purchasable(
        &self,
        tenant_id: TenantId,
        variant_ids: &[Uuid],
        now_unix: i64,
    ) -> (HashSet<Uuid>, bool) {
        if variant_ids.is_empty() {
            return (HashSet::new(), true);
        }
        let read = self
            .reader
            .purchasable_variants(tenant_id, variant_ids, now_unix);
        match tokio::time::timeout(self.timeout, read).await {
            Ok(Ok(purchasable)) => (purchasable, true),
            Ok(Err(_)) => {
                tracing::warn!("variant availability read failed");
                (HashSet::new(), false)
            }
            Err(_) => {
                tracing::warn!("variant availability read timed out");
                (HashSet::new(), false)
            }
        }
    }
}

#[async_trait]
pub trait PublicCatalogReader: Send + Sync {
    /// Produtos publicados e `active` da loja, lidos em um mesmo instante do banco.
    async fn product_candidates(
        &self,
        tenant_id: TenantId,
        filter: &PublicCandidateFilter,
    ) -> Result<Vec<ProductCandidate>, StorefrontRepositoryError>;

    async fn categories(
        &self,
        tenant_id: TenantId,
    ) -> Result<Vec<PublicCategory>, StorefrontRepositoryError>;

    /// Produto visível pelo slug já normalizado.
    async fn product_detail(
        &self,
        tenant_id: TenantId,
        slug: &str,
    ) -> Result<Option<PublicDetail>, StorefrontRepositoryError>;

    /// Objeto da foto do produto, só se ele está visível.
    async fn product_photo(
        &self,
        tenant_id: TenantId,
        slug: &str,
    ) -> Result<Option<StoredPhoto>, StorefrontRepositoryError>;

    /// Objeto da foto de variante `active` de produto visível.
    async fn variant_photo(
        &self,
        tenant_id: TenantId,
        photo_id: Uuid,
    ) -> Result<Option<StoredPhoto>, StorefrontRepositoryError>;
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublicVariant {
    pub id: Uuid,
    pub name: String,
    pub sku: String,
    pub options: Vec<VariantOption>,
    pub price: Money,
    pub photos: Vec<PublicVariantPhoto>,
    pub purchase_state: PurchaseState,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublicProductDetail {
    pub id: Uuid,
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
    pub categories: Vec<PublicCategoryRef>,
    pub photo: Option<PhotoFormat>,
    pub variants: Vec<PublicVariant>,
    pub purchase_state: PurchaseState,
    pub requires_height: bool,
}

fn public_variant(variant: PublicDetailVariant, purchasable: &HashSet<Uuid>) -> PublicVariant {
    let state = purchase_state(purchasable.contains(&variant.id));
    PublicVariant {
        id: variant.id,
        name: variant.name,
        sku: variant.sku,
        options: variant.options,
        price: Money::brl(variant.price),
        photos: variant.photos,
        purchase_state: state,
    }
}

fn public_detail(detail: PublicDetail, purchasable: &HashSet<Uuid>) -> PublicProductDetail {
    let variants: Vec<PublicVariant> = detail
        .variants
        .into_iter()
        .map(|variant| public_variant(variant, purchasable))
        .collect();
    let state = purchase_state(
        variants
            .iter()
            .any(|variant| variant.purchase_state == PurchaseState::Purchasable),
    );
    PublicProductDetail {
        id: detail.id,
        name: detail.name,
        slug: detail.slug,
        description: detail.description,
        categories: detail.categories,
        photo: detail.photo,
        variants,
        purchase_state: state,
        requires_height: detail.requires_height,
    }
}

/// O Catalog gera slugs `[a-z0-9-]`; fora disso o produto não existe e não há consulta. Sem
/// limite de tamanho, como no Catalog.
fn public_product_slug(value: &str) -> Option<String> {
    let slug = value.trim().to_ascii_lowercase();
    (!slug.is_empty()
        && slug
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'))
    .then_some(slug)
}

fn purchase_state(purchasable: bool) -> PurchaseState {
    if purchasable {
        PurchaseState::Purchasable
    } else {
        PurchaseState::Unavailable
    }
}

/// Item pronto com as chaves de ordenação.
struct Ranked {
    published_at: i64,
    sort_name: String,
    item: PublicProductItem,
}

/// Item de vitrine da listagem, da homepage e das coleções; `None` para produto sem variante com
/// preço (não vendável).
pub(super) fn product_item(
    product: PublicCandidate,
    purchasable: &HashSet<Uuid>,
) -> Option<PublicProductItem> {
    let prices = || product.variants.iter().map(|variant| variant.price);
    let (min, max) = (prices().min()?, prices().max()?);
    let state = purchase_state(
        product
            .variants
            .iter()
            .any(|variant| purchasable.contains(&variant.id)),
    );
    Some(PublicProductItem {
        id: product.id,
        name: product.name,
        slug: product.slug,
        price_min: Money::brl(min),
        price_max: Money::brl(max),
        photo: product.photo,
        purchase_state: state,
        requires_height: product.requires_height,
    })
}

/// `None` para produto não vendável ou fora dos filtros.
fn rank(
    candidate: ProductCandidate,
    purchasable: &HashSet<Uuid>,
    query: &PublicCatalogQuery,
) -> Option<Ranked> {
    let ProductCandidate {
        product,
        published_at,
    } = candidate;
    let in_range = |price: Decimal| {
        query.min_price.is_none_or(|bound| price >= bound)
            && query.max_price.is_none_or(|bound| price <= bound)
    };
    // Com `available_only`, a mesma variante precisa estar na faixa e ser comprável.
    let matches = product.variants.iter().any(|variant| {
        in_range(variant.price) && (!query.available_only || purchasable.contains(&variant.id))
    });
    if !matches {
        return None;
    }
    let sort_name = product.sort_name.clone();
    Some(Ranked {
        published_at,
        sort_name,
        item: product_item(product, purchasable)?,
    })
}

/// Filtra, ordena e recorta a página em memória: o estado de compra vem de outro contexto.
fn paginate(
    candidates: Vec<ProductCandidate>,
    purchasable: &HashSet<Uuid>,
    query: &PublicCatalogQuery,
) -> PublicCatalogPage {
    let mut ranked: Vec<Ranked> = candidates
        .into_iter()
        .filter_map(|candidate| rank(candidate, purchasable, query))
        .collect();
    ranked.sort_by(|a, b| {
        let order = match query.sort {
            PublicSort::Newest => b.published_at.cmp(&a.published_at),
            PublicSort::NameAsc => a.sort_name.cmp(&b.sort_name),
            PublicSort::PriceAsc => a.item.price_min.amount.cmp(&b.item.price_min.amount),
            PublicSort::PriceDesc => b.item.price_min.amount.cmp(&a.item.price_min.amount),
        };
        order.then_with(|| a.item.id.cmp(&b.item.id))
    });
    let total = ranked.len() as u64;
    PublicCatalogPage {
        items: ranked
            .into_iter()
            .skip(query.offset as usize)
            .take(query.limit as usize)
            .map(|ranked| ranked.item)
            .collect(),
        total,
        limit: query.limit,
        offset: query.offset,
    }
}

/// Resposta pública e se pode ficar em cache.
#[derive(Clone, Debug)]
pub struct CatalogRead<T> {
    pub value: T,
    pub cacheable: bool,
}

#[derive(Clone)]
pub struct PublicCatalogService {
    resolver: StorefrontResolver,
    reader: Arc<dyn PublicCatalogReader>,
    availability: AvailabilityCheck,
    storage: Arc<dyn PhotoStorage>,
    clock: Arc<dyn Clock>,
}

impl PublicCatalogService {
    pub fn new(
        resolver: StorefrontResolver,
        reader: Arc<dyn PublicCatalogReader>,
        availability: Arc<dyn VariantAvailabilityReader>,
        storage: Arc<dyn PhotoStorage>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            resolver,
            reader,
            availability: AvailabilityCheck::new(availability),
            storage,
            clock,
        }
    }

    pub fn with_availability_timeout(mut self, timeout: Duration) -> Self {
        self.availability.timeout = timeout;
        self
    }

    /// `None` para loja ou produto não visível.
    pub async fn product(
        &self,
        slug: &str,
        product_slug: &str,
    ) -> Result<Option<CatalogRead<PublicProductDetail>>, StorefrontApplicationError> {
        let Some(product_slug) = public_product_slug(product_slug) else {
            return Ok(None);
        };
        let Some(tenant_id) = self.resolve(slug).await? else {
            return Ok(None);
        };
        let detail = self
            .reader
            .product_detail(tenant_id, &product_slug)
            .await
            .map_err(map_repository_error)?;
        let Some(detail) = detail.filter(|detail| !detail.variants.is_empty()) else {
            return Ok(None);
        };
        let variant_ids: Vec<Uuid> = detail.variants.iter().map(|variant| variant.id).collect();
        let (purchasable, confirmed) = self
            .availability
            .purchasable(tenant_id, &variant_ids, self.clock.now_unix())
            .await;
        Ok(Some(CatalogRead {
            value: public_detail(detail, &purchasable),
            cacheable: confirmed,
        }))
    }

    pub async fn product_photo(
        &self,
        slug: &str,
        product_slug: &str,
    ) -> Result<Option<PhotoContent>, StorefrontApplicationError> {
        let Some(product_slug) = public_product_slug(product_slug) else {
            return Ok(None);
        };
        let Some(tenant_id) = self.resolve(slug).await? else {
            return Ok(None);
        };
        let photo = self
            .reader
            .product_photo(tenant_id, &product_slug)
            .await
            .map_err(map_repository_error)?;
        self.content(photo).await
    }

    pub async fn variant_photo(
        &self,
        slug: &str,
        photo_id: Uuid,
    ) -> Result<Option<PhotoContent>, StorefrontApplicationError> {
        let Some(tenant_id) = self.resolve(slug).await? else {
            return Ok(None);
        };
        let photo = self
            .reader
            .variant_photo(tenant_id, photo_id)
            .await
            .map_err(map_repository_error)?;
        self.content(photo).await
    }

    /// Leitura do storage fora de qualquer transação.
    async fn content(
        &self,
        photo: Option<StoredPhoto>,
    ) -> Result<Option<PhotoContent>, StorefrontApplicationError> {
        let Some(photo) = photo else {
            return Ok(None);
        };
        let bytes = self
            .storage
            .get_photo(&photo.storage_key)
            .await
            .map_err(|_| StorefrontApplicationError::Storage)?;
        Ok(Some(PhotoContent {
            format: photo.format,
            bytes,
        }))
    }

    /// `None` quando a loja não resolve.
    pub async fn products(
        &self,
        slug: &str,
        query: &RawCatalogQuery,
    ) -> Result<Option<CatalogRead<PublicCatalogPage>>, StorefrontApplicationError> {
        let query =
            PublicCatalogQuery::parse(query).map_err(|_| StorefrontApplicationError::Validation)?;
        let Some(tenant_id) = self.resolve(slug).await? else {
            return Ok(None);
        };
        let filter = PublicCandidateFilter {
            search: query.search.clone(),
            category_slug: query.category_slug.clone(),
        };
        let candidates = self
            .reader
            .product_candidates(tenant_id, &filter)
            .await
            .map_err(map_repository_error)?;
        let variant_ids: Vec<Uuid> = candidates
            .iter()
            .flat_map(|candidate| candidate.product.variants.iter().map(|variant| variant.id))
            .collect();
        let (purchasable, confirmed) = self
            .availability
            .purchasable(tenant_id, &variant_ids, self.clock.now_unix())
            .await;
        Ok(Some(CatalogRead {
            value: paginate(candidates, &purchasable, &query),
            cacheable: confirmed,
        }))
    }

    pub async fn categories(
        &self,
        slug: &str,
    ) -> Result<Option<Vec<PublicCategory>>, StorefrontApplicationError> {
        let Some(tenant_id) = self.resolve(slug).await? else {
            return Ok(None);
        };
        self.reader
            .categories(tenant_id)
            .await
            .map(Some)
            .map_err(map_repository_error)
    }

    async fn resolve(&self, slug: &str) -> Result<Option<TenantId>, StorefrontApplicationError> {
        self.resolver
            .resolve(PublicStoreAddress::Slug(slug.to_owned()))
            .await
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/storefront/application/catalog.rs"]
mod tests;
