//! Persistência do carrinho (ADR-032). Só as tabelas `sales_*`; catálogo, estoque, cupom e conta
//! chegam pelas portas dos contextos donos. Toda mutação trava a linha do carrinho numa
//! transação curta, sem I/O externo.

use super::{
    CART_TTL_DAYS, CartLine, Quantity,
    application::{
        CartError, CartOwner, CartRepository, CartRepositoryError, ConsumerAuthenticator,
        ConsumerIdentity, MergeReport, SalesStorageError, StoreResolver, StoredCart,
    },
    merge_lines, quantity_after_add,
};
use crate::{
    consumers::application::{ConsumerAccountService, ConsumerApplicationError},
    identity::TenantId,
    storefront::application::{PublicStoreAddress, StorefrontResolver},
};
use async_trait::async_trait;
use sqlx::{PgConnection, PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

mod metrics;
mod orders;
pub use orders::*;

/// RFC 3339 em UTC, com precisão de segundos.
const EXPIRES_AT: &str = "to_char(expires_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"')";

#[async_trait]
impl StoreResolver for StorefrontResolver {
    async fn resolve_store(&self, slug: &str) -> Result<Option<TenantId>, SalesStorageError> {
        self.resolve(PublicStoreAddress::Slug(slug.to_owned()))
            .await
            .map_err(|_| SalesStorageError)
    }
}

/// A sessão é validada pelos casos de uso do Consumers, dono dela.
#[async_trait]
impl ConsumerAuthenticator for ConsumerAccountService {
    async fn authenticate(
        &self,
        store_slug: &str,
        token: Option<&str>,
    ) -> Result<ConsumerIdentity, CartError> {
        let principal = ConsumerAccountService::authenticate(self, store_slug, token)
            .await
            .map_err(|error| match error {
                ConsumerApplicationError::Unauthenticated => CartError::Unauthenticated,
                ConsumerApplicationError::NotFound => CartError::NotFound,
                ConsumerApplicationError::Storage => CartError::Storage,
                _ => CartError::Internal,
            })?;
        Ok(ConsumerIdentity {
            tenant_id: principal.tenant_id,
            account_id: principal.account_id.0,
            customer_id: principal.customer_id.0,
        })
    }
}

#[derive(Clone)]
pub struct PgCartRepository {
    pool: PgPool,
}

impl PgCartRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    async fn begin(&self) -> Result<Transaction<'_, Postgres>, CartRepositoryError> {
        self.pool.begin().await.map_err(storage)
    }
}

fn storage(_: sqlx::Error) -> CartRepositoryError {
    CartRepositoryError::Storage
}

fn ttl_days() -> i32 {
    i32::try_from(CART_TTL_DAYS).unwrap_or(30)
}

/// Apaga um lote de carrinhos da loja vencidos há mais de um dia; itens e cotações saem em
/// cascata, e linhas travadas ficam para a próxima. Roda depois da gravação principal, e a
/// falha só é registrada (ADR-036).
async fn purge_expired_carts(pool: &PgPool, tenant_id: TenantId) {
    let purged = sqlx::query(
        "WITH expired AS MATERIALIZED ( \
             SELECT id FROM sales_carts \
             WHERE tenant_id = $1 AND expires_at < now() - interval '1 day' \
             ORDER BY expires_at LIMIT 20 FOR UPDATE SKIP LOCKED \
         ) \
         DELETE FROM sales_carts AS carts USING expired \
         WHERE carts.tenant_id = $1 AND carts.id = expired.id",
    )
    .bind(tenant_id.0)
    .execute(pool)
    .await;
    if purged.is_err() {
        tracing::warn!("expired cart cleanup failed");
    }
}

/// O carrinho ativo do dono, opcionalmente travado.
async fn find_cart(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    owner: &CartOwner,
    lock: bool,
) -> Result<Option<(Uuid, String)>, CartRepositoryError> {
    let condition = match owner {
        CartOwner::Guest(_) => "token_hash = $2 AND consumer_account_id IS NULL",
        CartOwner::Account(_) => "consumer_account_id = $2",
    };
    let lock = if lock { " FOR UPDATE" } else { "" };
    // Só fragmentos constantes são interpolados.
    let query = sqlx::AssertSqlSafe(format!(
        "SELECT id, {EXPIRES_AT} AS expires_at FROM sales_carts \
         WHERE tenant_id = $1 AND {condition} AND merged_into_cart_id IS NULL \
         AND checked_out_at IS NULL AND expires_at > now(){lock}"
    ));
    let query = sqlx::query(query).bind(tenant_id.0);
    let query = match owner {
        CartOwner::Guest(token_hash) => query.bind(token_hash),
        CartOwner::Account(account_id) => query.bind(account_id),
    };
    Ok(query
        .fetch_optional(connection)
        .await
        .map_err(storage)?
        .map(|row| (row.get("id"), row.get("expires_at"))))
}

/// Linhas na ordem de inclusão.
async fn load_lines(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    cart_id: Uuid,
) -> Result<Vec<CartLine>, CartRepositoryError> {
    sqlx::query(
        "SELECT product_id, variant_id, quantity FROM sales_cart_items \
         WHERE tenant_id = $1 AND cart_id = $2 ORDER BY added_at, variant_id",
    )
    .bind(tenant_id.0)
    .bind(cart_id)
    .fetch_all(connection)
    .await
    .map_err(storage)?
    .iter()
    .map(|row| {
        let quantity = u32::try_from(row.get::<i32, _>("quantity"))
            .ok()
            .and_then(|quantity| Quantity::new(quantity).ok())
            .ok_or(CartRepositoryError::Storage)?;
        Ok(CartLine {
            product_id: row.get("product_id"),
            variant_id: row.get("variant_id"),
            quantity,
        })
    })
    .collect()
}

/// Renova os 30 dias e devolve a nova expiração.
async fn renew(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    cart_id: Uuid,
) -> Result<String, CartRepositoryError> {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "UPDATE sales_carts SET last_activity_at = now(), \
         expires_at = now() + make_interval(days => $3) \
         WHERE tenant_id = $1 AND id = $2 AND checked_out_at IS NULL RETURNING {EXPIRES_AT}"
    )))
    .bind(tenant_id.0)
    .bind(cart_id)
    .bind(ttl_days())
    .fetch_optional(connection)
    .await
    .map_err(storage)?
    .ok_or(CartRepositoryError::NotFound)
}

/// Fecha a mutação: renova, relê as linhas e confirma.
async fn finish(
    mut transaction: Transaction<'_, Postgres>,
    tenant_id: TenantId,
    cart_id: Uuid,
) -> Result<StoredCart, CartRepositoryError> {
    let expires_at = renew(&mut transaction, tenant_id, cart_id).await?;
    let cart = load(&mut transaction, tenant_id, cart_id, expires_at).await?;
    transaction.commit().await.map_err(storage)?;
    Ok(cart)
}

async fn load(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    cart_id: Uuid,
    expires_at: String,
) -> Result<StoredCart, CartRepositoryError> {
    let coupon_code =
        sqlx::query_scalar("SELECT coupon_code FROM sales_carts WHERE tenant_id = $1 AND id = $2")
            .bind(tenant_id.0)
            .bind(cart_id)
            .fetch_one(&mut *connection)
            .await
            .map_err(storage)?;
    Ok(StoredCart {
        id: cart_id,
        lines: load_lines(connection, tenant_id, cart_id).await?,
        coupon_code,
        expires_at,
    })
}

/// Carrinho alcançado por um token numa junção, em qualquer situação.
struct MergeSource {
    id: Uuid,
    account_id: Option<Uuid>,
    merged_into: Option<Uuid>,
    active: bool,
}

async fn merge_source(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    token_hash: &[u8],
) -> Result<MergeSource, CartRepositoryError> {
    let row = sqlx::query(
        "SELECT id, consumer_account_id, merged_into_cart_id, \
         expires_at > now() AND checked_out_at IS NULL AS active \
         FROM sales_carts WHERE tenant_id = $1 AND token_hash = $2",
    )
    .bind(tenant_id.0)
    .bind(token_hash)
    .fetch_optional(connection)
    .await
    .map_err(storage)?
    .ok_or(CartRepositoryError::NotFound)?;
    Ok(MergeSource {
        id: row.get("id"),
        account_id: row.get("consumer_account_id"),
        merged_into: row.get("merged_into_cart_id"),
        active: row.get("active"),
    })
}

/// ID do carrinho não mesclado da conta, expirado ou não, e se está ativo.
async fn account_cart(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    account_id: Uuid,
) -> Result<Option<(Uuid, bool)>, CartRepositoryError> {
    sqlx::query_as(
        "SELECT id, expires_at > now() FROM sales_carts \
         WHERE tenant_id = $1 AND consumer_account_id = $2 AND merged_into_cart_id IS NULL \
         AND checked_out_at IS NULL",
    )
    .bind(tenant_id.0)
    .bind(account_id)
    .fetch_optional(connection)
    .await
    .map_err(storage)
}

async fn delete_cart(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    cart_id: Uuid,
) -> Result<(), CartRepositoryError> {
    sqlx::query("DELETE FROM sales_carts WHERE tenant_id = $1 AND id = $2")
        .bind(tenant_id.0)
        .bind(cart_id)
        .execute(connection)
        .await
        .map_err(storage)?;
    Ok(())
}

/// Leva linhas e cupom do convidado para o carrinho da conta e marca o convidado.
async fn merge_into(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    guest_id: Uuid,
    account_cart_id: Uuid,
) -> Result<MergeReport, CartRepositoryError> {
    let account_lines = load_lines(connection, tenant_id, account_cart_id).await?;
    let guest_lines = load_lines(connection, tenant_id, guest_id).await?;
    let outcome = merge_lines(&account_lines, &guest_lines);
    for line in outcome
        .lines
        .iter()
        .filter(|line| !account_lines.contains(line))
    {
        // As linhas novas entram na ordem do convidado; as existentes mantêm a delas.
        upsert_line(connection, tenant_id, account_cart_id, line).await?;
    }
    sqlx::query(
        "UPDATE sales_carts AS account SET coupon_code = COALESCE(guest.coupon_code, \
         account.coupon_code) FROM sales_carts AS guest \
         WHERE account.tenant_id = $1 AND account.id = $2 \
         AND guest.tenant_id = $1 AND guest.id = $3",
    )
    .bind(tenant_id.0)
    .bind(account_cart_id)
    .bind(guest_id)
    .execute(&mut *connection)
    .await
    .map_err(storage)?;
    sqlx::query(
        "UPDATE sales_carts SET merged_into_cart_id = $3, merged_at = now() \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.0)
    .bind(guest_id)
    .bind(account_cart_id)
    .execute(connection)
    .await
    .map_err(storage)?;
    Ok(MergeReport {
        capped: outcome.capped,
        dropped: outcome.dropped,
    })
}

async fn upsert_line(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    cart_id: Uuid,
    line: &CartLine,
) -> Result<(), CartRepositoryError> {
    sqlx::query(
        "INSERT INTO sales_cart_items (tenant_id, cart_id, product_id, variant_id, quantity) \
         VALUES ($1, $2, $3, $4, $5) ON CONFLICT (tenant_id, cart_id, variant_id) \
         DO UPDATE SET quantity = EXCLUDED.quantity",
    )
    .bind(tenant_id.0)
    .bind(cart_id)
    .bind(line.product_id)
    .bind(line.variant_id)
    .bind(i32::try_from(line.quantity.get()).map_err(|_| CartRepositoryError::Storage)?)
    .execute(connection)
    .await
    .map_err(storage)?;
    Ok(())
}

/// Tentativas quando outra operação muda o carrinho da conta entre a leitura e o lock.
const MERGE_ATTEMPTS: u32 = 5;

impl PgCartRepository {
    /// Uma tentativa de junção; `None` quando o estado mudou e é preciso reler.
    async fn try_merge(
        &self,
        tenant_id: TenantId,
        token_hash: &[u8],
        account_id: Uuid,
    ) -> Result<Option<(StoredCart, Option<MergeReport>)>, CartRepositoryError> {
        let mut transaction = self.begin().await?;
        let guest = merge_source(&mut transaction, tenant_id, token_hash).await?;
        let target = account_cart(&mut transaction, tenant_id, account_id).await?;
        let mut ids = vec![guest.id];
        ids.extend(target.map(|(id, _)| id));
        // Locks em ordem de ID, para duas junções não se esperarem mutuamente.
        sqlx::query(
            "SELECT id FROM sales_carts WHERE tenant_id = $1 AND id = ANY($2) \
             ORDER BY id FOR UPDATE",
        )
        .bind(tenant_id.0)
        .bind(&ids)
        .fetch_all(&mut *transaction)
        .await
        .map_err(storage)?;
        let guest = merge_source(&mut transaction, tenant_id, token_hash).await?;
        let target = account_cart(&mut transaction, tenant_id, account_id).await?;
        if target.is_some_and(|(id, _)| !ids.contains(&id)) {
            return Ok(None);
        }

        // Repetição: o carrinho já é desta conta ou já foi mesclado no dela.
        let already_received = match (guest.account_id, guest.merged_into) {
            (Some(owner), _) if owner == account_id && guest.active => Some(guest.id),
            (None, Some(into)) => target
                .filter(|&(id, active)| id == into && active)
                .map(|(id, _)| id),
            (None, None) if guest.active => None,
            _ => return Err(CartRepositoryError::NotFound),
        };
        if let Some(cart_id) = already_received {
            let cart = finish(transaction, tenant_id, cart_id).await?;
            return Ok(Some((cart, None)));
        }
        if guest.merged_into.is_some() {
            return Err(CartRepositoryError::NotFound);
        }

        let (cart_id, report) = match target {
            Some((cart_id, true)) => {
                let report = merge_into(&mut transaction, tenant_id, guest.id, cart_id).await?;
                (cart_id, report)
            }
            expired => {
                if let Some((expired_id, _)) = expired {
                    delete_cart(&mut transaction, tenant_id, expired_id).await?;
                }
                // Sem carrinho da conta, o de convidado passa a ser o dela.
                let transferred = sqlx::query(
                    "UPDATE sales_carts SET consumer_account_id = $3 \
                     WHERE tenant_id = $1 AND id = $2",
                )
                .bind(tenant_id.0)
                .bind(guest.id)
                .bind(account_id)
                .execute(&mut *transaction)
                .await;
                match transferred {
                    Ok(_) => (guest.id, MergeReport::default()),
                    // A conta ganhou um carrinho nesse meio tempo.
                    Err(error)
                        if error
                            .as_database_error()
                            .is_some_and(|error| error.is_unique_violation()) =>
                    {
                        return Ok(None);
                    }
                    Err(error) => return Err(storage(error)),
                }
            }
        };
        let cart = finish(transaction, tenant_id, cart_id).await?;
        Ok(Some((cart, Some(report))))
    }
}

async fn lock_cart(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    owner: &CartOwner,
) -> Result<Uuid, CartRepositoryError> {
    find_cart(connection, tenant_id, owner, true)
        .await?
        .map(|(id, _)| id)
        .ok_or(CartRepositoryError::NotFound)
}

#[async_trait]
impl CartRepository for PgCartRepository {
    async fn create_guest(
        &self,
        tenant_id: TenantId,
        token_hash: &[u8],
    ) -> Result<StoredCart, CartRepositoryError> {
        let id = Uuid::new_v4();
        let expires_at = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "INSERT INTO sales_carts (id, tenant_id, token_hash, expires_at) \
             VALUES ($1, $2, $3, now() + make_interval(days => $4)) RETURNING {EXPIRES_AT}"
        )))
        .bind(id)
        .bind(tenant_id.0)
        .bind(token_hash)
        .bind(ttl_days())
        .fetch_one(&self.pool)
        .await
        .map_err(storage)?;
        purge_expired_carts(&self.pool, tenant_id).await;
        Ok(StoredCart {
            id,
            lines: Vec::new(),
            coupon_code: None,
            expires_at,
        })
    }

    async fn open_account(
        &self,
        tenant_id: TenantId,
        account_id: Uuid,
        token_hash: &[u8],
    ) -> Result<(StoredCart, bool), CartRepositoryError> {
        let mut transaction = self.begin().await?;
        if let Some((expired_id, false)) =
            account_cart(&mut transaction, tenant_id, account_id).await?
        {
            delete_cart(&mut transaction, tenant_id, expired_id).await?;
        }
        // Duas aberturas simultâneas: o índice único parcial deixa uma inserir.
        let inserted = sqlx::query(
            "INSERT INTO sales_carts (id, tenant_id, token_hash, consumer_account_id, expires_at) \
             VALUES ($1, $2, $3, $4, now() + make_interval(days => $5)) ON CONFLICT DO NOTHING",
        )
        .bind(Uuid::new_v4())
        .bind(tenant_id.0)
        .bind(token_hash)
        .bind(account_id)
        .bind(ttl_days())
        .execute(&mut *transaction)
        .await
        .map_err(storage)?;
        let cart_id =
            lock_cart(&mut transaction, tenant_id, &CartOwner::Account(account_id)).await?;
        let cart = finish(transaction, tenant_id, cart_id).await?;
        let created = inserted.rows_affected() == 1;
        if created {
            purge_expired_carts(&self.pool, tenant_id).await;
        }
        Ok((cart, created))
    }

    async fn merge(
        &self,
        tenant_id: TenantId,
        guest_token_hash: &[u8],
        account_id: Uuid,
    ) -> Result<(StoredCart, Option<MergeReport>), CartRepositoryError> {
        for _ in 0..MERGE_ATTEMPTS {
            if let Some(merged) = self
                .try_merge(tenant_id, guest_token_hash, account_id)
                .await?
            {
                return Ok(merged);
            }
        }
        Err(CartRepositoryError::Storage)
    }

    async fn find(
        &self,
        tenant_id: TenantId,
        owner: &CartOwner,
    ) -> Result<Option<StoredCart>, CartRepositoryError> {
        let mut connection = self.pool.acquire().await.map_err(storage)?;
        let Some((id, expires_at)) = find_cart(&mut connection, tenant_id, owner, false).await?
        else {
            return Ok(None);
        };
        load(&mut connection, tenant_id, id, expires_at)
            .await
            .map(Some)
    }

    async fn touch(
        &self,
        tenant_id: TenantId,
        cart_id: Uuid,
    ) -> Result<String, CartRepositoryError> {
        let mut connection = self.pool.acquire().await.map_err(storage)?;
        renew(&mut connection, tenant_id, cart_id).await
    }

    async fn add_item(
        &self,
        tenant_id: TenantId,
        owner: &CartOwner,
        line: CartLine,
    ) -> Result<StoredCart, CartRepositoryError> {
        let mut transaction = self.begin().await?;
        let cart_id = lock_cart(&mut transaction, tenant_id, owner).await?;
        // Contagem e soma lidas sob o lock do carrinho.
        let lines = load_lines(&mut transaction, tenant_id, cart_id).await?;
        let existing = lines
            .iter()
            .find(|existing| existing.variant_id == line.variant_id)
            .map(|existing| existing.quantity);
        let quantity = quantity_after_add(existing, line.quantity, lines.len())?;
        upsert_line(
            &mut transaction,
            tenant_id,
            cart_id,
            &CartLine { quantity, ..line },
        )
        .await?;
        finish(transaction, tenant_id, cart_id).await
    }

    async fn set_quantity(
        &self,
        tenant_id: TenantId,
        owner: &CartOwner,
        variant_id: Uuid,
        quantity: Quantity,
    ) -> Result<StoredCart, CartRepositoryError> {
        let mut transaction = self.begin().await?;
        let cart_id = lock_cart(&mut transaction, tenant_id, owner).await?;
        let updated = sqlx::query(
            "UPDATE sales_cart_items SET quantity = $4 \
             WHERE tenant_id = $1 AND cart_id = $2 AND variant_id = $3",
        )
        .bind(tenant_id.0)
        .bind(cart_id)
        .bind(variant_id)
        .bind(i32::try_from(quantity.get()).map_err(|_| CartRepositoryError::Storage)?)
        .execute(&mut *transaction)
        .await
        .map_err(storage)?;
        if updated.rows_affected() == 0 {
            return Err(CartRepositoryError::NotFound);
        }
        finish(transaction, tenant_id, cart_id).await
    }

    async fn remove_item(
        &self,
        tenant_id: TenantId,
        owner: &CartOwner,
        variant_id: Uuid,
    ) -> Result<StoredCart, CartRepositoryError> {
        let mut transaction = self.begin().await?;
        let cart_id = lock_cart(&mut transaction, tenant_id, owner).await?;
        let removed = sqlx::query(
            "DELETE FROM sales_cart_items \
             WHERE tenant_id = $1 AND cart_id = $2 AND variant_id = $3",
        )
        .bind(tenant_id.0)
        .bind(cart_id)
        .bind(variant_id)
        .execute(&mut *transaction)
        .await
        .map_err(storage)?;
        if removed.rows_affected() == 0 {
            return Err(CartRepositoryError::NotFound);
        }
        finish(transaction, tenant_id, cart_id).await
    }

    async fn set_coupon(
        &self,
        tenant_id: TenantId,
        owner: &CartOwner,
        code: Option<&str>,
    ) -> Result<StoredCart, CartRepositoryError> {
        let mut transaction = self.begin().await?;
        let cart_id = lock_cart(&mut transaction, tenant_id, owner).await?;
        sqlx::query("UPDATE sales_carts SET coupon_code = $3 WHERE tenant_id = $1 AND id = $2")
            .bind(tenant_id.0)
            .bind(cart_id)
            .bind(code)
            .execute(&mut *transaction)
            .await
            .map_err(storage)?;
        finish(transaction, tenant_id, cart_id).await
    }
}
