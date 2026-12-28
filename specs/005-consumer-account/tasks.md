# Tasks: Conta e perfil de consumidor (Parte 2 — Ciclo 4)

**Input**: Design documents from `specs/005-consumer-account/`
**Prerequisites**: plan.md, spec.md, research.md, data-model.md, contracts/consumer-account-api.md, quickstart.md

**Tests**: obrigatórios. O projeto exige TDD (AGENTS.md, constituição III): cada tarefa de teste é escrita e executada **antes** da implementação correspondente e precisa falhar pelo motivo esperado. Testes ficam em `tests/` (unitários em `tests/unit/` via `#[cfg(test)] #[path = "..."] mod tests;` no fonte; integração em `tests/integration/`, com alvo registrado em `Cargo.toml`).

**Organization**: por user story (spec.md). US1 (conta e sessão) é pré-requisito de US2 e US3.

## Format: `[ID] [P?] [Story] Description`

- **[P]**: pode rodar em paralelo (arquivos diferentes, sem dependência pendente)
- **[Story]**: US1…US3 da spec

---

## Phase 1: Setup

- [X] T001 Conferir o estado: branch `feat/parte-2-ciclo-4-conta-consumidor`, árvore limpa exceto `specs/005-consumer-account/`, PostgreSQL e MailCatcher locais acessíveis (`docker compose up -d postgres mailcatcher`); rodar `cargo test --locked --test customer_api --test password_reset_api --test rate_limit_api` como linha de base e, se algo falhar antes de qualquer mudança, registrar em `specs/005-consumer-account/decisoes-autonomas.md`

---

## Phase 2: Foundational (bloqueia todas as stories)

### Primitivas de credencial (research R2)

- [X] T002 [P] Escrever testes (falham antes) em `tests/unit/credentials.rs`: `hash_password` gera PHC Argon2id verificável por `verify_password`; senha errada não verifica; `validate_password` recusa < 12 e > 1024 bytes; `dummy_password_hash` é PHC válido; `random_token_hex` tem 64 hex e dois valores diferem; `token_hash` tem 32 bytes e é determinístico
- [X] T003 Criar `src/credentials.rs` (registrar em `src/lib.rs`, com `#[cfg(test)] #[path = "../tests/unit/credentials.rs"] mod tests;`) movendo a lógica de `src/identity/application.rs` (`hash_password`, `verify_password`, `dummy_password_hash`, `validate_password`) e de `src/identity/recovery.rs`/`session_refresh.rs`/`team.rs` (geração de token e SHA-256) sem alterar parâmetros; `identity` passa a chamar `credentials`; fazer T002 passar e rodar `cargo test --locked --lib identity` e `cargo test --locked --test password_reset_api --test session_refresh_api --test team_management` sem regressão

### Schema (data-model.md)

- [X] T004 Escrever testes de migration (falham antes) em `tests/integration/migrations.rs`: `consumer_accounts_*` — e-mail único por `(tenant_id, lower(email))` e repetível em outro tenant (data-model.md `consumer_accounts.email`), FK composta recusa `customer_id` de outro tenant (`consumer_accounts.customer_id`), `UNIQUE (tenant_id, customer_id)`, `password_hash` obrigatório (`consumer_accounts.password_hash`); `consumer_sessions.token_hash` exige 32 bytes e é único, FK composta para a conta (`consumer_sessions.account_id`), `consumer_sessions.expires_at` obrigatório; `consumer_password_reset_tokens.token_hash` 32 bytes único, `consumer_password_reset_tokens.expires_at` obrigatório; apagar a conta apaga sessões e tokens; apagar o tenant apaga contas; nenhuma coluna/FK das três tabelas referencia `users`, `memberships`, `auth_sessions` ou tabelas de papéis/permissões (consulta ao `information_schema`/`pg_constraint`); `customers_addresses.recipient_name`, `customers_addresses.number`, `customers_addresses.district` aceitam NULL e recusam vazio/acima do limite; `customers_addresses.is_default` padrão `false` e índice `customers_addresses_one_default` recusa dois padrões no mesmo cliente
- [X] T005 Criar `migrations/0040_consumer_accounts.sql` conforme data-model.md, com os campos e restrições de `consumer_accounts.id`, `consumer_accounts.tenant_id`, `consumer_accounts.customer_id`, `consumer_accounts.email`, `consumer_accounts.password_hash`, `consumer_accounts.created_at`, `consumer_accounts.updated_at`; `consumer_sessions.id`, `consumer_sessions.tenant_id`, `consumer_sessions.account_id`, `consumer_sessions.token_hash`, `consumer_sessions.expires_at`, `consumer_sessions.revoked_at`, `consumer_sessions.created_at`; `consumer_password_reset_tokens.id`, `consumer_password_reset_tokens.tenant_id`, `consumer_password_reset_tokens.account_id`, `consumer_password_reset_tokens.token_hash`, `consumer_password_reset_tokens.expires_at`, `consumer_password_reset_tokens.used_at`, `consumer_password_reset_tokens.created_at`; e as colunas `customers_addresses.recipient_name`, `customers_addresses.number`, `customers_addresses.district`, `customers_addresses.is_default` com o índice `customers_addresses_one_default`; fazer T004 passar

### Domínio do consumidor

- [X] T006 [P] Escrever testes de domínio (falham antes) em `tests/unit/consumers.rs`: `ConsumerEmail` normaliza (aparado, minúsculo) e recusa vazio, sem `@`, `@` nas pontas e > 254 (data-model.md `consumer_accounts.email`); nome de registro aparado 1–160, recusa controle; `Debug` de `SessionToken` não mostra o valor
- [X] T007 Implementar `src/consumers.rs` (registrar `pub mod consumers;` em `src/lib.rs`, `#[path]` para `tests/unit/consumers.rs`): `ConsumerAccountId`, `ConsumerSessionId`, `ConsumerEmail` (data-model.md `consumer_accounts.email`: normalizado, ≤ 254, com `@`), `RegistrationName`, `SessionToken` (redigido), `ConsumerError`; sem SQLx/Axum; fazer T006 passar

### Endereço de entrega no Customers (research R6)

- [X] T008 [P] Escrever testes de domínio (falham antes) em `tests/unit/customers.rs`: `CustomerAddress::delivery` exige destinatário 1–120 (data-model.md `customers_addresses.recipient_name`), número 1–20 (`customers_addresses.number`), bairro 1–120 (`customers_addresses.district`), rótulo 1–40, logradouro 1–200, cidade 1–120, complemento opcional ≤ 200; CEP aceita `01310100` e `01310-100` e grava `01310100`, recusa 7/9 dígitos e letras; UF só entre as 27 siglas (recusa `XX`, `sp` é normalizado para `SP`); país sempre `BR`; `CustomerAddress::new` (admin) continua aceitando os campos novos ausentes
- [X] T009 Estender `src/customers.rs`: campos data-model.md `customers_addresses.recipient_name` (1–120), `customers_addresses.number` (1–20), `customers_addresses.district` (1–120) e `customers_addresses.is_default` em `CustomerAddress` e construtor `delivery` (CEP de 8 dígitos, UF entre as 27, país `BR`); atualizar chamadas existentes; fazer T008 passar e rodar `cargo test --locked --lib customers`

### Contrato administrativo de clientes (FR-016, FR-027, D5)

- [X] T010 Escrever testes (falham antes) em `tests/integration/customer_api.rs`: `POST`/`PUT`/`GET` de cliente aceitam e devolvem `recipient_name`, `number`, `district`, `is_default` (data-model.md `customers_addresses.is_default`); dois `is_default: true` na mesma requisição → `422`; omitir os campos novos continua funcionando (compatibilidade)
- [X] T011 Implementar em `src/customers/application.rs` (`NewAddress` com campos novos; validação de no máximo um padrão no create/update admin), `src/customers/infrastructure.rs` (`insert_addresses`, `parse_address` e `load_customer` com as colunas novas) e `src/presentation/customers.rs` (DTOs); fazer T010 passar

**Checkpoint**: credenciais, schema e domínio prontos; contrato admin compatível.

---

## Phase 3: User Story 1 — Consumidor cria conta e entra na loja (P1) 🎯 MVP

**Goal**: registro com cliente do CRM, login sem enumeração, sessão bearer por loja, logout, `GET /account`, limites de tentativa.

**Independent Test**: quickstart, linhas "Registrar…" até "Loja fechada" e "Rajada de login".

### Tests (escrever primeiro, ver falhar)

- [X] T012 [P] [US1] Escrever testes de aplicação com fakes em `tests/unit/consumers/application.rs`: loja não resolvida → `NotFound` em todas as operações; registro valida nome/e-mail/senha antes de chamar o repositório e passa hash Argon2id (não a senha); e-mail repetido → `EmailAlreadyRegistered`; login com conta inexistente executa verificação contra o hash fictício e devolve o mesmo erro (`InvalidCredentials`) que senha errada; senha vazia ou > 1024 bytes → `InvalidCredentials` sem hash; `authenticate` com token de sessão de outro tenant, expirada ou revogada → `Unauthenticated`; logout revoga a sessão corrente; sessão emitida tem 64 hex e expira em 30 dias (data-model.md `consumer_sessions.expires_at`)
- [X] T013 [P] [US1] Escrever testes HTTP em `tests/integration/consumer_account_api.rs` (novo; registrar `[[test]] name = "consumer_account_api"` em `Cargo.toml`): registro `201` com `account` e `session` e cliente visível em `GET /api/v1/customers/{id}` com nome e e-mail; e-mail com maiúsculas diferentes → `409 email_already_registered` e nenhum cliente extra no CRM; registro com e-mail já usado por cliente do CRM sem conta → `201`, novo cliente sem contato de e-mail, cliente original intacto (D3); login `200`; conta inexistente e senha errada → corpos e status idênticos `401`; `GET /account` `200`; logout `204` e reuso `401`; token do consumidor em `GET /api/v1/identity` e `GET /api/v1/customers` → `401`; JWT admin em `GET /account` → `401`; token da loja A com slug da loja B → `401`; login com credenciais da loja A na loja B → `401`; mesmo e-mail registrável na loja B; loja fechada/inexistente → `404` idêntico ao do catálogo público, inclusive com token válido emitido antes de fechar a loja; sessão expirada (ajustar `expires_at` no banco de teste) → `401`; `Cache-Control: no-store` nas respostas de conta; nenhum corpo de resposta contém `password_hash`, `customer_id` nem `tenant_id`
- [X] T014 [P] [US1] Escrever teste de concorrência em `tests/integration/consumer_account_api.rs`: 8 registros simultâneos com o mesmo e-mail na mesma loja → exatamente um `201`, demais `409`, exatamente uma conta e um cliente do CRM criados (SC-006)
- [X] T015 [P] [US1] Escrever testes em `tests/integration/rate_limit_api.rs`: login do consumidor com o mesmo e-mail 11 vezes em um minuto → `429` com `Retry-After`; o mesmo e-mail em outra loja tem cota própria; registro e recuperação também limitados por e-mail; confirmação limitada por IP; corpo > 16 KiB → `413`
- [X] T016 [P] [US1] Escrever teste arquitetural em `tests/integration/architecture_boundaries.rs`: arquivos de `src/consumers*` não referenciam `identity::application`, `identity::team`, `Permission`, `Role`, nem SQL sobre as tabelas `users`, `memberships`, `auth_sessions`, `auth_refresh_tokens`, `customers`, `customers_contacts`, `customers_addresses` (casar padrões SQL como `FROM <tabela>`, `JOIN <tabela>`, `INTO <tabela>`, `UPDATE <tabela>`, para não confundir com o caminho Rust `crate::customers`, que `consumers::infrastructure` usa para o adapter de registro e o `CustomersService`); `src/identity*` não referencia `consumers`; `src/consumers.rs` não importa `sqlx`/`axum`

### Implementation

- [X] T017 [US1] Implementar em `src/customers/infrastructure.rs` o adapter `pub(crate) create_customer_for_consumer_on_connection(tx, tenant, customer_id, name, email)` (valida pelo domínio `Customer::new`; contato de e-mail principal com `ON CONFLICT (tenant_id, lower(value)) WHERE contact_kind = 'email' DO NOTHING` — D3)
- [X] T018 [US1] Implementar `src/consumers/application.rs` (`#[path]` para `tests/unit/consumers/application.rs`): `ConsumerAccountService` com `register`, `login`, `authenticate`, `logout`, `account`; portas `ConsumerAccountRepository` e resolvedor de loja (reutilizar o `StorefrontResolver` por trait pequena, como `storefront::application::public`); `ConsumerPrincipal { tenant_id, account_id, customer_id, session_id, expires_at }`; Argon2 via `credentials` fora de transação; fazer T012 passar
- [X] T019 [US1] Implementar `src/consumers/infrastructure.rs`: `PgConsumerAccountRepository` com registro atômico (cliente CRM → conta → sessão; violação de `consumer_accounts_tenant_email_unique` → `EmailAlreadyRegistered` com rollback), criação/consulta/revogação de sessão por `token_hash` e `tenant_id` (data-model.md `consumer_sessions.token_hash`, `consumer_sessions.expires_at` = criação + 30 dias, `consumer_sessions.revoked_at`), gravação de data-model.md `consumer_accounts.password_hash` (PHC Argon2id) e `consumer_accounts.customer_id` (cliente criado na mesma transação), busca de conta por `(tenant_id, lower(email))` (data-model.md `consumer_accounts.email`)
- [X] T020 [US1] Implementar `src/presentation/consumer_account.rs` (registrar em `src/presentation.rs`): extractor do bearer do consumidor, rotas `POST /account/register`, `POST /account/login`, `POST /account/logout`, `GET /account` conforme `contracts/consumer-account-api.md`; erros refinados `409 email_already_registered`; injetar serviço no `AppState` em `src/bootstrap.rs`; fazer T013 e T014 passar
- [X] T021 [US1] Estender `src/presentation/rate_limit.rs` com casamento por segmentos das rotas `POST /api/v1/public/stores/{slug}/account/{register|login|password-reset|password-reset/confirm}`, operações `consumer_*` e hash de conta `"{secret}:consumer:{slug}:{email}"` (research R9); fazer T015 passar
- [X] T022 [US1] Fazer T016 passar (ajustar imports se necessário) e rodar `cargo test --locked --test consumer_account_api --test rate_limit_api --test architecture_boundaries --test migrations`

**Checkpoint**: US1 entregue e testável sozinha.

---

## Phase 4: User Story 2 — Consumidor mantém perfil e endereços (P2)

**Goal**: perfil (nome, telefone) e até 10 endereços de entrega no CRM, com padrão único, autorização pela sessão.

**Independent Test**: quickstart, linhas "Atualizar perfil…" até "Anonimizar…".

### Tests (escrever primeiro, ver falhar)

- [X] T023 [P] [US2] Escrever testes de aplicação do Customers com fakes em `tests/unit/customers/application.rs` (novo, `#[path]` em `src/customers/application.rs`): `update_consumer_profile` troca só o telefone principal (cria, altera, remove com `None`) sem tocar outros contatos (D6); `add_consumer_address` recusa o 11º com `AddressLimitReached`; primeiro endereço vira padrão (data-model.md `customers_addresses.is_default`); remover o padrão não promove outro; endereço de outro cliente → `NotFound`; cliente anonimizado → `NotFound`
- [X] T024 [P] [US2] Escrever testes de aplicação do consumidor em `tests/unit/consumers/application.rs`: operações de perfil e endereço usam o `customer_id` do `ConsumerPrincipal`, nunca um ID externo; sem sessão → `Unauthenticated`
- [X] T025 [P] [US2] Escrever testes HTTP em `tests/integration/consumer_account_api.rs`: `PUT /account/profile` reflete em `GET /account` e em `GET /api/v1/customers/{id}` (FR-027); nome vazio ou telefone > 50 → `422`; CRUD de endereços conforme contrato (`postal_code` `01310-100` volta `01310100`, `state`, `country_code: "BR"`); 11º → `409 address_limit_reached`; endereço de outra conta (mesma loja), de outra loja e `address_id` que não é UUID → `404` em `GET`/`PUT`/`DELETE`/`default`; `PUT …/default` idempotente; 10 marcações de padrão concorrentes em endereços diferentes → exatamente um `is_default` (SC-006); `PUT` administrativo do cliente recria endereços e o consumidor vê a lista nova (D5)
- [X] T026 [P] [US2] Escrever teste em `tests/integration/customer_api.rs`: anonimizar cliente com conta → sessão do consumidor `401`, login `401`, conta, sessões e tokens apagados, e o e-mail volta a ser registrável (research R7, D4)

### Implementation

- [X] T027 [US2] Implementar no `src/customers/application.rs` os casos de uso do consumidor (padrão único por cliente — data-model.md `customers_addresses.is_default`) (`consumer_profile`, `update_consumer_profile`, `add_consumer_address`, `update_consumer_address`, `remove_consumer_address`, `set_default_consumer_address`) e no `src/customers/infrastructure.rs` as consultas com `FOR UPDATE` no cliente, limite de 10 e troca de padrão na mesma transação; fazer T023 passar
- [X] T028 [US2] Implementar em `src/consumers/application.rs` a porta `CustomerProfilePort` e os casos de uso de perfil/endereços; em `src/consumers/infrastructure.rs` o adapter que delega ao `CustomersService`; fazer T024 passar
- [X] T029 [US2] Implementar rotas `PUT /account/profile`, `GET|POST /account/addresses`, `GET|PUT|DELETE /account/addresses/{address_id}`, `PUT /account/addresses/{address_id}/default` em `src/presentation/consumer_account.rs` (mapear `region`↔`state`; erro refinado `409 address_limit_reached`); fazer T025 passar
- [X] T030 [US2] Implementar `consumers::infrastructure::delete_account_for_customer_on_connection` e chamá-lo em `anonymize_customer` (`src/customers/infrastructure.rs`) na mesma transação; fazer T026 passar

**Checkpoint**: US1 e US2 funcionam.

---

## Phase 5: User Story 3 — Consumidor recupera o acesso (P3)

**Goal**: token de uso único de 1 h, sem enumeração, porta de notificação, SMTP só local, confirmação revoga sessões.

**Independent Test**: quickstart, linhas "Recuperação…" até "E-mail pelo MailCatcher".

### Tests (escrever primeiro, ver falhar)

- [X] T031 [P] [US3] Escrever testes com fakes em `tests/unit/consumers/recovery.rs`: sem entregador → `Unavailable` antes de consultar o repositório; conta existente e inexistente → mesmo resultado público; token gerado com 64 hex e hash de 32 bytes guardado com expiração de 1 h (data-model.md `consumer_password_reset_tokens.expires_at`); novo pedido invalida o pendente; falha de entrega remove o token; `Debug` da entrega redigido; confirmação com senha inválida → `Validation`; token inválido/usado/expirado/de outra loja → `Unauthenticated`
- [X] T032 [P] [US3] Escrever teste da função pura em `tests/unit/consumers/recovery/smtp.rs`: `consumer_password_reset_email(store_slug, token)` com assunto "Redefinição de senha da sua conta", corpo em português com slug, token em linha própria, validade de uma hora, uso único e orientação para ignorar
- [X] T033 [P] [US3] Escrever testes HTTP em `tests/integration/consumer_account_api.rs` com notificador de teste que captura tokens: `202` idênticos para conta existente e inexistente e token entregue só para a existente; confirmar → `204`, sessões antigas `401`, login com a nova senha `200`; reutilizar o token → `401`; token expirado (ajustar `expires_at` no banco de teste) → `401`; token da loja A com slug da loja B → `401`; sem notificador → `503` idêntico para existente e inexistente; captura de logs (`tracing` subscriber de teste) não contém token, hash hex nem senha em nenhum fluxo (SC-003)
- [X] T034 [P] [US3] Escrever teste `#[ignore = "requires TEST_DATABASE_URL, local MailCatcher, and app environment variables"]` `consumer_password_reset_flows_through_local_mailcatcher` em `tests/integration/consumer_account_api.rs`: pedido pela API, e-mail lido do MailCatcher com assunto e token, confirmação com esse token `204`

### Implementation

- [X] T035 [US3] Implementar `src/consumers/recovery.rs` (`ConsumerPasswordRecoveryService`, porta `ConsumerAccountNotifier`, `ResetDelivery` redigido) e no `src/consumers/infrastructure.rs` criação/invalidação/remoção/confirmação de token (`FOR UPDATE`, troca de hash, `used_at`, revogação de todas as sessões na mesma transação — data-model.md `consumer_password_reset_tokens.token_hash` (SHA-256, 32 bytes), `consumer_password_reset_tokens.expires_at` (criação + 1 hora), `consumer_password_reset_tokens.used_at`, `consumer_sessions.revoked_at`); fazer T031 passar
- [X] T036 [US3] Implementar `src/consumers/recovery/smtp.rs` (`SmtpConsumerAccountNotifier` com `LocalSmtpConfig`, `text/plain; charset=utf-8`, função pura do texto); construir no `src/bootstrap.rs` só quando `local_smtp` existir; fazer T032 passar
- [X] T037 [US3] Implementar rotas `POST /account/password-reset` (`202`/`503`, entrega em `tokio::spawn`, falha registrada sem e-mail nem token) e `POST /account/password-reset/confirm` (`204`/`401`/`422`) em `src/presentation/consumer_account.rs`; fazer T033 e T034 passar

**Checkpoint**: todas as stories funcionam.

---

## Phase 6: Polish & cross-cutting

- [X] T038 [P] Escrever `docs/decisions/ADR-031-identidade-e-conta-do-consumidor.md` (research R1–R12, decisões D1–D8, dados pessoais coletados — e-mail, nome, telefone, endereços —, minimização, retenção até anonimização/remoção do tenant, o que nunca é logado, enumeração aceita no registro, pedidos futuros copiam dados no checkout — FR-019, lacunas: verificação de e-mail, exclusão pelo consumidor, link de recuperação); atualizar status do `docs/decisions/ADR-009-clientes-administrativos.md` (alterado pelo ADR-031: campos de endereço, padrão, criação pelo registro, anonimização apaga a conta) e notas em `ADR-012`/`ADR-015` (novas operações de limite)
- [X] T039 [P] Atualizar `docs/openapi-public-storefront.yaml` (11 rotas, `consumerBearer`, schemas, exemplos, `429`/`413`/`503`) e `docs/openapi-admin-customers.yaml` (campos novos de endereço) conforme `contracts/consumer-account-api.md`; rodar `python scripts/validate-openapi.py`
- [X] T040 [P] Atualizar `docs/arquitetura_plano.md` (§5.1 e §5.14 citam o ADR-031 e o contexto `consumers`), `README.md` (comandos dos testes novos, incluindo o `--ignored` do MailCatcher) e `.github/workflows/ci.yml` (passo `cargo test --locked --test consumer_account_api consumer_password_reset_flows_through_local_mailcatcher -- --ignored` junto aos demais `--ignored`)
- [X] T041 Rodar todos os gates: `cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo check --locked`, `cargo test --locked`, `cargo audit`, `python scripts/validate-openapi.py`, e os `--ignored` do workflow que dependem de PostgreSQL/MailCatcher locais; corrigir falhas
- [X] T042 Marcar `[x]` em P2-16..P2-20 de `docs/backend_parte_2_loja.md` somente depois de T041 passar

---

## Dependencies & Execution Order

- Phase 1 → Phase 2 (T002–T011) → US1 (T012–T022) → US2 (T023–T030) e US3 (T031–T037) → Polish (T038–T042).
- US2 e US3 dependem de US1 (sessão); são independentes entre si, mas ambas editam `src/presentation/consumer_account.rs` e `src/consumers/infrastructure.rs`: executar em sequência.
- Dentro de cada fase, testes antes da implementação; T003 antes de T018; T005 antes de T019; T009/T011 antes de T017 e T027; T017 antes de T019.

## Parallel Example: User Story 1

```text
T012 tests/unit/consumers/application.rs
T013 tests/integration/consumer_account_api.rs (HTTP)
T015 tests/integration/rate_limit_api.rs
T016 tests/integration/architecture_boundaries.rs
```

## Implementation Strategy

MVP = Phase 1 + 2 + US1 (registro, login, sessão isolados do painel). Depois US2 (perfil e endereços no CRM), US3 (recuperação) e Polish. Cada checkpoint roda os testes focados antes de seguir.

## Phase 7: Convergence

- [X] T043 Cobrir em `tests/integration/consumer_account_api.rs` confirmações concorrentes com o mesmo token de recuperação: exatamente uma `204`, as demais `401`, per SC-003 (partial)
- [X] T044 Assegurar em `tests/integration/consumer_account_api.rs` que o fluxo de falha de entrega registra o aviso sem token, hash, senha nem e-mail, per US3/AC6 e US3/AC7 (partial)
