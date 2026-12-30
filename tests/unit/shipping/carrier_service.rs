use super::{
    ActiveConnection, AuthorizationRequest, CarrierAuthorizer, CarrierConnection, CarrierGateway,
    CarrierGatewayError, CarrierRepository, CarrierService, CarrierToken, VariantPackageReader,
};
use crate::{
    application::Clock,
    credentials, fake_identity,
    identity::{Role, TenantId, UserId, application::AuthenticatedSession},
    shipping::{
        PostalCode,
        application::{ShippingApplicationError, ShippingStorageError},
        carrier::{CarrierRate, CarrierSettings, PackageDimensions, PackageItem},
    },
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
};
use uuid::Uuid;

pub(crate) const VARIANT: Uuid = Uuid::from_u128(1);
const NOW: i64 = 1_798_470_000;
const TOKEN: &str = "superfrete-secret-token";

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|_| panic!("test double must not be poisoned"))
}

#[derive(Clone)]
struct Connected {
    id: Uuid,
    token: CarrierToken,
    rejected_at: Option<i64>,
}

/// Hash do estado e prazo, por loja e usuário.
type Authorizations = HashMap<(TenantId, UserId), (Vec<u8>, i64)>;

#[derive(Default)]
pub(crate) struct FakeRepository {
    settings: Mutex<HashMap<TenantId, CarrierSettings>>,
    connections: Mutex<HashMap<TenantId, Connected>>,
    authorizations: Mutex<Authorizations>,
    failing: Mutex<bool>,
}

impl FakeRepository {
    fn check(&self) -> Result<(), ShippingStorageError> {
        if *locked(&self.failing) {
            return Err(ShippingStorageError);
        }
        Ok(())
    }
}

#[async_trait]
impl CarrierRepository for FakeRepository {
    async fn settings(&self, tenant: TenantId) -> Result<CarrierSettings, ShippingStorageError> {
        self.check()?;
        Ok(locked(&self.settings)
            .get(&tenant)
            .cloned()
            .unwrap_or_default())
    }

    async fn replace_settings(
        &self,
        tenant: TenantId,
        _actor: UserId,
        _now_unix: i64,
        settings: &CarrierSettings,
    ) -> Result<(), ShippingStorageError> {
        self.check()?;
        locked(&self.settings).insert(tenant, settings.clone());
        Ok(())
    }

    async fn connection(
        &self,
        tenant: TenantId,
    ) -> Result<Option<CarrierConnection>, ShippingStorageError> {
        self.check()?;
        Ok(locked(&self.connections)
            .get(&tenant)
            .map(|connected| CarrierConnection {
                connected_at: NOW,
                rejected: connected.rejected_at.is_some(),
            }))
    }

    async fn active_connection(
        &self,
        tenant: TenantId,
    ) -> Result<Option<ActiveConnection>, ShippingStorageError> {
        self.check()?;
        Ok(locked(&self.connections)
            .get(&tenant)
            .filter(|connected| connected.rejected_at.is_none())
            .map(|connected| ActiveConnection {
                id: connected.id,
                token: connected.token.clone(),
            }))
    }

    async fn save_authorization(
        &self,
        request: &AuthorizationRequest,
    ) -> Result<(), ShippingStorageError> {
        self.check()?;
        locked(&self.authorizations).insert(
            (request.tenant_id, request.user_id),
            (request.state_hash.clone(), request.expires_at),
        );
        Ok(())
    }

    async fn consume_authorization(
        &self,
        tenant: TenantId,
        user: UserId,
        state_hash: &[u8],
        now_unix: i64,
    ) -> Result<bool, ShippingStorageError> {
        let mut authorizations = locked(&self.authorizations);
        let valid = authorizations
            .get(&(tenant, user))
            .is_some_and(|(hash, expires_at)| hash == state_hash && *expires_at > now_unix);
        if valid {
            authorizations.remove(&(tenant, user));
        }
        Ok(valid)
    }

    async fn connect(
        &self,
        tenant: TenantId,
        _actor: UserId,
        _now_unix: i64,
        token: &CarrierToken,
    ) -> Result<(), ShippingStorageError> {
        self.check()?;
        locked(&self.connections).insert(
            tenant,
            Connected {
                id: Uuid::new_v4(),
                token: token.clone(),
                rejected_at: None,
            },
        );
        Ok(())
    }

    async fn disconnect(
        &self,
        tenant: TenantId,
        _actor: UserId,
    ) -> Result<(), ShippingStorageError> {
        self.check()?;
        locked(&self.connections).remove(&tenant);
        Ok(())
    }

    async fn mark_rejected(
        &self,
        tenant: TenantId,
        connection_id: Uuid,
        now_unix: i64,
    ) -> Result<(), ShippingStorageError> {
        if let Some(connected) = locked(&self.connections)
            .get_mut(&tenant)
            .filter(|connected| connected.id == connection_id)
        {
            connected.rejected_at = Some(now_unix);
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub(crate) struct RateCall {
    pub origin: String,
    pub destination: String,
    pub items: Vec<PackageItem>,
}

pub(crate) struct FakeGateway {
    rates: Mutex<Result<Vec<CarrierRate>, CarrierGatewayError>>,
    calls: Mutex<Vec<RateCall>>,
    exchange: Mutex<Result<(), CarrierGatewayError>>,
    codes: Mutex<Vec<String>>,
}

impl FakeGateway {
    pub(crate) fn rate_calls(&self) -> Vec<RateCall> {
        locked(&self.calls).clone()
    }

    pub(crate) fn fail(&self, error: CarrierGatewayError) {
        *locked(&self.rates) = Err(error);
    }

    pub(crate) fn answer(&self, rates: Vec<CarrierRate>) {
        *locked(&self.rates) = Ok(rates);
    }
}

#[async_trait]
impl CarrierAuthorizer for FakeGateway {
    fn authorization_url(&self, state: &str) -> String {
        format!("https://carrier.test/authorize?state={state}")
    }

    async fn exchange_code(
        &self,
        code: &str,
        _state: &str,
    ) -> Result<CarrierToken, CarrierGatewayError> {
        locked(&self.codes).push(code.to_owned());
        locked(&self.exchange).map(|()| CarrierToken::new(TOKEN.to_owned()))
    }
}

#[async_trait]
impl CarrierGateway for FakeGateway {
    async fn rates(
        &self,
        token: &CarrierToken,
        origin: &PostalCode,
        destination: &PostalCode,
        items: &[PackageItem],
    ) -> Result<Vec<CarrierRate>, CarrierGatewayError> {
        assert_eq!(token.expose(), TOKEN);
        locked(&self.calls).push(RateCall {
            origin: origin.as_str().to_owned(),
            destination: destination.as_str().to_owned(),
            items: items.to_vec(),
        });
        locked(&self.rates).clone()
    }
}

#[derive(Default)]
pub(crate) struct FakePackages(Mutex<HashMap<Uuid, PackageDimensions>>, Mutex<bool>);

#[async_trait]
impl VariantPackageReader for FakePackages {
    async fn variant_packages(
        &self,
        _tenant: TenantId,
        variants: &[Uuid],
    ) -> Result<HashMap<Uuid, PackageDimensions>, ShippingStorageError> {
        if *locked(&self.1) {
            return Err(ShippingStorageError);
        }
        let known = locked(&self.0);
        Ok(variants
            .iter()
            .filter_map(|variant| known.get(variant).map(|package| (*variant, *package)))
            .collect())
    }
}

/// O SuperFrete em memória, com tudo o que uma cotação precisa.
pub(crate) struct FakeCarrier {
    pub tenant: TenantId,
    pub repository: Arc<FakeRepository>,
    pub gateway: Arc<FakeGateway>,
    pub packages: Arc<FakePackages>,
}

pub(crate) type Damage = fn(&FakeCarrier);

impl FakeCarrier {
    pub(crate) fn connected(tenant: TenantId) -> Self {
        let rate = |name: &str, cents, min_days, max_days| CarrierRate {
            name: name.to_owned(),
            fee: Decimal::new(cents, 2),
            min_days,
            max_days,
        };
        let repository = FakeRepository::default();
        let settings = CarrierSettings::new(true, Some("50000123"), None)
            .unwrap_or_else(|error| panic!("valid settings: {error}"));
        locked(&repository.settings).insert(tenant, settings);
        locked(&repository.connections).insert(
            tenant,
            Connected {
                id: Uuid::new_v4(),
                token: CarrierToken::new(TOKEN.to_owned()),
                rejected_at: None,
            },
        );
        let packages = FakePackages::default();
        locked(&packages.0).insert(
            VARIANT,
            PackageDimensions {
                weight_grams: 300,
                height_cm: 4,
                width_cm: 25,
                length_cm: 30,
            },
        );
        Self {
            tenant,
            repository: Arc::new(repository),
            gateway: Arc::new(FakeGateway {
                rates: Mutex::new(Ok(vec![
                    rate("PAC", 1_861, 5, 7),
                    rate("SEDEX", 3_250, 1, 1),
                ])),
                calls: Mutex::default(),
                exchange: Mutex::new(Ok(())),
                codes: Mutex::default(),
            }),
            packages: Arc::new(packages),
        }
    }

    /// Cada motivo para a cotação sair da tabela por região.
    pub(crate) fn damages() -> Vec<(&'static str, Damage)> {
        vec![
            ("disabled", |carrier| {
                locked(&carrier.repository.settings).remove(&carrier.tenant);
            }),
            ("disconnected", |carrier| {
                locked(&carrier.repository.connections).remove(&carrier.tenant);
            }),
            ("rejected connection", |carrier| {
                for connected in locked(&carrier.repository.connections).values_mut() {
                    connected.rejected_at = Some(NOW);
                }
            }),
            ("no package", |carrier| locked(&carrier.packages.0).clear()),
            ("packages unavailable", |carrier| {
                *locked(&carrier.packages.1) = true;
            }),
            ("storage unavailable", |carrier| {
                *locked(&carrier.repository.failing) = true;
            }),
            ("carrier unavailable", |carrier| {
                carrier.gateway.fail(CarrierGatewayError::Unavailable);
            }),
            ("carrier refused the request", |carrier| {
                carrier.gateway.fail(CarrierGatewayError::Rejected);
            }),
            ("carrier does not know the origin", |carrier| {
                carrier.gateway.fail(CarrierGatewayError::UnknownOrigin);
            }),
            ("carrier refused the token", |carrier| {
                carrier.gateway.fail(CarrierGatewayError::Unauthorized);
            }),
            ("no rate", |carrier| carrier.gateway.answer(Vec::new())),
        ]
    }
}

struct FixedClock(Mutex<i64>);

impl Clock for FixedClock {
    fn now_unix(&self) -> i64 {
        *locked(&self.0)
    }
}

struct Admin {
    service: CarrierService,
    actor: AuthenticatedSession,
    carrier: FakeCarrier,
    clock: Arc<FixedClock>,
}

/// Loja sem conexão nem configuração do SuperFrete.
fn admin(role: Role) -> Admin {
    let tenant = TenantId(Uuid::new_v4());
    let carrier = FakeCarrier::connected(tenant);
    locked(&carrier.repository.settings).clear();
    locked(&carrier.repository.connections).clear();
    let clock = Arc::new(FixedClock(Mutex::new(NOW)));
    let (identity, actor) = fake_identity::identity(tenant, role);
    Admin {
        service: CarrierService::new(
            identity,
            carrier.repository.clone(),
            Some(carrier.gateway.clone()),
            Some(carrier.gateway.clone()),
            clock.clone(),
        ),
        actor,
        carrier,
        clock,
    }
}

fn state_of(url: &str) -> String {
    url.split_once("state=")
        .map(|(_, state)| state.to_owned())
        .unwrap_or_else(|| panic!("state expected in {url}"))
}

#[tokio::test]
async fn only_managers_change_the_carrier_and_auditors_read_it() {
    let auditor = admin(Role::Auditor);
    let status = auditor
        .service
        .status(&auditor.actor)
        .await
        .unwrap_or_else(|error| panic!("status: {error}"));
    assert!(status.available && status.oauth_available);
    assert_eq!(status.settings, CarrierSettings::default());
    assert_eq!(status.connection, None);
    let forbidden = ShippingApplicationError::Forbidden;
    let Admin { service, actor, .. } = &auditor;
    assert_eq!(
        service
            .replace_settings(actor, CarrierSettings::default())
            .await,
        Err(forbidden)
    );
    assert_eq!(
        service.start_connection(actor).await.map(|_| ()),
        Err(forbidden)
    );
    assert_eq!(
        service.complete_connection(actor, "code", "state").await,
        Err(forbidden)
    );
    assert_eq!(service.connect_token(actor, TOKEN).await, Err(forbidden));
    assert!(auditor.carrier.gateway.rate_calls().is_empty());
    assert_eq!(service.disconnect(actor).await, Err(forbidden));

    let outsider = admin(Role::CatalogManager);
    assert_eq!(
        outsider.service.status(&outsider.actor).await,
        Err(forbidden)
    );
}

#[tokio::test]
async fn a_store_connects_once_per_authorization_and_disconnects() {
    let admin = admin(Role::Administrator);
    let Admin { service, actor, .. } = &admin;
    let started = service
        .start_connection(actor)
        .await
        .unwrap_or_else(|error| panic!("start: {error}"));
    assert_eq!(started.expires_at, NOW + 600);
    let state = state_of(&started.authorization_url);
    assert_eq!(state.len(), 64);
    let stored = locked(&admin.carrier.repository.authorizations)
        .values()
        .next()
        .cloned();
    // O estado em claro nunca é guardado.
    assert_eq!(
        stored.map(|(hash, _)| hash),
        Some(credentials::token_hash(&state))
    );

    let invalid = Err(ShippingApplicationError::CarrierAuthorizationInvalid);
    for (code, attempt) in [("code", "0".repeat(64)), ("", state.clone())] {
        assert_eq!(
            service.complete_connection(actor, code, &attempt).await,
            invalid
        );
    }
    assert!(locked(&admin.carrier.gateway.codes).is_empty());
    assert_eq!(
        service.complete_connection(actor, "code", &state).await,
        Ok(())
    );
    assert_eq!(
        service.complete_connection(actor, "code", &state).await,
        invalid
    );
    assert_eq!(*locked(&admin.carrier.gateway.codes), ["code"]);
    let connection = |status: Result<super::CarrierStatus, _>| {
        status
            .unwrap_or_else(|error: ShippingApplicationError| panic!("status: {error}"))
            .connection
    };
    assert_eq!(
        connection(service.status(actor).await),
        Some(CarrierConnection {
            connected_at: NOW,
            rejected: false
        })
    );
    assert_eq!(service.disconnect(actor).await, Ok(()));
    assert_eq!(connection(service.status(actor).await), None);
}

#[tokio::test]
async fn an_authorization_expires_and_belongs_to_who_started_it() {
    let first = admin(Role::Administrator);
    let started = first
        .service
        .start_connection(&first.actor)
        .await
        .unwrap_or_else(|error| panic!("start: {error}"));
    let state = state_of(&started.authorization_url);

    // Outra loja e outro usuário, sobre o mesmo repositório.
    let (identity, stranger) =
        fake_identity::identity(TenantId(Uuid::new_v4()), Role::Administrator);
    let foreign = CarrierService::new(
        identity,
        first.carrier.repository.clone(),
        Some(first.carrier.gateway.clone()),
        Some(first.carrier.gateway.clone()),
        first.clock.clone(),
    );
    let invalid = Err(ShippingApplicationError::CarrierAuthorizationInvalid);
    assert_eq!(
        foreign.complete_connection(&stranger, "code", &state).await,
        invalid
    );
    *locked(&first.clock.0) = NOW + 600;
    assert_eq!(
        first
            .service
            .complete_connection(&first.actor, "code", &state)
            .await,
        invalid
    );
    assert!(locked(&first.carrier.repository.connections).is_empty());
}

#[tokio::test]
async fn a_refused_code_connects_nothing_and_spends_the_authorization() {
    for (error, expected) in [
        (
            CarrierGatewayError::Rejected,
            ShippingApplicationError::CarrierAuthorizationInvalid,
        ),
        (
            CarrierGatewayError::Unavailable,
            ShippingApplicationError::CarrierUnavailable,
        ),
        // Credencial da plataforma recusada: não é erro de quem está conectando.
        (
            CarrierGatewayError::Unauthorized,
            ShippingApplicationError::CarrierUnavailable,
        ),
    ] {
        let admin = admin(Role::Administrator);
        let Admin { service, actor, .. } = &admin;
        *locked(&admin.carrier.gateway.exchange) = Err(error);
        let started = service
            .start_connection(actor)
            .await
            .unwrap_or_else(|error| panic!("start: {error}"));
        let state = state_of(&started.authorization_url);
        assert_eq!(
            service.complete_connection(actor, "code", &state).await,
            Err(expected)
        );
        assert!(locked(&admin.carrier.repository.connections).is_empty());
        assert_eq!(
            service.complete_connection(actor, "code", &state).await,
            Err(ShippingApplicationError::CarrierAuthorizationInvalid)
        );
    }
}

#[tokio::test]
async fn without_platform_credentials_nothing_can_be_connected() {
    let tenant = TenantId(Uuid::new_v4());
    let (identity, actor) = fake_identity::identity(tenant, Role::Administrator);
    let service = CarrierService::new(
        identity,
        Arc::new(FakeRepository::default()),
        None,
        None,
        Arc::new(FixedClock(Mutex::new(NOW))),
    );
    let status = service.status(&actor).await;
    assert_eq!(status.map(|status| status.available), Ok(false));
    let missing = ShippingApplicationError::CarrierNotConfigured;
    assert_eq!(
        service.start_connection(&actor).await.map(|_| ()),
        Err(missing)
    );
    assert_eq!(
        service
            .complete_connection(&actor, "code", &"0".repeat(64))
            .await,
        Err(missing)
    );
    assert_eq!(service.connect_token(&actor, TOKEN).await, Err(missing));
}

#[tokio::test]
async fn a_refused_token_marks_the_connection_and_stops_the_calls() {
    let tenant = TenantId(Uuid::new_v4());
    let carrier = FakeCarrier::connected(tenant);
    let quoter = super::CarrierQuoter::new(
        carrier.repository.clone(),
        carrier.gateway.clone(),
        carrier.packages.clone(),
        Arc::new(FixedClock(Mutex::new(NOW))),
    );
    let destination =
        PostalCode::parse("01310100").unwrap_or_else(|error| panic!("postal code: {error}"));
    let items = [crate::shipping::application::CartQuoteItem {
        variant_id: VARIANT,
        quantity: 1,
    }];
    carrier.gateway.fail(CarrierGatewayError::Unauthorized);
    for _ in 0..2 {
        assert!(
            quoter
                .methods(tenant, &destination, &items)
                .await
                .is_empty()
        );
    }
    assert_eq!(carrier.gateway.rate_calls().len(), 1);
    let connection = carrier.repository.connection(tenant).await;
    assert_eq!(
        connection.map(|connection| connection.map(|connection| connection.rejected)),
        Ok(Some(true))
    );
    // Sem item não há o que perguntar.
    assert!(quoter.methods(tenant, &destination, &[]).await.is_empty());
}

#[tokio::test]
async fn a_pasted_token_connects_the_store_even_without_oauth() {
    let Admin {
        actor,
        carrier,
        clock,
        ..
    } = admin(Role::Administrator);
    let (identity, _) = fake_identity::identity(carrier.tenant, Role::Administrator);
    let service = CarrierService::new(
        identity,
        carrier.repository.clone(),
        Some(carrier.gateway.clone()),
        None,
        clock,
    );
    let status = service.status(&actor).await;
    assert_eq!(
        status.map(|status| (status.available, status.oauth_available)),
        Ok((true, false))
    );
    assert_eq!(
        service.start_connection(&actor).await.map(|_| ()),
        Err(ShippingApplicationError::CarrierNotConfigured)
    );
    // Copiar e colar costuma trazer espaços e quebra de linha.
    assert_eq!(
        service.connect_token(&actor, &format!(" {TOKEN}\n")).await,
        Ok(())
    );
    // O token é provado com uma cotação antes de ser guardado.
    assert_eq!(carrier.gateway.rate_calls().len(), 1);
    let stored = carrier.repository.active_connection(carrier.tenant).await;
    assert_eq!(
        stored.map(|stored| stored.map(|stored| stored.token)),
        Ok(Some(CarrierToken::new(TOKEN.to_owned())))
    );
}

#[tokio::test]
async fn a_token_that_cannot_quote_keeps_the_previous_connection() {
    let Admin {
        service,
        actor,
        carrier,
        ..
    } = admin(Role::Administrator);
    assert_eq!(service.connect_token(&actor, TOKEN).await, Ok(()));
    let connected = async || {
        carrier
            .repository
            .active_connection(carrier.tenant)
            .await
            .map(|stored| stored.map(|stored| stored.id))
    };
    let before = connected().await;
    assert!(matches!(before, Ok(Some(_))));

    let invalid = ShippingApplicationError::CarrierTokenInvalid;
    for malformed in ["", "  ", "two words", "acentuação", &"a".repeat(4_097)] {
        assert_eq!(
            service.connect_token(&actor, malformed).await,
            Err(invalid),
            "{malformed}"
        );
    }
    assert_eq!(carrier.gateway.rate_calls().len(), 1);

    let unavailable = ShippingApplicationError::CarrierUnavailable;
    for (answer, expected) in [
        (Err(CarrierGatewayError::Unauthorized), invalid),
        // O pedido é fixo e válido: outra recusa também é do token.
        (Err(CarrierGatewayError::Rejected), invalid),
        (Err(CarrierGatewayError::Unavailable), unavailable),
        // Sem nenhuma tarifa, nada prova que o token serve.
        (Ok(Vec::new()), unavailable),
    ] {
        *locked(&carrier.gateway.rates) = answer;
        assert_eq!(service.connect_token(&actor, TOKEN).await, Err(expected));
    }
    assert_eq!(connected().await, before);
}

fn settings(enabled: bool, origin: &str) -> CarrierSettings {
    CarrierSettings::new(enabled, Some(origin), None)
        .unwrap_or_else(|error| panic!("valid settings: {error}"))
}

#[tokio::test]
async fn an_unknown_origin_is_refused_when_it_would_be_used() {
    let Admin {
        service,
        actor,
        carrier,
        ..
    } = admin(Role::Administrator);
    let saved = |status: Result<super::CarrierStatus, _>| {
        status.map(|status| {
            status
                .settings
                .origin_postal_code
                .map(|origin| origin.as_str().to_owned())
        })
    };
    let origin = |value: &str| Ok(Some(value.to_owned()));
    let unknown = ShippingApplicationError::CarrierOriginNotFound;
    let wrong = settings(true, "50000999");

    // Sem conexão não há como perguntar; a conexão confere a origem já ativada.
    carrier.gateway.fail(CarrierGatewayError::UnknownOrigin);
    let status = service.replace_settings(&actor, wrong.clone()).await;
    assert_eq!(saved(status), origin("50000999"));
    assert!(carrier.gateway.rate_calls().is_empty());
    assert_eq!(service.connect_token(&actor, TOKEN).await, Err(unknown));
    assert_eq!(carrier.gateway.rate_calls()[0].origin, "50000999");
    assert!(locked(&carrier.repository.connections).is_empty());

    carrier.gateway.answer(vec![CarrierRate {
        name: "PAC".to_owned(),
        fee: Decimal::TEN,
        min_days: 1,
        max_days: 1,
    }]);
    let status = service
        .replace_settings(&actor, settings(true, "50030230"))
        .await;
    assert_eq!(saved(status), origin("50030230"));
    assert_eq!(service.connect_token(&actor, TOKEN).await, Ok(()));

    // Conectada, a recusa preserva a configuração anterior.
    carrier.gateway.fail(CarrierGatewayError::UnknownOrigin);
    let status = service.replace_settings(&actor, wrong.clone()).await;
    assert_eq!(saved(status), Err(unknown));
    assert_eq!(saved(service.status(&actor).await), origin("50030230"));
    // Desligada, a origem não é usada nem conferida.
    let asked = carrier.gateway.rate_calls().len();
    let status = service
        .replace_settings(&actor, settings(false, "50000999"))
        .await;
    assert_eq!(saved(status), origin("50000999"));
    assert_eq!(carrier.gateway.rate_calls().len(), asked);
}

#[tokio::test]
async fn a_carrier_failure_never_blocks_the_settings() {
    for (error, rejected) in [
        (CarrierGatewayError::Unavailable, false),
        (CarrierGatewayError::Rejected, false),
        (CarrierGatewayError::Unauthorized, true),
    ] {
        let Admin {
            service,
            actor,
            carrier,
            ..
        } = admin(Role::Administrator);
        assert_eq!(service.connect_token(&actor, TOKEN).await, Ok(()));
        carrier.gateway.fail(error);
        let status = service
            .replace_settings(&actor, settings(true, "50030230"))
            .await
            .unwrap_or_else(|error| panic!("settings: {error}"));
        assert!(status.settings.enabled);
        assert_eq!(
            status.connection.map(|connection| connection.rejected),
            Some(rejected)
        );
    }
}

#[test]
fn the_token_is_never_shown_by_debug() {
    let token = CarrierToken::new(TOKEN.to_owned());
    assert!(!format!("{token:?}").contains(TOKEN));
}
