use super::{
    ContactKind, Customer, CustomerAddress, CustomerAddressId, CustomerContact, CustomerContactId,
    CustomerError, CustomerId, CustomerStatus, DeliveryAddress,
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
    /// Sugestão de compra do consumidor (ADR-034); o Admin não a expõe.
    pub height_cm: Option<u16>,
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
    pub recipient_name: Option<String>,
    pub number: Option<String>,
    pub district: Option<String>,
    pub is_default: bool,
}

/// Perfil do cliente visto pelo próprio consumidor (ADR-031).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConsumerProfile {
    pub name: String,
    /// Contato de telefone principal.
    pub phone: Option<String>,
    /// Altura em centímetros informada pelo consumidor.
    pub height_cm: Option<u16>,
    /// Em ordem de criação.
    pub addresses: Vec<CustomerAddress>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum ConsumerProfileError {
    #[error("customer input is invalid")]
    Validation,
    #[error("customer resource was not found")]
    NotFound,
    #[error("address limit was reached")]
    AddressLimitReached,
    #[error("customer storage is unavailable")]
    Storage,
}

/// Alteração do perfil aplicada com o cliente travado; só é gravada quando devolve sucesso.
pub type ProfileMutation =
    Box<dyn FnOnce(&mut CustomerDetails) -> Result<(), ConsumerProfileError> + Send>;

/// Endereços que o consumidor pode manter (ADR-031).
const MAX_CONSUMER_ADDRESSES: usize = 10;

/// Faixa aceita para a altura do perfil, em centímetros (ADR-034).
const PROFILE_HEIGHT_CM: std::ops::RangeInclusive<u16> = 50..=250;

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

    /// Numa transação, trava o cliente ativo, aplica `mutation` sobre o perfil atual e grava
    /// só o que mudou. Cliente ausente ou não ativo é `NotFound`.
    async fn change_consumer_profile(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
        mutation: ProfileMutation,
    ) -> Result<CustomerDetails, ConsumerProfileError>;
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

    // Casos de uso do consumidor: o chamador já autenticou a sessão do consumidor e passa o
    // cliente vinculado à própria conta (ADR-031).

    pub async fn consumer_profile(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
    ) -> Result<ConsumerProfile, ConsumerProfileError> {
        let details = self
            .repository
            .get_customer(tenant_id, customer_id)
            .await
            .map_err(|error| match error {
                CustomersRepositoryError::NotFound => ConsumerProfileError::NotFound,
                _ => ConsumerProfileError::Storage,
            })?;
        if details.status != CustomerStatus::Active {
            return Err(ConsumerProfileError::NotFound);
        }
        Ok(consumer_profile_of(details))
    }

    pub async fn update_consumer_profile(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
        name: &str,
        phone: Option<&str>,
        height_cm: Option<Option<i64>>,
    ) -> Result<ConsumerProfile, ConsumerProfileError> {
        // `None` mantém a altura, `Some(None)` a remove.
        let height = height_cm
            .map(|height| {
                height
                    .map(|height| {
                        u16::try_from(height)
                            .ok()
                            .filter(|height| PROFILE_HEIGHT_CM.contains(height))
                            .ok_or(ConsumerProfileError::Validation)
                    })
                    .transpose()
            })
            .transpose()?;
        let name = name.trim().to_owned();
        if name.chars().any(char::is_control) {
            return Err(ConsumerProfileError::Validation);
        }
        Customer::new(customer_id, tenant_id, &name)
            .map_err(|_| ConsumerProfileError::Validation)?;
        let phone = phone
            .map(|phone| {
                if phone.chars().any(char::is_control) {
                    return Err(ConsumerProfileError::Validation);
                }
                CustomerContact::new(
                    CustomerContactId(Uuid::new_v4()),
                    ContactKind::Phone,
                    phone,
                    true,
                )
                .map_err(|_| ConsumerProfileError::Validation)
            })
            .transpose()?;
        let details = self
            .repository
            .change_consumer_profile(
                tenant_id,
                customer_id,
                Box::new(move |details| {
                    details.name = name;
                    set_primary_phone(&mut details.contacts, phone);
                    if let Some(height) = height {
                        details.height_cm = height;
                    }
                    Ok(())
                }),
            )
            .await?;
        Ok(consumer_profile_of(details))
    }

    pub async fn add_consumer_address(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
        input: DeliveryAddress,
    ) -> Result<CustomerAddress, ConsumerProfileError> {
        let address_id = CustomerAddressId(Uuid::new_v4());
        let address = delivery_address(address_id, input)?;
        self.change_address(
            tenant_id,
            customer_id,
            address_id,
            Box::new(move |details| {
                if details.addresses.len() >= MAX_CONSUMER_ADDRESSES {
                    return Err(ConsumerProfileError::AddressLimitReached);
                }
                let is_default = details.addresses.is_empty();
                details.addresses.push(CustomerAddress {
                    is_default,
                    ..address
                });
                Ok(())
            }),
        )
        .await
    }

    pub async fn update_consumer_address(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
        address_id: CustomerAddressId,
        input: DeliveryAddress,
    ) -> Result<CustomerAddress, ConsumerProfileError> {
        let address = delivery_address(address_id, input)?;
        self.change_address(
            tenant_id,
            customer_id,
            address_id,
            Box::new(move |details| {
                let current = find_address(&mut details.addresses, address_id)?;
                *current = CustomerAddress {
                    is_default: current.is_default,
                    ..address
                };
                Ok(())
            }),
        )
        .await
    }

    pub async fn set_default_consumer_address(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
        address_id: CustomerAddressId,
    ) -> Result<CustomerAddress, ConsumerProfileError> {
        self.change_address(
            tenant_id,
            customer_id,
            address_id,
            Box::new(move |details| {
                find_address(&mut details.addresses, address_id)?;
                for address in &mut details.addresses {
                    address.is_default = address.id == address_id;
                }
                Ok(())
            }),
        )
        .await
    }

    pub async fn remove_consumer_address(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
        address_id: CustomerAddressId,
    ) -> Result<(), ConsumerProfileError> {
        self.repository
            .change_consumer_profile(
                tenant_id,
                customer_id,
                Box::new(move |details| {
                    find_address(&mut details.addresses, address_id)?;
                    details.addresses.retain(|address| address.id != address_id);
                    Ok(())
                }),
            )
            .await?;
        Ok(())
    }

    async fn change_address(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
        address_id: CustomerAddressId,
        mutation: ProfileMutation,
    ) -> Result<CustomerAddress, ConsumerProfileError> {
        self.repository
            .change_consumer_profile(tenant_id, customer_id, mutation)
            .await?
            .addresses
            .into_iter()
            .find(|address| address.id == address_id)
            .ok_or(ConsumerProfileError::Storage)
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

fn consumer_profile_of(details: CustomerDetails) -> ConsumerProfile {
    ConsumerProfile {
        name: details.name,
        phone: details
            .contacts
            .into_iter()
            .find(|contact| contact.kind == ContactKind::Phone && contact.is_primary)
            .map(|contact| contact.value),
        height_cm: details.height_cm,
        addresses: details.addresses,
    }
}

/// Troca somente o telefone principal; os demais contatos do CRM ficam intactos. Um número já
/// cadastrado como secundário é promovido, para não repetir o contato.
fn set_primary_phone(contacts: &mut Vec<CustomerContact>, phone: Option<CustomerContact>) {
    let is_primary_phone =
        |contact: &CustomerContact| contact.kind == ContactKind::Phone && contact.is_primary;
    let Some(phone) = phone else {
        contacts.retain(|contact| !is_primary_phone(contact));
        return;
    };
    let same_number = |contact: &CustomerContact| {
        contact.kind == ContactKind::Phone && contact.value == phone.value
    };
    if contacts.iter().any(same_number) {
        contacts.retain(|contact| !is_primary_phone(contact) || same_number(contact));
        for contact in contacts.iter_mut().filter(|contact| same_number(contact)) {
            contact.is_primary = true;
        }
    } else if let Some(current) = contacts
        .iter_mut()
        .find(|contact| is_primary_phone(contact))
    {
        current.value = phone.value;
    } else {
        contacts.push(phone);
    }
}

fn delivery_address(
    id: CustomerAddressId,
    input: DeliveryAddress,
) -> Result<CustomerAddress, ConsumerProfileError> {
    CustomerAddress::delivery(id, input).map_err(|_| ConsumerProfileError::Validation)
}

fn find_address(
    addresses: &mut [CustomerAddress],
    address_id: CustomerAddressId,
) -> Result<&mut CustomerAddress, ConsumerProfileError> {
    addresses
        .iter_mut()
        .find(|address| address.id == address_id)
        .ok_or(ConsumerProfileError::NotFound)
}

fn build_profile(
    contacts: Vec<NewContact>,
    addresses: Vec<NewAddress>,
) -> Result<(Vec<CustomerContact>, Vec<CustomerAddress>), CustomersApplicationError> {
    if contacts.len() > 10
        || addresses.len() > 10
        || addresses
            .iter()
            .filter(|address| address.is_default)
            .count()
            > 1
    {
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
            .and_then(|built| {
                built.with_delivery_fields(
                    address.recipient_name.as_deref(),
                    address.number.as_deref(),
                    address.district.as_deref(),
                    address.is_default,
                )
            })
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

#[cfg(test)]
#[path = "../../tests/unit/customers/application.rs"]
mod tests;
