use super::{
    Banner, BannerContent, BannerPlacement, ContentPage, PageContent, PublicationRecord,
    PublicationState, PublicationStatus, SocialLinks, StoreInformation, StoreInformationInput,
    StoreInformationRecord,
    application::{
        BannerChange, BannerGuard, ContentRepository, ContentRepositoryError, Mutation, PageChange,
        PageGuard, StoreInformationChange,
    },
};
use crate::identity::{TenantId, UserId, infrastructure::record_audit_event_on_connection};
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
     v.contact_email, v.contact_phone, v.address_street, v.address_number, \
     v.address_complement, v.address_district, v.address_city, v.address_state, \
     v.address_postal_code, v.instagram_url, v.facebook_url, v.tiktok_url, v.whatsapp_url, \
     v.youtube_url, v.seo_title, v.seo_description, \
     extract(epoch FROM m.published_at)::bigint AS published_at, m.published_by_user_id \
     FROM content_store_information_versions v \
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
        let information = parse_information(&row)?;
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
    })
    .map_err(|_| ContentRepositoryError::Storage)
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
          whatsapp_url, youtube_url, seo_title, seo_description, updated_by_user_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, \
                 $18, $19, $20, $21) \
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
          updated_by_user_id = EXCLUDED.updated_by_user_id, updated_at = now()",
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
    ", d.title, d.body, d.seo_title, d.seo_description, v.title AS published_title, \
     v.body AS published_body, v.seo_title AS published_seo_title, \
     v.seo_description AS published_seo_description FROM content_pages p \
     JOIN content_page_versions d ON d.page_id = p.id AND d.version_kind = 'draft' \
     LEFT JOIN content_page_versions v ON v.page_id = p.id AND v.version_kind = 'published' "
);

const BANNER_SELECT: &str = concat!(
    "SELECT b.id, b.placement, b.sort_order, ",
    state_columns!("b"),
    ", d.title, d.subtitle, d.target_url, v.title AS published_title, \
     v.subtitle AS published_subtitle, v.target_url AS published_target_url \
     FROM content_banners b \
     JOIN content_banner_versions d ON d.banner_id = b.id AND d.version_kind = 'draft' \
     LEFT JOIN content_banner_versions v ON v.banner_id = b.id AND v.version_kind = 'published' "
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
    let content = |title: String, body: String, seo_title, seo_description| {
        PageContent::new(&title, &body, seo_title, seo_description)
            .map_err(|_| ContentRepositoryError::Storage)
    };
    let published = match row.get::<Option<String>, _>("published_title") {
        Some(title) => Some(content(
            title,
            row.get("published_body"),
            row.get("published_seo_title"),
            row.get("published_seo_description"),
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
        Some(title) => Some(content(
            title,
            row.get("published_subtitle"),
            row.get("published_target_url"),
        )?),
        None => None,
    };
    Ok(Banner::restore(
        row.get("id"),
        BannerPlacement::from_key(row.get::<&str, _>("placement"))
            .ok_or(ContentRepositoryError::Storage)?,
        row.get("sort_order"),
        parse_state(&row)?,
        content(row.get("title"), row.get("subtitle"), row.get("target_url"))?,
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
         (page_id, tenant_id, version_kind, title, body, seo_title, seo_description) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) \
         ON CONFLICT (page_id, version_kind) DO UPDATE SET title = EXCLUDED.title, \
          body = EXCLUDED.body, seo_title = EXCLUDED.seo_title, \
          seo_description = EXCLUDED.seo_description, updated_at = now()",
    )
    .bind(page_id)
    .bind(tenant_id.0)
    .bind(version_kind)
    .bind(content.title())
    .bind(content.body())
    .bind(content.seo_title())
    .bind(content.seo_description())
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
         (banner_id, tenant_id, version_kind, title, subtitle, target_url) \
         VALUES ($1, $2, $3, $4, $5, $6) \
         ON CONFLICT (banner_id, version_kind) DO UPDATE SET title = EXCLUDED.title, \
          subtitle = EXCLUDED.subtitle, target_url = EXCLUDED.target_url, updated_at = now()",
    )
    .bind(banner_id)
    .bind(tenant_id.0)
    .bind(version_kind)
    .bind(content.title())
    .bind(content.subtitle())
    .bind(content.target_url())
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
        change: StoreInformationChange,
    ) -> Result<StoreInformationRecord, ContentRepositoryError> {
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
        let mutation = change(&mut record)?;
        if mutation == Mutation::Unchanged {
            return Ok(record);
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
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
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
        change: BannerChange,
    ) -> Result<Banner, ContentRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let mut banner = lock_banner(&mut transaction, tenant_id, banner_id).await?;
        let mutation = change(&mut banner)?;
        if mutation == Mutation::Unchanged {
            return Ok(banner);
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
        transaction.commit().await.map_err(map_database_error)?;
        Ok(banner)
    }

    async fn delete_banner(
        &self,
        tenant_id: TenantId,
        banner_id: Uuid,
        guard: BannerGuard,
    ) -> Result<(), ContentRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let banner = lock_banner(&mut transaction, tenant_id, banner_id).await?;
        guard(&banner)?;
        sqlx::query("DELETE FROM content_banners WHERE tenant_id = $1 AND id = $2")
            .bind(tenant_id.0)
            .bind(banner_id)
            .execute(&mut *transaction)
            .await
            .map_err(map_database_error)?;
        transaction.commit().await.map_err(map_database_error)
    }
}
