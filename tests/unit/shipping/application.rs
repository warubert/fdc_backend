use super::{
    CartQuoteBasis, CartQuoteItem, CartQuoteSource, ConsumerPostalCodeReader, QuoteDestination,
    Revalidation, RulesChange, ShippingApplicationError, ShippingQuote, ShippingQuoteRepository,
    ShippingQuoteService, ShippingRulesRepository, ShippingRulesService, ShippingSettings,
    ShippingStorageError, StoreTimezoneReader,
};
use crate::{
    application::Clock,
    fake_identity,
    identity::{Role, TenantId, UserId},
    sales::application::CartCredential,
    shipping::{
        PostalCode, RevalidationReason, ShippingRules,
        carrier::CarrierRate,
        carrier_service::{
            CarrierGatewayError, CarrierQuoter,
            tests::{FakeCarrier, VARIANT},
        },
        tests as domain,
    },
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use std::sync::{Arc, Mutex, MutexGuard};
use uuid::Uuid;

const NOW: i64 = 1_798_470_000;

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|_| panic!("test double must not be poisoned"))
}

struct FixedClock(Mutex<i64>);

impl Clock for FixedClock {
    fn now_unix(&self) -> i64 {
        *locked(&self.0)
    }
}

/// Uma loja em memória; `writes` é também a trilha de auditoria (gravação e auditoria são uma
/// só operação do repositório).
#[derive(Default)]
struct FakeRules {
    settings: Mutex<ShippingSettings>,
    writes: Mutex<Vec<(TenantId, UserId, i64)>>,
    reads: Mutex<u32>,
    /// CEPs pelos quais a cotação pediu as regras.
    lookups: Mutex<Vec<String>>,
    failing: Mutex<bool>,
}

#[async_trait]
impl ShippingRulesRepository for FakeRules {
    async fn current(
        &self,
        _tenant_id: TenantId,
    ) -> Result<ShippingSettings, ShippingStorageError> {
        *locked(&self.reads) += 1;
        if *locked(&self.failing) {
            return Err(ShippingStorageError);
        }
        Ok(locked(&self.settings).clone())
    }

    async fn applicable(
        &self,
        tenant_id: TenantId,
        postal_code: &PostalCode,
    ) -> Result<ShippingSettings, ShippingStorageError> {
        locked(&self.lookups).push(postal_code.as_str().to_owned());
        let mut settings = self.current(tenant_id).await?;
        settings
            .rules
            .regions
            .retain(|region| region.contains(postal_code));
        Ok(settings)
    }

    async fn replace(
        &self,
        tenant_id: TenantId,
        actor: UserId,
        now_unix: i64,
        change: RulesChange,
    ) -> Result<ShippingSettings, ShippingStorageError> {
        let mut settings = locked(&self.settings);
        if let Some(rules) = change(&settings) {
            *settings = ShippingSettings {
                version: settings.version + 1,
                rules,
                updated_at: Some(now_unix),
                updated_by: Some(actor),
            };
            locked(&self.writes).push((tenant_id, actor, now_unix));
        }
        Ok(settings.clone())
    }
}

fn sample_rules(fee: &str) -> ShippingRules {
    domain::rules(
        2,
        vec![domain::region(
            "Capital",
            "01000000",
            "05999999",
            vec![
                domain::method("Padrão", fee, Some("200"), 2, 4),
                domain::method("Expressa", "35", None, 1, 1),
            ],
        )],
    )
}

#[tokio::test]
async fn settings_are_read_with_permission_and_start_empty() {
    let tenant = TenantId(Uuid::new_v4());
    let repository = Arc::new(FakeRules::default());
    let (identity, actor) = fake_identity::identity(tenant, Role::Auditor);
    let service = ShippingRulesService::new(
        identity,
        repository.clone(),
        Arc::new(FixedClock(Mutex::new(NOW))),
    );
    let settings = service.get(&actor).await;
    assert_eq!(settings, Ok(ShippingSettings::default()));
    assert_eq!(settings.map(|settings| settings.version), Ok(0));

    assert_eq!(
        service.replace(&actor, sample_rules("15")).await,
        Err(ShippingApplicationError::Forbidden)
    );
    assert_eq!(
        service.authorize_manage(&actor).await,
        Err(ShippingApplicationError::Forbidden)
    );
    assert!(locked(&repository.writes).is_empty());
}

#[tokio::test]
async fn roles_without_shipping_permission_cannot_read() {
    let tenant = TenantId(Uuid::new_v4());
    let (identity, actor) = fake_identity::identity(tenant, Role::CatalogManager);
    let service = ShippingRulesService::new(
        identity,
        Arc::new(FakeRules::default()),
        Arc::new(FixedClock(Mutex::new(NOW))),
    );
    assert_eq!(
        service.get(&actor).await,
        Err(ShippingApplicationError::Forbidden)
    );
}

#[tokio::test]
async fn only_an_effective_change_creates_a_version_and_is_audited() {
    let tenant = TenantId(Uuid::new_v4());
    let repository = Arc::new(FakeRules::default());
    let (identity, actor) = fake_identity::identity(tenant, Role::Administrator);
    let service = ShippingRulesService::new(
        identity,
        repository.clone(),
        Arc::new(FixedClock(Mutex::new(NOW))),
    );

    // Vazio sobre nada configurado não é mudança.
    let settings = service.replace(&actor, ShippingRules::default()).await;
    assert_eq!(settings.map(|settings| settings.version), Ok(0));
    assert!(locked(&repository.writes).is_empty());

    let first = service.replace(&actor, sample_rules("15")).await;
    assert_eq!(first.map(|settings| settings.version), Ok(1));
    let repeated = service.replace(&actor, sample_rules("15.00")).await;
    assert_eq!(repeated.map(|settings| settings.version), Ok(1));
    let changed = service.replace(&actor, sample_rules("16")).await;
    assert_eq!(changed.map(|settings| settings.version), Ok(2));

    let writes = locked(&repository.writes).clone();
    assert_eq!(writes, vec![(tenant, actor.user_id, NOW); 2]);
}

#[tokio::test]
async fn invalid_rules_never_reach_the_repository() {
    let tenant = TenantId(Uuid::new_v4());
    let repository = Arc::new(FakeRules::default());
    let (identity, actor) = fake_identity::identity(tenant, Role::Owner);
    let service = ShippingRulesService::new(
        identity,
        repository.clone(),
        Arc::new(FixedClock(Mutex::new(NOW))),
    );
    let region = domain::region(
        "Capital",
        "01000000",
        "05999999",
        vec![domain::method("Padrão", "1", None, 1, 1)],
    );
    let mut overlapping = region.clone();
    overlapping.name = "Outra".to_owned();
    let overlap = ShippingRules {
        preparation_days: 1,
        regions: vec![region, overlapping],
    };
    assert_eq!(
        service.replace(&actor, overlap).await,
        Err(ShippingApplicationError::RegionsOverlap)
    );
    let too_long = ShippingRules {
        preparation_days: 31,
        regions: Vec::new(),
    };
    assert_eq!(
        service.replace(&actor, too_long).await,
        Err(ShippingApplicationError::Validation)
    );
    assert!(locked(&repository.writes).is_empty());
    assert_eq!(*locked(&repository.reads), 0);
}

#[tokio::test]
async fn storage_failures_are_reported() {
    let tenant = TenantId(Uuid::new_v4());
    let repository = Arc::new(FakeRules::default());
    *locked(&repository.failing) = true;
    let (identity, actor) = fake_identity::identity(tenant, Role::Owner);
    let service =
        ShippingRulesService::new(identity, repository, Arc::new(FixedClock(Mutex::new(NOW))));
    assert_eq!(
        service.get(&actor).await,
        Err(ShippingApplicationError::Storage)
    );
}

const STORE: &str = "loja";
const BEARER: &str = "sessao";

/// Carrinho em memória: `basis` é o que Sales diria agora.
struct FakeCarts {
    basis: Mutex<Result<CartQuoteBasis, ShippingApplicationError>>,
}

#[async_trait]
impl CartQuoteSource for FakeCarts {
    async fn quote_basis(
        &self,
        _store_slug: &str,
        _credential: &CartCredential,
    ) -> Result<CartQuoteBasis, ShippingApplicationError> {
        locked(&self.basis).clone()
    }
}

struct FakeTimezone;

#[async_trait]
impl StoreTimezoneReader for FakeTimezone {
    async fn store_timezone(&self, _tenant_id: TenantId) -> Result<String, ShippingStorageError> {
        Ok("America/Sao_Paulo".to_owned())
    }
}

struct FakeAddresses(Uuid);

#[async_trait]
impl ConsumerPostalCodeReader for FakeAddresses {
    async fn postal_code(
        &self,
        _store_slug: &str,
        bearer: &str,
        address_id: Uuid,
    ) -> Result<String, ShippingApplicationError> {
        if bearer != BEARER {
            return Err(ShippingApplicationError::Unauthenticated);
        }
        (address_id == self.0)
            .then(|| "01310100".to_owned())
            .ok_or(ShippingApplicationError::NotFound)
    }
}

/// Só insere e lê, como a porta.
#[derive(Default)]
struct FakeQuotes {
    stored: Mutex<Vec<ShippingQuote>>,
}

#[async_trait]
impl ShippingQuoteRepository for FakeQuotes {
    async fn insert(&self, quote: &ShippingQuote) -> Result<(), ShippingStorageError> {
        locked(&self.stored).push(quote.clone());
        Ok(())
    }

    async fn find(
        &self,
        tenant_id: TenantId,
        cart_id: Uuid,
        quote_id: Uuid,
    ) -> Result<Option<ShippingQuote>, ShippingStorageError> {
        Ok(locked(&self.stored)
            .iter()
            .find(|quote| {
                quote.tenant_id == tenant_id && quote.cart_id == cart_id && quote.id == quote_id
            })
            .cloned())
    }
}

struct Quoting {
    tenant: TenantId,
    address: Uuid,
    carts: Arc<FakeCarts>,
    rules: Arc<FakeRules>,
    quotes: Arc<FakeQuotes>,
    clock: Arc<FixedClock>,
    service: ShippingQuoteService,
}

impl Quoting {
    fn new() -> Self {
        let tenant = TenantId(Uuid::new_v4());
        let address = Uuid::new_v4();
        let carts = Arc::new(FakeCarts {
            basis: Mutex::new(Ok(CartQuoteBasis {
                tenant_id: tenant,
                cart_id: Uuid::new_v4(),
                fingerprint: vec![1; 32],
                subtotal_after_discount: Decimal::new(5_000, 2),
                has_purchasable_line: true,
                items: vec![CartQuoteItem {
                    variant_id: VARIANT,
                    quantity: 2,
                }],
            })),
        });
        let rules = Arc::new(FakeRules::default());
        *locked(&rules.settings) = ShippingSettings {
            version: 3,
            rules: sample_rules("15"),
            updated_at: Some(NOW),
            updated_by: None,
        };
        let quotes = Arc::new(FakeQuotes::default());
        let clock = Arc::new(FixedClock(Mutex::new(NOW)));
        let service = ShippingQuoteService::new(
            carts.clone(),
            Arc::new(FakeTimezone),
            Arc::new(FakeAddresses(address)),
            rules.clone(),
            quotes.clone(),
            clock.clone(),
        );
        Self {
            tenant,
            address,
            carts,
            rules,
            quotes,
            clock,
            service,
        }
    }

    /// A mesma loja com o SuperFrete ligado, conectado e com medidas da variante.
    fn with_carrier() -> (Self, FakeCarrier) {
        let mut quoting = Self::new();
        let carrier = FakeCarrier::connected(quoting.tenant);
        quoting.service = quoting.service.with_carrier(CarrierQuoter::new(
            carrier.repository.clone(),
            carrier.gateway.clone(),
            carrier.packages.clone(),
            quoting.clock.clone(),
        ));
        (quoting, carrier)
    }

    fn basis(&self) -> CartQuoteBasis {
        locked(&self.carts.basis)
            .clone()
            .unwrap_or_else(|error| panic!("test basis: {error}"))
    }

    fn change_basis(&self, change: impl FnOnce(&mut CartQuoteBasis)) {
        let mut basis = self.basis();
        change(&mut basis);
        *locked(&self.carts.basis) = Ok(basis);
    }

    async fn quote(&self, postal_code: &str) -> Result<ShippingQuote, ShippingApplicationError> {
        self.service
            .quote(STORE, &guest(), by_postal_code(postal_code))
            .await
    }

    fn stored(&self) -> Vec<ShippingQuote> {
        locked(&self.quotes.stored).clone()
    }
}

fn guest() -> CartCredential {
    CartCredential::Guest(Some("a".repeat(64)))
}

fn consumer(bearer: &str) -> CartCredential {
    CartCredential::Consumer(Some(bearer.to_owned()))
}

fn by_postal_code(postal_code: &str) -> QuoteDestination {
    QuoteDestination {
        postal_code: Some(postal_code.to_owned()),
        address_id: None,
    }
}

fn by_address(address_id: Uuid) -> QuoteDestination {
    QuoteDestination {
        postal_code: None,
        address_id: Some(address_id),
    }
}

#[tokio::test]
async fn a_quote_is_persisted_once_with_its_whole_snapshot() {
    let quoting = Quoting::new();
    let quote = quoting
        .quote("01310-100")
        .await
        .unwrap_or_else(|error| panic!("quote: {error}"));
    assert_eq!(quoting.stored(), vec![quote.clone()]);
    assert_eq!(quote.tenant_id, quoting.tenant);
    assert_eq!(quote.cart_id, quoting.basis().cart_id);
    assert_eq!(quote.cart_fingerprint, vec![1; 32]);
    let snapshot = &quote.computation;
    assert_eq!(snapshot.postal_code.as_str(), "01310100");
    let region = snapshot
        .region
        .as_ref()
        .unwrap_or_else(|| panic!("a table quote has a region"));
    assert_eq!(region.name, "Capital");
    assert_eq!(region.postal_code_start.as_str(), "01000000");
    assert_eq!(region.postal_code_end.as_str(), "05999999");
    assert_eq!(snapshot.rules_version, 3);
    assert_eq!(snapshot.timezone, "America/Sao_Paulo");
    assert_eq!(snapshot.utc_offset_minutes, -180);
    assert_eq!(snapshot.subtotal_after_discount.to_string(), "50.00");
    assert_eq!(snapshot.issued_at, NOW);
    assert_eq!(snapshot.options.len(), 2);

    let again = quoting
        .quote("01310100")
        .await
        .unwrap_or_else(|error| panic!("quote: {error}"));
    assert_ne!(again.id, quote.id);
    assert_eq!(again.computation, quote.computation);
}

#[tokio::test]
async fn the_destination_is_a_postal_code_or_an_own_address() {
    let quoting = Quoting::new();
    for destination in [
        QuoteDestination::default(),
        QuoteDestination {
            postal_code: Some("01310100".to_owned()),
            address_id: Some(quoting.address),
        },
        by_postal_code("0131010"),
        by_postal_code("ABCDE-FGH"),
    ] {
        assert_eq!(
            quoting
                .service
                .quote(STORE, &consumer(BEARER), destination)
                .await,
            Err(ShippingApplicationError::Validation)
        );
    }
    assert_eq!(*locked(&quoting.rules.reads), 0);

    for credential in [guest(), CartCredential::Consumer(None)] {
        assert_eq!(
            quoting
                .service
                .quote(STORE, &credential, by_address(quoting.address))
                .await,
            Err(ShippingApplicationError::Unauthenticated)
        );
    }
    assert_eq!(
        quoting
            .service
            .quote(STORE, &consumer(BEARER), by_address(Uuid::new_v4()))
            .await,
        Err(ShippingApplicationError::NotFound)
    );
    assert!(quoting.stored().is_empty());
    let quote = quoting
        .service
        .quote(STORE, &consumer(BEARER), by_address(quoting.address))
        .await;
    assert_eq!(
        quote.map(|quote| quote.computation.postal_code.as_str().to_owned()),
        Ok("01310100".to_owned())
    );
}

#[tokio::test]
async fn refused_quotes_persist_nothing() {
    let quoting = Quoting::new();
    assert_eq!(
        quoting.quote("06000000").await,
        Err(ShippingApplicationError::NotAvailable)
    );
    quoting.change_basis(|basis| basis.has_purchasable_line = false);
    assert_eq!(
        quoting.quote("01310100").await,
        Err(ShippingApplicationError::CartNotQuotable)
    );
    for error in [
        ShippingApplicationError::NotFound,
        ShippingApplicationError::Unauthenticated,
        ShippingApplicationError::Storage,
    ] {
        *locked(&quoting.carts.basis) = Err(error);
        assert_eq!(quoting.quote("01310100").await, Err(error));
    }
    assert!(quoting.stored().is_empty());

    let quoting = Quoting::new();
    *locked(&quoting.rules.failing) = true;
    assert_eq!(
        quoting.quote("01310100").await,
        Err(ShippingApplicationError::Storage)
    );
    let quoting = Quoting::new();
    *locked(&quoting.rules.settings) = ShippingSettings::default();
    assert_eq!(
        quoting.quote("01310100").await,
        Err(ShippingApplicationError::NotAvailable)
    );
    assert!(quoting.stored().is_empty());
}

impl Quoting {
    async fn revalidate(
        &self,
        postal_code: &str,
        quote_id: Uuid,
        method_code: &str,
    ) -> Result<Revalidation, ShippingApplicationError> {
        self.service
            .revalidate(
                self.tenant,
                &self.basis(),
                postal_code,
                quote_id,
                method_code,
            )
            .await
    }

    fn replace_rules(&self, rules: ShippingRules) {
        let mut settings = locked(&self.rules.settings);
        settings.version += 1;
        settings.rules = rules;
    }

    async fn issued(&self) -> ShippingQuote {
        self.quote("01310100")
            .await
            .unwrap_or_else(|error| panic!("quote: {error}"))
    }
}

struct Requote {
    reason: RevalidationReason,
    quote: ShippingQuote,
    option: Option<String>,
    fee_changed: bool,
    window_changed: bool,
}

fn requoted(result: Result<Revalidation, ShippingApplicationError>, previous: Uuid) -> Requote {
    let Ok(Revalidation::Requoted {
        reason,
        previous_quote_id,
        quote,
        option,
        fee_changed,
        window_changed,
    }) = result
    else {
        panic!("a new quote was expected: {result:?}");
    };
    assert_eq!(previous_quote_id, previous);
    assert_ne!(quote.id, previous);
    Requote {
        reason,
        quote,
        option: option.map(|option| option.name),
        fee_changed,
        window_changed,
    }
}

#[tokio::test]
async fn an_unchanged_quote_stays_current_and_persists_nothing() {
    let quoting = Quoting::new();
    let issued = quoting.issued().await;
    *locked(&quoting.clock.0) = NOW + 1799;
    let result = quoting.revalidate("01310-100", issued.id, "2").await;
    assert_eq!(
        result,
        Ok(Revalidation::Current {
            option: issued.computation.options[1].clone(),
            quote: issued.clone(),
        })
    );
    assert_eq!(quoting.stored(), vec![issued]);
}

#[tokio::test]
async fn an_outdated_quote_is_recomputed_and_the_original_is_kept() {
    let quoting = Quoting::new();
    let issued = quoting.issued().await;

    *locked(&quoting.clock.0) = NOW + 1800;
    let expired = requoted(
        quoting.revalidate("01310100", issued.id, "1").await,
        issued.id,
    );
    assert_eq!(expired.reason, RevalidationReason::Expired);
    assert_eq!(expired.option.as_deref(), Some("Padrão"));
    assert!(!expired.fee_changed && !expired.window_changed);
    *locked(&quoting.clock.0) = NOW;

    quoting.replace_rules(domain::rules(
        3,
        vec![domain::region(
            "Capital",
            "01000000",
            "05999999",
            vec![
                // A modalidade escolhida muda de posição, tarifa e é reencontrada pelo nome.
                domain::method("Expressa", "35", None, 1, 1),
                domain::method("Padrão", "20", None, 2, 4),
            ],
        )],
    ));
    let changed = requoted(
        quoting.revalidate("01310100", issued.id, "1").await,
        issued.id,
    );
    assert_eq!(changed.reason, RevalidationReason::RulesChanged);
    assert_eq!(changed.option.as_deref(), Some("Padrão"));
    assert!(changed.fee_changed && changed.window_changed);
    assert_eq!(changed.quote.computation.options[1].code, 2);
    let express = requoted(
        quoting.revalidate("01310100", issued.id, "2").await,
        issued.id,
    );
    assert_eq!(express.option.as_deref(), Some("Expressa"));
    assert!(!express.fee_changed && express.window_changed);

    let moved = requoted(
        quoting.revalidate("02000000", issued.id, "1").await,
        issued.id,
    );
    assert_eq!(moved.reason, RevalidationReason::PostalCodeChanged);
    assert_eq!(moved.quote.computation.postal_code.as_str(), "02000000");

    quoting.change_basis(|basis| basis.fingerprint = vec![2; 32]);
    let cart = requoted(
        quoting.revalidate("01310100", issued.id, "1").await,
        issued.id,
    );
    assert_eq!(cart.reason, RevalidationReason::CartChanged);
    assert_eq!(cart.quote.cart_fingerprint, vec![2; 32]);

    let stored = quoting.stored();
    assert_eq!(stored.len(), 6);
    assert_eq!(stored[0], issued);
}

#[tokio::test]
async fn an_unavailable_method_is_reported_with_the_reference_quote() {
    let quoting = Quoting::new();
    let issued = quoting.issued().await;
    for code in ["3", "0", "", "x", "01"] {
        assert_eq!(
            quoting.revalidate("01310100", issued.id, code).await,
            Ok(Revalidation::MethodUnavailable {
                quote: issued.clone()
            }),
            "{code:?}"
        );
    }
    assert_eq!(quoting.stored().len(), 1);

    quoting.replace_rules(domain::rules(
        2,
        vec![domain::region(
            "Capital",
            "01000000",
            "05999999",
            vec![domain::method("Padrão", "15", None, 2, 4)],
        )],
    ));
    let removed = requoted(
        quoting.revalidate("01310100", issued.id, "2").await,
        issued.id,
    );
    assert_eq!(removed.option, None);
    assert_eq!(removed.quote.computation.options.len(), 1);
}

#[tokio::test]
async fn foreign_quotes_and_unservable_carts_are_refused() {
    let quoting = Quoting::new();
    let issued = quoting.issued().await;
    assert_eq!(
        quoting.revalidate("01310100", Uuid::new_v4(), "1").await,
        Ok(Revalidation::NotFound)
    );
    let basis = quoting.basis();
    for (tenant, cart_id) in [
        (TenantId(Uuid::new_v4()), basis.cart_id),
        (quoting.tenant, Uuid::new_v4()),
    ] {
        let mut foreign = basis.clone();
        foreign.tenant_id = tenant;
        foreign.cart_id = cart_id;
        assert_eq!(
            quoting
                .service
                .revalidate(tenant, &foreign, "01310100", issued.id, "1")
                .await,
            Ok(Revalidation::NotFound)
        );
    }
    // A base de outra loja não vale para o tenant informado.
    assert_eq!(
        quoting
            .service
            .revalidate(TenantId(Uuid::new_v4()), &basis, "01310100", issued.id, "1")
            .await,
        Ok(Revalidation::NotFound)
    );
    assert_eq!(
        quoting.revalidate("123", issued.id, "1").await,
        Err(ShippingApplicationError::Validation)
    );
    assert_eq!(
        quoting.revalidate("06000000", issued.id, "1").await,
        Ok(Revalidation::NotAvailable)
    );
    quoting.change_basis(|basis| basis.has_purchasable_line = false);
    assert_eq!(
        quoting.revalidate("01310100", issued.id, "1").await,
        Ok(Revalidation::NotQuotable)
    );
    assert_eq!(quoting.stored(), vec![issued]);
}

#[tokio::test]
async fn quoting_asks_only_for_the_rules_of_the_destination() {
    let quoting = Quoting::new();
    let issued = quoting.issued().await;
    *locked(&quoting.clock.0) = NOW + 1800;
    let result = quoting.revalidate("02000000", issued.id, "1").await;
    assert!(
        matches!(result, Ok(Revalidation::Requoted { .. })),
        "{result:?}"
    );
    assert_eq!(*locked(&quoting.rules.lookups), ["01310100", "02000000"]);
}

fn names(quote: &ShippingQuote) -> Vec<&str> {
    quote
        .computation
        .options
        .iter()
        .map(|option| option.name.as_str())
        .collect()
}

#[tokio::test]
async fn the_carrier_prices_the_cart_even_outside_the_regions() {
    let (quoting, carrier) = Quoting::with_carrier();
    for postal_code in ["01310100", "69900000"] {
        let quote = quoting
            .quote(postal_code)
            .await
            .unwrap_or_else(|error| panic!("quote: {error}"));
        assert_eq!(names(&quote), ["PAC", "SEDEX"]);
        assert_eq!(quote.computation.region, None);
        assert_eq!(quote.computation.rules_version, 3);
    }
    let calls = carrier.gateway.rate_calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].origin, "50000123");
    assert_eq!(calls[0].destination, "01310100");
    assert_eq!(calls[0].items.len(), 1);
    assert_eq!(calls[0].items[0].quantity, 2);
    assert_eq!(calls[0].items[0].dimensions.weight_grams, 300);
}

#[tokio::test]
async fn any_carrier_failure_falls_back_to_the_regions() {
    for (case, damage) in FakeCarrier::damages() {
        let (quoting, carrier) = Quoting::with_carrier();
        damage(&carrier);
        let quote = quoting
            .quote("01310100")
            .await
            .unwrap_or_else(|error| panic!("{case}: {error}"));
        assert_eq!(names(&quote), ["Padrão", "Expressa"], "{case}");
        assert!(quote.computation.region.is_some(), "{case}");
        // Sem tarifa em lugar nenhum, a recusa é a de sempre.
        assert_eq!(
            quoting.quote("69900000").await,
            Err(ShippingApplicationError::NotAvailable),
            "{case}"
        );
    }
}

#[tokio::test]
async fn a_current_carrier_quote_is_confirmed_without_asking_again() {
    let (quoting, carrier) = Quoting::with_carrier();
    let issued = quoting.issued().await;
    carrier.gateway.fail(CarrierGatewayError::Unavailable);
    assert_eq!(
        quoting.revalidate("01310100", issued.id, "1").await,
        Ok(Revalidation::Current {
            option: issued.computation.options[0].clone(),
            quote: issued.clone(),
        })
    );
    assert_eq!(carrier.gateway.rate_calls().len(), 1);
}

#[tokio::test]
async fn an_expired_carrier_quote_is_priced_again_by_the_carrier_or_the_regions() {
    let (quoting, carrier) = Quoting::with_carrier();
    let issued = quoting.issued().await;
    *locked(&quoting.clock.0) = NOW + 1800;
    carrier.gateway.answer(vec![CarrierRate {
        name: "PAC".to_owned(),
        fee: Decimal::new(2_000, 2),
        min_days: 5,
        max_days: 7,
    }]);
    let dearer = requoted(
        quoting.revalidate("01310100", issued.id, "1").await,
        issued.id,
    );
    assert_eq!(dearer.reason, RevalidationReason::Expired);
    assert_eq!(dearer.option.as_deref(), Some("PAC"));
    assert!(dearer.fee_changed);

    // Nunca se cobra a tarifa da tabela no lugar da escolhida: a escolha precisa ser refeita.
    carrier.gateway.fail(CarrierGatewayError::Unavailable);
    let table = requoted(
        quoting.revalidate("01310100", issued.id, "1").await,
        issued.id,
    );
    assert_eq!(table.option, None);
    assert_eq!(names(&table.quote), ["Padrão", "Expressa"]);
}
