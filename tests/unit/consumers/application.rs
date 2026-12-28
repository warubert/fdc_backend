use super::{
    ConsumerAccountRepository, ConsumerAccountService, ConsumerApplicationError,
    ConsumerRepositoryError, CustomerProfilePort, NewConsumerAccount, NewSession,
    SESSION_LIFETIME_SECONDS, StoreResolver, StoredCredentials, StoredSession,
};
use crate::{
    application::Clock,
    consumers::{ConsumerAccountId, ConsumerEmail, ConsumerSessionId},
    credentials,
    customers::{
        CustomerAddress, CustomerAddressId, CustomerId, DeliveryAddress,
        application::{ConsumerProfile, ConsumerProfileError},
    },
    identity::TenantId,
};
use async_trait::async_trait;
use std::{
    cell::RefCell,
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
};
use uuid::Uuid;

type TestResult = Result<(), ConsumerApplicationError>;

const NOW: i64 = 1_800_000_000;
const PASSWORD: &str = "uma-senha-bem-longa";

struct FixedClock;

impl Clock for FixedClock {
    fn now_unix(&self) -> i64 {
        NOW
    }
}

struct Stores(HashMap<&'static str, TenantId>);

#[async_trait]
impl StoreResolver for Stores {
    async fn resolve_store(&self, slug: &str) -> Result<Option<TenantId>, ConsumerRepositoryError> {
        Ok(self.0.get(slug).copied())
    }
}

#[derive(Default)]
struct State {
    accounts: Vec<(TenantId, ConsumerAccountId, CustomerId, String, String)>,
    sessions: Vec<(TenantId, Vec<u8>, StoredSession)>,
}

#[derive(Default)]
struct Repository(Mutex<State>);

impl Repository {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|_| panic!("fake state lock"))
    }

    fn push_session(
        &self,
        tenant_id: TenantId,
        account_id: ConsumerAccountId,
        session: NewSession,
    ) {
        let mut state = self.state();
        let customer_id = state
            .accounts
            .iter()
            .find(|account| account.1 == account_id)
            .map(|account| account.2)
            .unwrap_or_else(|| panic!("account must exist"));
        state.sessions.push((
            tenant_id,
            session.token_hash,
            StoredSession {
                id: session.id,
                account_id,
                customer_id,
                expires_at_unix: session.expires_at_unix,
                revoked: false,
            },
        ));
    }
}

#[async_trait]
impl ConsumerAccountRepository for Repository {
    async fn register(
        &self,
        account: NewConsumerAccount,
        session: NewSession,
    ) -> Result<(), ConsumerRepositoryError> {
        let taken = self.state().accounts.iter().any(|existing| {
            existing.0 == account.tenant_id && existing.3 == account.email.as_str()
        });
        if taken {
            return Err(ConsumerRepositoryError::EmailAlreadyRegistered);
        }
        self.state().accounts.push((
            account.tenant_id,
            account.account_id,
            account.customer_id,
            account.email.as_str().to_owned(),
            account.password_hash,
        ));
        self.push_session(account.tenant_id, account.account_id, session);
        Ok(())
    }

    async fn credentials_by_email(
        &self,
        tenant_id: TenantId,
        email: &ConsumerEmail,
    ) -> Result<Option<StoredCredentials>, ConsumerRepositoryError> {
        Ok(self
            .state()
            .accounts
            .iter()
            .find(|account| account.0 == tenant_id && account.3 == email.as_str())
            .map(|account| StoredCredentials {
                account_id: account.1,
                password_hash: account.4.clone(),
            }))
    }

    async fn create_session(
        &self,
        tenant_id: TenantId,
        account_id: ConsumerAccountId,
        _verified_password_hash: &str,
        session: NewSession,
    ) -> Result<bool, ConsumerRepositoryError> {
        self.push_session(tenant_id, account_id, session);
        Ok(true)
    }

    async fn session_by_token_hash(
        &self,
        tenant_id: TenantId,
        token_hash: &[u8],
    ) -> Result<Option<StoredSession>, ConsumerRepositoryError> {
        Ok(self
            .state()
            .sessions
            .iter()
            .find(|session| session.0 == tenant_id && session.1 == token_hash)
            .map(|session| session.2.clone()))
    }

    async fn revoke_session(
        &self,
        tenant_id: TenantId,
        session_id: ConsumerSessionId,
    ) -> Result<(), ConsumerRepositoryError> {
        for session in &mut self.state().sessions {
            if session.0 == tenant_id && session.2.id == session_id {
                session.2.revoked = true;
            }
        }
        Ok(())
    }

    async fn account_email(
        &self,
        tenant_id: TenantId,
        account_id: ConsumerAccountId,
    ) -> Result<Option<String>, ConsumerRepositoryError> {
        Ok(self
            .state()
            .accounts
            .iter()
            .find(|account| account.0 == tenant_id && account.1 == account_id)
            .map(|account| account.3.clone()))
    }
}

/// Registra o cliente de cada chamada de perfil.
#[derive(Default)]
struct Profiles(Mutex<Vec<(TenantId, CustomerId)>>);

impl Profiles {
    fn record(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
    ) -> Result<(), ConsumerProfileError> {
        self.0
            .lock()
            .map_err(|_| ConsumerProfileError::Storage)?
            .push((tenant_id, customer_id));
        Ok(())
    }

    fn calls(&self) -> Vec<(TenantId, CustomerId)> {
        self.0.lock().map(|calls| calls.clone()).unwrap_or_default()
    }
}

fn delivery() -> DeliveryAddress {
    DeliveryAddress {
        label: "Casa".to_owned(),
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

fn address(id: CustomerAddressId) -> Result<CustomerAddress, ConsumerProfileError> {
    CustomerAddress::delivery(id, delivery()).map_err(|_| ConsumerProfileError::Validation)
}

#[async_trait]
impl CustomerProfilePort for Profiles {
    async fn profile(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
    ) -> Result<ConsumerProfile, ConsumerProfileError> {
        self.record(tenant_id, customer_id)?;
        Ok(ConsumerProfile {
            name: "Ana".to_owned(),
            phone: None,
            height_cm: None,
            addresses: Vec::new(),
        })
    }

    async fn update_profile(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
        name: &str,
        phone: Option<&str>,
        height_cm: Option<Option<i64>>,
    ) -> Result<ConsumerProfile, ConsumerProfileError> {
        self.record(tenant_id, customer_id)?;
        Ok(ConsumerProfile {
            name: name.to_owned(),
            phone: phone.map(str::to_owned),
            height_cm: height_cm
                .flatten()
                .and_then(|height| u16::try_from(height).ok()),
            addresses: Vec::new(),
        })
    }

    async fn add_address(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
        _input: DeliveryAddress,
    ) -> Result<CustomerAddress, ConsumerProfileError> {
        self.record(tenant_id, customer_id)?;
        address(CustomerAddressId(Uuid::new_v4()))
    }

    async fn update_address(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
        address_id: CustomerAddressId,
        _input: DeliveryAddress,
    ) -> Result<CustomerAddress, ConsumerProfileError> {
        self.record(tenant_id, customer_id)?;
        address(address_id)
    }

    async fn set_default_address(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
        address_id: CustomerAddressId,
    ) -> Result<CustomerAddress, ConsumerProfileError> {
        self.record(tenant_id, customer_id)?;
        address(address_id)
    }

    async fn remove_address(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
        _address_id: CustomerAddressId,
    ) -> Result<(), ConsumerProfileError> {
        self.record(tenant_id, customer_id)
    }
}

struct Setup {
    service: ConsumerAccountService,
    repository: Arc<Repository>,
    profiles: Arc<Profiles>,
}

fn setup() -> Setup {
    let repository = Arc::new(Repository::default());
    let profiles = Arc::new(Profiles::default());
    let stores = Stores(HashMap::from([
        ("loja-a", TenantId(Uuid::new_v4())),
        ("loja-b", TenantId(Uuid::new_v4())),
    ]));
    Setup {
        service: ConsumerAccountService::new(
            Arc::new(stores),
            repository.clone(),
            profiles.clone(),
            Arc::new(FixedClock),
        ),
        repository,
        profiles,
    }
}

thread_local! {
    static VERIFIED_HASHES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn spy_verify(password: &str, password_hash: &str) -> bool {
    VERIFIED_HASHES.with(|hashes| hashes.borrow_mut().push(password_hash.to_owned()));
    credentials::verify_password(password, password_hash)
}

fn verified_hashes() -> Vec<String> {
    VERIFIED_HASHES.with(|hashes| hashes.take())
}

#[tokio::test]
async fn unresolved_store_is_not_found_in_every_operation() {
    let setup = setup();
    let not_found = ConsumerApplicationError::NotFound;

    assert_eq!(
        setup
            .service
            .register("fechada", "Ana", "ana@example.test", PASSWORD)
            .await
            .err(),
        Some(not_found)
    );
    assert_eq!(
        setup
            .service
            .login("fechada", "ana@example.test", PASSWORD)
            .await
            .err(),
        Some(not_found)
    );
    assert_eq!(
        setup
            .service
            .authenticate("fechada", Some(&"a".repeat(64)))
            .await
            .err(),
        Some(not_found)
    );
    assert_eq!(setup.service.store("fechada").await.err(), Some(not_found));
}

#[tokio::test]
async fn registration_validates_before_persisting_and_stores_only_the_hash() -> TestResult {
    let setup = setup();
    for (name, email, password) in [
        ("", "ana@example.test", PASSWORD),
        ("Ana", "invalido", PASSWORD),
        ("Ana", "ana@example.test", "curta"),
    ] {
        assert_eq!(
            setup
                .service
                .register("loja-a", name, email, password)
                .await
                .err(),
            Some(ConsumerApplicationError::Validation)
        );
    }
    assert!(setup.repository.state().accounts.is_empty());

    let registration = setup
        .service
        .register("loja-a", " Ana ", " Ana@Example.test ", PASSWORD)
        .await?;

    assert_eq!(registration.account.name, "Ana");
    assert_eq!(registration.account.email, "ana@example.test");
    assert_eq!(registration.account.phone, None);
    let stored = setup.repository.state().accounts[0].4.clone();
    assert!(stored.starts_with("$argon2id$"));
    assert!(credentials::verify_password(PASSWORD, &stored));
    let token = registration.session.token.expose().to_owned();
    assert_eq!(token.len(), 64);
    assert!(token.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert_eq!(
        registration.session.expires_at_unix,
        NOW + SESSION_LIFETIME_SECONDS
    );
    assert_eq!(SESSION_LIFETIME_SECONDS, 30 * 24 * 60 * 60);
    assert_eq!(
        setup.repository.state().sessions[0].1,
        credentials::token_hash(&token)
    );
    assert_eq!(
        setup
            .service
            .register("loja-a", "Ana", "ANA@example.test", PASSWORD)
            .await
            .err(),
        Some(ConsumerApplicationError::EmailAlreadyRegistered)
    );
    Ok(())
}

#[tokio::test]
async fn login_hashes_for_unknown_accounts_and_fails_like_a_wrong_password() -> TestResult {
    let mut setup = setup();
    setup.service.verify_password = spy_verify;
    setup
        .service
        .register("loja-a", "Ana", "ana@example.test", PASSWORD)
        .await?;
    let stored = setup.repository.state().accounts[0].4.clone();
    let dummy = credentials::dummy_password_hash()
        .map_err(|_| ConsumerApplicationError::Internal)?
        .to_owned();
    verified_hashes();

    let unknown = setup
        .service
        .login("loja-a", "outra@example.test", PASSWORD)
        .await
        .err();
    assert_eq!(verified_hashes(), vec![dummy.clone()]);
    let wrong = setup
        .service
        .login("loja-a", "ana@example.test", "senha-errada-longa")
        .await
        .err();
    assert_eq!(verified_hashes(), vec![stored]);
    let other_store = setup
        .service
        .login("loja-b", "ana@example.test", PASSWORD)
        .await
        .err();
    assert_eq!(verified_hashes(), vec![dummy]);

    assert_eq!(unknown, Some(ConsumerApplicationError::InvalidCredentials));
    assert_eq!(wrong, unknown);
    assert_eq!(other_store, unknown);
    for password in [String::new(), "a".repeat(1025)] {
        assert_eq!(
            setup
                .service
                .login("loja-a", "ana@example.test", &password)
                .await
                .err(),
            Some(ConsumerApplicationError::InvalidCredentials)
        );
    }
    assert!(verified_hashes().is_empty());
    assert_eq!(
        setup.service.login("loja-a", "", PASSWORD).await.err(),
        Some(ConsumerApplicationError::Validation)
    );
    let session = setup
        .service
        .login("loja-a", " ANA@example.test", PASSWORD)
        .await?;
    assert_eq!(session.expires_at_unix, NOW + SESSION_LIFETIME_SECONDS);
    Ok(())
}

#[tokio::test]
async fn sessions_of_other_stores_expired_or_revoked_are_rejected() -> TestResult {
    let setup = setup();
    let token = setup
        .service
        .register("loja-a", "Ana", "ana@example.test", PASSWORD)
        .await?
        .session
        .token
        .expose()
        .to_owned();
    let unauthenticated = Some(ConsumerApplicationError::Unauthenticated);

    let principal = setup.service.authenticate("loja-a", Some(&token)).await?;
    assert_eq!(principal.expires_at_unix, NOW + SESSION_LIFETIME_SECONDS);
    for (store, presented) in [
        ("loja-b", Some(token.as_str())),
        ("loja-a", None),
        ("loja-a", Some("abc")),
        ("loja-a", Some(&*"f".repeat(64))),
    ] {
        assert_eq!(
            setup.service.authenticate(store, presented).await.err(),
            unauthenticated
        );
    }

    setup.repository.state().sessions[0].2.expires_at_unix = NOW;
    assert_eq!(
        setup
            .service
            .authenticate("loja-a", Some(&token))
            .await
            .err(),
        unauthenticated
    );
    setup.repository.state().sessions[0].2.expires_at_unix = NOW + 1;

    setup.service.logout(&principal).await?;
    assert_eq!(
        setup
            .service
            .authenticate("loja-a", Some(&token))
            .await
            .err(),
        unauthenticated
    );
    Ok(())
}

#[tokio::test]
async fn profile_and_addresses_always_use_the_customer_of_the_session() -> TestResult {
    let setup = setup();
    let token = setup
        .service
        .register("loja-a", "Ana", "ana@example.test", PASSWORD)
        .await?
        .session
        .token
        .expose()
        .to_owned();
    let principal = setup.service.authenticate("loja-a", Some(&token)).await?;
    let id = CustomerAddressId(Uuid::new_v4());
    let service = &setup.service;

    let view = service
        .update_profile(&principal, "Ana S.", Some("+55 11 99999-0000"), None)
        .await?;
    assert_eq!(view.name, "Ana S.");
    assert_eq!(view.phone.as_deref(), Some("+55 11 99999-0000"));
    assert_eq!(view.email, "ana@example.test");
    service.addresses(&principal).await?;
    service.add_address(&principal, delivery()).await?;
    service.update_address(&principal, id, delivery()).await?;
    service.set_default_address(&principal, id).await?;
    service.remove_address(&principal, id).await?;
    assert_eq!(
        service.address(&principal, id).await.err(),
        Some(ConsumerApplicationError::NotFound)
    );

    let calls = setup.profiles.calls();
    assert_eq!(calls.len(), 7);
    assert!(
        calls
            .iter()
            .all(|call| *call == (principal.tenant_id, principal.customer_id))
    );
    assert_eq!(
        service.authenticate("loja-a", None).await.err(),
        Some(ConsumerApplicationError::Unauthenticated)
    );
    Ok(())
}
