//! Storefront (ADR-028): configurações públicas, endereço da loja, coleções de merchandising e
//! homepage. Produtos são referenciados pelo ID; o cadastro pertence ao Catalog.

use crate::catalog::ProductStatus;
use slug::slugify;
use std::{collections::HashSet, net::Ipv4Addr};
use thiserror::Error;
use uuid::Uuid;

pub mod application;
pub mod infrastructure;

pub const MAX_COLLECTION_PRODUCTS: usize = 200;
pub const MAX_HOMEPAGE_SECTIONS: usize = 30;
pub const MAX_SECTION_PRODUCTS: usize = 24;
pub const MAX_DOMAINS: usize = 5;
pub const CURRENCY: &str = "BRL";
pub const DEFAULT_TIMEZONE: &str = "America/Sao_Paulo";
/// Posições de banner, iguais às do Content Management (um teste garante a igualdade).
/// Posições de banner da homepage; `store_header` fica fora dela (ADR-038).
pub const BANNER_PLACEMENTS: [&str; 2] = ["home_hero", "home_secondary"];
pub const BRAZILIAN_TIMEZONES: [&str; 16] = [
    "America/Noronha",
    "America/Belem",
    "America/Fortaleza",
    "America/Recife",
    "America/Araguaina",
    "America/Maceio",
    "America/Bahia",
    "America/Sao_Paulo",
    "America/Campo_Grande",
    "America/Cuiaba",
    "America/Santarem",
    "America/Porto_Velho",
    "America/Boa_Vista",
    "America/Manaus",
    "America/Eirunepe",
    "America/Rio_Branco",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum StorefrontError {
    #[error("storefront input is invalid")]
    Validation,
    #[error("the transition is not allowed in the current state")]
    InvalidTransition,
    #[error("the slug can only change while in draft")]
    SlugLocked,
    #[error("the product is already in the collection")]
    DuplicateProduct,
    #[error("the storefront item was not found")]
    NotFound,
    #[error("an empty homepage cannot be published")]
    HomepageEmpty,
    #[error("only an active product can be published")]
    ProductNotPublishable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Transition {
    Unchanged,
    Changed,
}

/// Estado de coleções e da homepage.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CollectionStatus {
    #[default]
    Draft,
    Published,
}

impl CollectionStatus {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Published => "published",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "draft" => Some(Self::Draft),
            "published" => Some(Self::Published),
            _ => None,
        }
    }
}

/// Registro de publicação e retirada (instantes em segundos Unix).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Publication {
    pub status: CollectionStatus,
    pub published_at: Option<i64>,
    pub published_by: Option<Uuid>,
    pub unpublished_at: Option<i64>,
    pub unpublished_by: Option<Uuid>,
}

impl Publication {
    fn publish(&mut self, now: i64, actor: Uuid) {
        self.status = CollectionStatus::Published;
        self.published_at = Some(now);
        self.published_by = Some(actor);
    }

    fn unpublish(&mut self, now: i64, actor: Uuid) -> Result<Transition, StorefrontError> {
        if self.status == CollectionStatus::Draft {
            return Err(StorefrontError::InvalidTransition);
        }
        self.status = CollectionStatus::Draft;
        self.unpublished_at = Some(now);
        self.unpublished_by = Some(actor);
        Ok(Transition::Changed)
    }
}

/// Publicação de um produto na vitrine (ADR-030): existe só enquanto o produto está publicado.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProductPublication {
    pub product_id: Uuid,
    /// Instante UTC em segundos Unix.
    pub published_at: i64,
    pub published_by_user_id: Uuid,
}

/// O público só vê o produto publicado na vitrine e `active` no Catalog.
pub fn is_visible(published: bool, status: ProductStatus) -> bool {
    published && status == ProductStatus::Active
}

/// Publicar exige produto `active`; repetir não muda nada.
pub fn publish_decision(
    already_published: bool,
    status: ProductStatus,
) -> Result<Transition, StorefrontError> {
    if status != ProductStatus::Active {
        return Err(StorefrontError::ProductNotPublishable);
    }
    Ok(if already_published {
        Transition::Unchanged
    } else {
        Transition::Changed
    })
}

/// Só um produto publicado pode ser retirado.
pub fn unpublish_decision(published: bool) -> Result<Transition, StorefrontError> {
    if published {
        Ok(Transition::Changed)
    } else {
        Err(StorefrontError::InvalidTransition)
    }
}

/// `requested` contém exatamente os IDs de `current`, sem repetição.
pub fn is_exact_permutation(current: &[Uuid], requested: &[Uuid]) -> bool {
    let expected: HashSet<&Uuid> = current.iter().collect();
    let mut seen = HashSet::new();
    current.len() == requested.len()
        && requested
            .iter()
            .all(|id| expected.contains(id) && seen.insert(id))
}

fn single_line(value: &str, max: usize) -> bool {
    value.chars().count() <= max && !value.chars().any(char::is_control)
}

fn optional_line(value: Option<String>, max: usize) -> Result<Option<String>, StorefrontError> {
    match value.as_deref().map(str::trim) {
        None | Some("") => Ok(None),
        Some(value) if single_line(value, max) => Ok(Some(value.to_owned())),
        Some(_) => Err(StorefrontError::Validation),
    }
}

fn multiline_text(value: &str, max: usize) -> bool {
    !value.trim().is_empty()
        && value.chars().count() <= max
        && !value
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CollectionDetails {
    name: String,
    slug: String,
    description: Option<String>,
}

impl CollectionDetails {
    pub fn new(
        name: &str,
        slug: &str,
        description: Option<String>,
    ) -> Result<Self, StorefrontError> {
        let name = name.trim();
        let slug = slugify(slug.trim());
        if name.is_empty() || !single_line(name, 120) || slug.is_empty() || slug.len() > 80 {
            return Err(StorefrontError::Validation);
        }
        Ok(Self {
            name: name.to_owned(),
            slug,
            description: match description.as_deref().map(str::trim) {
                None | Some("") => None,
                Some(value) if multiline_text(value, 500) => Some(value.to_owned()),
                Some(_) => return Err(StorefrontError::Validation),
            },
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn slug(&self) -> &str {
        &self.slug
    }

    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoreCollection {
    id: Uuid,
    details: CollectionDetails,
    publication: Publication,
    product_ids: Vec<Uuid>,
    created_at: i64,
    updated_at: i64,
}

impl StoreCollection {
    pub fn new(id: Uuid, details: CollectionDetails, now: i64) -> Self {
        Self {
            id,
            details,
            publication: Publication::default(),
            product_ids: Vec::new(),
            created_at: now,
            updated_at: now,
        }
    }

    pub fn restore(
        id: Uuid,
        details: CollectionDetails,
        publication: Publication,
        product_ids: Vec<Uuid>,
        created_at: i64,
        updated_at: i64,
    ) -> Self {
        Self {
            id,
            details,
            publication,
            product_ids,
            created_at,
            updated_at,
        }
    }

    pub const fn id(&self) -> Uuid {
        self.id
    }

    pub const fn details(&self) -> &CollectionDetails {
        &self.details
    }

    pub const fn publication(&self) -> &Publication {
        &self.publication
    }

    pub const fn status(&self) -> CollectionStatus {
        self.publication.status
    }

    pub fn product_ids(&self) -> &[Uuid] {
        &self.product_ids
    }

    pub const fn created_at(&self) -> i64 {
        self.created_at
    }

    pub const fn updated_at(&self) -> i64 {
        self.updated_at
    }

    pub fn edit(&mut self, details: CollectionDetails, now: i64) -> Result<(), StorefrontError> {
        if details.slug != self.details.slug && self.status() != CollectionStatus::Draft {
            return Err(StorefrontError::SlugLocked);
        }
        self.details = details;
        self.updated_at = now;
        Ok(())
    }

    pub fn publish(&mut self, now: i64, actor: Uuid) -> Transition {
        if self.status() == CollectionStatus::Published {
            return Transition::Unchanged;
        }
        self.publication.publish(now, actor);
        self.updated_at = now;
        Transition::Changed
    }

    pub fn unpublish(&mut self, now: i64, actor: Uuid) -> Result<Transition, StorefrontError> {
        let transition = self.publication.unpublish(now, actor)?;
        self.updated_at = now;
        Ok(transition)
    }

    pub fn add_product(&mut self, product_id: Uuid, now: i64) -> Result<(), StorefrontError> {
        if self.product_ids.contains(&product_id) {
            return Err(StorefrontError::DuplicateProduct);
        }
        if self.product_ids.len() >= MAX_COLLECTION_PRODUCTS {
            return Err(StorefrontError::Validation);
        }
        self.product_ids.push(product_id);
        self.updated_at = now;
        Ok(())
    }

    pub fn remove_product(&mut self, product_id: Uuid, now: i64) -> Result<(), StorefrontError> {
        let index = self
            .product_ids
            .iter()
            .position(|id| *id == product_id)
            .ok_or(StorefrontError::NotFound)?;
        self.product_ids.remove(index);
        self.updated_at = now;
        Ok(())
    }

    pub fn reorder(&mut self, product_ids: Vec<Uuid>, now: i64) -> Result<(), StorefrontError> {
        if !is_exact_permutation(&self.product_ids, &product_ids) {
            return Err(StorefrontError::Validation);
        }
        self.product_ids = product_ids;
        self.updated_at = now;
        Ok(())
    }
}

/// Coleção como aparece na listagem, sem os produtos.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CollectionSummary {
    pub id: Uuid,
    pub details: CollectionDetails,
    pub publication: Publication,
    pub product_count: u32,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SectionKind {
    HeroBanners,
    FeaturedCollection,
    FeaturedProducts,
    Text,
}

impl SectionKind {
    pub const fn key(self) -> &'static str {
        match self {
            Self::HeroBanners => "hero_banners",
            Self::FeaturedCollection => "featured_collection",
            Self::FeaturedProducts => "featured_products",
            Self::Text => "text",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        [
            Self::HeroBanners,
            Self::FeaturedCollection,
            Self::FeaturedProducts,
            Self::Text,
        ]
        .into_iter()
        .find(|kind| kind.key() == key)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SectionInput {
    pub kind: SectionKind,
    pub banner_placement: Option<String>,
    pub collection_id: Option<Uuid>,
    pub product_ids: Option<Vec<Uuid>>,
    pub title: Option<String>,
    pub body: Option<String>,
}

/// Seção tipada: cada tipo só carrega os próprios campos.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SectionContent {
    HeroBanners {
        placement: &'static str,
    },
    FeaturedCollection {
        collection_id: Uuid,
        title: Option<String>,
    },
    FeaturedProducts {
        product_ids: Vec<Uuid>,
        title: Option<String>,
    },
    Text {
        title: Option<String>,
        body: String,
    },
}

impl SectionContent {
    /// Campos de outro tipo são recusados em vez de ignorados.
    pub fn new(input: SectionInput) -> Result<Self, StorefrontError> {
        let title = optional_line(input.title, 120)?;
        match (
            input.kind,
            input.banner_placement,
            input.collection_id,
            input.product_ids,
            input.body,
        ) {
            (SectionKind::HeroBanners, Some(placement), None, None, None) if title.is_none() => {
                BANNER_PLACEMENTS
                    .into_iter()
                    .find(|candidate| *candidate == placement)
                    .map(|placement| Self::HeroBanners { placement })
                    .ok_or(StorefrontError::Validation)
            }
            (SectionKind::FeaturedCollection, None, Some(collection_id), None, None) => {
                Ok(Self::FeaturedCollection {
                    collection_id,
                    title,
                })
            }
            (SectionKind::FeaturedProducts, None, None, Some(product_ids), None)
                if (1..=MAX_SECTION_PRODUCTS).contains(&product_ids.len())
                    && product_ids.iter().collect::<HashSet<_>>().len() == product_ids.len() =>
            {
                Ok(Self::FeaturedProducts { product_ids, title })
            }
            (SectionKind::Text, None, None, None, Some(body)) if multiline_text(&body, 20_000) => {
                Ok(Self::Text { title, body })
            }
            _ => Err(StorefrontError::Validation),
        }
    }

    pub const fn kind(&self) -> SectionKind {
        match self {
            Self::HeroBanners { .. } => SectionKind::HeroBanners,
            Self::FeaturedCollection { .. } => SectionKind::FeaturedCollection,
            Self::FeaturedProducts { .. } => SectionKind::FeaturedProducts,
            Self::Text { .. } => SectionKind::Text,
        }
    }

    pub const fn banner_placement(&self) -> Option<&'static str> {
        match self {
            Self::HeroBanners { placement } => Some(placement),
            _ => None,
        }
    }

    pub const fn collection_id(&self) -> Option<Uuid> {
        match self {
            Self::FeaturedCollection { collection_id, .. } => Some(*collection_id),
            _ => None,
        }
    }

    pub fn product_ids(&self) -> &[Uuid] {
        match self {
            Self::FeaturedProducts { product_ids, .. } => product_ids,
            _ => &[],
        }
    }

    pub fn title(&self) -> Option<&str> {
        match self {
            Self::HeroBanners { .. } => None,
            Self::FeaturedCollection { title, .. }
            | Self::FeaturedProducts { title, .. }
            | Self::Text { title, .. } => title.as_deref(),
        }
    }

    pub fn body(&self) -> Option<&str> {
        match self {
            Self::Text { body, .. } => Some(body),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HomepageSection {
    pub id: Uuid,
    pub content: SectionContent,
}

/// Composição da homepage; a ordem das listas é a ordem de exibição.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Homepage {
    pub publication: Publication,
    pub draft_sections: Vec<HomepageSection>,
    pub published_sections: Vec<HomepageSection>,
}

impl Homepage {
    fn draft_index(&self, section_id: Uuid) -> Result<usize, StorefrontError> {
        self.draft_sections
            .iter()
            .position(|section| section.id == section_id)
            .ok_or(StorefrontError::NotFound)
    }

    pub fn add_section(&mut self, section: HomepageSection) -> Result<(), StorefrontError> {
        if self.draft_sections.len() >= MAX_HOMEPAGE_SECTIONS {
            return Err(StorefrontError::Validation);
        }
        self.draft_sections.push(section);
        Ok(())
    }

    /// Altera uma seção do rascunho sem trocar o tipo.
    pub fn replace_section(
        &mut self,
        section_id: Uuid,
        content: SectionContent,
    ) -> Result<(), StorefrontError> {
        let index = self.draft_index(section_id)?;
        let section = &mut self.draft_sections[index];
        if section.content.kind() != content.kind() {
            return Err(StorefrontError::Validation);
        }
        section.content = content;
        Ok(())
    }

    pub fn remove_section(&mut self, section_id: Uuid) -> Result<(), StorefrontError> {
        let index = self.draft_index(section_id)?;
        self.draft_sections.remove(index);
        Ok(())
    }

    pub fn reorder_sections(&mut self, section_ids: &[Uuid]) -> Result<(), StorefrontError> {
        let current: Vec<Uuid> = self
            .draft_sections
            .iter()
            .map(|section| section.id)
            .collect();
        if !is_exact_permutation(&current, section_ids) {
            return Err(StorefrontError::Validation);
        }
        self.draft_sections.sort_by_key(|section| {
            section_ids
                .iter()
                .position(|id| *id == section.id)
                .unwrap_or(usize::MAX)
        });
        Ok(())
    }

    /// Substitui a composição publicada por uma cópia do rascunho, com novos IDs.
    pub fn publish(
        &mut self,
        now: i64,
        actor: Uuid,
        mut new_id: impl FnMut() -> Uuid,
    ) -> Result<Transition, StorefrontError> {
        if self.draft_sections.is_empty() {
            return Err(StorefrontError::HomepageEmpty);
        }
        if self.publication.status == CollectionStatus::Published
            && self
                .draft_sections
                .iter()
                .map(|section| &section.content)
                .eq(self
                    .published_sections
                    .iter()
                    .map(|section| &section.content))
        {
            return Ok(Transition::Unchanged);
        }
        self.published_sections = self
            .draft_sections
            .iter()
            .map(|section| HomepageSection {
                id: new_id(),
                content: section.content.clone(),
            })
            .collect();
        self.publication.publish(now, actor);
        Ok(Transition::Changed)
    }

    pub fn unpublish(&mut self, now: i64, actor: Uuid) -> Result<Transition, StorefrontError> {
        let transition = self.publication.unpublish(now, actor)?;
        self.published_sections.clear();
        Ok(transition)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StorefrontSettings {
    pub is_open: bool,
    pub timezone: String,
    pub updated_at: Option<i64>,
}

impl Default for StorefrontSettings {
    /// Loja sem configuração: vitrine fechada.
    fn default() -> Self {
        Self {
            is_open: false,
            timezone: DEFAULT_TIMEZONE.to_owned(),
            updated_at: None,
        }
    }
}

impl StorefrontSettings {
    pub fn new(
        is_open: bool,
        timezone: &str,
        currency: Option<&str>,
    ) -> Result<Self, StorefrontError> {
        if !BRAZILIAN_TIMEZONES.contains(&timezone)
            || currency.is_some_and(|currency| currency != CURRENCY)
        {
            return Err(StorefrontError::Validation);
        }
        Ok(Self {
            is_open,
            timezone: timezone.to_owned(),
            updated_at: None,
        })
    }
}

/// Nome de domínio público normalizado: sem esquema, caminho, porta, IP ou curinga.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Hostname(String);

impl Hostname {
    pub fn parse(value: &str) -> Result<Self, StorefrontError> {
        let value = value.trim().to_ascii_lowercase();
        let valid_label = |label: &str| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        };
        let top_level = value.rsplit('.').next().unwrap_or_default();
        if !(4..=253).contains(&value.len())
            || !value.contains('.')
            || !value.split('.').all(valid_label)
            || top_level.bytes().all(|byte| byte.is_ascii_digit())
            || top_level == "localhost"
            || value.parse::<Ipv4Addr>().is_ok()
        {
            return Err(StorefrontError::Validation);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DomainStatus {
    Pending,
    /// Nenhuma operação atual produz este estado; a verificação de posse é decisão futura.
    Verified,
}

impl DomainStatus {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Verified => "verified",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "pending" => Some(Self::Pending),
            "verified" => Some(Self::Verified),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoreDomain {
    pub id: Uuid,
    pub hostname: Hostname,
    pub status: DomainStatus,
    pub created_at: i64,
}

/// Recusa o registro quando a loja já tem o máximo de domínios.
pub fn ensure_domain_capacity(current: usize) -> Result<(), StorefrontError> {
    if current >= MAX_DOMAINS {
        return Err(StorefrontError::Validation);
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/storefront.rs"]
mod tests;
