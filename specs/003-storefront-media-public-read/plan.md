# Implementation Plan: Mídia e leitura pública de conteúdo (Parte 2 — Ciclo 2)

**Branch**: `feat/parte-2-ciclo-2-midia-leitura-publica` | **Date**: 2026-12-27 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/003-storefront-media-public-read/spec.md`

## Summary

Entregar P2-06 a P2-10: imagens de conteúdo (imagem do banner, obrigatória para publicar, e logo opcional das informações da loja) guardadas no object storage pelo módulo compartilhado `media`, com registros próprios do Content (`content_images`) referenciados por versão (rascunho/publicada); rotas administrativas de envio/leitura/remoção; e a primeira API pública da Parte 2, `/api/v1/public/stores/{store_slug}/…`, servindo informações da loja, páginas e banners vigentes, homepage com seções resolvidas, coleções publicadas com produtos `active` do Catalog e as imagens publicadas por rota pública do backend com cache imutável. Respostas de conteúdo têm `Cache-Control` de até 60 s, limitado pelo próximo início/fim de agendamento; 404 público com `no-store`. Novo ADR-029 e novo contrato `docs/openapi-public-storefront.yaml`.

## Technical Context

**Language/Version**: Rust (toolchain do CI 1.100.1)

**Primary Dependencies**: Axum 0.8, SQLx 0.9, aws-sdk-s3 (já usado pelo adapter `S3PhotoStorage`), async-trait, thiserror, uuid, serde. **Nenhuma dependência nova.**

**Storage**: PostgreSQL 17 — migration `migrations/0038_content_images.sql`; SeaweedFS (S3) local do Compose, mesmo bucket das fotos.

**Testing**: unitários em `tests/unit/` (via `#[path]`); integração em `tests/integration/` com PostgreSQL real (`TEST_DATABASE_URL`) e, para imagens, SeaweedFS local (`TEST_S3_*`, teste `#[ignore]` rodado explicitamente na CI); OpenAPI por `scripts/validate-openapi.py`.

**Target Platform**: servidor Linux (monólito HTTP)

**Project Type**: web-service (backend modular)

**Performance Goals**: leituras públicas com consultas indexadas por `tenant_id` e no máximo um round-trip por bloco (seções resolvidas em lote, produtos em lote por `ANY($ids)`), sem N+1 por item.

**Constraints**: tenant só pelo resolvedor (slug); nenhuma chamada de storage dentro de transação; corpo de upload limitado a 5 MiB no transporte; respostas públicas sem dados privados; cache ≤ 60 s nunca antecipando agendamento.

**Scale/Scope**: por loja — 1 imagem por banner/versão, 1 logo por versão, ≤ 30 seções, ≤ 200 produtos por coleção, ≤ 24 por seção, páginas paginadas (≤ 100 por página); 6 rotas admin novas e 7 rotas públicas.

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| Princípio | Avaliação | Status |
|---|---|---|
| I. Monólito modular e ownership | Content é dono das imagens (`content_images`); `media` só valida e armazena (sem conhecer contextos); Storefront obtém banners vigentes e produtos públicos por adapters explícitos (`content::infrastructure::published_banners_on_connection`, `catalog::infrastructure::active_product_summaries_on_connection`); domínios `content`/`storefront` continuam sem se importar; handlers públicos finos chamando casos de uso | ✅ |
| II. Isolamento e autorização | Rotas admin exigem sessão + `storefront.content.read/manage`; rotas públicas resolvem tenant só pelo slug via `StorefrontResolver` (vitrine aberta), nunca por ID; 404 idêntico; projeções públicas sem tenant, chave, status, autor ou custo; FK composta `(tenant_id, image_id)`; imagem pública só se publicada e vigente | ✅ |
| III. Test-first | TDD (AGENTS.md): cada tarefa de implementação precedida por teste que falha — domínio, aplicação com fakes de repositório/storage, migration, HTTP público com PostgreSQL, imagem com SeaweedFS, arquitetura | ✅ |
| IV. Contratos e integridade | `/api/v1/public/...` e `/api/v1/admin/...`; OpenAPI pública nova + admin atualizada; CHECK de banner publicado com imagem; transações curtas com `FOR UPDATE`; limpeza pós-commit; concorrência de upload testada; idempotência: PUT de imagem não é idempotente por conteúdo (cada envio gera novo ID), mas o estado final é "uma imagem no rascunho" — documentado | ✅ |
| V. Entrega incremental e simplicidade | Só P2-06 a P2-10; catálogo público/preço/fotos do catálogo (Ciclo 3), publicação de produto (P2-15) e rotas por domínio (sem verificação) fora; sem dependências novas | ✅ |

Re-check pós-design (Fase 1): sem violações; nenhuma entrada em Complexity Tracking.

## Project Structure

### Documentation (this feature)

```text
specs/003-storefront-media-public-read/
├── plan.md
├── research.md
├── data-model.md
├── quickstart.md
├── contracts/
│   ├── admin-content-images.md
│   └── public-storefront-api.md
├── checklists/requirements.md
├── decisoes-autonomas.md
└── tasks.md
```

### Source Code (repository root)

```text
migrations/0038_content_images.sql            # content_images, image_id/logo_image_id, CHECK banner publicado com imagem

src/
├── media.rs                                  # só comentário de módulo (Content passa a usar)
├── content.rs                                # ContentImageId, ContentImageMetadata; BannerContent.image; StoreInformation.logo;
│                                             # Banner::set_image/has_image; PublicationState::next_change_after; public_max_age
├── content/application.rs                    # ContentService: set/get/delete banner image e logo (PhotoStorage);
│                                             # PublicContentService (ou métodos públicos) — info, páginas, banners, imagem pública;
│                                             # porta ContentImageRepository; projeções Public*; PublicRead<T>
├── content/infrastructure.rs                 # PgContentRepository: imagens, coleta de órfãs, leituras publicadas;
│                                             # pub fn published_banners_on_connection (adapter p/ Storefront)
├── catalog/infrastructure.rs                 # pub fn active_product_summaries_on_connection (adapter p/ Storefront)
├── storefront/application.rs                 # PublicStorefrontService: homepage e coleção públicas (porta de leitura);
│                                             # usa StorefrontResolver
├── storefront/infrastructure.rs              # leitura publicada de homepage/seções/coleções + adapters Content/Catalog
├── bootstrap.rs                              # ContentService recebe Arc<dyn PhotoStorage>; serviços públicos no AppState
├── presentation.rs                           # + pub mod public_storefront;
├── presentation/storefront/content.rs        # rotas admin de imagem do banner e do logo (DefaultBodyLimit 5 MiB)
└── presentation/public_storefront.rs         # rotas /api/v1/public/stores/{store_slug}/…, Cache-Control

tests/
├── unit/content.rs                           # ampliado
├── unit/content/application.rs               # ampliado (fakes de PhotoStorage e repositório)
├── unit/storefront/application.rs            # ampliado (homepage/coleção públicas)
├── integration/storefront_public_api.rs      # novo [[test]] no Cargo.toml (PostgreSQL)
├── integration/storefront_admin_api.rs       # + content_images_are_stored_in_object_storage (#[ignore], SeaweedFS)
├── integration/migrations.rs                 # ampliado
└── integration/architecture_boundaries.rs    # ampliado

docs/
├── decisions/ADR-029-midia-e-leitura-publica-da-vitrine.md   # novo
├── decisions/ADR-028-conteudo-e-identidade-publica-da-vitrine.md  # nota "complementado pelo ADR-029"
├── openapi-public-storefront.yaml            # novo
├── openapi-admin-storefront.yaml             # rotas/campos de imagem
├── arquitetura_plano.md                      # §5.3/§5.4: referência ao ADR-029
└── backend_parte_2_loja.md                   # [x] P2-06..P2-10 só após aceite
README.md                                     # comandos dos testes novos
.github/workflows/ci.yml                      # roda o teste #[ignore] de imagens com SeaweedFS
```

**Structure Decision**: segue os contextos `content`/`storefront` do Ciclo 1. As rotas públicas ficam em um arquivo de apresentação próprio (`presentation/public_storefront.rs`) para separar o contrato público do administrativo, com um único `router()` mesclado no bootstrap. Se passar de ~800 linhas, divide-se em `public_storefront/content.rs` e `public_storefront/layout.rs`.

## Design Notes

- **Upload** (research R3): validar → conferir item → `put_photo` → transação (lock, inserir imagem, apontar rascunho, coletar órfãs) → commit → apagar objetos órfãos; erro na transação apaga o objeto recém-enviado. Mesmo padrão de `MaterialsService::set_material_photo`.
- **Coleta de órfãs**: função de infraestrutura `delete_unreferenced_images(tx, tenant_id, candidate_ids) -> Vec<String /*storage_key*/>` usada no fim de cada transação que muda referências; o caso de uso apaga os objetos depois do commit e registra `tracing::warn!` em falha.
- **Erros refinados** (ADR-016): reutilizar `photo_too_large`, `unsupported_photo_type`, `banner_image_required`, `store_information_draft_missing`; `503 service_unavailable` para storage.
- **Leituras públicas**: casos de uso recebem `PublicStoreAddress::Slug` e resolvem a loja — o `PublicContentService` (Content) pela porta `PublicStoreResolution` implementada para `StorefrontResolver` (research R10a), o `PublicStorefrontService` pelo `StorefrontResolver` direto — e devolvem `Option<PublicRead<T>>` (None → 404). O handler só traduz para HTTP e calcula `Cache-Control` a partir de `next_change_at` com `public_max_age`.
- **Relógio**: os serviços já usam `now()` em segundos Unix; os fakes de teste injetam o instante como no Ciclo 1.
- **Sem rate limit novo** (Ciclo 9, P2-42).

## Complexity Tracking

Sem violações da constituição.
