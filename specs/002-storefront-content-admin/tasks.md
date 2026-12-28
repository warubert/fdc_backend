---

description: "Tarefas da Parte 2, Ciclo 1 — conteúdo e edição da vitrine"
---

# Tasks: Conteúdo e edição da vitrine (Parte 2 — Ciclo 1)

**Input**: Design documents from `specs/002-storefront-content-admin/`

**Prerequisites**: [plan.md](plan.md), [spec.md](spec.md), [research.md](research.md), [data-model.md](data-model.md), [contracts/admin-storefront-api.md](contracts/admin-storefront-api.md), [quickstart.md](quickstart.md)

**Tests**: obrigatórios. O AGENTS.md exige TDD (Red-Green-Refactor): cada tarefa de teste é escrita e executada **antes** da implementação correspondente e deve falhar pelo motivo esperado. Corpos de teste ficam em `tests/`; em `src/` só `#[cfg(test)] #[path = "..."] mod tests;`.

**Organization**: por história de usuário, em ordem de prioridade (P1: US1, US2, US5; P2: US3, US4).

## Format: `[ID] [P?] [Story] Description`

- **[P]**: pode rodar em paralelo (arquivos diferentes, sem dependência pendente)
- **[Story]**: história do spec (US1…US5)

---

## Phase 1: Setup

**Purpose**: esqueleto dos módulos e alvo de teste, sem comportamento.

- [X] T001 Criar os módulos vazios `src/content.rs`, `src/content/application.rs`, `src/content/infrastructure.rs`, `src/storefront.rs`, `src/storefront/application.rs`, `src/storefront/infrastructure.rs` e `src/presentation/storefront.rs`, registrá-los em `src/lib.rs` e `src/presentation.rs`, com as declarações `#[cfg(test)] #[path]` apontando para `tests/unit/content.rs`, `tests/unit/content/application.rs`, `tests/unit/storefront.rs` e `tests/unit/storefront/application.rs` (arquivos criados vazios)
- [X] T002 Registrar o alvo `[[test]] name = "storefront_admin_api" path = "tests/integration/storefront_admin_api.rs"` em `Cargo.toml` e criar o arquivo com o fixture base (dois tenants, `owner`, `administrator`, `catalog_manager`, `auditor`, `customer_manager`, produtos de catálogo em cada tenant, servidor via `build_app`, login, limpeza garantida mesmo em falha), seguindo `tests/integration/promotions_notifications_api.rs`

---

## Phase 2: Foundational (bloqueia todas as histórias)

**⚠️ CRITICAL**: nenhuma história começa antes desta fase.

### Testes primeiro

- [X] T003 [P] Escrever testes da matriz de permissões em `tests/unit/identity.rs`: chaves `storefront.content.read`, `storefront.content.manage`, `storefront.settings.manage`; `owner`/`administrator` com as três; `catalog_manager` com leitura e gestão de conteúdo e sem `storefront.settings.manage`; `auditor` só leitura; `inventory_manager`, `procurement_manager`, `customer_manager`, `materials_manager` sem nenhuma (research R12, spec FR-021). Rodar e ver falhar
- [X] T004 [P] Escrever testes de migration em `tests/integration/migrations.rs` (schema isolado, `TEST_DATABASE_URL`, nomes de teste contendo `storefront` para o filtro do quickstart) para `migrations/0037_storefront_content.sql`: tabelas e CHECKs de [data-model.md](data-model.md) (conforme as citações de T007); unicidades `(tenant_id, slug)` de página e coleção e global de `StoreDomain.hostname`; FKs compostas recusando produto/coleção de outro tenant; exclusão isolada de produto referenciado e de coleção referenciada recusada (`NO ACTION`); **remoção do tenant inteiro em cascata funcionando** com conteúdo, coleções com produtos e homepage com seções (padrão da migration 0024); novas ações/entidades aceitas pelos CHECKs de `audit_events` (research R13). Rodar e ver falhar
- [X] T005 [P] Escrever testes em `tests/integration/architecture_boundaries.rs`: `src/content*` e `src/storefront*` não contêm `catalog_products`, `FROM tenants`, `JOIN tenants`, `audit_events`, `axum` no domínio nem `sqlx` no domínio/aplicação; usam `product_exists_on_connection`, `tenant_slug_on_connection`/`tenant_id_by_slug_on_connection` e `record_audit_event_on_connection`; domínio `content` e `storefront` não se importam mutuamente (research R1, R7, R9; spec FR-019). Rodar e ver falhar

### Implementação

- [X] T006 Adicionar `Permission::StorefrontContentRead`, `StorefrontContentManage`, `StorefrontSettingsManage`, suas chaves e a matriz de papéis em `src/identity.rs` até T003 passar
- [X] T007 Criar `migrations/0037_storefront_content.sql` com tabelas, CHECKs, FKs (`NO ACTION` entre tabelas sem cascata) e índices de [data-model.md](data-model.md) para: StoreInformation.version_kind, .display_name, .description, .contact_email, .contact_phone, .address_street, .address_number, .address_complement, .address_district, .address_city, .address_state, .address_postal_code, .instagram_url, .facebook_url, .tiktok_url, .whatsapp_url, .youtube_url, .seo_title, .seo_description, .updated_by_user_id; ContentPage.slug, .status, .scheduled_start_at, .scheduled_end_at, .published_at, .published_by_user_id, .unpublished_at, .unpublished_by_user_id; Banner.placement, .sort_order (demais campos de estado como ContentPage); StorefrontSettings.is_open, .currency, .timezone; StoreDomain.hostname, .status; StoreCollection.name, .slug, .description, .status; StoreCollectionItem.collection_id, .product_id, .position; Homepage.status; HomepageSection.version_kind, .position, .kind, .banner_placement, .collection_id, .title, .body; HomepageSectionProduct.section_id, .product_id, .position; e a ampliação dos CHECKs de `audit_events`; atualizar `AUDIT_ACTIONS` e `AUDIT_ENTITY_TYPES` em `src/identity/application.rs` (research R13) até T004 passar
- [X] T008 [P] Adicionar o adapter `product_exists_on_connection(connection, tenant_id, product_id)` em `src/catalog/infrastructure.rs` (padrão de `variant_exists_on_connection`, research R7)
- [X] T009 [P] Adicionar os adapters `tenant_slug_on_connection(connection, tenant_id)` e `tenant_id_by_slug_on_connection(connection, slug)` em `src/identity/infrastructure.rs` (research R10, R11)
- [X] T010 Criar a porta de relógio (instante atual em segundos Unix, falsificável nos testes) e os tipos de erro de aplicação de `content` e `storefront` com mapeamento para `ApplicationError` e códigos refinados (plan, Design Notes); declarar `ContentService`/`StorefrontService` com repositórios PostgreSQL vazios e incluí-los no `AppState` em `src/bootstrap.rs`; montar `presentation::storefront::router()` no router principal; T005 passa
- [X] T011 Redigir `docs/decisions/ADR-028-conteudo-e-identidade-publica-da-vitrine.md` (P2-01, P2-02): ownership Content × Storefront × Catalog, entidades e campos tipados, estados e transições, vigência no momento da leitura, auditoria, banner exige imagem, slug público = slug do tenant, domínios `pending` sem verificação neste ciclo, ordem de resolução e vitrine fechada, permissões, idempotência (research R2–R16; spec FR-001, FR-002); adicionar nota de alteração em `docs/decisions/ADR-003-autorizacao-equipe-auditoria.md`

**Checkpoint**: permissões, schema, adapters e esqueleto prontos; gates `cargo fmt`, `cargo clippy` e `cargo test` passam.

---

## Phase 3: User Story 1 — Preparar e publicar informações da loja (P1) 🎯 MVP

**Goal**: rascunho e publicação auditada das informações da loja.

**Independent Test**: gravar rascunho, publicar, alterar rascunho e conferir que o publicado não muda; autor/instante registrados.

### Testes primeiro

- [X] T012 [P] [US1] Testes de domínio em `tests/unit/content.rs` para `StoreInformation`: validação de cada campo conforme [data-model.md](data-model.md) StoreInformation.display_name, .description, .contact_email, .contact_phone, .address_city/.address_state (juntos), .address_postal_code, .instagram_url…youtube_url (`https`), .seo_title, .seo_description; normalização de e-mail e CEP (research R16). Rodar e ver falhar
- [X] T013 [P] [US1] Testes de aplicação com fakes em `tests/unit/content/application.rs`: gravar exige `storefront.content.manage`, ler exige `storefront.content.read`; publicar sem rascunho → `store_information_draft_missing`; publicar igual ao publicado → no-op sem auditoria; publicar registra ator e instante do relógio. Rodar e ver falhar
- [X] T014 [US1] Teste HTTP em `tests/integration/storefront_admin_api.rs`: `GET`/`PUT /api/v1/admin/storefront/store-information` e `POST …/publish` (contrato), publicado inalterado após nova edição, evento `content.store_information.published` em `GET /api/v1/admin/audit/events`, `422` para entrada inválida sem alteração. Rodar e ver falhar

### Implementação

- [X] T015 [US1] Implementar `StoreInformation` e seus value objects em `src/content.rs` com as regras de [data-model.md](data-model.md) StoreInformation.display_name, .description, .contact_email, .contact_phone, .address_street, .address_number, .address_complement, .address_district, .address_city, .address_state, .address_postal_code, .instagram_url, .facebook_url, .tiktok_url, .whatsapp_url, .youtube_url, .seo_title, .seo_description até T012 passar
- [X] T016 [US1] Implementar os casos de uso de informações da loja e a porta `ContentRepository` (parte de StoreInformation) em `src/content/application.rs` até T013 passar
- [X] T017 [US1] Implementar a persistência em `src/content/infrastructure.rs` (`content_store_information_versions`, `content_store_information`, cópia draft → published com `FOR UPDATE`, auditoria na mesma transação) e os handlers/DTOs em `src/presentation/storefront.rs` até T014 passar

**Checkpoint**: US1 funcional e testada isoladamente.

---

## Phase 4: User Story 2 — Páginas e banners com rascunho, agendamento e retirada (P1)

**Goal**: ciclo de vida draft/published/scheduled de páginas; banners preparados com publicação recusada por falta de imagem.

**Independent Test**: agendar, publicar e retirar uma página com auditoria; publicar/agendar banner → `409 banner_image_required`.

### Testes primeiro

- [X] T018 [P] [US2] Testes de domínio em `tests/unit/content.rs` para a máquina de estados da tabela de [data-model.md](data-model.md) (seção "Máquina de estados"): todas as transições válidas e inválidas, no-op de publicar/agendar sem mudança, `start` no passado aceito, `end <= start` e `end <= now` recusados, limites Unix, e `is_live` para `draft`/`published`/`scheduled` antes, durante e depois do período (research R3; spec FR-010, FR-011, FR-014)
- [X] T019 [P] [US2] Testes de domínio em `tests/unit/content.rs` para `ContentPage` e `Banner`: ContentPage.slug (normalização, travado fora de `draft`, research R5), título/corpo/SEO das versões, Banner.placement, Banner.sort_order, `target_url` `https` ou relativa sem `//` (research R16), `Banner::publish`/`schedule` → `BannerImageRequired` (research R4; spec FR-010a). Rodar T018–T019 e ver falhar
- [X] T020 [P] [US2] Testes de aplicação com fakes em `tests/unit/content/application.rs`: permissões; edição de item publicado altera só o rascunho; slug duplicado → `page_slug_taken`; exclusão de publicado → `content_published`; retirada de `draft` → `invalid_transition`; banner → `banner_image_required` sem alterar estado; publicação/agendamento/retirada auditados com ator/instante. Rodar e ver falhar
- [X] T021 [US2] Testes HTTP em `tests/integration/storefront_admin_api.rs`: CRUD e transições de `/api/v1/admin/storefront/pages` e `/banners` conforme [contracts/admin-storefront-api.md](contracts/admin-storefront-api.md), códigos refinados, `is_live`, eventos `content.page.*` na auditoria, slug igual permitido em outro tenant, e duas publicações concorrentes da mesma página resultando em um único estado consistente. Rodar e ver falhar

### Implementação

- [X] T022 [US2] Implementar a máquina de estados, `Schedule`, `is_live`, `ContentPage` e `Banner` em `src/content.rs` com as regras de [data-model.md](data-model.md) ContentPage.slug, .status, .scheduled_start_at, .scheduled_end_at, versão (title, body, seo_title, seo_description), Banner.placement, .sort_order, versão (title, subtitle, target_url) até T018–T019 passarem
- [X] T023 [US2] Implementar os casos de uso de páginas e banners em `src/content/application.rs` até T020 passar
- [X] T024 [US2] Implementar a persistência de páginas e banners em `src/content/infrastructure.rs` (entidade + versões, `FOR UPDATE`, unicidade de slug → conflito, auditoria) e os handlers em `src/presentation/storefront.rs` até T021 passar

**Checkpoint**: US1 e US2 funcionais.

---

## Phase 5: User Story 5 — API administrativa protegida e documentada (P1)

**Goal**: autorização, isolamento e contrato das rotas de conteúdo (US1/US2); US3 e US4 acrescentam suas rotas a esta mesma matriz e contrato.

**Independent Test**: matriz HTTP de 401/403/404 cross-tenant e validação OpenAPI.

### Testes primeiro

- [X] T025 [US5] Matriz HTTP em `tests/integration/storefront_admin_api.rs` para todas as rotas de informações, páginas e banners: sem token → `401`; `customer_manager` → `403` em leitura e escrita; `auditor` → leitura `200` e escrita `403`; `catalog_manager` → leitura e escrita permitidas; ID de outro tenant → mesma resposta de ID inexistente em `GET`/`PUT`/`DELETE`/`publish`/`schedule`/`unpublish`, com o recurso estrangeiro inalterado (spec FR-020, FR-022, FR-024; SC-004). Rodar e ver falhar onde houver lacuna

### Implementação

- [X] T026 [US5] Corrigir lacunas de autorização/isolamento reveladas por T025 nos serviços `src/content/application.rs` e nos handlers `src/presentation/storefront.rs`
- [X] T027 [US5] Criar `docs/openapi-admin-storefront.yaml` com as rotas de informações, páginas e banners, schemas, códigos refinados e exemplos de rascunho, agendamento, publicação e retirada (spec FR-023); atualizar ações/entidades de auditoria em `docs/openapi-admin-identity.yaml`; `python scripts/validate-openapi.py` passa

**Checkpoint**: gate P1 — conteúdo editorial preparado e publicado por API protegida.

---

## Phase 6: User Story 3 — Coleções de merchandising e seções da homepage (P2)

**Goal**: coleções ordenadas que referenciam o Catalog e homepage com seções tipadas, rascunho e publicação.

**Independent Test**: criar coleção com três produtos, reordenar, montar e publicar a homepage; catálogo inalterado.

### Testes primeiro

- [X] T028 [P] [US3] Testes de domínio em `tests/unit/storefront.rs`: StoreCollection.name/.slug (travado fora de `draft`)/.description/.status; limite de 200 produtos; reordenação exige permutação exata (repetido, ausente ou estranho → erro); HomepageSection.kind com campos exigidos por tipo (HomepageSection.banner_placement, .collection_id, .body; HomepageSectionProduct 1–24), limite de 30 seções, permutação exata das seções; lista de posições de banner igual à do domínio `content` (research R6, R8, R9; spec FR-015, FR-017, FR-018)
- [X] T029 [P] [US3] Testes de aplicação com fakes em `tests/unit/storefront/application.rs`: permissões de conteúdo; produto inexistente/estrangeiro → `NotFound` idêntico; produto duplicado → `collection_product_duplicate`; exclusão de coleção referenciada → `collection_in_use`; publicar homepage vazia → `homepage_empty`; publicar idêntico → no-op; retirar coleção ou homepage em `draft` → `invalid_transition`; publicação/retirada de coleção e homepage auditadas. Rodar T028–T029 e ver falhar
- [X] T030 [US3] Testes HTTP em `tests/integration/storefront_admin_api.rs`: rotas de `/collections` e `/homepage` do contrato; produto de outro tenant → `404`; reordenação atômica (falha não altera ordem); dados de `catalog_products` idênticos antes e depois (SC-005); eventos `storefront.collection.*` e `storefront.homepage.*`; matriz 401/403/404 cross-tenant dessas rotas (incluindo seção do tipo coleção com coleção estrangeira). Rodar e ver falhar

### Implementação

- [X] T031 [US3] Implementar `StoreCollection`, `Homepage`, `HomepageSection` e a regra de permutação em `src/storefront.rs` com as regras de [data-model.md](data-model.md) StoreCollection.name, .slug, .description, .status, StoreCollectionItem.position (máx. 200), Homepage.status, HomepageSection.kind, .banner_placement, .collection_id, .title, .body, .position (máx. 30) e HomepageSectionProduct.position (1–24) até T028 passar
- [X] T032 [US3] Implementar os casos de uso de coleções e homepage em `src/storefront/application.rs` até T029 passar
- [X] T033 [US3] Implementar a persistência em `src/storefront/infrastructure.rs` (validação de produto por `product_exists_on_connection`, posições deferrable, cópia draft → published das seções e dos produtos, `FOR UPDATE` na coleção/homepage, auditoria) e os handlers em `src/presentation/storefront.rs` até T030 passar
- [X] T034 [US3] Acrescentar as rotas de coleções e homepage a `docs/openapi-admin-storefront.yaml` (seções como `oneOf` por `kind`, notas de não idempotência de criação de seção); `python scripts/validate-openapi.py` passa

**Checkpoint**: US3 funcional e isolada.

---

## Phase 7: User Story 4 — Endereço público e configurações da loja (P2)

**Goal**: configurações públicas, domínios pendentes únicos globalmente e resolução pública por slug.

**Independent Test**: domínio registrado fica `pending` e não resolve; slug só resolve com vitrine aberta; domínio duplicado entre lojas recusado.

### Testes primeiro

- [X] T035 [P] [US4] Testes de domínio em `tests/unit/storefront.rs`: `Hostname` conforme [data-model.md](data-model.md) StoreDomain.hostname (normalização, rótulos, recusa de esquema/caminho/porta/IP/curinga/`localhost`, research R10); StorefrontSettings.timezone (lista de fusos brasileiros), StorefrontSettings.currency (`BRL`), padrões da vitrine fechada; limite de 5 domínios. Rodar e ver falhar
- [X] T036 [P] [US4] Testes de aplicação com fakes em `tests/unit/storefront/application.rs`: leitura com `storefront.content.read`, escrita com `storefront.settings.manage` (`catalog_manager` → `Forbidden`); `StorefrontResolver`: slug de loja aberta resolve, loja fechada não, slug inexistente não, domínio `pending` não, domínio `verified` de loja aberta resolve (fake), e nenhuma entrada aceita ID de tenant (research R11; spec FR-005). Rodar e ver falhar
- [X] T037 [US4] Testes HTTP e PostgreSQL em `tests/integration/storefront_admin_api.rs`: `GET`/`PUT /settings` com `public_slug` igual ao slug do tenant; `POST`/`GET`/`DELETE /domains`; `409 domain_taken` sem revelar o dono; registros simultâneos do mesmo hostname por duas lojas → exatamente um sucesso (SC-006); remoção libera o hostname; `422` para hostname malformado e acima do limite; eventos `storefront.settings.updated`/`storefront.domain.*`; resolução por slug e por domínio contra o PostgreSQL real; matriz 401/403/404 cross-tenant. Rodar e ver falhar

### Implementação

- [X] T038 [US4] Implementar `StorefrontSettings`, `Hostname` e `StoreDomain` em `src/storefront.rs` com as regras de [data-model.md](data-model.md) StorefrontSettings.is_open, .currency, .timezone e StoreDomain.hostname, .status até T035 passar
- [X] T039 [US4] Implementar os casos de uso de configurações/domínios e `StorefrontResolver` em `src/storefront/application.rs` até T036 passar
- [X] T040 [US4] Implementar a persistência em `src/storefront/infrastructure.rs` (slug via `tenant_slug_on_connection`/`tenant_id_by_slug_on_connection`, unicidade global → `domain_taken`, limite de 5 com `pg_advisory_xact_lock` por tenant conforme [data-model.md](data-model.md) StoreDomain, auditoria) e os handlers em `src/presentation/storefront.rs` até T037 passar
- [X] T041 [US4] Acrescentar as rotas de configurações e domínios a `docs/openapi-admin-storefront.yaml`; `python scripts/validate-openapi.py` passa

**Checkpoint**: todas as histórias funcionais.

---

## Phase 8: Polish & Cross-Cutting

- [X] T042 [P] Atualizar `docs/arquitetura_plano.md` (§5.3 e §5.4 apontando para o ADR-028) e finalizar o ADR-028 com o que foi implementado
- [X] T043 [P] Documentar em `README.md` o comando exato do teste `storefront_admin_api` e do teste de migrations do ciclo, com pré-requisitos (quickstart)
- [X] T044 Refatorar sem mudar contrato (duplicação entre handlers, tamanho de `src/presentation/storefront.rs` — dividir conforme plan se passar de ~1.000 linhas) e rerodar os testes focados
- [X] T045 Executar todos os comandos de [quickstart.md](quickstart.md) e o gate completo do CI (`cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo check --locked`, `cargo test --locked`, `cargo audit`, `python scripts/validate-openapi.py`), registrando os resultados reais
- [X] T046 Marcar `[x]` em P2-01 a P2-05 de `docs/backend_parte_2_loja.md` somente depois de T045 passar integralmente

---

## Dependencies & Execution Order

- **Setup (Phase 1)** → **Foundational (Phase 2)** → histórias.
- **US1 (Phase 3)** e **US2 (Phase 4)** dependem só da Phase 2; US2 compartilha arquivos com US1 (`src/content*`, `src/presentation/storefront.rs`), então rodam em sequência.
- **US5 (Phase 5)** depende de US1 e US2 (matriz das rotas delas) e cria a OpenAPI base.
- **US3 (Phase 6)** depende da Phase 2 e de T027 (arquivo OpenAPI existente); independe de US1/US2 no domínio.
- **US4 (Phase 7)** depende da Phase 2 e de T027.
- **Polish (Phase 8)** depende de todas.
- Dentro de cada história: testes (falhando) → domínio → aplicação → infraestrutura/HTTP → OpenAPI.

## Parallel Example: Phase 2

```text
T003 tests/unit/identity.rs   |  T004 tests/integration/migrations.rs  |  T005 tests/integration/architecture_boundaries.rs
T008 src/catalog/infrastructure.rs  |  T009 src/identity/infrastructure.rs
```

## Parallel Example: User Story 3

```text
T028 tests/unit/storefront.rs  |  T029 tests/unit/storefront/application.rs
```

## Implementation Strategy

1. Phases 1–2 (fundação, ADR) → checkpoint com gates.
2. US1 → validar isoladamente (MVP de conteúdo).
3. US2 → US5 → gate P1 (conteúdo editorial por API protegida e documentada).
4. US3 → US4 → Polish e gate completo.

## Coverage Map (FR → tarefas)

| Requisito | Tarefas |
|---|---|
| FR-001, FR-002 | T011, T042 |
| FR-003 | T035, T036, T037, T038–T040 |
| FR-004, FR-006 | T035, T037, T038, T040 |
| FR-005 | T009, T036, T037, T039, T040 |
| FR-007 | T012–T017 |
| FR-008, FR-009, FR-010, FR-010a, FR-011, FR-013, FR-014 | T018–T024 |
| FR-012 | T004, T007, T013, T014, T020, T021, T029, T030, T037 |
| FR-015, FR-016, FR-017, FR-018 | T008, T028–T034 |
| FR-019 | T005, T030 |
| FR-020, FR-022, FR-024 | T010, T025, T026, T030, T037 |
| FR-021 | T003, T006, T025, T036 |
| FR-023 | T027, T034, T041 |
| SC-001…SC-007 | T014, T021, T025, T030, T037, T045 |

## Notes

- Não fazer commit, push nem criar branch sem pedido explícito (a branch do ciclo já existe).
- Não remover nem enfraquecer testes existentes; não alterar a constituição.
- Testes de integração usam base dedicada (`TEST_DATABASE_URL`), IDs únicos e limpeza garantida.

## Phase 9: Convergence

- [X] T047 Responder identificador de caminho malformado nas rotas `/api/v1/admin/storefront/*` com o erro comum do projeto (`422 validation_error`, depois da autenticação), com teste HTTP, em `src/presentation/storefront*` per FR-024 (partial)
