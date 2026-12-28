# Tasks: Catálogo público e preço (Parte 2 — Ciclo 3)

**Input**: Design documents from `specs/004-storefront-public-catalog/`
**Prerequisites**: plan.md, spec.md, research.md, data-model.md, contracts/, quickstart.md

**Tests**: obrigatórios. O projeto exige TDD (AGENTS.md, constituição III): cada tarefa de teste é escrita e executada **antes** da implementação correspondente, e precisa falhar pelo motivo esperado. Testes ficam em `tests/` (unitários em `tests/unit/` via `#[path]`; integração em `tests/integration/`).

**Organization**: por user story (spec.md). US1 (publicação) é pré-requisito real das leituras públicas, porque a visibilidade depende dela.

## Format: `[ID] [P?] [Story] Description`

- **[P]**: pode rodar em paralelo (arquivos diferentes, sem dependência pendente)
- **[Story]**: US1…US6 da spec

---

## Phase 1: Setup

- [X] T001 Conferir o estado: branch `feat/parte-2-ciclo-3-catalogo-publico`, árvore limpa exceto `specs/004-storefront-public-catalog/`, PostgreSQL e SeaweedFS locais acessíveis; rodar `cargo test --locked --test storefront_public_api --test storefront_admin_api` como linha de base e, se algo já falhar antes de qualquer mudança, registrar em `specs/004-storefront-public-catalog/decisoes-autonomas.md`

---

## Phase 2: Foundational (bloqueia todas as stories)

- [X] T002 Escrever teste de migration (falha antes) em `tests/integration/migrations.rs`: `product_publications_*` — tabela `storefront_product_publications` existe com PK `(tenant_id, product_id)`, FK composta recusa produto de outro tenant, `published_by_user_id` obrigatório, índice por `(tenant_id, published_at DESC, product_id DESC)`, e `SELECT unaccent('Ação')` retorna `Acao` (campos: data-model.md `storefront_product_publications.tenant_id`, `.product_id`, `.published_at`, `.published_by_user_id`)
- [X] T003 Criar `migrations/0039_storefront_product_publications.sql` conforme data-model.md (`storefront_product_publications.*`, `CREATE EXTENSION IF NOT EXISTS unaccent`, sem backfill — clarify Q1) e fazer T002 passar
- [X] T004 [P] Escrever testes de domínio (falham antes) em `tests/unit/storefront.rs`: `is_visible` (publicado+active → true; demais → false) e transições de publicação (publicar active, no-op já publicado, `draft`/`archived` → não publicável, retirar não publicado → transição inválida) — data-model.md `ProductPublication`, seção Transições
- [X] T005 Implementar em `src/storefront.rs` o valor `ProductPublication` (data-model.md `ProductPublication.product_id`, `.published_at`, `.published_by_user_id`), `is_visible` e a decisão pura de transição/erro (`ProductNotPublishable`, `InvalidTransition`); fazer T004 passar

**Checkpoint**: schema e regras puras prontos.

---

## Phase 3: User Story 1 — Lojista publica e retira produtos da vitrine (P1) 🎯 MVP

**Goal**: publicar/retirar/listar estado de publicação por API admin, auditado, distinto do Catalog.

**Independent Test**: quickstart cenário 2.

### Tests (escrever primeiro, ver falhar)

- [X] T006 [P] [US1] Testes de aplicação com fakes em `tests/unit/storefront/application.rs`: publish/unpublish/get/list exigem sessão e `storefront.content.manage`/`storefront.content.read` (401/403), auditoria `storefront.product.published`/`unpublished` só em mudança efetiva, no-op sem auditoria, `409 product_not_publishable`, `409 invalid_transition`, `404` para produto ausente
- [X] T007 [P] [US1] Testes HTTP+PostgreSQL em `tests/integration/storefront_admin_api.rs` (`product_publication_*`): contrato de `contracts/admin-product-publication.md` (status, corpo `ProductPublicationState`/`ProductPublicationView`, `published_at` em segundos Unix), `auditor` → 403, sem sessão → 401, produto de outra loja → 404, cadastro no Catalog inalterado após publicar, produto arquivado depois de publicado mostra `visible: false` e volta a `true` ao reativar, exatamente um evento de auditoria por mudança efetiva
- [X] T008 [P] [US1] Teste de concorrência em `tests/integration/storefront_admin_api.rs`: duas publicações simultâneas do mesmo produto → ambas 200, uma linha, um evento de auditoria; publicação concorrente com o arquivamento do produto termina em um de dois estados coerentes — publicar responde `409 product_not_publishable` e não há linha, ou publicar responde `200`, há linha e `GET …/products/{id}` mostra `visible` conforme o status atual do Catalog

### Implementation

- [X] T009 [US1] Adapters do Catalog em `src/catalog/infrastructure.rs`: `product_status_on_connection` (com `FOR SHARE`, `None` se ausente no tenant) e `publication_product_summaries_on_connection` (nome, slug, status em lote por IDs) — research R2/R5
- [X] T010 [US1] Porta e implementação da persistência de publicação: método(s) no repositório do Storefront em `src/storefront/application.rs` e `src/storefront/infrastructure.rs` com `INSERT … ON CONFLICT DO NOTHING` / `DELETE … RETURNING`, auditoria na mesma transação via `record_audit_event_on_connection` só quando houve mudança, listagem paginada por `published_at DESC, product_id DESC` (data-model.md `storefront_product_publications.published_at`) — research R3
- [X] T011 [US1] Casos de uso no `StorefrontService` em `src/storefront/application.rs`: `publish_product`, `unpublish_product`, `product_publication`, `list_product_publications` com autorização (research R4) e mapeamento de erros; fazer T006 passar
- [X] T012 [US1] Rotas admin em `src/presentation/storefront/products.rs` (novo) e registro em `src/presentation/storefront.rs`; erro `product_not_publishable` mapeado em `src/presentation/api_error.rs`/mapeador do Storefront; paginação com os mesmos padrões das listas admin; fazer T007 e T008 passarem
- [X] T013 [US1] OpenAPI admin: rotas e schemas `ProductPublicationState`/`ProductPublicationView`, erros e permissões em `docs/openapi-admin-storefront.yaml`; rodar `python scripts/validate-openapi.py`

**Checkpoint**: publicação funcional e testada.

---

## Phase 4: User Story 2 — Visitante descobre produtos e categorias (P1)

**Goal**: `GET /categories` e `GET /products` (lista paginada básica, sem busca/filtros avançados ainda).

**Independent Test**: quickstart cenário 3 (partes de lista, categorias, 404, paginação).

### Tests

- [X] T014 [P] [US2] Testes unitários em `tests/unit/storefront/application/catalog.rs` (novo; `#[path]` a partir de `src/storefront/application/catalog.rs`): validação de `PublicCatalogQuery.limit` e `.offset` (data-model.md `PublicCatalogQuery.limit`, `PublicCatalogQuery.offset`), paginação pura com `total`, `price_range` mínimo/máximo, `Money` com duas casas (data-model.md `Money.amount`, `Money.currency`), foto da lista (data-model.md `ProductCandidate.photo`), produto sem variante com preço omitido
- [X] T015 [P] [US2] Testes HTTP+PostgreSQL em `tests/integration/storefront_public_api.rs` (`public_catalog_list_*`, `public_categories_*`): só produtos visíveis da loja (publicado e `active`; não publicado, `draft`, `archived` e de outra loja ausentes), `total`/`limit`/`offset`, `limit` 0/49 e `offset` −1/10001 → 422 `no-store`, categorias só com produto visível (direto ou em descendente) + ancestrais com `parent_slug`, loja fechada/slug inválido → 404 `no-store`, `Cache-Control: public, max-age=60`, ID de tenant em query/cabeçalho ignorado

### Implementation

- [X] T016 [US2] Tipos de projeção pública do Catalog em `src/catalog/application.rs` (data-model.md `ProductCandidate.*`, `PublicCategory.*`, `PublicPhoto.*`) e adapters em `src/catalog/infrastructure.rs`: `public_product_candidates_on_connection` (recebe IDs publicados; só `active`; variantes `active` com preço efetivo `COALESCE(v.price, p.price)`; foto do produto e foto principal da variante ativa mais antiga com foto) e `public_categories_on_connection` (CTE recursivo: categorias com produto ativo publicado em si ou descendente, mais ancestrais; ordem `lower(name), id`)
- [X] T017 [US2] `src/storefront/application/catalog.rs` (novo, `pub mod catalog;` em `src/storefront/application.rs`): `PublicCatalogQuery` (só paginação nesta fase), `Money`, `PurchaseState` (até a US4 integrar o Inventory, todo produto e variante sai `unavailable` — o valor conservador; a US4 troca pela leitura real), porta `PublicCatalogReader`, `PublicCatalogService` com resolução da loja pelo `StorefrontResolver` e função pura de paginação — campos data-model.md `PublicCatalogQuery.limit`, `PublicCatalogQuery.offset`, `Money.amount`, `Money.currency`, `PublicProductListItem.price_range`, `PublicProductListItem.photo`; fazer T014 passar
- [X] T018 [US2] `impl PublicCatalogReader for PgStorefrontRepository` em `src/storefront/infrastructure.rs` usando `snapshot()` e os IDs publicados da própria tabela
- [X] T019 [US2] Wiring em `src/bootstrap.rs` (AppState) e rotas públicas `GET /categories` e `GET /products` em `src/presentation/public_storefront.rs` com `Cache-Control` e serialização conforme data-model.md `PublicProductListItem.*`, `PublicCategory.*`, `Money.*`; fazer T015 passar

**Checkpoint**: lista e categorias públicas funcionando.

---

## Phase 5: User Story 3 — Detalhe do produto com variantes, preço e fotos (P1)

**Goal**: `GET /products/{product_slug}`, `GET /products/{product_slug}/photo`, `GET /variant-photos/{photo_id}`.

**Independent Test**: quickstart cenários 3 (detalhe e varredura) e 5 (fotos).

### Tests

- [X] T020 [P] [US3] Testes unitários em `tests/unit/storefront/application/catalog.rs`: validação do slug público (research R13: trim/lowercase, `^[a-z0-9-]{1,255}$`, byte nulo → `None` sem chamar o reader), montagem do detalhe (variantes ordenadas `created_at ASC, id ASC`, opções, preço efetivo — data-model.md `PublicVariant.price`, `PublicVariant.options`, `PublicVariant.photos`), foto pública só se visível, storage falhando → erro de indisponibilidade
- [X] T021 [P] [US3] Testes HTTP+PostgreSQL em `tests/integration/storefront_public_api.rs` (`public_product_detail_*`): preço próprio vs preço do produto, variante arquivada ausente, categorias do produto, `description`, fotos em ordem com URLs relativas, produto não publicado/`draft`/`archived`/de outra loja → 404, **varredura** recursiva do JSON de lista e detalhe sem as chaves `cost`, `margin`, `labor_cost`, `machine_cost`, `loss_percent`, `materials`, `supplier`, `stock_quantity`, `quantity`, `storage_key`, `tenant_id`, `status`, `published_by_user_id` (SC-002)
- [X] T022 [P] [US3] Teste `#[ignore]` com SeaweedFS em `tests/integration/storefront_public_api.rs`: `public_catalog_photos_are_served_from_object_storage` — foto de variante visível com `Cache-Control: public, max-age=31536000, immutable` e bytes corretos; foto do produto com `public, max-age=60`; troca da foto do produto serve o novo conteúdo; produto retirado, variante arquivada, foto de outra loja e UUID inválido → 404 `no-store`; limpeza do bucket temporário (ver memória do projeto sobre buckets órfãos)

### Implementation

- [X] T023 [US3] Adapters do Catalog em `src/catalog/infrastructure.rs`: `public_product_detail_on_connection` (produto `active` entre os publicados pelo slug normalizado `lower(btrim(slug))`, categorias, variantes `active` com opções e fotos ordenadas por `position`), `public_variant_photo_on_connection` e `public_product_photo_on_connection` (chave+formato só se visível) — data-model.md `PublicProductDetail.*`, `PublicVariant.*` (`PublicVariant.options`, `PublicVariant.price`, `PublicVariant.photos`), `PublicPhotoContent.*`
- [X] T024 [US3] Estender `PublicCatalogReader`/`PgStorefrontRepository` e `PublicCatalogService` (`product_detail`, `product_photo`, `variant_photo` lendo do `PhotoStorage` fora de transação); fazer T020 passar
- [X] T025 [US3] Rotas públicas de detalhe e fotos em `src/presentation/public_storefront.rs` (dividir em `src/presentation/public_storefront/{content,catalog}.rs` se o arquivo passar de ~800 linhas), `Content-Type` do formato, cabeçalhos de cache de research R9, `503 service_unavailable` para storage; fazer T021 e T022 passarem
- [X] T026 [US3] CI: acrescentar em `.github/workflows/ci.yml` o passo `cargo test --locked --test storefront_public_api public_catalog_photos_are_served_from_object_storage -- --ignored` junto dos demais testes com SeaweedFS

**Checkpoint**: descoberta completa de produto, variante, preço e foto.

---

## Phase 6: User Story 4 — Comprável/indisponível sem expor estoque (P2)

**Goal**: estado de compra por variante e produto a partir do Inventory, com degradação conservadora.

**Independent Test**: quickstart cenário 4 e trechos de disponibilidade do cenário 3.

### Tests

- [X] T027 [P] [US4] Testes unitários em `tests/unit/storefront/application/catalog.rs` com fake de `VariantAvailabilityReader`: saldo>0 → `purchasable`; ausente → `unavailable`; produto comprável se alguma variante é; reader com erro ou que demora mais que o timeout (usar `tokio::time::pause`/timeout configurável no serviço) → todas `unavailable`, resultado marcado não cacheável — data-model.md `PurchaseState`
- [X] T028 [P] [US4] Testes HTTP+PostgreSQL em `tests/integration/storefront_public_api.rs` (`public_availability_*`): variantes com saldo positivo, zero e negativo (via `PUT /api/v1/admin/inventory/variants/{id}/stock` ou helper existente de ajuste) refletidas em lista e detalhe; nenhuma quantidade na resposta
- [X] T029 [P] [US4] Teste de integração da implementação Postgres da porta em `tests/integration/storefront_public_api.rs` (`variant_availability_reader_*`): `purchasable_variants` respeita tenant (variante de outro tenant com saldo não aparece) e soma de saldos por variante

### Implementation

- [X] T030 [US4] Porta `VariantAvailabilityReader` em `src/storefront/application/catalog.rs` e `impl` para `PgInventoryRepository` em `src/inventory/infrastructure.rs` (`GROUP BY variant_id HAVING SUM(quantity) > 0`), resultado mapeado para data-model.md `PurchaseState` — research R7
- [X] T031 [US4] Integrar disponibilidade ao `PublicCatalogService` (lista e detalhe) com `tokio::time::timeout` de 2 s, `tracing::warn!` sem dados sensíveis, flag de cache; handler usa `no-store` quando degradado; wiring em `src/bootstrap.rs`; fazer T027–T029 passarem

**Checkpoint**: gate do ciclo funcional (descobrir produto, variante, preço e estado de compra).

---

## Phase 7: User Story 5 — Busca, filtros e ordenação (P2)

**Goal**: `q`, `category`, `min_price`, `max_price`, `available_only`, `sort` validados e limitados.

**Independent Test**: quickstart cenário 3 (busca/filtros/ordenação).

### Tests

- [X] T032 [P] [US5] Testes unitários em `tests/unit/storefront/application/catalog.rs`: validação de `PublicCatalogQuery.search`, `.category_slug`, `.min_price`, `.max_price`, `.sort`, `.available_only` (data-model.md `PublicCatalogQuery.*`), escape de `%`, `_`, `\`; filtro de preço "alguma variante na faixa"; `available_only`; ordenações `newest`/`name_asc`/`price_asc`/`price_desc` com desempate `product_id ASC` (research R8)
- [X] T033 [P] [US5] Testes HTTP+PostgreSQL em `tests/integration/storefront_public_api.rs` (`public_catalog_search_*`): busca sem acento/maiúsculas (`camisa` acha `Camisão`), `q=%` literal, `q` com 1 ou 101 caracteres → 422, categoria-pai traz produtos das subcategorias, categoria inexistente → lista vazia, formato de categoria inválido → 422, faixa de preço, `min>max`/negativo/3 casas → 422, `sort` desconhecido → 422, `available_only=true`, resultado sempre restrito à loja e ao `limit`

### Implementation

- [X] T034 [US5] Estender `public_product_candidates_on_connection` em `src/catalog/infrastructure.rs` com `search` (`unaccent(lower(name)) LIKE … ESCAPE '\'`) e `category_slug` com descendentes (CTE recursivo) — research R8
- [X] T035 [US5] Completar `PublicCatalogQuery` (data-model.md `PublicCatalogQuery.search`, `.category_slug`, `.min_price`, `.max_price`, `.available_only`, `.sort`) e a função pura de filtro/ordenação em `src/storefront/application/catalog.rs` e o parse de query em `src/presentation/public_storefront.rs`; fazer T032 e T033 passarem

---

## Phase 8: User Story 6 — Homepage e coleções exigem publicação (P3)

**Goal**: mesma regra de visibilidade em homepage e coleções.

### Tests

- [X] T036 [P] [US6] Ajustar/estender testes em `tests/integration/storefront_public_api.rs`: produto `active` não publicado é omitido de coleção publicada e de seção `featured_products`, com ordem dos demais preservada; ao publicar, aparece. Atualizar os testes existentes do Ciclo 2 que assumiam "elegível = active" para publicar os produtos no arranjo (sem enfraquecer asserções)

### Implementation

- [X] T037 [US6] Em `src/storefront/infrastructure.rs`, `eligible_products` passa a intersectar com `storefront_product_publications` antes de `active_product_summaries_on_connection`; atualizar comentários do módulo `src/storefront/application/public.rs`; fazer T036 passar

---

## Phase 9: Polish & Cross-Cutting

- [X] T038 [P] OpenAPI pública em `docs/openapi-public-storefront.yaml`: rotas `/categories`, `/products`, `/products/{product_slug}`, `/products/{product_slug}/photo`, `/variant-photos/{photo_id}`, schemas (`Money`, `PriceRange`, `PublicPhoto`, `PublicProductListItem`, `PublicProductDetail`, `PublicVariant`, `PublicCategory`, `PurchaseState`), parâmetros com limites, `Cache-Control` por resposta, 404/422/503; nota sobre homepage/coleções exigirem publicação; rodar `python scripts/validate-openapi.py`
- [X] T039 [P] Teste arquitetural em `tests/integration/architecture_boundaries.rs`: `src/storefront/**` não contém SQL sobre `catalog_`/`inventory_` (só chama adapters), `src/catalog/**` não referencia `storefront_product_publications`, domínio `src/storefront.rs` não importa `sqlx`/`axum`
- [X] T040 [P] ADR `docs/decisions/ADR-030-catalogo-publico-e-publicacao-de-produto.md` (research R1–R13, clarify, consequências: paginação em memória e revisão de escala, cache de foto do produto 60 s, sem backfill); notas de complemento em `docs/decisions/ADR-029-midia-e-leitura-publica-da-vitrine.md` e `docs/decisions/ADR-028-conteudo-e-identidade-publica-da-vitrine.md`; `docs/arquitetura_plano.md` §5.3 cita ADR-030
- [X] T041 [P] README: seção da Parte 2, Ciclo 3 com comandos exatos dos testes novos (inclusive o `--ignored` de fotos) em `README.md`
- [X] T042 Marcar `[x]` P2-11 a P2-15 em `docs/backend_parte_2_loja.md` somente após todos os testes e gates passarem
- [X] T043 Rodar todos os gates do CI (AGENTS.md) e os testes `--ignored` com PostgreSQL/SeaweedFS locais; corrigir falhas; registrar resultados

---

## Dependencies & Execution Order

- Setup (T001) → Foundational (T002–T005) → US1 (T006–T013) → US2 (T014–T019) → US3 (T020–T026) → US4 (T027–T031) → US5 (T032–T035) → US6 (T036–T037) → Polish (T038–T043).
- US2–US6 dependem de US1 (visibilidade exige publicação). US3 depende de US2 (reader/serviço). US4 e US5 dependem de US2. US6 depende só de US1 e pode rodar em paralelo com US2–US5.
- Dentro de cada story: testes (falhando) → adapters/infra → aplicação → apresentação.

## Parallel Examples

- US1: T006, T007, T008 em paralelo (arquivos de teste distintos ou blocos independentes).
- US3: T020, T021, T022 em paralelo; depois T023 → T024 → T025.
- Polish: T038, T039, T040, T041 em paralelo.

## Implementation Strategy

MVP = Foundational + US1 + US2 + US3 (publicar e descobrir produtos com preço e fotos). Em seguida US4 (gate completo do ciclo), US5, US6 e Polish. Cada checkpoint roda o teste mais estreito e depois `cargo test --locked`.

## Requirement Coverage

| Requisito | Tarefas |
|---|---|
| FR-001–FR-003, FR-005 | T002–T013 |
| FR-004 (visibilidade) | T004, T005, T015, T021, T036, T037 |
| FR-006 | T015, T016, T019 |
| FR-007 | T014–T019 |
| FR-008 | T020, T021, T023–T025 |
| FR-009 | T014, T021, T038 |
| FR-010 | T021 (varredura), T039 |
| FR-011 | T015, T021 |
| FR-012–FR-015 | T022–T026, T040 |
| FR-016–FR-018 | T027–T031 |
| FR-019–FR-022 | T032–T035 |
| FR-023 | T015, T019, T031 |
| FR-024 | T036, T037 |
| FR-025 | T013, T038 |
| SC-001–SC-006 | T007, T008, T015, T021, T027, T033 |
