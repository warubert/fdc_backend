use super::{
    ContactKind, Customer, CustomerAddress, CustomerContact, CustomerContactId, CustomerId,
    CustomerStatus,
    application::{
        ConsumerProfileError, CustomerDetails, CustomerSummary, CustomersRepository,
        CustomersRepositoryError, ProfileMutation,
    },
};
use crate::{
    consumers::infrastructure::delete_account_for_customer_on_connection, identity::TenantId,
};
use async_trait::async_trait;
use sqlx::{PgConnection, PgPool, Row, postgres::PgRow};
use uuid::Uuid;

#[derive(Clone)]
pub struct PgCustomersRepository {
    pool: PgPool,
}

impl PgCustomersRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    async fn load_customer(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
    ) -> Result<CustomerDetails, CustomersRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .execute(&mut *transaction)
            .await
            .map_err(map_database_error)?;
        let details = read_customer(&mut transaction, tenant_id, customer_id).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(details)
    }
}

/// Cliente do CRM criado pelo registro de um consumidor, na transação do chamador (ADR-031).
/// Se outro cliente da loja já usa o e-mail, o novo cliente fica sem esse contato: nenhum
/// perfil existente é assumido por um e-mail não verificado.
pub(crate) async fn create_customer_for_consumer_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    customer_id: CustomerId,
    name: &str,
    email: &str,
) -> Result<(), CustomersRepositoryError> {
    let customer = Customer::new(customer_id, tenant_id, name)
        .map_err(|_| CustomersRepositoryError::Storage)?;
    let contact = CustomerContact::new(
        CustomerContactId(Uuid::new_v4()),
        ContactKind::Email,
        email,
        true,
    )
    .map_err(|_| CustomersRepositoryError::Storage)?;
    sqlx::query("INSERT INTO customers (id, tenant_id, name) VALUES ($1, $2, $3)")
        .bind(customer.id().0)
        .bind(tenant_id.0)
        .bind(customer.name())
        .execute(&mut *connection)
        .await
        .map_err(map_database_error)?;
    sqlx::query(
        "INSERT INTO customers_contacts \
         (id, tenant_id, customer_id, contact_kind, value, is_primary) \
         VALUES ($1, $2, $3, $4, $5, $6) \
         ON CONFLICT (tenant_id, lower(value)) WHERE contact_kind = 'email' DO NOTHING",
    )
    .bind(contact.id.0)
    .bind(tenant_id.0)
    .bind(customer_id.0)
    .bind(contact.kind.key())
    .bind(&contact.value)
    .bind(contact.is_primary)
    .execute(&mut *connection)
    .await
    .map_err(map_database_error)?;
    Ok(())
}

async fn read_customer(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: TenantId,
    customer_id: CustomerId,
) -> Result<CustomerDetails, CustomersRepositoryError> {
    let row = sqlx::query(
        "SELECT id, name, status, height_cm FROM customers WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.0)
    .bind(customer_id.0)
    .fetch_optional(&mut **transaction)
    .await
    .map_err(map_database_error)?
    .ok_or(CustomersRepositoryError::NotFound)?;
    let id = CustomerId(row.get("id"));
    let name: String = row.get("name");
    let status = parse_status(&row.get::<String, _>("status"))?;

    let contact_rows = sqlx::query(
        "SELECT id, contact_kind, value, is_primary FROM customers_contacts \
         WHERE tenant_id = $1 AND customer_id = $2 \
         ORDER BY contact_kind, is_primary DESC, id",
    )
    .bind(tenant_id.0)
    .bind(customer_id.0)
    .fetch_all(&mut **transaction)
    .await
    .map_err(map_database_error)?;
    let contacts = contact_rows
        .into_iter()
        .map(parse_contact)
        .collect::<Result<Vec<_>, _>>()?;

    let address_rows = sqlx::query(
        "SELECT id, label, street, complement, city, region, postal_code, country_code, \
                recipient_name, number, district, is_default \
         FROM customers_addresses WHERE tenant_id = $1 AND customer_id = $2 \
         ORDER BY created_at, id",
    )
    .bind(tenant_id.0)
    .bind(customer_id.0)
    .fetch_all(&mut **transaction)
    .await
    .map_err(map_database_error)?;
    let addresses = address_rows.into_iter().map(parse_address).collect();
    let height_cm = row
        .get::<Option<i16>, _>("height_cm")
        .map(u16::try_from)
        .transpose()
        .map_err(|_| CustomersRepositoryError::Storage)?;
    Ok(CustomerDetails {
        id,
        name,
        status,
        contacts,
        addresses,
        height_cm,
    })
}

/// Atualiza a altura sugerida de um cliente ativo, na transação do chamador (ADR-034).
pub async fn set_height_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    customer_id: CustomerId,
    height_cm: u16,
) -> Result<(), CustomersRepositoryError> {
    let height_cm = i16::try_from(height_cm).map_err(|_| CustomersRepositoryError::Storage)?;
    sqlx::query(
        "UPDATE customers SET height_cm = $3, updated_at = now() \
         WHERE tenant_id = $1 AND id = $2 AND status = 'active'",
    )
    .bind(tenant_id.0)
    .bind(customer_id.0)
    .bind(height_cm)
    .execute(connection)
    .await
    .map_err(map_database_error)?;
    Ok(())
}

#[async_trait]
impl CustomersRepository for PgCustomersRepository {
    async fn list_customers(
        &self,
        tenant_id: TenantId,
        query: Option<&str>,
        status: Option<CustomerStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<CustomerSummary>, CustomersRepositoryError> {
        let rows = sqlx::query(
            "SELECT c.id, c.name, c.status FROM customers c \
             WHERE c.tenant_id = $1 \
               AND ($2::text IS NULL OR position(lower($2) in lower(c.name)) > 0 \
                    OR EXISTS (SELECT 1 FROM customers_contacts cc \
                               WHERE cc.tenant_id = c.tenant_id \
                                 AND cc.customer_id = c.id \
                                 AND position(lower($2) in lower(cc.value)) > 0)) \
               AND ($3::text IS NULL OR c.status = $3) \
             ORDER BY lower(c.name), c.id LIMIT $4 OFFSET $5",
        )
        .bind(tenant_id.0)
        .bind(query)
        .bind(status.map(CustomerStatus::key))
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&self.pool)
        .await
        .map_err(map_database_error)?;
        rows.into_iter().map(parse_summary).collect()
    }

    async fn get_customer(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
    ) -> Result<CustomerDetails, CustomersRepositoryError> {
        self.load_customer(tenant_id, customer_id).await
    }

    async fn create_customer(
        &self,
        customer: Customer,
        contacts: Vec<CustomerContact>,
        addresses: Vec<CustomerAddress>,
    ) -> Result<CustomerDetails, CustomersRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        sqlx::query("INSERT INTO customers (id, tenant_id, name) VALUES ($1, $2, $3)")
            .bind(customer.id().0)
            .bind(customer.tenant_id().0)
            .bind(customer.name())
            .execute(&mut *transaction)
            .await
            .map_err(map_database_error)?;
        insert_contacts(
            &mut transaction,
            customer.tenant_id(),
            customer.id(),
            &contacts,
        )
        .await?;
        insert_addresses(
            &mut transaction,
            customer.tenant_id(),
            customer.id(),
            &addresses,
        )
        .await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(CustomerDetails {
            id: customer.id(),
            name: customer.name().to_owned(),
            status: CustomerStatus::Active,
            contacts,
            addresses,
            height_cm: None,
        })
    }

    async fn update_customer(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
        name: &str,
        contacts: Vec<CustomerContact>,
        addresses: Vec<CustomerAddress>,
    ) -> Result<CustomerDetails, CustomersRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let status = sqlx::query_scalar::<_, String>(
            "SELECT status FROM customers WHERE tenant_id = $1 AND id = $2 FOR UPDATE",
        )
        .bind(tenant_id.0)
        .bind(customer_id.0)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(map_database_error)?
        .ok_or(CustomersRepositoryError::NotFound)?;
        if status != "active" {
            return Err(CustomersRepositoryError::Conflict);
        }
        sqlx::query(
            "UPDATE customers SET name = $3, updated_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(customer_id.0)
        .bind(name)
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        sqlx::query("DELETE FROM customers_contacts WHERE tenant_id = $1 AND customer_id = $2")
            .bind(tenant_id.0)
            .bind(customer_id.0)
            .execute(&mut *transaction)
            .await
            .map_err(map_database_error)?;
        sqlx::query("DELETE FROM customers_addresses WHERE tenant_id = $1 AND customer_id = $2")
            .bind(tenant_id.0)
            .bind(customer_id.0)
            .execute(&mut *transaction)
            .await
            .map_err(map_database_error)?;
        insert_contacts(&mut transaction, tenant_id, customer_id, &contacts).await?;
        insert_addresses(&mut transaction, tenant_id, customer_id, &addresses).await?;
        let height_cm = read_customer(&mut transaction, tenant_id, customer_id)
            .await?
            .height_cm;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(CustomerDetails {
            id: customer_id,
            name: name.to_owned(),
            status: CustomerStatus::Active,
            contacts,
            addresses,
            height_cm,
        })
    }

    async fn anonymize_customer(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
    ) -> Result<CustomerDetails, CustomersRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let row = sqlx::query(
            "SELECT id, name, status FROM customers WHERE tenant_id = $1 AND id = $2 FOR UPDATE",
        )
        .bind(tenant_id.0)
        .bind(customer_id.0)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(map_database_error)?
        .ok_or(CustomersRepositoryError::NotFound)?;
        let mut customer = Customer::new(
            CustomerId(row.get("id")),
            tenant_id,
            &row.get::<String, _>("name"),
        )
        .map_err(|_| CustomersRepositoryError::Storage)?;
        parse_status(&row.get::<String, _>("status"))?;
        customer.anonymize();
        sqlx::query(
            "UPDATE customers SET name = $3, status = $4, height_cm = NULL, \
             anonymized_at = COALESCE(anonymized_at, now()), updated_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(customer_id.0)
        .bind(customer.name())
        .bind(customer.status().key())
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        sqlx::query("DELETE FROM customers_contacts WHERE tenant_id = $1 AND customer_id = $2")
            .bind(tenant_id.0)
            .bind(customer_id.0)
            .execute(&mut *transaction)
            .await
            .map_err(map_database_error)?;
        sqlx::query("DELETE FROM customers_addresses WHERE tenant_id = $1 AND customer_id = $2")
            .bind(tenant_id.0)
            .bind(customer_id.0)
            .execute(&mut *transaction)
            .await
            .map_err(map_database_error)?;
        delete_account_for_customer_on_connection(&mut transaction, tenant_id, customer_id)
            .await
            .map_err(map_database_error)?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(CustomerDetails {
            id: customer.id(),
            name: customer.name().to_owned(),
            status: customer.status(),
            contacts: Vec::new(),
            addresses: Vec::new(),
            height_cm: None,
        })
    }

    async fn change_consumer_profile(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
        mutation: ProfileMutation,
    ) -> Result<CustomerDetails, ConsumerProfileError> {
        let mut transaction = self.pool.begin().await.map_err(storage)?;
        // O lock na linha do cliente serializa as escritas do perfil (limite e padrão).
        let status = sqlx::query_scalar::<_, String>(
            "SELECT status FROM customers WHERE tenant_id = $1 AND id = $2 FOR UPDATE",
        )
        .bind(tenant_id.0)
        .bind(customer_id.0)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(storage)?
        .ok_or(ConsumerProfileError::NotFound)?;
        if status != CustomerStatus::Active.key() {
            return Err(ConsumerProfileError::NotFound);
        }
        let before = read_customer(&mut transaction, tenant_id, customer_id)
            .await
            .map_err(storage)?;
        let mut after = before.clone();
        mutation(&mut after)?;
        save_profile_changes(&mut transaction, tenant_id, &before, &after)
            .await
            .map_err(storage)?;
        transaction.commit().await.map_err(storage)?;
        Ok(after)
    }
}

fn storage<E>(_: E) -> ConsumerProfileError {
    ConsumerProfileError::Storage
}

/// Grava só o que a mutação mudou, preservando IDs e instantes do restante do perfil.
async fn save_profile_changes(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: TenantId,
    before: &CustomerDetails,
    after: &CustomerDetails,
) -> Result<(), CustomersRepositoryError> {
    let customer_id = before.id;
    if before.name != after.name {
        sqlx::query(
            "UPDATE customers SET name = $3, updated_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(customer_id.0)
        .bind(&after.name)
        .execute(&mut **transaction)
        .await
        .map_err(map_database_error)?;
    }

    if before.height_cm != after.height_cm {
        let height_cm = after
            .height_cm
            .map(i16::try_from)
            .transpose()
            .map_err(|_| CustomersRepositoryError::Storage)?;
        sqlx::query(
            "UPDATE customers SET height_cm = $3, updated_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(customer_id.0)
        .bind(height_cm)
        .execute(&mut **transaction)
        .await
        .map_err(map_database_error)?;
    }

    // Contatos e endereços alterados são removidos e reinseridos, nesta ordem, para que a
    // troca de principal ou padrão nunca colida com o índice único parcial.
    for contact in &before.contacts {
        if !after.contacts.contains(contact) {
            sqlx::query("DELETE FROM customers_contacts WHERE tenant_id = $1 AND id = $2")
                .bind(tenant_id.0)
                .bind(contact.id.0)
                .execute(&mut **transaction)
                .await
                .map_err(map_database_error)?;
        }
    }
    let added: Vec<_> = after
        .contacts
        .iter()
        .filter(|contact| !before.contacts.contains(contact))
        .cloned()
        .collect();
    insert_contacts(transaction, tenant_id, customer_id, &added).await?;

    for address in &before.addresses {
        if !after.addresses.iter().any(|other| other.id == address.id) {
            sqlx::query("DELETE FROM customers_addresses WHERE tenant_id = $1 AND id = $2")
                .bind(tenant_id.0)
                .bind(address.id.0)
                .execute(&mut **transaction)
                .await
                .map_err(map_database_error)?;
        }
    }
    let mut changed: Vec<_> = after
        .addresses
        .iter()
        .filter(|address| !before.addresses.contains(address))
        .collect();
    // Desmarca o padrão anterior antes de marcar o novo.
    changed.sort_by_key(|address| address.is_default);
    for address in changed {
        if before.addresses.iter().any(|other| other.id == address.id) {
            update_address(transaction, tenant_id, address).await?;
        } else {
            insert_addresses(
                transaction,
                tenant_id,
                customer_id,
                std::slice::from_ref(address),
            )
            .await?;
        }
    }
    Ok(())
}

async fn update_address(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: TenantId,
    address: &CustomerAddress,
) -> Result<(), CustomersRepositoryError> {
    sqlx::query(
        "UPDATE customers_addresses SET label = $3, street = $4, complement = $5, city = $6, \
         region = $7, postal_code = $8, country_code = $9, recipient_name = $10, number = $11, \
         district = $12, is_default = $13, updated_at = now() \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.0)
    .bind(address.id.0)
    .bind(&address.label)
    .bind(&address.street)
    .bind(&address.complement)
    .bind(&address.city)
    .bind(&address.region)
    .bind(&address.postal_code)
    .bind(&address.country_code)
    .bind(&address.recipient_name)
    .bind(&address.number)
    .bind(&address.district)
    .bind(address.is_default)
    .execute(&mut **transaction)
    .await
    .map_err(map_database_error)?;
    Ok(())
}

async fn insert_contacts(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: TenantId,
    customer_id: CustomerId,
    contacts: &[CustomerContact],
) -> Result<(), CustomersRepositoryError> {
    for contact in contacts {
        sqlx::query(
            "INSERT INTO customers_contacts \
             (id, tenant_id, customer_id, contact_kind, value, is_primary) \
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(contact.id.0)
        .bind(tenant_id.0)
        .bind(customer_id.0)
        .bind(contact.kind.key())
        .bind(&contact.value)
        .bind(contact.is_primary)
        .execute(&mut **transaction)
        .await
        .map_err(map_database_error)?;
    }
    Ok(())
}

async fn insert_addresses(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: TenantId,
    customer_id: CustomerId,
    addresses: &[CustomerAddress],
) -> Result<(), CustomersRepositoryError> {
    for address in addresses {
        sqlx::query(
            "INSERT INTO customers_addresses \
             (id, tenant_id, customer_id, label, street, complement, city, region, postal_code, \
              country_code, recipient_name, number, district, is_default, created_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, \
                     clock_timestamp())",
        )
        .bind(address.id.0)
        .bind(tenant_id.0)
        .bind(customer_id.0)
        .bind(&address.label)
        .bind(&address.street)
        .bind(&address.complement)
        .bind(&address.city)
        .bind(&address.region)
        .bind(&address.postal_code)
        .bind(&address.country_code)
        .bind(&address.recipient_name)
        .bind(&address.number)
        .bind(&address.district)
        .bind(address.is_default)
        .execute(&mut **transaction)
        .await
        .map_err(map_database_error)?;
    }
    Ok(())
}

fn parse_summary(row: PgRow) -> Result<CustomerSummary, CustomersRepositoryError> {
    Ok(CustomerSummary {
        id: CustomerId(row.get("id")),
        name: row.get("name"),
        status: parse_status(&row.get::<String, _>("status"))?,
    })
}

fn parse_contact(row: PgRow) -> Result<CustomerContact, CustomersRepositoryError> {
    let kind = match row.get::<String, _>("contact_kind").as_str() {
        "email" => ContactKind::Email,
        "phone" => ContactKind::Phone,
        _ => return Err(CustomersRepositoryError::Storage),
    };
    Ok(CustomerContact {
        id: CustomerContactId(row.get("id")),
        kind,
        value: row.get("value"),
        is_primary: row.get("is_primary"),
    })
}

fn parse_address(row: PgRow) -> CustomerAddress {
    CustomerAddress {
        id: super::CustomerAddressId(row.get("id")),
        label: row.get("label"),
        street: row.get("street"),
        complement: row.get("complement"),
        city: row.get("city"),
        region: row.get("region"),
        postal_code: row.get("postal_code"),
        country_code: row.get("country_code"),
        recipient_name: row.get("recipient_name"),
        number: row.get("number"),
        district: row.get("district"),
        is_default: row.get("is_default"),
    }
}

fn parse_status(status: &str) -> Result<CustomerStatus, CustomersRepositoryError> {
    match status {
        "active" => Ok(CustomerStatus::Active),
        "anonymized" => Ok(CustomerStatus::Anonymized),
        _ => Err(CustomersRepositoryError::Storage),
    }
}

fn map_database_error(error: sqlx::Error) -> CustomersRepositoryError {
    match error
        .as_database_error()
        .and_then(|database_error| database_error.code())
        .as_deref()
    {
        Some("23505" | "23503" | "23514") => CustomersRepositoryError::Conflict,
        _ => CustomersRepositoryError::Storage,
    }
}
