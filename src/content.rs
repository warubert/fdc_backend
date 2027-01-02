//! Content Management (ADR-028): informações da loja, páginas institucionais, banners e as
//! imagens desses itens (ADR-029).

use crate::media::PhotoFormat;
use slug::slugify;
use thiserror::Error;
use uuid::Uuid;

pub mod application;
pub mod infrastructure;

const MIN_SUPPORTED_UNIX_TIMESTAMP: i64 = -62_135_596_800;
const MAX_SUPPORTED_UNIX_TIMESTAMP: i64 = 253_402_300_799;
const MAX_URL_LENGTH: usize = 2048;
const MAX_SORT_ORDER: i32 = 1000;
const BRAZILIAN_STATES: [&str; 27] = [
    "AC", "AL", "AP", "AM", "BA", "CE", "DF", "ES", "GO", "MA", "MT", "MS", "MG", "PA", "PB", "PR",
    "PE", "PI", "RJ", "RN", "RS", "RO", "RR", "SC", "SP", "SE", "TO",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum ContentError {
    #[error("content input is invalid")]
    Validation,
    #[error("the transition is not allowed in the current state")]
    InvalidTransition,
    #[error("the slug can only change while in draft")]
    SlugLocked,
    #[error("published content must be withdrawn before removal")]
    Published,
    #[error("a banner needs an image to be published")]
    BannerImageRequired,
    #[error("there is no draft to publish")]
    DraftMissing,
    #[error("the item has no image")]
    ImageMissing,
}

/// Tempo máximo, em segundos, de cache de uma resposta pública de conteúdo.
const MAX_PUBLIC_AGE: u32 = 60;

/// Segundos que uma resposta pública pode ficar em cache sem passar da próxima mudança de
/// vigência que a altere.
pub fn public_max_age(now: i64, next_change_at: Option<i64>) -> u32 {
    next_change_at.map_or(MAX_PUBLIC_AGE, |next| {
        u32::try_from(next.saturating_sub(now).clamp(0, i64::from(MAX_PUBLIC_AGE)))
            .unwrap_or_default()
    })
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ContentImageId(pub Uuid);

/// Metadados de uma imagem de conteúdo. A chave do objeto fica só na infraestrutura.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContentImageMetadata {
    pub id: ContentImageId,
    pub format: PhotoFormat,
    pub size_bytes: u32,
    /// Instante UTC do envio, em segundos Unix.
    pub uploaded_at: i64,
}

/// Resultado de um comando: sem mudança, o comando é um no-op sem auditoria.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Transition {
    Unchanged,
    Changed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PublicationStatus {
    Draft,
    Published,
    Scheduled,
}

impl PublicationStatus {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Published => "published",
            Self::Scheduled => "scheduled",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "draft" => Some(Self::Draft),
            "published" => Some(Self::Published),
            "scheduled" => Some(Self::Scheduled),
            _ => None,
        }
    }
}

/// Estado persistido de publicação de páginas e banners (instantes em segundos Unix).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PublicationRecord {
    pub status: PublicationStatus,
    pub scheduled_start_at: Option<i64>,
    pub scheduled_end_at: Option<i64>,
    pub published_at: Option<i64>,
    pub published_by: Option<Uuid>,
    pub unpublished_at: Option<i64>,
    pub unpublished_by: Option<Uuid>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PublicationState(PublicationRecord);

impl Default for PublicationState {
    fn default() -> Self {
        Self(PublicationRecord {
            status: PublicationStatus::Draft,
            scheduled_start_at: None,
            scheduled_end_at: None,
            published_at: None,
            published_by: None,
            unpublished_at: None,
            unpublished_by: None,
        })
    }
}

impl PublicationState {
    pub const fn restore(record: PublicationRecord) -> Self {
        Self(record)
    }

    pub const fn status(&self) -> PublicationStatus {
        self.0.status
    }

    pub const fn scheduled_start_at(&self) -> Option<i64> {
        self.0.scheduled_start_at
    }

    pub const fn scheduled_end_at(&self) -> Option<i64> {
        self.0.scheduled_end_at
    }

    pub const fn published_at(&self) -> Option<i64> {
        self.0.published_at
    }

    pub const fn published_by(&self) -> Option<Uuid> {
        self.0.published_by
    }

    pub const fn unpublished_at(&self) -> Option<i64> {
        self.0.unpublished_at
    }

    pub const fn unpublished_by(&self) -> Option<Uuid> {
        self.0.unpublished_by
    }

    /// Vigência calculada no momento da leitura; nenhum job altera o estado.
    pub fn is_live(&self, now: i64) -> bool {
        match self.0.status {
            PublicationStatus::Draft => false,
            PublicationStatus::Published => true,
            PublicationStatus::Scheduled => {
                self.0.scheduled_start_at.is_some_and(|start| start <= now)
                    && self.0.scheduled_end_at.is_none_or(|end| now < end)
            }
        }
    }

    /// Próximo instante, depois de `now`, em que o agendamento começa ou termina.
    pub fn next_change_after(&self, now: i64) -> Option<i64> {
        if self.0.status != PublicationStatus::Scheduled {
            return None;
        }
        [self.0.scheduled_start_at, self.0.scheduled_end_at]
            .into_iter()
            .flatten()
            .find(|instant| *instant > now)
    }

    fn publish(&mut self, content_changed: bool, now: i64, actor: Uuid) -> Transition {
        if self.0.status == PublicationStatus::Published && !content_changed {
            return Transition::Unchanged;
        }
        self.0.status = PublicationStatus::Published;
        self.0.scheduled_start_at = None;
        self.0.scheduled_end_at = None;
        self.0.published_at = Some(now);
        self.0.published_by = Some(actor);
        Transition::Changed
    }

    fn schedule(
        &mut self,
        content_changed: bool,
        start: i64,
        end: Option<i64>,
        now: i64,
        actor: Uuid,
    ) -> Result<Transition, ContentError> {
        let supported = |value: i64| {
            (MIN_SUPPORTED_UNIX_TIMESTAMP..=MAX_SUPPORTED_UNIX_TIMESTAMP).contains(&value)
        };
        if !supported(start) || end.is_some_and(|end| !supported(end) || end <= start || end <= now)
        {
            return Err(ContentError::Validation);
        }
        if self.0.status == PublicationStatus::Scheduled
            && self.0.scheduled_start_at == Some(start)
            && self.0.scheduled_end_at == end
            && !content_changed
        {
            return Ok(Transition::Unchanged);
        }
        self.0.status = PublicationStatus::Scheduled;
        self.0.scheduled_start_at = Some(start);
        self.0.scheduled_end_at = end;
        self.0.published_at = Some(now);
        self.0.published_by = Some(actor);
        Ok(Transition::Changed)
    }

    fn unpublish(&mut self, now: i64, actor: Uuid) -> Result<Transition, ContentError> {
        if self.0.status == PublicationStatus::Draft {
            return Err(ContentError::InvalidTransition);
        }
        self.0.status = PublicationStatus::Draft;
        self.0.scheduled_start_at = None;
        self.0.scheduled_end_at = None;
        self.0.unpublished_at = Some(now);
        self.0.unpublished_by = Some(actor);
        Ok(Transition::Changed)
    }

    fn ensure_deletable(&self) -> Result<(), ContentError> {
        match self.0.status {
            PublicationStatus::Draft => Ok(()),
            _ => Err(ContentError::Published),
        }
    }
}

/// Texto obrigatório: sem espaços nas pontas, não vazio e até `max` caracteres.
fn required_text(value: &str, max: usize) -> Result<String, ContentError> {
    let value = value.trim();
    if value.is_empty() || !is_single_line(value, max) {
        return Err(ContentError::Validation);
    }
    Ok(value.to_owned())
}

/// Texto opcional: em branco equivale a ausente.
fn optional_text(value: Option<String>, max: usize) -> Result<Option<String>, ContentError> {
    match value.as_deref().map(str::trim) {
        None | Some("") => Ok(None),
        Some(value) if is_single_line(value, max) => Ok(Some(value.to_owned())),
        Some(_) => Err(ContentError::Validation),
    }
}

/// Texto opcional que aceita várias linhas.
fn optional_block(value: Option<String>, max: usize) -> Result<Option<String>, ContentError> {
    match value.as_deref().map(str::trim) {
        None | Some("") => Ok(None),
        Some(value) if multiline_text(value, max) => Ok(Some(value.to_owned())),
        Some(_) => Err(ContentError::Validation),
    }
}

fn is_single_line(value: &str, max: usize) -> bool {
    value.chars().count() <= max && !value.chars().any(char::is_control)
}

fn multiline_text(value: &str, max: usize) -> bool {
    !value.trim().is_empty()
        && value.chars().count() <= max
        && !value
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
}

fn has_forbidden_url_characters(url: &str) -> bool {
    url.chars().count() > MAX_URL_LENGTH
        || url
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
}

fn is_https_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    !has_forbidden_url_characters(url)
        && host.split('.').all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.chars().all(|c| c.is_alphanumeric() || c == '-')
        })
        && port.is_none_or(|port| port.parse::<u16>().is_ok())
}

fn optional_https_url(value: Option<String>) -> Result<Option<String>, ContentError> {
    match value.as_deref().map(str::trim) {
        None | Some("") => Ok(None),
        Some(url) if is_https_url(url) => Ok(Some(url.to_owned())),
        Some(_) => Err(ContentError::Validation),
    }
}

/// Destino do banner: URL `https` ou caminho relativo da loja.
fn optional_target_url(value: Option<String>) -> Result<Option<String>, ContentError> {
    match value.as_deref().map(str::trim) {
        None | Some("") => Ok(None),
        Some(url)
            if url.starts_with('/')
                && !url.starts_with("//")
                && !has_forbidden_url_characters(url) =>
        {
            Ok(Some(url.to_owned()))
        }
        Some(url) => optional_https_url(Some(url.to_owned())),
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AddressInput {
    pub street: Option<String>,
    pub number: Option<String>,
    pub complement: Option<String>,
    pub district: Option<String>,
    pub city: Option<String>,
    pub state: Option<String>,
    pub postal_code: Option<String>,
}

/// Endereço já validado; todos os campos são opcionais, cidade e UF andam juntas.
pub type Address = AddressInput;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SocialLinksInput {
    pub instagram_url: Option<String>,
    pub facebook_url: Option<String>,
    pub tiktok_url: Option<String>,
    pub whatsapp_url: Option<String>,
    pub youtube_url: Option<String>,
}

pub type SocialLinks = SocialLinksInput;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AnnouncementInput {
    pub text: Option<String>,
    pub target_url: Option<String>,
}

/// Faixa de aviso da loja (ADR-038): texto puro de uma linha e destino opcional.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Announcement {
    text: String,
    target_url: Option<String>,
}

impl Announcement {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn target_url(&self) -> Option<&str> {
        self.target_url.as_deref()
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct StoreInformationInput {
    pub display_name: String,
    pub description: Option<String>,
    pub legal_name: Option<String>,
    pub cnpj: Option<String>,
    pub contact_email: Option<String>,
    pub contact_phone: Option<String>,
    pub address: Option<AddressInput>,
    pub social_links: SocialLinksInput,
    pub seo_title: Option<String>,
    pub seo_description: Option<String>,
    pub announcement: Option<AnnouncementInput>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoreInformation {
    display_name: String,
    description: Option<String>,
    legal_name: Option<String>,
    cnpj: Option<String>,
    contact_email: Option<String>,
    contact_phone: Option<String>,
    address: Option<Address>,
    social_links: SocialLinks,
    seo_title: Option<String>,
    seo_description: Option<String>,
    announcement: Option<Announcement>,
    logo: Option<ContentImageMetadata>,
}

impl StoreInformation {
    pub fn new(input: StoreInformationInput) -> Result<Self, ContentError> {
        let links = input.social_links;
        Ok(Self {
            display_name: required_text(&input.display_name, 120)?,
            description: optional_block(input.description, 500)?,
            legal_name: optional_text(input.legal_name, 200)?,
            cnpj: cnpj(input.cnpj)?,
            contact_email: contact_email(input.contact_email)?,
            contact_phone: contact_phone(input.contact_phone)?,
            address: address(input.address.unwrap_or_default())?,
            social_links: SocialLinks {
                instagram_url: optional_https_url(links.instagram_url)?,
                facebook_url: optional_https_url(links.facebook_url)?,
                tiktok_url: optional_https_url(links.tiktok_url)?,
                whatsapp_url: optional_https_url(links.whatsapp_url)?,
                youtube_url: optional_https_url(links.youtube_url)?,
            },
            seo_title: optional_text(input.seo_title, 70)?,
            seo_description: optional_text(input.seo_description, 160)?,
            announcement: announcement(input.announcement.unwrap_or_default())?,
            logo: None,
        })
    }

    pub const fn logo(&self) -> Option<ContentImageMetadata> {
        self.logo
    }

    /// Só a persistência e o caso de uso de imagem definem o logo; o texto não o altera.
    pub(crate) fn set_logo(&mut self, logo: Option<ContentImageMetadata>) {
        self.logo = logo;
    }

    pub fn display_name(&self) -> &str {
        &self.display_name
    }

    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }

    /// Razão social.
    pub fn legal_name(&self) -> Option<&str> {
        self.legal_name.as_deref()
    }

    /// CNPJ sem pontuação, com 14 posições.
    pub fn cnpj(&self) -> Option<&str> {
        self.cnpj.as_deref()
    }

    pub fn contact_email(&self) -> Option<&str> {
        self.contact_email.as_deref()
    }

    pub fn contact_phone(&self) -> Option<&str> {
        self.contact_phone.as_deref()
    }

    pub fn address(&self) -> Option<&Address> {
        self.address.as_ref()
    }

    pub fn social_links(&self) -> &SocialLinks {
        &self.social_links
    }

    pub fn seo_title(&self) -> Option<&str> {
        self.seo_title.as_deref()
    }

    pub fn seo_description(&self) -> Option<&str> {
        self.seo_description.as_deref()
    }

    /// Faixa de aviso; ausente quando o lojista não a preencheu.
    pub const fn announcement(&self) -> Option<&Announcement> {
        self.announcement.as_ref()
    }
}

/// Sem texto não há faixa; um destino sem texto é recusado, pois não teria onde aparecer.
fn announcement(input: AnnouncementInput) -> Result<Option<Announcement>, ContentError> {
    let target_url = optional_target_url(input.target_url)?;
    match optional_text(input.text, 120)? {
        Some(text) => Ok(Some(Announcement { text, target_url })),
        None if target_url.is_some() => Err(ContentError::Validation),
        None => Ok(None),
    }
}

/// CNPJ numérico ou alfanumérico, com ou sem a pontuação `NN.NNN.NNN/NNNN-NN`, guardado só com
/// as 14 posições em maiúsculas. Os dois dígitos verificadores são conferidos.
fn cnpj(value: Option<String>) -> Result<Option<String>, ContentError> {
    let Some(text) = optional_text(value, 18)? else {
        return Ok(None);
    };
    let text = text.to_ascii_uppercase();
    let code: String = if text.len() == 18 {
        let punctuated = text.char_indices().all(|(index, c)| match index {
            2 | 6 => c == '.',
            10 => c == '/',
            15 => c == '-',
            _ => c.is_ascii_alphanumeric(),
        });
        if !punctuated {
            return Err(ContentError::Validation);
        }
        text.chars().filter(char::is_ascii_alphanumeric).collect()
    } else {
        text
    };
    let bytes = code.as_bytes();
    let well_formed = bytes.len() == 14
        && bytes[..12].iter().all(u8::is_ascii_alphanumeric)
        && bytes[12..].iter().all(u8::is_ascii_digit)
        && bytes.iter().any(|byte| *byte != b'0');
    if !well_formed
        || cnpj_check_digit(&bytes[..12]) != bytes[12]
        || cnpj_check_digit(&bytes[..13]) != bytes[13]
    {
        return Err(ContentError::Validation);
    }
    Ok(Some(code))
}

/// Módulo 11 com pesos de 2 a 9 da direita para a esquerda; cada posição vale o código ASCII
/// menos 48, regra que cobre os dois formatos.
fn cnpj_check_digit(positions: &[u8]) -> u8 {
    let sum: u32 = positions
        .iter()
        .rev()
        .zip((2..=9).cycle())
        .map(|(position, weight)| u32::from(position.saturating_sub(b'0')) * weight)
        .sum();
    match sum % 11 {
        0 | 1 => b'0',
        rest => b'0' + u8::try_from(11 - rest).unwrap_or_default(),
    }
}

fn contact_email(value: Option<String>) -> Result<Option<String>, ContentError> {
    let Some(email) = optional_text(value, 254)? else {
        return Ok(None);
    };
    let email = email.to_lowercase();
    if !email.contains('@')
        || email.starts_with('@')
        || email.ends_with('@')
        || email.chars().any(char::is_whitespace)
        || email.chars().count() > 254
    {
        return Err(ContentError::Validation);
    }
    Ok(Some(email))
}

fn contact_phone(value: Option<String>) -> Result<Option<String>, ContentError> {
    let Some(phone) = optional_text(value, 20)? else {
        return Ok(None);
    };
    if phone.len() < 8
        || !phone
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, ' ' | '+' | '(' | ')' | '-'))
    {
        return Err(ContentError::Validation);
    }
    Ok(Some(phone))
}

fn address(input: AddressInput) -> Result<Option<Address>, ContentError> {
    let state = match optional_text(input.state, 2)? {
        None => None,
        Some(state) => {
            let state = state.to_ascii_uppercase();
            if !BRAZILIAN_STATES.contains(&state.as_str()) {
                return Err(ContentError::Validation);
            }
            Some(state)
        }
    };
    let address = Address {
        street: optional_text(input.street, 120)?,
        number: optional_text(input.number, 120)?,
        complement: optional_text(input.complement, 120)?,
        district: optional_text(input.district, 120)?,
        city: optional_text(input.city, 120)?,
        state,
        postal_code: postal_code(input.postal_code)?,
    };
    if address.city.is_some() != address.state.is_some() {
        return Err(ContentError::Validation);
    }
    Ok((address != Address::default()).then_some(address))
}

/// CEP `NNNNN-NNN` ou oito dígitos, guardado só com os dígitos.
fn postal_code(value: Option<String>) -> Result<Option<String>, ContentError> {
    let Some(code) = optional_text(value, 9)? else {
        return Ok(None);
    };
    let digits = match code.split_once('-') {
        Some((prefix, suffix)) if prefix.len() == 5 && suffix.len() == 3 => {
            format!("{prefix}{suffix}")
        }
        Some(_) => return Err(ContentError::Validation),
        None => code,
    };
    if digits.len() != 8 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(ContentError::Validation);
    }
    Ok(Some(digits))
}

/// Rascunho e versão publicada das informações da loja.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct StoreInformationRecord {
    pub draft: Option<StoreInformation>,
    pub published: Option<StoreInformation>,
    pub published_at: Option<i64>,
    pub published_by: Option<Uuid>,
}

impl StoreInformationRecord {
    /// Substitui o texto do rascunho; o logo enviado continua nele.
    pub fn save_draft(&mut self, mut draft: StoreInformation) {
        draft.set_logo(self.draft.as_ref().and_then(StoreInformation::logo));
        self.draft = Some(draft);
    }

    /// Define ou remove o logo do rascunho; a versão publicada só muda por publicação.
    pub fn set_logo(&mut self, logo: Option<ContentImageMetadata>) -> Result<(), ContentError> {
        let draft = self.draft.as_mut().ok_or(ContentError::DraftMissing)?;
        if logo.is_none() && draft.logo.is_none() {
            return Err(ContentError::ImageMissing);
        }
        draft.set_logo(logo);
        Ok(())
    }

    pub fn publish(&mut self, now: i64, actor: Uuid) -> Result<Transition, ContentError> {
        let draft = self.draft.as_ref().ok_or(ContentError::DraftMissing)?;
        if self.published.as_ref() == Some(draft) {
            return Ok(Transition::Unchanged);
        }
        self.published = Some(draft.clone());
        self.published_at = Some(now);
        self.published_by = Some(actor);
        Ok(Transition::Changed)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PageContent {
    title: String,
    body: String,
    seo_title: Option<String>,
    seo_description: Option<String>,
    show_in_menu: bool,
}

impl PageContent {
    pub fn new(
        title: &str,
        body: &str,
        seo_title: Option<String>,
        seo_description: Option<String>,
    ) -> Result<Self, ContentError> {
        if !multiline_text(body, 20_000) {
            return Err(ContentError::Validation);
        }
        Ok(Self {
            title: required_text(title, 120)?,
            body: body.to_owned(),
            seo_title: optional_text(seo_title, 70)?,
            seo_description: optional_text(seo_description, 160)?,
            show_in_menu: false,
        })
    }

    /// A página nasce fora do menu da loja (ADR-041).
    #[must_use]
    pub fn in_menu(mut self, show_in_menu: bool) -> Self {
        self.show_in_menu = show_in_menu;
        self
    }

    pub const fn show_in_menu(&self) -> bool {
        self.show_in_menu
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn body(&self) -> &str {
        &self.body
    }

    pub fn seo_title(&self) -> Option<&str> {
        self.seo_title.as_deref()
    }

    pub fn seo_description(&self) -> Option<&str> {
        self.seo_description.as_deref()
    }
}

/// Slug de página: mesma normalização do catálogo, até 80 caracteres.
fn page_slug(value: &str) -> Result<String, ContentError> {
    let slug = slugify(value.trim());
    if slug.is_empty() || slug.len() > 80 {
        return Err(ContentError::Validation);
    }
    Ok(slug)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContentPage {
    id: Uuid,
    slug: String,
    state: PublicationState,
    draft: PageContent,
    published: Option<PageContent>,
    created_at: i64,
    updated_at: i64,
}

impl ContentPage {
    pub fn new(id: Uuid, slug: &str, draft: PageContent, now: i64) -> Result<Self, ContentError> {
        Ok(Self {
            id,
            slug: page_slug(slug)?,
            state: PublicationState::default(),
            draft,
            published: None,
            created_at: now,
            updated_at: now,
        })
    }

    pub fn restore(
        id: Uuid,
        slug: String,
        state: PublicationState,
        draft: PageContent,
        published: Option<PageContent>,
        created_at: i64,
        updated_at: i64,
    ) -> Self {
        Self {
            id,
            slug,
            state,
            draft,
            published,
            created_at,
            updated_at,
        }
    }

    pub const fn id(&self) -> Uuid {
        self.id
    }

    pub fn slug(&self) -> &str {
        &self.slug
    }

    pub const fn state(&self) -> &PublicationState {
        &self.state
    }

    pub const fn draft(&self) -> &PageContent {
        &self.draft
    }

    pub const fn published(&self) -> Option<&PageContent> {
        self.published.as_ref()
    }

    pub const fn created_at(&self) -> i64 {
        self.created_at
    }

    pub const fn updated_at(&self) -> i64 {
        self.updated_at
    }

    /// Altera só o rascunho; o slug é a URL pública e só muda em `draft`.
    pub fn edit(&mut self, slug: &str, draft: PageContent, now: i64) -> Result<(), ContentError> {
        let slug = page_slug(slug)?;
        if slug != self.slug && self.state.status() != PublicationStatus::Draft {
            return Err(ContentError::SlugLocked);
        }
        self.slug = slug;
        self.draft = draft;
        self.updated_at = now;
        Ok(())
    }

    fn draft_differs(&self) -> bool {
        self.published.as_ref() != Some(&self.draft)
    }

    pub fn publish(&mut self, now: i64, actor: Uuid) -> Result<Transition, ContentError> {
        let transition = self.state.publish(self.draft_differs(), now, actor);
        self.apply_publication(transition, now);
        Ok(transition)
    }

    pub fn schedule(
        &mut self,
        start: i64,
        end: Option<i64>,
        now: i64,
        actor: Uuid,
    ) -> Result<Transition, ContentError> {
        let transition = self
            .state
            .schedule(self.draft_differs(), start, end, now, actor)?;
        self.apply_publication(transition, now);
        Ok(transition)
    }

    pub fn unpublish(&mut self, now: i64, actor: Uuid) -> Result<Transition, ContentError> {
        let transition = self.state.unpublish(now, actor)?;
        self.published = None;
        self.updated_at = now;
        Ok(transition)
    }

    pub fn ensure_deletable(&self) -> Result<(), ContentError> {
        self.state.ensure_deletable()
    }

    fn apply_publication(&mut self, transition: Transition, now: i64) {
        if transition == Transition::Changed {
            self.published = Some(self.draft.clone());
            self.updated_at = now;
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BannerPlacement {
    HomeHero,
    HomeSecondary,
    /// Imagem de fundo do cabeçalho, em todas as páginas da loja (ADR-038).
    StoreHeader,
}

impl BannerPlacement {
    pub const ALL: [Self; 3] = [Self::HomeHero, Self::HomeSecondary, Self::StoreHeader];

    /// Posições que uma seção da homepage pode exibir.
    pub const fn is_on_homepage(self) -> bool {
        !matches!(self, Self::StoreHeader)
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::HomeHero => "home_hero",
            Self::HomeSecondary => "home_secondary",
            Self::StoreHeader => "store_header",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|value| value.key() == key)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BannerContent {
    title: String,
    subtitle: Option<String>,
    target_url: Option<String>,
    image: Option<ContentImageMetadata>,
}

impl BannerContent {
    pub fn new(
        title: &str,
        subtitle: Option<String>,
        target_url: Option<String>,
    ) -> Result<Self, ContentError> {
        Ok(Self {
            title: required_text(title, 120)?,
            subtitle: optional_block(subtitle, 500)?,
            target_url: optional_target_url(target_url)?,
            image: None,
        })
    }

    pub const fn image(&self) -> Option<ContentImageMetadata> {
        self.image
    }

    pub(crate) fn with_image(mut self, image: Option<ContentImageMetadata>) -> Self {
        self.image = image;
        self
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn subtitle(&self) -> Option<&str> {
        self.subtitle.as_deref()
    }

    pub fn target_url(&self) -> Option<&str> {
        self.target_url.as_deref()
    }
}

fn banner_sort_order(value: i32) -> Result<i32, ContentError> {
    if !(0..=MAX_SORT_ORDER).contains(&value) {
        return Err(ContentError::Validation);
    }
    Ok(value)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Banner {
    id: Uuid,
    placement: BannerPlacement,
    sort_order: i32,
    state: PublicationState,
    draft: BannerContent,
    published: Option<BannerContent>,
    created_at: i64,
    updated_at: i64,
}

impl Banner {
    pub fn new(
        id: Uuid,
        placement: BannerPlacement,
        sort_order: i32,
        draft: BannerContent,
        now: i64,
    ) -> Result<Self, ContentError> {
        Ok(Self {
            id,
            placement,
            sort_order: banner_sort_order(sort_order)?,
            state: PublicationState::default(),
            draft,
            published: None,
            created_at: now,
            updated_at: now,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn restore(
        id: Uuid,
        placement: BannerPlacement,
        sort_order: i32,
        state: PublicationState,
        draft: BannerContent,
        published: Option<BannerContent>,
        created_at: i64,
        updated_at: i64,
    ) -> Self {
        Self {
            id,
            placement,
            sort_order,
            state,
            draft,
            published,
            created_at,
            updated_at,
        }
    }

    pub const fn id(&self) -> Uuid {
        self.id
    }

    pub const fn placement(&self) -> BannerPlacement {
        self.placement
    }

    pub const fn sort_order(&self) -> i32 {
        self.sort_order
    }

    pub const fn state(&self) -> &PublicationState {
        &self.state
    }

    pub const fn draft(&self) -> &BannerContent {
        &self.draft
    }

    pub const fn published(&self) -> Option<&BannerContent> {
        self.published.as_ref()
    }

    pub const fn created_at(&self) -> i64 {
        self.created_at
    }

    pub const fn updated_at(&self) -> i64 {
        self.updated_at
    }

    /// A publicação exige imagem no rascunho.
    pub const fn has_image(&self) -> bool {
        self.draft.image.is_some()
    }

    /// Define ou remove a imagem do rascunho; a versão publicada só muda por publicação.
    pub fn set_image(&mut self, image: Option<ContentImageMetadata>, now: i64) {
        self.draft.image = image;
        self.updated_at = now;
    }

    pub fn edit(
        &mut self,
        placement: BannerPlacement,
        sort_order: i32,
        draft: BannerContent,
        now: i64,
    ) -> Result<(), ContentError> {
        self.sort_order = banner_sort_order(sort_order)?;
        self.placement = placement;
        self.draft = draft.with_image(self.draft.image);
        self.updated_at = now;
        Ok(())
    }

    fn ensure_image(&self) -> Result<(), ContentError> {
        if self.has_image() {
            Ok(())
        } else {
            Err(ContentError::BannerImageRequired)
        }
    }

    fn draft_differs(&self) -> bool {
        self.published.as_ref() != Some(&self.draft)
    }

    pub fn publish(&mut self, now: i64, actor: Uuid) -> Result<Transition, ContentError> {
        self.ensure_image()?;
        let transition = self.state.publish(self.draft_differs(), now, actor);
        self.apply_publication(transition, now);
        Ok(transition)
    }

    pub fn schedule(
        &mut self,
        start: i64,
        end: Option<i64>,
        now: i64,
        actor: Uuid,
    ) -> Result<Transition, ContentError> {
        self.ensure_image()?;
        let transition = self
            .state
            .schedule(self.draft_differs(), start, end, now, actor)?;
        self.apply_publication(transition, now);
        Ok(transition)
    }

    pub fn unpublish(&mut self, now: i64, actor: Uuid) -> Result<Transition, ContentError> {
        let transition = self.state.unpublish(now, actor)?;
        self.published = None;
        self.updated_at = now;
        Ok(transition)
    }

    pub fn ensure_deletable(&self) -> Result<(), ContentError> {
        self.state.ensure_deletable()
    }

    fn apply_publication(&mut self, transition: Transition, now: i64) {
        if transition == Transition::Changed {
            self.published = Some(self.draft.clone());
            self.updated_at = now;
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/content.rs"]
mod tests;
