use super::{
    Announcement, AnnouncementInput, Banner, BannerContent, BannerPlacement, ContentImageId,
    ContentImageMetadata, ContentPage, PageContent, PublicationRecord, PublicationState,
    PublicationStatus, SocialLinks, StoreInformation, StoreInformationInput,
    StoreInformationRecord,
    application::{
        BannerChange, BannerGuard, Changed, ContentRepository, ContentRepositoryError, Mutation,
        NewContentImage, PageChange, PageGuard, PublishedBanner, PublishedImageReferences,
        PublishedPage, PublishedPageSummary, StoreInformationChange,
    },
};
use crate::{
    identity::{TenantId, UserId, infrastructure::record_audit_event_on_connection},
    media::{PhotoFormat, StoredPhoto},
};
use async_trait::async_trait;
use sqlx::{PgConnection, PgPool, Row, postgres::PgRow};
use uuid::Uuid;

#[derive(Clone)]
pub struct PgContentRepository {
    pool: PgPool,
}

impl PgContentRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

fn map_database_error(error: sqlx::Error) -> ContentRepositoryError {
    if error
        .as_database_error()
        .is_some_and(|database_error| database_error.is_unique_violation())
    {
        ContentRepositoryError::SlugTaken
    } else {
        ContentRepositoryError::Storage
    }
}

async fn audit(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    actor: UserId,
    mutation: Mutation,
    entity_type: &str,
    entity_id: Uuid,
) -> Result<(), ContentRepositoryError> {
    if let Mutation::Audited(action) = mutation {
        record_audit_event_on_connection(
            connection,
            tenant_id,
            actor,
            action,
            entity_type,
            entity_id,
        )
        .await
        .map_err(map_database_error)?;
    }
    Ok(())
}

const INFORMATION_QUERY: &str = "SELECT v.version_kind, v.display_name, v.description, \
     v.legal_name, v.cnpj, v.contact_email, v.contact_phone, v.address_street, v.address_number, \
     v.address_complement, v.address_district, v.address_city, v.address_state, \
     v.address_postal_code, v.instagram_url, v.facebook_url, v.tiktok_url, v.whatsapp_url, \
     v.youtube_url, v.seo_title, v.seo_description, v.announcement_text, \
     v.announcement_target_url, \
     extract(epoch FROM m.published_at)::bigint AS published_at, m.published_by_user_id, \
     i.id AS image_id, i.content_type AS image_content_type, i.size_bytes AS image_size_bytes, \
     extract(epoch FROM i.created_at)::bigint AS image_uploaded_at \
     FROM content_store_information_versions v \
     LEFT JOIN content_images i ON i.tenant_id = v.tenant_id AND i.id = v.logo_image_id \
     LEFT JOIN content_store_information m ON m.tenant_id = v.tenant_id \
     WHERE v.tenant_id = $1";

async fn load_information(
    connection: &mut PgConnection,
    tenant_id: TenantId,
) -> Result<StoreInformationRecord, ContentRepositoryError> {
    let rows = sqlx::query(INFORMATION_QUERY)
        .bind(tenant_id.0)
        .fetch_all(&mut *connection)
        .await
        .map_err(map_database_error)?;
    let mut record = StoreInformationRecord::default();
    for row in rows {
        record.published_at = row.get("published_at");
        record.published_by = row.get("published_by_user_id");
        let mut information = parse_information(&row)?;
        information.set_logo(parse_image(&row, ImageColumns::DRAFT)?);
        if row.get::<String, _>("version_kind") == "draft" {
            record.draft = Some(information);
        } else {
            record.published = Some(information);
        }
    }
    Ok(record)
}

fn parse_information(row: &PgRow) -> Result<StoreInformation, ContentRepositoryError> {
    StoreInformation::new(StoreInformationInput {
        display_name: row.get("display_name"),
        description: row.get("description"),
        legal_name: row.get("legal_name"),
        cnpj: row.get("cnpj"),
        contact_email: row.get("contact_email"),
        contact_phone: row.get("contact_phone"),
        address: Some(super::Address {
            street: row.get("address_street"),
            number: row.get("address_number"),
            complement: row.get("address_complement"),
            district: row.get("address_district"),
            city: row.get("address_city"),
            state: row.get("address_state"),
            postal_code: row.get("address_postal_code"),
        }),
        social_links: SocialLinks {
            instagram_url: row.get("instagram_url"),
            facebook_url: row.get("facebook_url"),
            tiktok_url: row.get("tiktok_url"),
            whatsapp_url: row.get("whatsapp_url"),
            youtube_url: row.get("youtube_url"),
        },
        seo_title: row.get("seo_title"),
        seo_description: row.get("seo_description"),
        announcement: Some(AnnouncementInput {
            text: row.get("announcement_text"),
            target_url: row.get("announcement_target_url"),
        }),
    })
    .map_err(|_| ContentRepositoryError::Storage)
}

/// Nomes das colunas de uma imagem em uma linha de versão.
#[derive(Clone, Copy)]
struct ImageColumns {
    id: &'static str,
    content_type: &'static str,
    size_bytes: &'static str,
    uploaded_at: &'static str,
}

impl ImageColumns {
    const DRAFT: Self = Self {
        id: "image_id",
        content_type: "image_content_type",
        size_bytes: "image_size_bytes",
        uploaded_at: "image_uploaded_at",
    };
    const PUBLISHED: Self = Self {
        id: "published_image_id",
        content_type: "published_image_content_type",
        size_bytes: "published_image_size_bytes",
        uploaded_at: "published_image_uploaded_at",
    };
}

fn parse_image(
    row: &PgRow,
    columns: ImageColumns,
) -> Result<Option<ContentImageMetadata>, ContentRepositoryError> {
    let Some(id) = row.get::<Option<Uuid>, _>(columns.id) else {
        return Ok(None);
    };
    Ok(Some(ContentImageMetadata {
        id: ContentImageId(id),
        format: PhotoFormat::from_content_type(row.get::<&str, _>(columns.content_type))
            .ok_or(ContentRepositoryError::Storage)?,
        size_bytes: u32::try_from(row.get::<i32, _>(columns.size_bytes))
            .map_err(|_| ContentRepositoryError::Storage)?,
        uploaded_at: row.get(columns.uploaded_at),
    }))
}

async fn insert_image(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    actor: UserId,
    image: &NewContentImage,
) -> Result<(), ContentRepositoryError> {
    let size_bytes =
        i32::try_from(image.metadata.size_bytes).map_err(|_| ContentRepositoryError::Storage)?;
    sqlx::query(
        "INSERT INTO content_images \
         (id, tenant_id, storage_key, content_type, size_bytes, created_at, created_by_user_id) \
         VALUES ($1, $2, $3, $4, $5, \
          TIMESTAMPTZ 'epoch' + $6::bigint * INTERVAL '1 second', $7)",
    )
    .bind(image.metadata.id.0)
    .bind(tenant_id.0)
    .bind(&image.storage_key)
    .bind(image.metadata.format.content_type())
    .bind(size_bytes)
    .bind(image.metadata.uploaded_at)
    .bind(actor.0)
    .execute(&mut *connection)
    .await
    .map_err(|_| ContentRepositoryError::Storage)?;
    Ok(())
}

/// Remove, entre as candidatas, as imagens que nenhuma versão referencia e devolve as chaves
/// dos objetos a apagar depois do commit.
async fn delete_unreferenced_images(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    candidates: &[Uuid],
) -> Result<Vec<String>, ContentRepositoryError> {
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar(
        "DELETE FROM content_images i WHERE i.tenant_id = $1 AND i.id = ANY($2) \
         AND NOT EXISTS (SELECT 1 FROM content_banner_versions b \
                         WHERE b.tenant_id = i.tenant_id AND b.image_id = i.id) \
         AND NOT EXISTS (SELECT 1 FROM content_store_information_versions s \
                         WHERE s.tenant_id = i.tenant_id AND s.logo_image_id = i.id) \
         RETURNING i.storage_key",
    )
    .bind(tenant_id.0)
    .bind(candidates)
    .fetch_all(&mut *connection)
    .await
    .map_err(map_database_error)
}

fn banner_image_ids(banner: &Banner) -> Vec<Uuid> {
    [Some(banner.draft()), banner.published()]
        .into_iter()
        .flatten()
        .filter_map(BannerContent::image)
        .map(|image| image.id.0)
        .collect()
}

fn logo_image_ids(record: &StoreInformationRecord) -> Vec<Uuid> {
    [record.draft.as_ref(), record.published.as_ref()]
        .into_iter()
        .flatten()
        .filter_map(StoreInformation::logo)
        .map(|image| image.id.0)
        .collect()
}

async fn save_information_version(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    actor: UserId,
    version_kind: &str,
    information: &StoreInformation,
) -> Result<(), ContentRepositoryError> {
    let address = information.address().cloned().unwrap_or_default();
    let links = information.social_links();
    sqlx::query(
        "INSERT INTO content_store_information_versions \
         (tenant_id, version_kind, display_name, description, contact_email, contact_phone, \
          address_street, address_number, address_complement, address_district, address_city, \
          address_state, address_postal_code, instagram_url, facebook_url, tiktok_url, \
          whatsapp_url, youtube_url, seo_title, seo_description, updated_by_user_id, \
          logo_image_id, legal_name, cnpj, announcement_text, announcement_target_url) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, \
                 $18, $19, $20, $21, $22, $23, $24, $25, $26) \
         ON CONFLICT (tenant_id, version_kind) DO UPDATE SET \
          display_name = EXCLUDED.display_name, description = EXCLUDED.description, \
          contact_email = EXCLUDED.contact_email, contact_phone = EXCLUDED.contact_phone, \
          address_street = EXCLUDED.address_street, address_number = EXCLUDED.address_number, \
          address_complement = EXCLUDED.address_complement, \
          address_district = EXCLUDED.address_district, address_city = EXCLUDED.address_city, \
          address_state = EXCLUDED.address_state, \
          address_postal_code = EXCLUDED.address_postal_code, \
          instagram_url = EXCLUDED.instagram_url, facebook_url = EXCLUDED.facebook_url, \
          tiktok_url = EXCLUDED.tiktok_url, whatsapp_url = EXCLUDED.whatsapp_url, \
          youtube_url = EXCLUDED.youtube_url, seo_title = EXCLUDED.seo_title, \
          seo_description = EXCLUDED.seo_description, \
          updated_by_user_id = EXCLUDED.updated_by_user_id, \
          logo_image_id = EXCLUDED.logo_image_id, legal_name = EXCLUDED.legal_name, \
          cnpj = EXCLUDED.cnpj, announcement_text = EXCLUDED.announcement_text, \
          announcement_target_url = EXCLUDED.announcement_target_url, updated_at = now()",
    )
    .bind(tenant_id.0)
    .bind(version_kind)
    .bind(information.display_name())
    .bind(information.description())
    .bind(information.contact_email())
    .bind(information.contact_phone())
    .bind(address.street)
    .bind(address.number)
    .bind(address.complement)
    .bind(address.district)
    .bind(address.city)
    .bind(address.state)
    .bind(address.postal_code)
    .bind(links.instagram_url.as_deref())
    .bind(links.facebook_url.as_deref())
    .bind(links.tiktok_url.as_deref())
    .bind(links.whatsapp_url.as_deref())
    .bind(links.youtube_url.as_deref())
    .bind(information.seo_title())
    .bind(information.seo_description())
    .bind(actor.0)
    .bind(information.logo().map(|image| image.id.0))
    .bind(information.legal_name())
    .bind(information.cnpj())
    .bind(information.announcement().map(Announcement::text))
    .bind(
        information
            .announcement()
            .and_then(Announcement::target_url),
    )
    .execute(&mut *connection)
    .await
    .map_err(map_database_error)?;
    Ok(())
}

macro_rules! state_columns {
    ($alias:literal) => {
        concat!(
            $alias,
            ".status, extract(epoch FROM ",
            $alias,
            ".scheduled_start_at)::bigint AS scheduled_start_at, extract(epoch FROM ",
            $alias,
            ".scheduled_end_at)::bigint AS scheduled_end_at, extract(epoch FROM ",
            $alias,
            ".published_at)::bigint AS published_at, ",
            $alias,
            ".published_by_user_id, extract(epoch FROM ",
            $alias,
            ".unpublished_at)::bigint AS unpublished_at, ",
            $alias,
            ".unpublished_by_user_id, extract(epoch FROM ",
            $alias,
            ".created_at)::bigint AS created_at, extract(epoch FROM ",
            $alias,
            ".updated_at)::bigint AS updated_at"
        )
    };
}

const PAGE_SELECT: &str = concat!(
    "SELECT p.id, p.slug, ",
    state_columns!("p"),
    ", d.title, d.body, d.seo_title, d.seo_description, d.show_in_menu, \
     v.show_in_menu AS published_show_in_menu, v.title AS published_title, \
     v.body AS published_body, v.seo_title AS published_seo_title, \
     v.seo_description AS published_seo_description FROM content_pages p \
     JOIN content_page_versions d ON d.page_id = p.id AND d.version_kind = 'draft' \
     LEFT JOIN content_page_versions v ON v.page_id = p.id AND v.version_kind = 'published' "
);

const BANNER_SELECT: &str = concat!(
    "SELECT b.id, b.placement, b.sort_order, ",
    state_columns!("b"),
    ", d.title, d.subtitle, d.target_url, v.title AS published_title, \
     v.subtitle AS published_subtitle, v.target_url AS published_target_url, \
     di.id AS image_id, di.content_type AS image_content_type, \
     di.size_bytes AS image_size_bytes, \
     extract(epoch FROM di.created_at)::bigint AS image_uploaded_at, \
     vi.id AS published_image_id, vi.content_type AS published_image_content_type, \
     vi.size_bytes AS published_image_size_bytes, \
     extract(epoch FROM vi.created_at)::bigint AS published_image_uploaded_at \
     FROM content_banners b \
     JOIN content_banner_versions d ON d.banner_id = b.id AND d.version_kind = 'draft' \
     LEFT JOIN content_banner_versions v ON v.banner_id = b.id AND v.version_kind = 'published' \
     LEFT JOIN content_images di ON di.tenant_id = d.tenant_id AND di.id = d.image_id \
     LEFT JOIN content_images vi ON vi.tenant_id = v.tenant_id AND vi.id = v.image_id "
);

fn parse_state(row: &PgRow) -> Result<PublicationState, ContentRepositoryError> {
    Ok(PublicationState::restore(PublicationRecord {
        status: PublicationStatus::from_key(row.get::<&str, _>("status"))
            .ok_or(ContentRepositoryError::Storage)?,
        scheduled_start_at: row.get("scheduled_start_at"),
        scheduled_end_at: row.get("scheduled_end_at"),
        published_at: row.get("published_at"),
        published_by: row.get("published_by_user_id"),
        unpublished_at: row.get("unpublished_at"),
        unpublished_by: row.get("unpublished_by_user_id"),
    }))
}

fn parse_page(row: PgRow) -> Result<ContentPage, ContentRepositoryError> {
    let content = |title: String, body: String, seo_title, seo_description, in_menu| {
        PageContent::new(&title, &body, seo_title, seo_description)
            .map(|content| content.in_menu(in_menu))
            .map_err(|_| ContentRepositoryError::Storage)
    };
    let published = match row.get::<Option<String>, _>("published_title") {
        Some(title) => Some(content(
            title,
            row.get("published_body"),
            row.get("published_seo_title"),
            row.get("published_seo_description"),
            row.get("published_show_in_menu"),
        )?),
        None => None,
    };
    Ok(ContentPage::restore(
        row.get("id"),
        row.get("slug"),
        parse_state(&row)?,
        content(
            row.get("title"),
            row.get("body"),
            row.get("seo_title"),
            row.get("seo_description"),
            row.get("show_in_menu"),
        )?,
        published,
        row.get("created_at"),
        row.get("updated_at"),
    ))
}

fn parse_banner(row: PgRow) -> Result<Banner, ContentRepositoryError> {
    let content = |title: String, subtitle, target_url| {
        BannerContent::new(&title, subtitle, target_url)
            .map_err(|_| ContentRepositoryError::Storage)
    };
    let published = match row.get::<Option<String>, _>("published_title") {
        Some(title) => Some(
            content(
                title,
                row.get("published_subtitle"),
                row.get("published_target_url"),
            )?
            .with_image(parse_image(&row, ImageColumns::PUBLISHED)?),
        ),
        None => None,
    };
    Ok(Banner::restore(
        row.get("id"),
        BannerPlacement::from_key(row.get::<&str, _>("placement"))
            .ok_or(ContentRepositoryError::Storage)?,
        row.get("sort_order"),
        parse_state(&row)?,
        content(row.get("title"), row.get("subtitle"), row.get("target_url"))?
            .with_image(parse_image(&row, ImageColumns::DRAFT)?),
        published,
        row.get("created_at"),
        row.get("updated_at"),
    ))
}

async fn load_page(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    page_id: Uuid,
) -> Result<ContentPage, ContentRepositoryError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{PAGE_SELECT} WHERE p.tenant_id = $1 AND p.id = $2"
    )))
    .bind(tenant_id.0)
    .bind(page_id)
    .fetch_optional(&mut *connection)
    .await
    .map_err(map_database_error)?
    .ok_or(ContentRepositoryError::NotFound)?;
    parse_page(row)
}

/// Bloqueia a linha antes de ler: a leitura seguinte enxerga o que a transação concorrente
/// gravou.
async fn lock_page(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    page_id: Uuid,
) -> Result<ContentPage, ContentRepositoryError> {
    sqlx::query("SELECT 1 FROM content_pages WHERE tenant_id = $1 AND id = $2 FOR UPDATE")
        .bind(tenant_id.0)
        .bind(page_id)
        .fetch_optional(&mut *connection)
        .await
        .map_err(map_database_error)?
        .ok_or(ContentRepositoryError::NotFound)?;
    load_page(connection, tenant_id, page_id).await
}

async fn load_banner(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    banner_id: Uuid,
) -> Result<Banner, ContentRepositoryError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{BANNER_SELECT} WHERE b.tenant_id = $1 AND b.id = $2"
    )))
    .bind(tenant_id.0)
    .bind(banner_id)
    .fetch_optional(&mut *connection)
    .await
    .map_err(map_database_error)?
    .ok_or(ContentRepositoryError::NotFound)?;
    parse_banner(row)
}

async fn lock_banner(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    banner_id: Uuid,
) -> Result<Banner, ContentRepositoryError> {
    sqlx::query("SELECT 1 FROM content_banners WHERE tenant_id = $1 AND id = $2 FOR UPDATE")
        .bind(tenant_id.0)
        .bind(banner_id)
        .fetch_optional(&mut *connection)
        .await
        .map_err(map_database_error)?
        .ok_or(ContentRepositoryError::NotFound)?;
    load_banner(connection, tenant_id, banner_id).await
}

async fn save_page_version(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    page_id: Uuid,
    version_kind: &str,
    content: &PageContent,
) -> Result<(), ContentRepositoryError> {
    sqlx::query(
        "INSERT INTO content_page_versions \
         (page_id, tenant_id, version_kind, title, body, seo_title, seo_description, \
          show_in_menu) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) \
         ON CONFLICT (page_id, version_kind) DO UPDATE SET title = EXCLUDED.title, \
          body = EXCLUDED.body, seo_title = EXCLUDED.seo_title, \
          seo_description = EXCLUDED.seo_description, \
          show_in_menu = EXCLUDED.show_in_menu, updated_at = now()",
    )
    .bind(page_id)
    .bind(tenant_id.0)
    .bind(version_kind)
    .bind(content.title())
    .bind(content.body())
    .bind(content.seo_title())
    .bind(content.seo_description())
    .bind(content.show_in_menu())
    .execute(&mut *connection)
    .await
    .map_err(map_database_error)?;
    Ok(())
}

async fn save_banner_version(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    banner_id: Uuid,
    version_kind: &str,
    content: &BannerContent,
) -> Result<(), ContentRepositoryError> {
    sqlx::query(
        "INSERT INTO content_banner_versions \
         (banner_id, tenant_id, version_kind, title, subtitle, target_url, image_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) \
         ON CONFLICT (banner_id, version_kind) DO UPDATE SET title = EXCLUDED.title, \
          subtitle = EXCLUDED.subtitle, target_url = EXCLUDED.target_url, \
          image_id = EXCLUDED.image_id, updated_at = now()",
    )
    .bind(banner_id)
    .bind(tenant_id.0)
    .bind(version_kind)
    .bind(content.title())
    .bind(content.subtitle())
    .bind(content.target_url())
    .bind(content.image().map(|image| image.id.0))
    .execute(&mut *connection)
    .await
    .map_err(map_database_error)?;
    Ok(())
}

/// Grava o item inteiro: estado, rascunho e a versão publicada (ou a sua remoção).
async fn save_page(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    page: &ContentPage,
) -> Result<(), ContentRepositoryError> {
    let state = page.state();
    sqlx::query(
        "INSERT INTO content_pages \
         (id, tenant_id, slug, status, scheduled_start_at, scheduled_end_at, published_at, \
          published_by_user_id, unpublished_at, unpublished_by_user_id, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, \
          TIMESTAMPTZ 'epoch' + $5::bigint * INTERVAL '1 second', \
          TIMESTAMPTZ 'epoch' + $6::bigint * INTERVAL '1 second', \
          TIMESTAMPTZ 'epoch' + $7::bigint * INTERVAL '1 second', $8, \
          TIMESTAMPTZ 'epoch' + $9::bigint * INTERVAL '1 second', $10, \
          TIMESTAMPTZ 'epoch' + $11::bigint * INTERVAL '1 second', \
          TIMESTAMPTZ 'epoch' + $12::bigint * INTERVAL '1 second') \
         ON CONFLICT (id) DO UPDATE SET slug = EXCLUDED.slug, status = EXCLUDED.status, \
          scheduled_start_at = EXCLUDED.scheduled_start_at, \
          scheduled_end_at = EXCLUDED.scheduled_end_at, published_at = EXCLUDED.published_at, \
          published_by_user_id = EXCLUDED.published_by_user_id, \
          unpublished_at = EXCLUDED.unpublished_at, \
          unpublished_by_user_id = EXCLUDED.unpublished_by_user_id, \
          updated_at = EXCLUDED.updated_at",
    )
    .bind(page.id())
    .bind(tenant_id.0)
    .bind(page.slug())
    .bind(state.status().key())
    .bind(state.scheduled_start_at())
    .bind(state.scheduled_end_at())
    .bind(state.published_at())
    .bind(state.published_by())
    .bind(state.unpublished_at())
    .bind(state.unpublished_by())
    .bind(page.created_at())
    .bind(page.updated_at())
    .execute(&mut *connection)
    .await
    .map_err(map_database_error)?;
    save_page_version(connection, tenant_id, page.id(), "draft", page.draft()).await?;
    match page.published() {
        Some(published) => {
            save_page_version(connection, tenant_id, page.id(), "published", published).await
        }
        None => {
            sqlx::query(
                "DELETE FROM content_page_versions \
                 WHERE tenant_id = $1 AND page_id = $2 AND version_kind = 'published'",
            )
            .bind(tenant_id.0)
            .bind(page.id())
            .execute(&mut *connection)
            .await
            .map_err(map_database_error)?;
            Ok(())
        }
    }
}

async fn save_banner(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    banner: &Banner,
) -> Result<(), ContentRepositoryError> {
    let state = banner.state();
    sqlx::query(
        "INSERT INTO content_banners \
         (id, tenant_id, placement, sort_order, status, scheduled_start_at, scheduled_end_at, \
          published_at, published_by_user_id, unpublished_at, unpublished_by_user_id, \
          created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, \
          TIMESTAMPTZ 'epoch' + $6::bigint * INTERVAL '1 second', \
          TIMESTAMPTZ 'epoch' + $7::bigint * INTERVAL '1 second', \
          TIMESTAMPTZ 'epoch' + $8::bigint * INTERVAL '1 second', $9, \
          TIMESTAMPTZ 'epoch' + $10::bigint * INTERVAL '1 second', $11, \
          TIMESTAMPTZ 'epoch' + $12::bigint * INTERVAL '1 second', \
          TIMESTAMPTZ 'epoch' + $13::bigint * INTERVAL '1 second') \
         ON CONFLICT (id) DO UPDATE SET placement = EXCLUDED.placement, \
          sort_order = EXCLUDED.sort_order, status = EXCLUDED.status, \
          scheduled_start_at = EXCLUDED.scheduled_start_at, \
          scheduled_end_at = EXCLUDED.scheduled_end_at, published_at = EXCLUDED.published_at, \
          published_by_user_id = EXCLUDED.published_by_user_id, \
          unpublished_at = EXCLUDED.unpublished_at, \
          unpublished_by_user_id = EXCLUDED.unpublished_by_user_id, \
          updated_at = EXCLUDED.updated_at",
    )
    .bind(banner.id())
    .bind(tenant_id.0)
    .bind(banner.placement().key())
    .bind(banner.sort_order())
    .bind(state.status().key())
    .bind(state.scheduled_start_at())
    .bind(state.scheduled_end_at())
    .bind(state.published_at())
    .bind(state.published_by())
    .bind(state.unpublished_at())
    .bind(state.unpublished_by())
    .bind(banner.created_at())
    .bind(banner.updated_at())
    .execute(&mut *connection)
    .await
    .map_err(map_database_error)?;
    save_banner_version(connection, tenant_id, banner.id(), "draft", banner.draft()).await?;
    match banner.published() {
        Some(published) => {
            save_banner_version(connection, tenant_id, banner.id(), "published", published).await
        }
        None => {
            sqlx::query(
                "DELETE FROM content_banner_versions \
                 WHERE tenant_id = $1 AND banner_id = $2 AND version_kind = 'published'",
            )
            .bind(tenant_id.0)
            .bind(banner.id())
            .execute(&mut *connection)
            .await
            .map_err(map_database_error)?;
            Ok(())
        }
    }
}

/// Adapter público do Content (ADR-029): versões publicadas dos banners, com o estado que o
/// domínio usa para decidir a vigência. Também usado pelo Storefront para montar a homepage.
pub async fn published_banners_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    placement: Option<BannerPlacement>,
) -> Result<Vec<PublishedBanner>, ContentRepositoryError> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{BANNER_SELECT} WHERE b.tenant_id = $1 AND b.status <> 'draft' \
         AND v.banner_id IS NOT NULL AND ($2::text IS NULL OR b.placement = $2) \
         ORDER BY b.placement, b.sort_order, b.created_at, b.id"
    )))
    .bind(tenant_id.0)
    .bind(placement.map(BannerPlacement::key))
    .fetch_all(&mut *connection)
    .await
    .map_err(map_database_error)?;
    rows.into_iter()
        .map(|row| {
            let banner = parse_banner(row)?;
            Ok(PublishedBanner {
                id: banner.id(),
                placement: banner.placement(),
                sort_order: banner.sort_order(),
                content: banner
                    .published()
                    .cloned()
                    .ok_or(ContentRepositoryError::Storage)?,
                state: *banner.state(),
            })
        })
        .collect()
}

#[async_trait]
impl ContentRepository for PgContentRepository {
    async fn store_information(
        &self,
        tenant_id: TenantId,
    ) -> Result<StoreInformationRecord, ContentRepositoryError> {
        let mut connection = self.pool.acquire().await.map_err(map_database_error)?;
        load_information(&mut connection, tenant_id).await
    }

    async fn change_store_information(
        &self,
        tenant_id: TenantId,
        actor: UserId,
        new_image: Option<NewContentImage>,
        change: StoreInformationChange,
    ) -> Result<Changed<StoreInformationRecord>, ContentRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        // A linha de metadados serializa rascunho e publicação da loja.
        sqlx::query(
            "INSERT INTO content_store_information (tenant_id) VALUES ($1) \
             ON CONFLICT (tenant_id) DO NOTHING",
        )
        .bind(tenant_id.0)
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        sqlx::query("SELECT 1 FROM content_store_information WHERE tenant_id = $1 FOR UPDATE")
            .bind(tenant_id.0)
            .execute(&mut *transaction)
            .await
            .map_err(map_database_error)?;
        let mut record = load_information(&mut transaction, tenant_id).await?;
        let candidates = logo_image_ids(&record);
        let mutation = change(&mut record)?;
        if mutation == Mutation::Unchanged {
            return Ok(Changed {
                item: record,
                orphaned_keys: Vec::new(),
            });
        }
        if let Some(image) = &new_image {
            insert_image(&mut transaction, tenant_id, actor, image).await?;
        }
        if let Some(draft) = &record.draft {
            save_information_version(&mut transaction, tenant_id, actor, "draft", draft).await?;
        }
        // A versão publicada só muda por publicação, sempre auditada.
        if let (Mutation::Audited(_), Some(published)) = (mutation, &record.published) {
            save_information_version(&mut transaction, tenant_id, actor, "published", published)
                .await?;
            sqlx::query(
                "UPDATE content_store_information SET \
                 published_at = TIMESTAMPTZ 'epoch' + $2::bigint * INTERVAL '1 second', \
                 published_by_user_id = $3 WHERE tenant_id = $1",
            )
            .bind(tenant_id.0)
            .bind(record.published_at)
            .bind(record.published_by)
            .execute(&mut *transaction)
            .await
            .map_err(map_database_error)?;
        }
        audit(
            &mut transaction,
            tenant_id,
            actor,
            mutation,
            "store_information",
            tenant_id.0,
        )
        .await?;
        let orphaned_keys =
            delete_unreferenced_images(&mut transaction, tenant_id, &candidates).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(Changed {
            item: record,
            orphaned_keys,
        })
    }

    async fn image_object(
        &self,
        tenant_id: TenantId,
        image_id: ContentImageId,
    ) -> Result<Option<StoredPhoto>, ContentRepositoryError> {
        sqlx::query(
            "SELECT storage_key, content_type FROM content_images \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(image_id.0)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_database_error)?
        .map(|row| {
            Ok(StoredPhoto {
                storage_key: row.get("storage_key"),
                format: PhotoFormat::from_content_type(row.get::<&str, _>("content_type"))
                    .ok_or(ContentRepositoryError::Storage)?,
            })
        })
        .transpose()
    }

    async fn published_pages(
        &self,
        tenant_id: TenantId,
    ) -> Result<Vec<PublishedPageSummary>, ContentRepositoryError> {
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT p.slug, {}, v.title, v.seo_title, v.seo_description, \
             v.show_in_menu FROM content_pages p \
             JOIN content_page_versions v \
               ON v.page_id = p.id AND v.version_kind = 'published' \
             WHERE p.tenant_id = $1 AND p.status <> 'draft' ORDER BY v.title, p.id",
            state_columns!("p")
        )))
        .bind(tenant_id.0)
        .fetch_all(&self.pool)
        .await
        .map_err(map_database_error)?;
        rows.into_iter()
            .map(|row| {
                Ok(PublishedPageSummary {
                    slug: row.get("slug"),
                    title: row.get("title"),
                    seo_title: row.get("seo_title"),
                    seo_description: row.get("seo_description"),
                    show_in_menu: row.get("show_in_menu"),
                    state: parse_state(&row)?,
                })
            })
            .collect()
    }

    async fn published_page(
        &self,
        tenant_id: TenantId,
        slug: &str,
    ) -> Result<Option<PublishedPage>, ContentRepositoryError> {
        let row = sqlx::query(sqlx::AssertSqlSafe(format!(
            "{PAGE_SELECT} WHERE p.tenant_id = $1 AND p.slug = $2 AND p.status <> 'draft'"
        )))
        .bind(tenant_id.0)
        .bind(slug)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_database_error)?;
        let Some(row) = row else {
            return Ok(None);
        };
        let page = parse_page(row)?;
        Ok(page.published().map(|content| PublishedPage {
            slug: page.slug().to_owned(),
            content: content.clone(),
            state: *page.state(),
        }))
    }

    async fn published_image_references(
        &self,
        tenant_id: TenantId,
        image_id: ContentImageId,
    ) -> Result<PublishedImageReferences, ContentRepositoryError> {
        let mut connection = self.pool.acquire().await.map_err(map_database_error)?;
        let banner_states = sqlx::query(concat!(
            "SELECT ",
            state_columns!("b"),
            " FROM content_banners b \
             JOIN content_banner_versions v ON v.tenant_id = b.tenant_id \
              AND v.banner_id = b.id AND v.version_kind = 'published' \
             WHERE b.tenant_id = $1 AND b.status <> 'draft' AND v.image_id = $2"
        ))
        .bind(tenant_id.0)
        .bind(image_id.0)
        .fetch_all(&mut *connection)
        .await
        .map_err(map_database_error)?
        .iter()
        .map(parse_state)
        .collect::<Result<Vec<_>, _>>()?;
        let is_published_logo = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM content_store_information_versions \
             WHERE tenant_id = $1 AND version_kind = 'published' AND logo_image_id = $2)",
        )
        .bind(tenant_id.0)
        .bind(image_id.0)
        .fetch_one(&mut *connection)
        .await
        .map_err(map_database_error)?;
        Ok(PublishedImageReferences {
            banner_states,
            is_published_logo,
        })
    }

    async fn published_banners(
        &self,
        tenant_id: TenantId,
        placement: Option<BannerPlacement>,
    ) -> Result<Vec<PublishedBanner>, ContentRepositoryError> {
        let mut connection = self.pool.acquire().await.map_err(map_database_error)?;
        published_banners_on_connection(&mut connection, tenant_id, placement).await
    }

    async fn list_pages(
        &self,
        tenant_id: TenantId,
        status: Option<PublicationStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<ContentPage>, ContentRepositoryError> {
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "{PAGE_SELECT} WHERE p.tenant_id = $1 AND ($2::text IS NULL OR p.status = $2) \
             ORDER BY p.created_at DESC, p.id LIMIT $3 OFFSET $4"
        )))
        .bind(tenant_id.0)
        .bind(status.map(PublicationStatus::key))
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&self.pool)
        .await
        .map_err(map_database_error)?;
        rows.into_iter().map(parse_page).collect()
    }

    async fn get_page(
        &self,
        tenant_id: TenantId,
        page_id: Uuid,
    ) -> Result<ContentPage, ContentRepositoryError> {
        let mut connection = self.pool.acquire().await.map_err(map_database_error)?;
        load_page(&mut connection, tenant_id, page_id).await
    }

    async fn create_page(
        &self,
        tenant_id: TenantId,
        page: &ContentPage,
    ) -> Result<(), ContentRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        save_page(&mut transaction, tenant_id, page).await?;
        transaction.commit().await.map_err(map_database_error)
    }

    async fn change_page(
        &self,
        tenant_id: TenantId,
        actor: UserId,
        page_id: Uuid,
        change: PageChange,
    ) -> Result<ContentPage, ContentRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let mut page = lock_page(&mut transaction, tenant_id, page_id).await?;
        let mutation = change(&mut page)?;
        if mutation == Mutation::Unchanged {
            return Ok(page);
        }
        save_page(&mut transaction, tenant_id, &page).await?;
        audit(
            &mut transaction,
            tenant_id,
            actor,
            mutation,
            "content_page",
            page_id,
        )
        .await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(page)
    }

    async fn delete_page(
        &self,
        tenant_id: TenantId,
        page_id: Uuid,
        guard: PageGuard,
    ) -> Result<(), ContentRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let page = lock_page(&mut transaction, tenant_id, page_id).await?;
        guard(&page)?;
        sqlx::query("DELETE FROM content_pages WHERE tenant_id = $1 AND id = $2")
            .bind(tenant_id.0)
            .bind(page_id)
            .execute(&mut *transaction)
            .await
            .map_err(map_database_error)?;
        transaction.commit().await.map_err(map_database_error)
    }

    async fn list_banners(
        &self,
        tenant_id: TenantId,
        status: Option<PublicationStatus>,
        placement: Option<BannerPlacement>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<Banner>, ContentRepositoryError> {
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "{BANNER_SELECT} WHERE b.tenant_id = $1 AND ($2::text IS NULL OR b.status = $2) \
             AND ($3::text IS NULL OR b.placement = $3) \
             ORDER BY b.placement, b.sort_order, b.created_at, b.id LIMIT $4 OFFSET $5"
        )))
        .bind(tenant_id.0)
        .bind(status.map(PublicationStatus::key))
        .bind(placement.map(BannerPlacement::key))
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&self.pool)
        .await
        .map_err(map_database_error)?;
        rows.into_iter().map(parse_banner).collect()
    }

    async fn get_banner(
        &self,
        tenant_id: TenantId,
        banner_id: Uuid,
    ) -> Result<Banner, ContentRepositoryError> {
        let mut connection = self.pool.acquire().await.map_err(map_database_error)?;
        load_banner(&mut connection, tenant_id, banner_id).await
    }

    async fn create_banner(
        &self,
        tenant_id: TenantId,
        banner: &Banner,
    ) -> Result<(), ContentRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        save_banner(&mut transaction, tenant_id, banner).await?;
        transaction.commit().await.map_err(map_database_error)
    }

    async fn change_banner(
        &self,
        tenant_id: TenantId,
        actor: UserId,
        banner_id: Uuid,
        new_image: Option<NewContentImage>,
        change: BannerChange,
    ) -> Result<Changed<Banner>, ContentRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let mut banner = lock_banner(&mut transaction, tenant_id, banner_id).await?;
        let candidates = banner_image_ids(&banner);
        let mutation = change(&mut banner)?;
        if mutation == Mutation::Unchanged {
            return Ok(Changed {
                item: banner,
                orphaned_keys: Vec::new(),
            });
        }
        if let Some(image) = &new_image {
            insert_image(&mut transaction, tenant_id, actor, image).await?;
        }
        save_banner(&mut transaction, tenant_id, &banner).await?;
        audit(
            &mut transaction,
            tenant_id,
            actor,
            mutation,
            "banner",
            banner_id,
        )
        .await?;
        let orphaned_keys =
            delete_unreferenced_images(&mut transaction, tenant_id, &candidates).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(Changed {
            item: banner,
            orphaned_keys,
        })
    }

    async fn delete_banner(
        &self,
        tenant_id: TenantId,
        banner_id: Uuid,
        guard: BannerGuard,
    ) -> Result<Vec<String>, ContentRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let banner = lock_banner(&mut transaction, tenant_id, banner_id).await?;
        guard(&banner)?;
        sqlx::query("DELETE FROM content_banners WHERE tenant_id = $1 AND id = $2")
            .bind(tenant_id.0)
            .bind(banner_id)
            .execute(&mut *transaction)
            .await
            .map_err(map_database_error)?;
        let orphaned_keys =
            delete_unreferenced_images(&mut transaction, tenant_id, &banner_image_ids(&banner))
                .await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(orphaned_keys)
    }
}
