---

description: "Tarefas da Parte 2, Ciclo 2 — mídia e leitura pública de conteúdo"
---

# Tasks: Mídia e leitura pública de conteúdo (Parte 2 — Ciclo 2)

**Input**: Design documents from `specs/003-storefront-media-public-read/`

**Prerequisites**: [plan.md](plan.md), [spec.md](spec.md), [research.md](research.md), [data-model.md](data-model.md), [contracts/admin-content-images.md](contracts/admin-content-images.md), [contracts/public-storefront-api.md](contracts/public-storefront-api.md), [quickstart.md](quickstart.md)

**Tests**: obrigatórios. O AGENTS.md exige TDD (Red-Green-Refactor): cada tarefa de teste é escrita e executada **antes** da implementação correspondente e deve falhar pelo motivo esperado. Corpos de teste ficam em `tests/`; em `src/` só `#[cfg(test)] #[path = "..."] mod tests;`.

**Organization**: por história de usuário, em ordem de prioridade (P1: US1, US2; P2: US3; P3: US4).

## Format: `[ID] [P?] [Story] Description`

- **[P]**: pode rodar em paralelo (arquivos diferentes, sem dependência pendente)
- **[Story]**: história do spec (US1…US4)

---

## Phase 1: Setup

- [X] T001 Registrar o alvo `[[test]] name = "storefront_public_api" path = "tests/integration/storefront_public_api.rs"` em `Cargo.toml` e criar o arquivo com fixture base (dois tenants com vitrine aberta e um com vitrine fechada, `owner` e `auditor`, produtos `active`, `draft` e `archived` no catálogo, servidor via `build_app`, cliente HTTP sem autenticação, limpeza garantida mesmo em falha), seguindo `tests/integration/storefront_admin_api.rs`

---

## Phase 2: Foundational (bloqueia todas as histórias)

### Testes primeiro

- [X] T002 [P] Escrever testes de migration em `tests/integration/migrations.rs` (schema isolado; nomes contendo `content_images`) para `migrations/0038_content_images.sql`: CHECKs de ContentImage.content_type e ContentImage.size_bytes; unicidade de ContentImage.storage_key; FK composta de ContentBannerVersion.image_id e de ContentStoreInformationVersion.logo_image_id recusando imagem de outro tenant; CHECK "versão publicada de banner exige image_id"; exclusão de imagem referenciada recusada (`NO ACTION`); remoção do tenant em cascata com imagens referenciadas funcionando ([data-model.md](data-model.md)). Rodar e ver falhar
- [X] T003 [P] Escrever testes de domínio em `tests/unit/content.rs`: `Banner::publish`/`schedule` com imagem no rascunho aceitos e sem imagem `BannerImageRequired` (BannerContent.image); `edit` preserva a imagem do rascunho; trocar imagem do rascunho não muda a publicada e torna `draft_differs` verdadeiro; publicar copia a imagem; `StoreInformation` com logo (StoreInformation.logo) — PUT preserva, `set_logo` muda só rascunho, publicar copia, logo não bloqueia publicação; `PublicationState::next_change_after(now)` (início futuro, fim futuro, `fim == agora` não vigente, sem agendamento → None); `public_max_age(now, next)` (None → 60, 30 s → 30, passado/agora → 0, > 60 → 60) (research R11). Rodar e ver falhar
- [X] T004 [P] Escrever testes em `tests/integration/architecture_boundaries.rs`: `src/storefront*` não contém `content_banner`, `content_images` nem `catalog_products` em SQL e usa `published_banners_on_connection` e `active_product_summaries_on_connection`; `src/content*` não contém SQL de `storefront_` nem `catalog_`; `src/presentation/public_storefront.rs` não contém `sqlx`; `src/media*` não referencia `content`, `storefront` nem `catalog` (research R2, R9, R10). Rodar e ver falhar

### Implementação

- [X] T005 Criar `migrations/0038_content_images.sql` com ContentImage.id, ContentImage.tenant_id, ContentImage.storage_key, ContentImage.content_type, ContentImage.size_bytes, ContentImage.created_at, ContentImage.created_by_user_id, `UNIQUE (tenant_id, id)` e índice; colunas ContentBannerVersion.image_id e ContentStoreInformationVersion.logo_image_id com FKs compostas `NO ACTION`, índices e o CHECK de banner publicado com imagem ([data-model.md](data-model.md)) até T002 passar
- [X] T006 Implementar no domínio `src/content.rs`: `ContentImageId`, `ContentImageMetadata` (metadado sem chave), BannerContent.image, `Banner::has_image` pelo rascunho, `Banner::set_image`, StoreInformation.logo com `set_logo`, `PublicationState::next_change_after` e `public_max_age` (research R1, R11) até T003 passar; ajustar `src/content/infrastructure.rs` para ler/gravar `image_id`/`logo_image_id` nas versões sem mudar o comportamento do Ciclo 1 (testes existentes de `storefront_admin_api` continuam passando)
- [X] T007 Adicionar o adapter `active_product_summaries_on_connection(connection, tenant_id, &[ProductId]) -> Vec<PublicProductSummary{id,name,slug}>` em `src/catalog/infrastructure.rs` (status `active`, uma consulta com `ANY`) e o adapter `published_banners_on_connection(connection, tenant_id, Option<placement>)` em `src/content/infrastructure.rs` (versão publicada + estado de agendamento; vigência decidida pelo domínio do Content), cada um com teste de integração em `tests/integration/migrations.rs` ou no teste de API correspondente (research R9, R10); T004 passa
- [X] T008 Atualizar o comentário do módulo em `src/media.rs` (Content passa a usar o módulo) e injetar `Arc<dyn PhotoStorage>` no `ContentService` em `src/bootstrap.rs` (research R2)

**Checkpoint**: schema, domínio e adapters prontos; `cargo fmt`, `cargo clippy` e `cargo test` passam.

---

## Phase 3: User Story 1 — Imagens de conteúdo e publicação de banner (P1) 🎯 MVP

**Goal**: enviar/trocar/ler/remover imagem do banner e logo; banner publicável com imagem.

**Independent Test**: enviar PNG a banner em rascunho → metadado na leitura admin → publicar → ler imagem pelo painel; arquivo inválido rejeitado sem alterar o banner.

### Testes primeiro

- [X] T009 [P] [US1] Escrever testes de aplicação em `tests/unit/content/application.rs` com fakes de `PhotoStorage` e do repositório: validação antes do storage (vazio, > 5 MiB, tipo inválido → nenhum `put`); chave `tenants/{tenant}/content/images/{id}` nova a cada envio; falha do `put` → `Storage` e nenhuma referência; falha da gravação → objeto enviado apagado; troca apaga objeto anterior só se não referenciado pela publicada; falha ao apagar objeto antigo não desfaz a operação; remoção de imagem/logo; logo sem rascunho → `store_information_draft_missing`; `auditor` não escreve e lê; sem sessão → `Unauthenticated`; item de outro tenant → `NotFound` (spec FR-001…FR-009; research R3, R5, R15). Rodar e ver falhar
- [X] T010 [P] [US1] Escrever testes HTTP em `tests/integration/storefront_admin_api.rs` **sem storage real** (casos que terminam antes do storage ou leem só metadados; banners com imagem são semeados por SQL no fixture — linha em `content_images` + `image_id` na versão rascunho — sem objeto no bucket): rotas `PUT/GET/DELETE /api/v1/admin/storefront/banners/{id}/image` e `/store-information/logo` — 401/403/404 cross-tenant, 422 `photo_too_large`/`unsupported_photo_type`/`validation_error`, campos `image`/`logo` nas visões de rascunho e publicado sem chave de storage, publicar banner com imagem semeada → 200 (versão publicada aponta para a mesma imagem) e sem imagem → 409 `banner_image_required`; upload com storage indisponível no ambiente de teste → 503 sem referência gravada (contracts/admin-content-images.md). Fluxos com upload bem-sucedido, troca e remoção de objeto ficam no teste `#[ignore]` de T011. Rodar e ver falhar
- [X] T011 [US1] Escrever o teste `#[ignore]` `content_images_are_stored_in_object_storage` em `tests/integration/storefront_admin_api.rs` com SeaweedFS real (`TEST_S3_*`, bucket temporário removido mesmo em falha, fluxo em task separada como nos testes de foto do catálogo): envio, leitura binária igual, troca remove o objeto antigo, publicação preserva objeto da versão publicada quando o rascunho troca, remoção apaga o objeto, dois envios concorrentes para o mesmo banner terminam com uma única imagem referenciada e nenhum objeto perdedor referenciado (research R4; spec SC-003). Rodar e ver falhar

### Implementação

- [X] T012 [US1] Implementar a porta de imagens e a coleta de órfãs em `src/content/application.rs` e `src/content/infrastructure.rs` (`FOR UPDATE` no banner/`content_store_information`, inserir ContentImage, apontar rascunho, `delete_unreferenced_images` devolvendo chaves; publicar/agendar/retirar/excluir banner e publicar informações também coletam órfãs) (research R3)
- [X] T013 [US1] Implementar em `ContentService` (`src/content/application.rs`) `set_banner_image`, `banner_image_content`, `delete_banner_image`, `set_store_logo`, `store_logo_content`, `delete_store_logo` com `validate_photo`, `PhotoStorage` fora da transação e limpeza pós-commit com `tracing::warn!` em falha até T009 passar
- [X] T014 [US1] Expor as rotas admin em `src/presentation/storefront/content.rs` com `DefaultBodyLimit::max(PHOTO_MAX_BYTES)`, mapeamento de erros refinados (`photo_too_large`, `unsupported_photo_type`, `banner_image_required`, `store_information_draft_missing`, 503) e campos `image`/`logo` nas visões até T010 e T011 passarem

**Checkpoint**: banner publicável com imagem; testes US1 verdes.

---

## Phase 4: User Story 2 — Informações, páginas e banners públicos (P1)

**Goal**: leitura pública pelo slug de informações publicadas, páginas e banners vigentes e imagens publicadas.

**Independent Test**: loja aberta com conteúdo publicado, rascunho e agendado → só o vigente; loja fechada/slug inexistente → 404 idêntico.

### Testes primeiro

- [X] T015 [P] [US2] Escrever testes de aplicação em `tests/unit/content/application.rs` para as leituras públicas: loja não resolvida → None; informações sem versão publicada → None; páginas `draft`/`scheduled` fora da janela ausentes; banners vigentes em ordem por posição/`sort_order`; imagem pública só se referenciada por banner publicado vigente ou logo publicado; `next_change_at` considera itens agendados ainda não vigentes da mesma lista; leitura pública de imagem com `PhotoStorage` falhando → `Storage` (503 sem detalhes), nunca outra imagem (spec FR-012…FR-014, FR-017, Edge Cases; research R6, R11). Rodar e ver falhar
- [X] T016 [P] [US2] Escrever testes HTTP em `tests/integration/storefront_public_api.rs` (imagens de banner/logo semeadas por SQL no fixture — `content_images` + `image_id`/`logo_image_id` — e conteúdo publicado pela API admin; JSON não depende do bucket): `GET /api/v1/public/stores/{slug}/store-information`, `/pages`, `/pages/{page_slug}`, `/banners?placement=` — só publicado/vigente; loja fechada, slug inexistente e slug de outra loja com item → `404` com corpo e status idênticos e `Cache-Control: no-store`; parâmetros `tenant_id` em query/cabeçalho ignorados; respostas sem `tenant_id`, `storage_key`, `status`, `published_by_user_id`, `published_at`, rascunho; `placement` inválido e `limit` fora de 1–100 → 422; slug com maiúsculas normalizado (contracts/public-storefront-api.md; spec FR-010, FR-011, FR-018, FR-019, SC-001, SC-002). Rodar e ver falhar
- [X] T017 [US2] Ampliar o teste `#[ignore]` de T011 (ou criar `public_content_images_are_served_from_object_storage` no mesmo arquivo) para a rota pública `GET /api/v1/public/stores/{slug}/images/{image_id}`: banner publicado → bytes iguais, `Content-Type` correto e `Cache-Control: public, max-age=31536000, immutable`; imagem só do rascunho, banner agendado futuro, banner retirado e imagem de outra loja → 404 `no-store` (spec FR-017, FR-022, SC-004). Rodar e ver falhar

### Implementação

- [X] T018 [US2] Implementar as leituras públicas do Content em `src/content/application.rs`/`src/content/infrastructure.rs` (`PublicContentService` com projeções `PublicStoreInformation`, `PublicPageSummary`, `PublicPage`, `PublicBanner`, `PublicRead<T>`; resolução pela porta `PublicStoreResolution` implementada para `StorefrontResolver` em `src/storefront/application.rs` e injetada no `src/bootstrap.rs` (research R10a); imagem pública lida pelo `PhotoStorage`) até T015 passar
- [X] T019 [US2] Criar `src/presentation/public_storefront.rs` com as rotas públicas de informações, páginas, banners e imagens, `Cache-Control` por `public_max_age`, `404` com `no-store`; registrar em `src/presentation.rs` e no router do `src/bootstrap.rs` sem middleware de autenticação até T016 e T017 passarem

**Checkpoint**: gate parcial — leitor público resolve a loja e recebe só conteúdo vigente.

---

## Phase 5: User Story 3 — Homepage, seções e coleções públicas (P2)

**Goal**: homepage publicada com seções resolvidas e coleção publicada por slug.

**Independent Test**: homepage com seção de cada tipo; coleção `draft` e produtos `draft`/`archived` omitidos; ordem preservada.

### Testes primeiro

- [X] T020 [P] [US3] Escrever testes de aplicação em `tests/unit/storefront/application.rs` para `PublicStorefrontService` com fakes: homepage não publicada → seções vazias; `hero_banners` sem banner vigente omitida; `featured_collection` com coleção `draft` omitida; `featured_products` sem produto elegível omitida; produtos não `active` omitidos preservando a ordem relativa; `text` com título/corpo; coleção `draft`/inexistente → None; `next_change_at` herdado dos banners das seções (spec FR-015, FR-016; research R9, R10). Rodar e ver falhar
- [X] T021 [P] [US3] Escrever testes HTTP em `tests/integration/storefront_public_api.rs` (mesmo fixture com imagens semeadas): `GET /api/v1/public/stores/{slug}/homepage` e `/collections/{collection_slug}` com PostgreSQL — ordem das seções e dos produtos, omissões, rascunho da homepage nunca servido, produto exibe só `id`/`name`/`slug` (sem preço, custo, status, estoque), loja fechada → 404 (spec SC-001). Rodar e ver falhar

### Implementação

- [X] T022 [US3] Implementar `PublicStorefrontService` em `src/storefront/application.rs` e a leitura publicada de homepage/seções/coleções em `src/storefront/infrastructure.rs` usando `published_banners_on_connection` e `active_product_summaries_on_connection` em lote (sem N+1) até T020 passar
- [X] T023 [US3] Adicionar as rotas públicas de homepage e coleção em `src/presentation/public_storefront.rs` e o serviço no `AppState` até T021 passar

---

## Phase 6: User Story 4 — Cache e SEO no contrato público (P3)

**Goal**: diretivas de cache que nunca antecipam agendamento; SEO documentado.

### Testes primeiro

- [X] T024 [P] [US4] Escrever testes HTTP em `tests/integration/storefront_public_api.rs`: página/banner agendado para iniciar em N < 60 s → `max-age` ≤ N nas rotas de páginas, banners e homepage; sem agendamento → `max-age=60`; fim de agendamento em N s → `max-age` ≤ N; respostas 404/422 com `no-store`; SEO (`seo.title`/`seo.description`) presente em informações e páginas (spec FR-020, FR-021, SC-005). Rodar e ver falhar

### Implementação

- [X] T025 [US4] Ajustar o cálculo de `next_change_at` nas leituras e o cabeçalho na apresentação até T024 passar

---

## Phase 7: Polish & cross-cutting

- [X] T026 [P] Criar `docs/openapi-public-storefront.yaml` com todas as rotas, schemas, cabeçalhos `Cache-Control` e erros de [contracts/public-storefront-api.md](contracts/public-storefront-api.md) (corpo texto puro, fallback SEO) e atualizar `docs/openapi-admin-storefront.yaml` com as rotas de imagem/logo, `ContentImage`, campos `image`/`logo` e a regra nova de `banner_image_required` ([contracts/admin-content-images.md](contracts/admin-content-images.md)); `python scripts/validate-openapi.py` passa (spec FR-023, SC-006)
- [X] T027 [P] Redigir `docs/decisions/ADR-029-midia-e-leitura-publica-da-vitrine.md` (imagens por versão e coleta de órfãs, serviço público de imagens e cache imutável com a limitação de retirada, rotas só por slug, elegibilidade de produto `active` até P2-15, cache ≤ 60 s, 404 indistinguível, texto puro) e nota de complemento em `docs/decisions/ADR-028-conteudo-e-identidade-publica-da-vitrine.md`; referência em `docs/arquitetura_plano.md` §5.3/§5.4 (spec FR-024)
- [X] T028 [P] Atualizar `README.md` com os comandos de `storefront_public_api` e do teste `#[ignore]` de imagens, e `.github/workflows/ci.yml` para rodar `cargo test --locked --test storefront_admin_api content_images_are_stored_in_object_storage -- --ignored` (e o teste público de imagens, se separado) no job com SeaweedFS
- [X] T029 Rodar o gate completo (spec SC-006) do [quickstart.md](quickstart.md) (fmt, clippy, check, test, audit, OpenAPI e os testes `#[ignore]` de imagem com SeaweedFS local) e corrigir falhas
- [X] T030 Marcar `[x]` P2-06 a P2-10 em `docs/backend_parte_2_loja.md` somente após T029 passar

---

## Dependencies & Execution Order

- Setup (T001) → Foundational (T002–T008) → US1 (T009–T014) → US2 (T015–T019) → US3 (T020–T023) → US4 (T024–T025) → Polish (T026–T030).
- US2 depende de US1 para banners públicos com imagem; US3 depende de US2 (banners vigentes e resolução pública); US4 depende de US2/US3.
- Dentro de cada fase: testes [P] antes da implementação; implementação na ordem listada.

## Parallel Example

```text
Foundational: T002, T003, T004 em paralelo (arquivos distintos)
US1: T009 e T010 em paralelo; T011 depois de T010 (mesmo arquivo)
US2: T015 e T016 em paralelo
US3: T020 e T021 em paralelo
Polish: T026, T027, T028 em paralelo
```

## Implementation Strategy

MVP = Foundational + US1 (banner publicável com imagem). Em seguida US2 fecha o gate do ciclo (leitura pública segura), US3 completa a homepage e US4 a política de cache. Validar cada checkpoint com os gates antes de seguir.
