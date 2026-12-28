# Tasks: Frete e estimativa de entrega (Parte 2 — Ciclo 6)

**Input**: Design documents from `specs/007-shipping-quotes/`
**Prerequisites**: plan.md, spec.md, research.md, data-model.md, contracts/shipping-api.md, quickstart.md

**Tests**: obrigatórios. O projeto exige TDD (AGENTS.md, constituição III): cada tarefa de teste é escrita e executada **antes** da implementação correspondente e precisa falhar pelo motivo esperado. Testes ficam em `tests/` (unitários em `tests/unit/` via `#[cfg(test)] #[path = "..."] mod tests;` no fonte; integração em `tests/integration/`, com alvo registrado em `Cargo.toml`).

**Organization**: por user story (spec.md). US1 (configuração) e US2 (cotação) são P1; US2 usa as regras de US1 nos testes de integração; US3 (persistência/revalidação) depende de US2.

## Format: `[ID] [P?] [Story] Description`

- **[P]**: pode rodar em paralelo (arquivos diferentes, sem dependência pendente)
- **[Story]**: US1…US3 da spec

---

## Phase 1: Setup

- [X] T001 Conferir o estado: branch `feat/parte-2-ciclo-6-frete`, árvore limpa exceto `specs/007-shipping-quotes/` e `.specify/feature.json`, PostgreSQL local acessível (`docker compose up -d postgres`); rodar `cargo test --locked --test cart_api --test migrations --test architecture_boundaries --test rate_limit_api` como linha de base e, se algo falhar antes de qualquer mudança, registrar em `specs/007-shipping-quotes/decisoes-autonomas.md`
- [X] T002 Registrar em `Cargo.toml` o alvo `[[test]]` `shipping_api` (`tests/integration/shipping_api.rs`), criando o arquivo com o helper de setup usado pelos testes existentes (ex.: `tests/integration/cart_api.rs`), sem testes ainda

---

## Phase 2: Foundational (bloqueia todas as stories)

### Schema (data-model.md)

- [X] T003 Escrever testes de migration (falham antes) em `tests/integration/migrations.rs`: `shipping_settings.preparation_days` recusa −1 e 31; `shipping_settings.version` recusa 0; `shipping_settings.updated_by_user_id` exige usuário existente; `shipping_regions.postal_code_start`/`shipping_regions.postal_code_end` recusam 7 dígitos e letras e recusam início > fim; `shipping_regions.name` é único por tenant (repetível em outro) e recusa vazio/espaço nas pontas; `shipping_regions.position` única por tenant; FK `(tenant_id, region_id)` de `shipping_methods.region_id` recusa região de outro tenant; `shipping_methods.position` 1..5; `shipping_methods.name` única por região; `shipping_methods.fee` e `shipping_methods.free_shipping_min_subtotal` recusam negativo; `shipping_methods.transit_min_days`/`shipping_methods.transit_max_days` recusam mín > máx e 61; apagar `shipping_settings` apaga regiões e modalidades; `shipping_quotes.cart_id` com FK `(tenant_id, cart_id)` recusa carrinho de outro tenant e apagar o carrinho apaga cotações e opções; `shipping_quotes.postal_code` 8 dígitos; `shipping_quotes.cart_fingerprint` exige 32 bytes; `shipping_quotes.expires_at` > `shipping_quotes.issued_at`; `shipping_quotes.subtotal_after_discount` ≥ 0; `shipping_quote_options.code` 1..5 e PK por cotação; `shipping_quote_options.fee` recusa valor > 0 com `shipping_quote_options.free_shipping_applied`; `shipping_quote_options.min_days` ≤ `shipping_quote_options.max_days`; `shipping_quote_options.earliest_date` ≤ `shipping_quote_options.latest_date`; apagar o tenant apaga tudo
- [X] T004 Criar `migrations/0042_shipping_rules_quotes.sql` conforme data-model.md, com `shipping_settings.tenant_id`, `shipping_settings.version`, `shipping_settings.preparation_days`, `shipping_settings.updated_at`, `shipping_settings.updated_by_user_id`; `shipping_regions.tenant_id`, `shipping_regions.id`, `shipping_regions.position`, `shipping_regions.name`, `shipping_regions.postal_code_start`, `shipping_regions.postal_code_end` e o índice de busca por CEP; `shipping_methods.tenant_id`, `shipping_methods.region_id`, `shipping_methods.position`, `shipping_methods.name`, `shipping_methods.fee`, `shipping_methods.free_shipping_min_subtotal`, `shipping_methods.transit_min_days`, `shipping_methods.transit_max_days`; `shipping_quotes.id`, `shipping_quotes.tenant_id`, `shipping_quotes.cart_id`, `shipping_quotes.postal_code`, `shipping_quotes.region_name`, `shipping_quotes.region_postal_code_start`, `shipping_quotes.region_postal_code_end`, `shipping_quotes.preparation_days`, `shipping_quotes.rules_version`, `shipping_quotes.timezone`, `shipping_quotes.utc_offset_minutes`, `shipping_quotes.subtotal_after_discount`, `shipping_quotes.cart_fingerprint`, `shipping_quotes.issued_at`, `shipping_quotes.expires_at` e o índice por carrinho; `shipping_quote_options.tenant_id`, `shipping_quote_options.quote_id`, `shipping_quote_options.code`, `shipping_quote_options.name`, `shipping_quote_options.configured_fee`, `shipping_quote_options.free_shipping_min_subtotal`, `shipping_quote_options.fee`, `shipping_quote_options.free_shipping_applied`, `shipping_quote_options.transit_min_days`, `shipping_quote_options.transit_max_days`, `shipping_quote_options.min_days`, `shipping_quote_options.max_days`, `shipping_quote_options.earliest_date`, `shipping_quote_options.latest_date`; fazer T003 passar

### Domínio de Shipping (research R3–R7)

- [X] T005 [P] Escrever testes de domínio (falham antes) em `tests/unit/shipping.rs`: `PostalCode::parse` aceita `01310-100`, `01310100` e com espaços nas pontas, recusa 7/9 dígitos, letras, hífen fora do lugar e vazio; validação de `ShippingMethodRule` e `ShippingRegionRule` cobrindo cada regra de data-model.md §Domínio (nome vazio/longo, tarifa negativa ou com 3 casas, trânsito mín > máx, 61 dias, 0 e 6 modalidades, nomes de modalidade repetidos, início > fim); `ShippingRules::validate` — 201 regiões, nomes de região repetidos, preparo 31, sobreposição com borda compartilhada (`…999999`/`…999999`) e com faixa contida → `Overlap` com os dois nomes; faixas adjacentes (`01999999`/`02000000`) e faixa de um CEP são válidas; configuração vazia é válida; `utc_offset_minutes` para todos os 16 fusos de `storefront::BRAZILIAN_TIMEZONES` (nenhum sem offset) e fallback para fuso desconhecido; conversão de dias para data civil (1970-01-01, 2024-02-29, 2026-12-31→2027-01-01)
- [X] T006 Criar `src/shipping.rs` (registrar `pub mod shipping;` em `src/lib.rs`, `#[cfg(test)] #[path = "../tests/unit/shipping.rs"] mod tests;`; tornar `pub` a constante `BRAZILIAN_TIMEZONES` em `src/storefront.rs`): `ShippingError` (`Validation { field }`, `Overlap { first, second }`), `PostalCode`, `ShippingMethodRule`, `ShippingRegionRule`, `ShippingRules` com `validate`, constantes de data-model.md §Domínio, `utc_offset_minutes`, `civil_date_from_days`; dinheiro em `Decimal` com duas casas e moeda BRL; sem SQLx/Axum; fazer T005 passar e rodar `cargo test --locked --lib shipping`

### Permissões (research R11)

- [X] T007 Escrever teste (falha antes) para `shipping.read`/`shipping.manage`: Owner e Administrator têm ambas, Auditor só `shipping.read`, demais papéis nenhuma — no teste unitário existente de `src/identity.rs` (`tests/unit/identity.rs`) e, se `tests/integration/team_management.rs` enumerar as permissões por papel, ali também
- [X] T008 Adicionar `Permission::ShippingRead`/`Permission::ShippingManage` em `src/identity.rs` e nas listas de papéis; atualizar as OpenAPI que enumeram permissões (se houver enumeração, ex.: `docs/openapi-admin-identity.yaml`); fazer T007 passar

**Checkpoint**: schema, domínio de validação e permissões prontos.

---

## Phase 3: User Story 1 — Lojista configura onde e por quanto entrega (P1) 🎯 MVP

**Goal**: `GET`/`PUT /api/v1/admin/shipping/settings` com validação, sobreposição recusada, versão e auditoria.

**Independent Test**: ver spec US1 e quickstart (linhas US1-*).

- [X] T009 [P] [US1] Escrever testes de aplicação (falham antes) em `tests/unit/shipping/application.rs` com fakes de `ShippingRulesRepository` e auditoria: `ShippingRulesService::replace` recusa regras inválidas sem chamar o repositório; conteúdo igual ao vigente não grava nem audita; conteúdo diferente grava, incrementa versão e audita com o ator; `get` sem configuração devolve `version 0` e listas vazias (data-model.md `shipping_settings.version`)
- [X] T010 [US1] Implementar em `src/shipping/application.rs` (com `#[path]` para `tests/unit/shipping/application.rs`) a porta `ShippingRulesRepository` (`current(tenant)`, `replace(tenant, rules, actor, now) -> version` atômico) e `ShippingRulesService` (`get`, `replace`), reutilizando o mecanismo de auditoria administrativa usado pelo Storefront; fazer T009 passar
- [X] T011 [US1] Escrever testes HTTP+PostgreSQL (falham antes) em `tests/integration/shipping_api.rs`: `PUT` válido (2 regiões, uma com 2 modalidades, frete grátis em uma) e `GET` iguais com CEPs normalizados e `code` "1"/"2"; `PUT` igual não muda `version`; cada caso inválido do quickstart → `422 validation_error` com a configuração anterior intacta; sobreposição → `422 shipping_regions_overlap` (corpo sem nomes de região); moeda ≠ BRL → `422`; corpo > 256 KiB → `413`; sem sessão `401`; papel sem permissão e Auditor no `PUT` `403`; Auditor no `GET` `200`; usuário da loja A não vê nem altera a loja B; 2 `PUT` concorrentes com conteúdos distintos → o `GET` final é exatamente um dos dois e `version` avançou 2
- [X] T012 [US1] Implementar `PgShippingRepository` (regras) em `src/shipping/infrastructure.rs`: `current` lê settings+regiões+modalidades ordenados por `shipping_regions.position`/`shipping_methods.position`; `replace` numa transação com `INSERT … ON CONFLICT DO NOTHING` + `SELECT … FOR UPDATE` em `shipping_settings`, compara com o vigente, apaga e reinsere regiões/modalidades, incrementa `shipping_settings.version`, grava `shipping_settings.updated_at`/`shipping_settings.updated_by_user_id`
- [X] T013 [US1] Criar `src/presentation/shipping.rs` (registrar em `src/presentation.rs` e no router) com as rotas Admin, DTOs de contrato (contracts/shipping-api.md §Admin), extração de usuário/tenant/permissão como nas rotas Admin existentes, limite de corpo 256 KiB e mapeamento de `ShippingError` para `422 validation_error`/`422 shipping_regions_overlap` com `ApiError::refined` (ADR-016; mensagens estáticas, nomes das regiões sobrepostas só em `tracing`); compor `ShippingRulesService` em `src/bootstrap.rs`; fazer T011 passar
- [X] T014 [P] [US1] Criar `docs/openapi-admin-shipping.yaml` (rotas, esquemas, erros, permissões) e validar com `python scripts/validate-openapi.py`

**Checkpoint**: US1 funcional e testada de forma independente.

---

## Phase 4: User Story 2 — Visitante cota o frete do carrinho (P1)

**Goal**: `POST /api/v1/public/stores/{store_slug}/cart/shipping-quote` com tarifa, frete grátis, janela em datas e validade, persistindo a cotação.

**Independent Test**: ver spec US2 e quickstart (linhas US2-*).

- [X] T015 [P] [US2] Escrever testes de domínio (falham antes) em `tests/unit/shipping.rs` para `compute_quote`: CEP nas bordas e vizinhos (fora), configuração vazia → `None`; frete grátis com subtotal 199.99/200.00/200.01 e mínimo 200.00 (data-model.md `shipping_quote_options.fee`, `shipping_quote_options.free_shipping_applied`), mínimo `0.00` sempre grátis, tarifa `0.00` sem mínimo; janela com preparo 0 + trânsito 0 → dia seguinte; preparo 2 + trânsito 2..4 → `min_days` 4, `max_days` 6 (data-model.md `shipping_quote_options.min_days`, `shipping_quote_options.max_days`); emissão 2026-12-31T02:30Z em `America/Sao_Paulo` e em `America/Noronha` (datas do quickstart), virada de mês e ano (data-model.md `shipping_quote_options.earliest_date`, `shipping_quote_options.latest_date`); `expires_at = issued_at + 1800` (data-model.md `shipping_quotes.expires_at`); modalidades em ordem com `code` "1".."n"; resultado idêntico para as mesmas entradas
- [X] T016 [US2] Implementar `compute_quote` e os tipos de cotação em `src/shipping.rs`; fazer T015 passar
- [X] T017 [P] [US2] Escrever teste (falha antes) em `tests/unit/sales.rs` para `cart_fingerprint_input`: independe da ordem das linhas, muda com quantidade, variante ou cupom; e em `tests/unit/sales/application.rs` que a impressão de `quote_basis` tem 32 bytes (data-model.md `shipping_quotes.cart_fingerprint`)
- [X] T018 [US2] Implementar `sales::cart_fingerprint_input(lines, coupon_code) -> String` em `src/sales.rs` (texto canônico de research R8, puro) e, em `src/sales/application.rs`, `CartService::quote_basis(slug, credential) -> sales::application::QuoteBasis` (tipo próprio de Sales; a impressão é `credentials::token_hash(&cart_fingerprint_input(...))`) (reaproveita `open` e o cálculo do resumo; devolve `tenant_id`, `cart_id`, `customer_id`, impressão, `total` do resumo como subtotal após cupom e se há linha `purchasable`; sem renovar expiração nem mudar comportamento existente); fazer T017 passar e manter `cargo test --locked --test cart_api` verde
- [X] T019 [P] [US2] Escrever testes de aplicação (falham antes) em `tests/unit/shipping/application.rs` com fakes de `CartQuoteSource`, `StoreTimezoneReader`, `ConsumerPostalCodeReader`, `ShippingRulesRepository`, `ShippingQuoteRepository` e relógio fixo: CEP inválido → `Validation` sem ler regras; ambos/nenhum destino → `Validation`; `address_id` sem bearer → `Unauthenticated`; endereço alheio → `NotFound`; carrinho sem linha comprável → `CartNotQuotable`; CEP fora → `NotAvailable` sem persistir; sucesso persiste exatamente uma cotação com snapshot completo (região, faixa, versão, fuso, offset, subtotal, impressão) e devolve as opções; erros de carrinho (`NotFound`, `Unauthenticated`, `Storage`) propagados
- [X] T020 [US2] Implementar em `src/shipping/application.rs` as portas `CartQuoteSource`, `StoreTimezoneReader`, `ConsumerPostalCodeReader`, `ShippingQuoteRepository` (`insert`, `find(tenant, cart_id, quote_id)`; sem atualização) e `ShippingQuoteService::quote(slug, credential, destination)`; fazer T019 passar
- [X] T021 [US2] Implementar os adapters: `impl StoreTimezoneReader for PgStorefrontRepository` em `src/storefront/infrastructure.rs` (lê `storefront_settings.timezone` do próprio contexto; sem configuração → `storefront::DEFAULT_TIMEZONE`); em `src/shipping/infrastructure.rs`, `SalesCartQuoteSource` (envolve `sales::application::CartService::quote_basis` e converte `sales::application::QuoteBasis` no `CartQuoteBasis` da porta de Shipping; erros de carrinho mapeados para os erros de Shipping) e `ConsumerPostalCodeAdapter` (envolve o serviço de aplicação de Consumers: autentica o bearer na loja e lê o endereço do próprio consumidor); `PgShippingRepository::insert`/`find` de cotação + opções numa transação curta (data-model.md `shipping_quotes.*`, `shipping_quote_options.*`)
- [X] T022 [US2] Escrever testes HTTP+PostgreSQL (falham antes) em `tests/integration/shipping_api.rs` cobrindo cada linha US2-* do quickstart: bordas/vizinhos, CEP com e sem hífen, CEP inválido, dois destinos, loja sem regras, carrinho vazio e só indisponível (`422 cart_not_quotable`), frete grátis 199.99/200.00 com cupom aplicado no carrinho (subtotal após cupom), datas no fuso configurado da loja (alterar o fuso da loja via Admin para `America/Noronha` e conferir), `address_id` próprio/alheio/sem `Authorization`, campos de preço/tarifa no corpo ignorados, carrinho de outra loja `404`, loja fechada `404`, resposta com `Cache-Control: no-store`, `estimate_only: true` e sem faixas/versão/impressão; para controlar o instante, usar o relógio injetável já usado pelos testes de integração (se não existir, validar as datas relativas ao `issued_at` devolvido)
- [X] T023 [US2] Adicionar a rota pública em `src/presentation/shipping.rs` (extração `X-Cart-Token`/`Authorization` igual a `src/presentation/cart.rs`, corpo 16 KiB, `201`, `no-store`, mapeamento `422 cart_not_quotable`/`422 shipping_not_available`, log com CEP truncado a 5 dígitos e sem token/bearer); compor `ShippingQuoteService` e adapters em `src/bootstrap.rs`; fazer T022 passar
- [X] T024 [US2] Escrever teste (falha antes) em `tests/integration/rate_limit_api.rs` para a cota `shipping_quote` (`POST …/cart/shipping-quote` acima do limite → `429`; outras rotas do carrinho não consomem a cota) e implementar em `src/presentation/rate_limit.rs` (`cart_operation`)
- [X] T025 [P] [US2] Atualizar `docs/openapi-public-storefront.yaml` com a rota de cotação, esquemas (`ShippingQuote`, `ShippingQuoteOption`), corpo `oneOf` (`postal_code` | `address_id`), cabeçalhos e erros de contracts/shipping-api.md §Público; validar com `python scripts/validate-openapi.py`

**Checkpoint**: US1 e US2 funcionais; o gate público do ciclo está atendido.

---

## Phase 5: User Story 3 — Cotação guardada e revalidada no checkout (P2)

**Goal**: snapshot imutável e operação interna `revalidate` para o Ciclo 7.

**Independent Test**: ver spec US3 e quickstart (linhas US3-*).

- [X] T026 [P] [US3] Escrever testes de domínio (falham antes) em `tests/unit/shipping.rs` para `revalidation_reason`: nada mudou → nenhum; `now == expires_at` → `Expired`; CEP diferente → `PostalCodeChanged`; impressão ou subtotal diferente → `CartChanged`; versão diferente → `RulesChanged`; vários ao mesmo tempo → o de maior prioridade (research R7, data-model.md `shipping_quotes.rules_version`)
- [X] T027 [US3] Implementar `RevalidationReason` e `revalidation_reason` em `src/shipping.rs`; fazer T026 passar
- [X] T028 [P] [US3] Escrever testes de aplicação (falham antes) em `tests/unit/shipping/application.rs` para `ShippingQuoteService::revalidate`: `Current` sem persistir; `Requoted` persiste nova cotação, informa `previous_quote_id`, `fee_changed`/`window_changed` e reencontra a modalidade pelo nome; modalidade removida → `option = None`; código inexistente na cotação original → `MethodUnavailable` com a cotação original e nada persistido; cotação de outro carrinho/tenant → `NotFound`; CEP agora fora → `NotAvailable`; carrinho sem linha comprável → `NotQuotable`; a cotação original nunca é alterada (fake registra só inserções)
- [X] T029 [US3] Implementar `ShippingQuoteService::revalidate(tenant_id, basis, postal_code, quote_id, method_code)` em `src/shipping/application.rs` conforme contracts/shipping-api.md §Interno, sem rota; fazer T028 passar
- [X] T030 [US3] Escrever testes PostgreSQL (falham antes) em `tests/integration/shipping_api.rs` chamando o serviço composto com repositório real e relógio controlado: cotação emitida pela rota pública, depois alteração da tarifa via `PUT` → `Requoted(RulesChanged)` com `fee_changed` e a cotação original lida do banco com os valores antigos; relógio em `expires_at` → `Requoted(Expired)`; item adicionado ao carrinho → `CartChanged`; CEP diferente → `PostalCodeChanged`; modalidade removida → `option = None`; cotação da loja A revalidada com tenant da loja B → `NotFound`; anonimização/remoção do carrinho apaga as cotações (cascata)
- [X] T031 [US3] Ajustar o que T030 revelar em `src/shipping/infrastructure.rs`/`src/shipping/application.rs`; fazer T030 passar

**Checkpoint**: todas as stories funcionais.

---

## Phase 6: Polish & Cross-Cutting

- [X] T032 Escrever teste de arquitetura (falha antes) em `tests/integration/architecture_boundaries.rs`: fontes de `shipping` não usam `FROM/JOIN/INTO/UPDATE` em `sales_`, `catalog_`, `storefront_`, `inventory_`, `promotions_`, `consumer_`, `customers`, nem `catalog::infrastructure`, `inventory::infrastructure`, `promotions::infrastructure`, `consumers::infrastructure`, `sales::infrastructure`, `storefront::infrastructure::Pg`, `identity::infrastructure`; nenhuma fonte contém `UPDATE shipping_quote`; fontes de `sales` não contêm `shipping_`; `src/shipping.rs` sem `sqlx`/`axum`; ajustar o código até passar
- [X] T033 [P] Escrever `docs/decisions/ADR-033-frete-e-estimativa-de-entrega.md` (contexto, decisões de FR-004 e research R1–R12: unidade de região, sobreposição recusada, modalidades e código, frete grátis após cupom, dias corridos a partir do dia seguinte, fuso da loja por offset fixo e a premissa de ausência de horário de verão, endereço não atendido, validade de 30 min, estimativa ≠ garantia, snapshot e revalidação, rate limit, privacidade, lacunas — sem limpeza de cotações, sem feriados, sem horário de corte; alternativas) e citá-lo em `docs/arquitetura_plano.md` §5.18
- [X] T034 [P] Atualizar `README.md` com o comando do novo teste (`cargo test --locked --test shipping_api`) e pré-requisitos
- [X] T035 Rodar os cenários de `specs/007-shipping-quotes/quickstart.md` e todos os gates do CI: `cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo check --locked`, `cargo test --locked`, `cargo audit`, `python scripts/validate-openapi.py`; corrigir falhas na mesma fatia
- [X] T036 Marcar `[x]` em P2-26..P2-30 de `docs/backend_parte_2_loja.md` somente depois de T035 passar

---

## Dependencies & Execution Order

- Setup (T001–T002) → Foundational (T003–T008) → US1 (T009–T014) → US2 (T015–T025) → US3 (T026–T031) → Polish (T032–T036).
- US2 depende da fundação; seus testes de integração usam a rota Admin de US1 para criar regras. US3 depende de US2 (cotação persistida).
- Dentro de cada story: teste → implementação (TDD); domínio → aplicação → infraestrutura → HTTP.

## Parallel Opportunities

- T005 com T003 (arquivos diferentes); T007 com T005.
- US1: T009 e T014 em paralelo com T011.
- US2: T015, T017, T019 e T025 em paralelo entre si.
- US3: T026 e T028 em paralelo.
- Polish: T033 e T034 em paralelo.

## Implementation Strategy

MVP = Setup + Foundational + US1 + US2 (gate do ciclo: loja fornece custo e estimativa por regras próprias). US3 completa P2-29 para o Ciclo 7. Cada checkpoint roda o teste focado da story antes de avançar.

## Phase 7: Convergence

- [X] T037 Ler na cotação e na revalidação apenas a região que contém o CEP (com versão e prazo de preparo), numa única consulta por `(tenant_id, postal_code_start, postal_code_end)`, em vez de carregar a configuração inteira; teste de aplicação e integração antes per plan: Performance Goals / data-model: índice de busca por CEP (partial)
