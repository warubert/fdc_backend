use super::{
    ConsumerProfileError, CustomerDetails, CustomerSummary, CustomersRepository,
    CustomersRepositoryError, CustomersService, ProfileMutation,
};
use crate::{
    customers::{
        ContactKind, Customer, CustomerAddress, CustomerAddressId, CustomerContact,
        CustomerContactId, CustomerId, CustomerStatus, DeliveryAddress,
    },
    fake_identity,
    identity::{Role, TenantId},
};
use async_trait::async_trait;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

/// Um único cliente em memória; a mutação só é gravada quando devolve sucesso.
struct FakeCustomers {
    tenant_id: TenantId,
    details: Mutex<CustomerDetails>,
}

impl FakeCustomers {
    fn owns(&self, tenant_id: TenantId, customer_id: CustomerId) -> bool {
        tenant_id == self.tenant_id && customer_id == self.snapshot().id
    }

    fn snapshot(&self) -> CustomerDetails {
        self.details
            .lock()
            .map(|details| details.clone())
            .unwrap_or_else(|_| panic!("fake customer lock"))
    }
}

#[async_trait]
impl CustomersRepository for FakeCustomers {
    async fn list_customers(
        &self,
        _tenant_id: TenantId,
        _query: Option<&str>,
        _status: Option<CustomerStatus>,
        _limit: u32,
        _offset: u32,
    ) -> Result<Vec<CustomerSummary>, CustomersRepositoryError> {
        Err(CustomersRepositoryError::Storage)
    }

    async fn get_customer(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
    ) -> Result<CustomerDetails, CustomersRepositoryError> {
        if !self.owns(tenant_id, customer_id) {
            return Err(CustomersRepositoryError::NotFound);
        }
        Ok(self.snapshot())
    }

    async fn create_customer(
        &self,
        _customer: Customer,
        _contacts: Vec<CustomerContact>,
        _addresses: Vec<CustomerAddress>,
    ) -> Result<CustomerDetails, CustomersRepositoryError> {
        Err(CustomersRepositoryError::Storage)
    }

    async fn update_customer(
        &self,
        _tenant_id: TenantId,
        _customer_id: CustomerId,
        _name: &str,
        _contacts: Vec<CustomerContact>,
        _addresses: Vec<CustomerAddress>,
    ) -> Result<CustomerDetails, CustomersRepositoryError> {
        Err(CustomersRepositoryError::Storage)
    }

    async fn anonymize_customer(
        &self,
        _tenant_id: TenantId,
        _customer_id: CustomerId,
    ) -> Result<CustomerDetails, CustomersRepositoryError> {
        Err(CustomersRepositoryError::Storage)
    }

    async fn change_consumer_profile(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
        mutation: ProfileMutation,
    ) -> Result<CustomerDetails, ConsumerProfileError> {
        // Contrato da porta: cliente ausente ou não ativo é `NotFound`.
        if !self.owns(tenant_id, customer_id) || self.snapshot().status != CustomerStatus::Active {
            return Err(ConsumerProfileError::NotFound);
        }
        let mut details = self.snapshot();
        mutation(&mut details)?;
        *self
            .details
            .lock()
            .map_err(|_| ConsumerProfileError::Storage)? = details.clone();
        Ok(details)
    }
}

struct Setup {
    service: CustomersService,
    repository: Arc<FakeCustomers>,
    tenant_id: TenantId,
    customer_id: CustomerId,
}

fn setup() -> Setup {
    let tenant_id = TenantId(Uuid::new_v4());
    let customer_id = CustomerId(Uuid::new_v4());
    let repository = Arc::new(FakeCustomers {
        tenant_id,
        details: Mutex::new(CustomerDetails {
            id: customer_id,
            name: "Ana".to_owned(),
            status: CustomerStatus::Active,
            contacts: Vec::new(),
            addresses: Vec::new(),
            height_cm: None,
        }),
    });
    let (identity, _) = fake_identity::identity(tenant_id, Role::Owner);
    Setup {
        service: CustomersService::new(identity, repository.clone()),
        repository,
        tenant_id,
        customer_id,
    }
}

fn contact(kind: ContactKind, value: &str, is_primary: bool) -> CustomerContact {
    CustomerContact {
        id: CustomerContactId(Uuid::new_v4()),
        kind,
        value: value.to_owned(),
        is_primary,
    }
}

fn delivery(label: &str) -> DeliveryAddress {
    DeliveryAddress {
        label: label.to_owned(),
        recipient_name: "Ana Souza".to_owned(),
        postal_code: "01310100".to_owned(),
        street: "Av. Paulista".to_owned(),
        number: "1000".to_owned(),
        complement: None,
        district: "Bela Vista".to_owned(),
        city: "São Paulo".to_owned(),
        state: "SP".to_owned(),
    }
}

#[tokio::test]
async fn profile_update_changes_only_the_primary_phone() -> Result<(), ConsumerProfileError> {
    let setup = setup();
    let email = contact(ContactKind::Email, "ana@example.test", true);
    let other = contact(ContactKind::Phone, "+55 11 1111-1111", false);
    if let Ok(mut details) = setup.repository.details.lock() {
        details.contacts = vec![email.clone(), other.clone()];
    }
    let (service, tenant, customer) = (&setup.service, setup.tenant_id, setup.customer_id);

    let created = service
        .update_consumer_profile(
            tenant,
            customer,
            " Ana Souza ",
            Some("+55 11 2222-2222"),
            None,
        )
        .await?;
    assert_eq!(created.name, "Ana Souza");
    assert_eq!(created.phone.as_deref(), Some("+55 11 2222-2222"));
    let primary_id = setup
        .repository
        .snapshot()
        .contacts
        .iter()
        .find(|contact| contact.kind == ContactKind::Phone && contact.is_primary)
        .map(|contact| contact.id);

    let changed = service
        .update_consumer_profile(
            tenant,
            customer,
            "Ana Souza",
            Some("+55 11 3333-3333"),
            None,
        )
        .await?;
    assert_eq!(changed.phone.as_deref(), Some("+55 11 3333-3333"));
    let contacts = setup.repository.snapshot().contacts;
    assert_eq!(contacts.len(), 3);
    assert!(
        contacts
            .iter()
            .any(|contact| Some(contact.id) == primary_id)
    );

    let removed = service
        .update_consumer_profile(tenant, customer, "Ana Souza", None, None)
        .await?;
    assert_eq!(removed.phone, None);
    assert_eq!(setup.repository.snapshot().contacts, vec![email, other]);
    Ok(())
}

#[tokio::test]
async fn profile_update_promotes_an_existing_phone_instead_of_duplicating_it()
-> Result<(), ConsumerProfileError> {
    let setup = setup();
    let secondary = contact(ContactKind::Phone, "+55 11 1111-1111", false);
    if let Ok(mut details) = setup.repository.details.lock() {
        details.contacts = vec![
            contact(ContactKind::Phone, "+55 11 2222-2222", true),
            secondary.clone(),
        ];
    }

    setup
        .service
        .update_consumer_profile(
            setup.tenant_id,
            setup.customer_id,
            "Ana",
            Some("+55 11 1111-1111"),
            None,
        )
        .await?;

    assert_eq!(
        setup.repository.snapshot().contacts,
        vec![CustomerContact {
            is_primary: true,
            ..secondary
        }]
    );
    Ok(())
}

#[tokio::test]
async fn profile_update_rejects_invalid_values_without_changes() {
    let setup = setup();
    let long = "1".repeat(51);
    for (name, phone) in [
        ("", None),
        ("Ana\u{7}B", None),
        ("Ana", Some("")),
        ("Ana", Some("11\u{0}22")),
        ("Ana", Some(long.as_str())),
    ] {
        let result = setup
            .service
            .update_consumer_profile(setup.tenant_id, setup.customer_id, name, phone, None)
            .await;
        assert_eq!(
            result,
            Err(ConsumerProfileError::Validation),
            "{name:?} {phone:?}"
        );
    }
}

#[tokio::test]
async fn first_address_becomes_default_and_the_eleventh_is_refused()
-> Result<(), ConsumerProfileError> {
    let setup = setup();
    let (service, tenant, customer) = (&setup.service, setup.tenant_id, setup.customer_id);

    let first = service
        .add_consumer_address(tenant, customer, delivery("Casa"))
        .await?;
    assert!(first.is_default);
    for index in 1..10 {
        let address = service
            .add_consumer_address(tenant, customer, delivery(&format!("Outro {index}")))
            .await?;
        assert!(!address.is_default);
    }
    assert_eq!(
        service
            .add_consumer_address(tenant, customer, delivery("Demais"))
            .await,
        Err(ConsumerProfileError::AddressLimitReached)
    );
    assert_eq!(setup.repository.snapshot().addresses.len(), 10);
    Ok(())
}

#[tokio::test]
async fn default_is_switched_kept_on_update_and_not_promoted_on_removal()
-> Result<(), ConsumerProfileError> {
    let setup = setup();
    let (service, tenant, customer) = (&setup.service, setup.tenant_id, setup.customer_id);
    let first = service
        .add_consumer_address(tenant, customer, delivery("Casa"))
        .await?;
    let second = service
        .add_consumer_address(tenant, customer, delivery("Trabalho"))
        .await?;

    let chosen = service
        .set_default_consumer_address(tenant, customer, second.id)
        .await?;
    assert!(chosen.is_default);
    let defaults: Vec<_> = setup
        .repository
        .snapshot()
        .addresses
        .iter()
        .filter(|address| address.is_default)
        .map(|address| address.id)
        .collect();
    assert_eq!(defaults, vec![second.id]);

    let updated = service
        .update_consumer_address(tenant, customer, second.id, delivery("Escritório"))
        .await?;
    assert_eq!(updated.id, second.id);
    assert_eq!(updated.label, "Escritório");
    assert!(updated.is_default);

    service
        .remove_consumer_address(tenant, customer, second.id)
        .await?;
    let remaining = setup.repository.snapshot().addresses;
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, first.id);
    assert!(!remaining[0].is_default);
    Ok(())
}

#[tokio::test]
async fn addresses_of_others_and_anonymized_customers_are_not_found()
-> Result<(), ConsumerProfileError> {
    let setup = setup();
    let (service, tenant, customer) = (&setup.service, setup.tenant_id, setup.customer_id);
    let unknown = CustomerAddressId(Uuid::new_v4());
    let not_found = Err(ConsumerProfileError::NotFound);

    assert_eq!(
        service
            .update_consumer_address(tenant, customer, unknown, delivery("Casa"))
            .await,
        not_found.clone()
    );
    assert_eq!(
        service
            .set_default_consumer_address(tenant, customer, unknown)
            .await,
        not_found.clone()
    );
    assert_eq!(
        service
            .remove_consumer_address(tenant, customer, unknown)
            .await,
        Err(ConsumerProfileError::NotFound)
    );
    assert_eq!(
        service
            .add_consumer_address(tenant, CustomerId(Uuid::new_v4()), delivery("Casa"))
            .await,
        not_found.clone()
    );

    if let Ok(mut details) = setup.repository.details.lock() {
        details.status = CustomerStatus::Anonymized;
    }
    assert_eq!(
        service.consumer_profile(tenant, customer).await,
        Err(ConsumerProfileError::NotFound)
    );
    assert_eq!(
        service
            .add_consumer_address(tenant, customer, delivery("Casa"))
            .await,
        not_found
    );
    Ok(())
}

#[tokio::test]
async fn profile_height_is_kept_removed_or_replaced() -> Result<(), ConsumerProfileError> {
    let setup = setup();
    let (service, tenant, customer) = (&setup.service, setup.tenant_id, setup.customer_id);
    for (height, expected) in [
        (Some(Some(172)), Some(172)),
        (None, Some(172)),
        (Some(None), None),
        (Some(Some(250)), Some(250)),
    ] {
        let profile = service
            .update_consumer_profile(tenant, customer, "Ana", None, height)
            .await?;
        assert_eq!(profile.height_cm, expected, "{height:?}");
    }
    for invalid in [49, 251, -1] {
        let result = service
            .update_consumer_profile(tenant, customer, "Ana", None, Some(Some(invalid)))
            .await;
        assert_eq!(result, Err(ConsumerProfileError::Validation), "{invalid}");
    }
    Ok(())
}
