use super::{
    ContactKind, Customer, CustomerAddress, CustomerAddressId, CustomerContact, CustomerContactId,
    CustomerError, CustomerId, CustomerStatus,
};
use crate::identity::{
    Permission, TenantId,
    application::{AuthenticatedSession, IdentityError, IdentityService},
};
use async_trait::async_trait;
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CustomerDetails {
    pub id: CustomerId,
    pub name: String,
    pub status: CustomerStatus,
    pub contacts: Vec<CustomerContact>,
    pub addresses: Vec<CustomerAddress>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CustomerSummary {
    pub id: CustomerId,
    pub name: String,
    pub status: CustomerStatus,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum CustomersApplicationError {
    #[error("customer input is invalid")]
    Validation,
    #[error("authentication is required")]
    Unauthenticated,
    #[error("customer permission is required")]
    Forbidden,
    #[error("customer was not found")]
    NotFound,
    #[error("customer operation conflicts with current state")]
    Conflict,
    #[error("customer storage is unavailable")]
    Storage,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum CustomersRepositoryError {
    #[error("customer repository operation failed")]
    Storage,
    #[error("customer data already exists or is immutable")]
    Conflict,
    #[error("customer was not found")]
    NotFound,
}

#[derive(Clone, Debug)]
pub struct NewContact {
    pub kind: ContactKind,
    pub value: String,
    pub is_primary: bool,
}

#[derive(Clone, Debug)]
pub struct NewAddress {
    pub label: String,
    pub street: String,
    pub complement: Option<String>,
    pub city: String,
    pub region: String,
    pub postal_code: String,
    pub country_code: String,
}

#[async_trait]
pub trait CustomersRepository: Send + Sync {
    async fn list_customers(
        &self,
        tenant_id: TenantId,
        query: Option<&str>,
        status: Option<CustomerStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<CustomerSummary>, CustomersRepositoryError>;

    async fn get_customer(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
    ) -> Result<CustomerDetails, CustomersRepositoryError>;

    async fn create_customer(
        &self,
        customer: Customer,
        contacts: Vec<CustomerContact>,
        addresses: Vec<CustomerAddress>,
    ) -> Result<CustomerDetails, CustomersRepositoryError>;

    async fn update_customer(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
        name: &str,
        contacts: Vec<CustomerContact>,
        addresses: Vec<CustomerAddress>,
    ) -> Result<CustomerDetails, CustomersRepositoryError>;

    async fn anonymize_customer(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
    ) -> Result<CustomerDetails, CustomersRepositoryError>;
}

#[derive(Clone)]
pub struct CustomersService {
    identity: IdentityService,
    repository: Arc<dyn CustomersRepository>,
}

impl CustomersService {
    pub fn new(identity: IdentityService, repository: Arc<dyn CustomersRepository>) -> Self {
        Self {
            identity,
            repository,
        }
    }

    pub async fn list_customers(
        &self,
        actor: &AuthenticatedSession,
        query: Option<&str>,
        status: Option<CustomerStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<CustomerSummary>, CustomersApplicationError> {
        let tenant_id = self.require_read(actor).await?;
        if !crate::application::is_valid_page(limit, offset)
            || query.is_some_and(|query| query.trim().chars().count() > 100)
        {
            return Err(CustomersApplicationError::Validation);
        }
        let query = query.map(str::trim).filter(|query| !query.is_empty());
        self.repository
            .list_customers(tenant_id, query, status, limit, offset)
            .await
            .map_err(map_repository_error)
    }

    pub async fn get_customer(
        &self,
        actor: &AuthenticatedSession,
        customer_id: CustomerId,
    ) -> Result<CustomerDetails, CustomersApplicationError> {
        let tenant_id = self.require_read(actor).await?;
        self.repository
            .get_customer(tenant_id, customer_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn create_customer(
        &self,
        actor: &AuthenticatedSession,
        name: &str,
        contacts: Vec<NewContact>,
        addresses: Vec<NewAddress>,
    ) -> Result<CustomerDetails, CustomersApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let customer =
            Customer::new(CustomerId(Uuid::new_v4()), tenant_id, name).map_err(map_domain_error)?;
        let (contacts, addresses) = build_profile(contacts, addresses)?;
        self.repository
            .create_customer(customer, contacts, addresses)
            .await
            .map_err(map_repository_error)
    }

    pub async fn update_customer(
        &self,
        actor: &AuthenticatedSession,
        customer_id: CustomerId,
        name: &str,
        contacts: Vec<NewContact>,
        addresses: Vec<NewAddress>,
    ) -> Result<CustomerDetails, CustomersApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        Customer::new(customer_id, tenant_id, name).map_err(map_domain_error)?;
        let (contacts, addresses) = build_profile(contacts, addresses)?;
        self.repository
            .update_customer(tenant_id, customer_id, name.trim(), contacts, addresses)
            .await
            .map_err(map_repository_error)
    }

    pub async fn anonymize_customer(
        &self,
        actor: &AuthenticatedSession,
        customer_id: CustomerId,
    ) -> Result<CustomerDetails, CustomersApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        self.repository
            .anonymize_customer(tenant_id, customer_id)
            .await
            .map_err(map_repository_error)
    }

    async fn require_read(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<TenantId, CustomersApplicationError> {
        self.identity
            .require_permission(actor, Permission::CustomersRead)
            .await
            .map_err(map_identity_error)
    }

    async fn require_manage(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<TenantId, CustomersApplicationError> {
        self.identity
            .require_permission(actor, Permission::CustomersManage)
            .await
            .map_err(map_identity_error)
    }
}

fn build_profile(
    contacts: Vec<NewContact>,
    addresses: Vec<NewAddress>,
) -> Result<(Vec<CustomerContact>, Vec<CustomerAddress>), CustomersApplicationError> {
    if contacts.len() > 10 || addresses.len() > 10 {
        return Err(CustomersApplicationError::Validation);
    }
    let mut primary_kinds = Vec::new();
    let mut contact_keys = Vec::new();
    let contacts = contacts
        .into_iter()
        .map(|contact| {
            if contact.is_primary && primary_kinds.contains(&contact.kind) {
                return Err(CustomersApplicationError::Validation);
            }
            let contact = CustomerContact::new(
                CustomerContactId(Uuid::new_v4()),
                contact.kind,
                &contact.value,
                contact.is_primary,
            )
            .map_err(map_domain_error)?;
            if contact_keys
                .iter()
                .any(|(kind, value): &(ContactKind, String)| {
                    *kind == contact.kind && value == &contact.value
                })
            {
                return Err(CustomersApplicationError::Validation);
            }
            if contact.is_primary {
                primary_kinds.push(contact.kind);
            }
            contact_keys.push((contact.kind, contact.value.clone()));
            Ok(contact)
        })
        .collect::<Result<Vec<_>, CustomersApplicationError>>()?;
    let addresses = addresses
        .into_iter()
        .map(|address| {
            CustomerAddress::new(
                CustomerAddressId(Uuid::new_v4()),
                &address.label,
                &address.street,
                address.complement.as_deref(),
                &address.city,
                &address.region,
                &address.postal_code,
                &address.country_code,
            )
            .map_err(map_domain_error)
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok((contacts, addresses))
}

fn map_identity_error(error: IdentityError) -> CustomersApplicationError {
    match error {
        IdentityError::Unauthenticated => CustomersApplicationError::Unauthenticated,
        IdentityError::Forbidden => CustomersApplicationError::Forbidden,
        IdentityError::Validation => CustomersApplicationError::Validation,
        IdentityError::Conflict => CustomersApplicationError::Conflict,
        IdentityError::Unavailable | IdentityError::Internal => CustomersApplicationError::Storage,
    }
}

fn map_domain_error(_: CustomerError) -> CustomersApplicationError {
    CustomersApplicationError::Validation
}

fn map_repository_error(error: CustomersRepositoryError) -> CustomersApplicationError {
    match error {
        CustomersRepositoryError::Storage => CustomersApplicationError::Storage,
        CustomersRepositoryError::Conflict => CustomersApplicationError::Conflict,
        CustomersRepositoryError::NotFound => CustomersApplicationError::NotFound,
    }
}
