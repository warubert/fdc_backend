# Implementation Plan: Conteúdo e edição da vitrine (Parte 2 — Ciclo 1)

**Branch**: `feat/parte-2-ciclo-1-conteudo-vitrine` | **Date**: 2026-12-27 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/002-storefront-content-admin/spec.md`

## Summary

Entregar P2-01 a P2-05: ADR do modelo de conteúdo e da identidade pública da loja (ADR-028), dois contextos novos no monólito — `content` (informações da loja, páginas, banners com draft/published/scheduled) e `storefront` (configurações públicas, domínios pendentes, coleções de merchandising, homepage com seções tipadas e resolução pública por slug) — e a API administrativa `/api/v1/admin/storefront/*` com permissões novas, auditoria de publicação, OpenAPI e testes de domínio, aplicação, PostgreSQL e HTTP. Banners já têm o ciclo de vida e as rotas completas, mas publicar/agendar responde `409 banner_image_required` até o Ciclo 2 trazer a imagem. Nenhuma rota pública, mídia, frontend ou pagamento.

## Technical Context

**Language/Version**: Rust (toolchain do CI 1.100.1), edição do `Cargo.toml` existente

**Primary Dependencies**: Axum 0.8, SQLx 0.9 (PostgreSQL), async-trait, thiserror, uuid, serde, `slug` (já presentes). **Nenhuma dependência nova.**

**Storage**: PostgreSQL 17 (Compose); migration nova `migrations/0037_storefront_content.sql`

**Testing**: `cargo test` — unitários em `tests/unit/` (via `#[path]`), integração em `tests/integration/` com PostgreSQL real (`TEST_DATABASE_URL`), validação OpenAPI por `scripts/validate-openapi.py`

**Target Platform**: servidor Linux (monólito HTTP)

**Project Type**: web-service (backend modular)

**Performance Goals**: operações administrativas de conteúdo com consultas indexadas por `tenant_id`; sem metas específicas além das rotas administrativas existentes

**Constraints**: tenant sempre da sessão; transações curtas; sem chamadas externas; limites de paginação e de tamanho (spec, Assumptions); instantes em segundos Unix no contrato (research R14)

**Scale/Scope**: por loja — até 200 produtos por coleção, 30 seções na homepage, 24 produtos por seção, 5 domínios; ~40 rotas administrativas novas

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| Princípio | Avaliação | Status |
|---|---|---|
| I. Monólito modular e ownership | Dois módulos novos (`content`, `storefront`) com camadas domínio/aplicação/infra/apresentação; acesso a Catalog e Identity só por adapters explícitos (`product_exists_on_connection`, `tenant_slug_on_connection`, `tenant_id_by_slug_on_connection`, `record_audit_event_on_connection`); domínio sem Axum/SQLx; sem repositório genérico | ✅ |
| II. Isolamento de tenant e autorização | Tenant da sessão; FKs compostas `(tenant_id, id)`; 404 idêntico para estrangeiro/inexistente; permissões novas separadas do catálogo; domínio não verificado nunca resolve; nenhuma rota pública neste ciclo | ✅ |
| III. Test-first | TDD obrigatório pelo AGENTS.md; testes de domínio, aplicação (fakes), migrations/constraints, HTTP e arquitetura planejados antes de cada implementação em `tasks.md` | ✅ |
| IV. Contratos e integridade | Rotas em `/api/v1`; OpenAPI nova + atualização da OpenAPI de identidade (auditoria); CHECKs, FKs, unicidade e transações curtas; UUID e `timestamptz`; idempotência definida (R15); concorrência por `FOR UPDATE` e unicidade testada | ✅ |
| V. Entrega incremental e simplicidade | Só P2-01 a P2-05; mídia, leitura pública e publicação de produto ficam nos ciclos seguintes; sem dependências novas; decisões abertas resolvidas no clarify | ✅ |

Re-check pós-design (Fase 1): sem violações; nenhuma entrada em Complexity Tracking.

## Project Structure

### Documentation (this feature)

```text
specs/002-storefront-content-admin/
├── plan.md
├── research.md
├── data-model.md
├── quickstart.md
├── contracts/
│   └── admin-storefront-api.md
├── checklists/requirements.md
├── decisoes-autonomas.md
└── tasks.md            # /speckit-tasks
```

### Source Code (repository root)

```text
src/
├── lib.rs                         # + pub mod content; pub mod storefront;
├── bootstrap.rs                   # + ContentService, StorefrontService no AppState
├── identity.rs                    # + Permission::StorefrontContentRead/Manage, StorefrontSettingsManage e matriz
├── identity/application.rs        # + AUDIT_ACTIONS / AUDIT_ENTITY_TYPES
├── identity/infrastructure.rs     # + tenant_slug_on_connection, tenant_id_by_slug_on_connection
├── catalog/infrastructure.rs      # + product_exists_on_connection
├── content.rs                     # domínio: StoreInformation, ContentPage, Banner, PublicationState, Schedule
├── content/application.rs         # ContentService, ContentRepository (porta), erros
├── content/infrastructure.rs      # PgContentRepository
├── storefront.rs                  # domínio: StorefrontSettings, Hostname, StoreDomain, StoreCollection, HomepageSection, ordem
├── storefront/application.rs      # StorefrontService, StorefrontResolver, StorefrontRepository (porta)
├── storefront/infrastructure.rs   # PgStorefrontRepository
├── presentation.rs                # + pub mod storefront;
└── presentation/storefront.rs     # rotas /api/v1/admin/storefront/* (conteúdo e vitrine)

migrations/0037_storefront_content.sql

tests/
├── unit/content.rs
├── unit/content/application.rs
├── unit/storefront.rs
├── unit/storefront/application.rs
├── unit/identity.rs               # ampliado (matriz)
├── integration/storefront_admin_api.rs   # novo [[test]] no Cargo.toml
├── integration/migrations.rs      # ampliado
└── integration/architecture_boundaries.rs # ampliado

docs/
├── decisions/ADR-028-conteudo-e-identidade-publica-da-vitrine.md
├── decisions/ADR-003-autorizacao-equipe-auditoria.md   # nota de permissões storefront
├── openapi-admin-storefront.yaml
├── openapi-admin-identity.yaml    # ações/entidades de auditoria
├── arquitetura_plano.md           # §5.3/§5.4: referência ao ADR-028
└── backend_parte_2_loja.md        # [x] P2-01..P2-05 só após aceite
README.md                          # comando do teste storefront_admin_api
```

**Structure Decision**: segue o layout dos contextos existentes (`promotions`, `customers`): um arquivo de domínio por contexto e submódulos `application`/`infrastructure`, apresentação em `src/presentation/`. Uma única camada de apresentação `presentation/storefront.rs` agrupa as rotas `/admin/storefront/*` dos dois contextos para manter um contrato OpenAPI único; os handlers chamam `ContentService` ou `StorefrontService` conforme o recurso. Se o arquivo passar de ~1.000 linhas, divide-se em `presentation/storefront/content.rs` e `presentation/storefront/layout.rs`, mantendo o mesmo `router()`.

## Design Notes

- **Transações**: cada caso de uso de escrita roda em uma transação curta no repositório (padrão dos repositórios existentes), com `SELECT … FOR UPDATE` na entidade e gravação do evento de auditoria na mesma transação. O domínio recebe e devolve valores; nada de `sqlx::Transaction` fora da infraestrutura.
- **Relógio**: casos de uso recebem o instante atual por uma porta `Clock` simples (ou parâmetro) para testes determinísticos de vigência e agendamento; o padrão é `SystemTime::now()` em segundos Unix.
- **Erros refinados**: códigos HTTP específicos (`banner_image_required`, `page_slug_taken`, `page_slug_locked`, `collection_slug_taken`, `collection_slug_locked`, `collection_in_use`, `collection_product_duplicate`, `content_published`, `invalid_transition`, `store_information_draft_missing`, `homepage_empty`, `domain_taken`) via `ApiError::refined` (ADR-016), documentados na OpenAPI.
- **Vigência**: `is_live` calculado no domínio no momento da resposta; nada é alterado por tempo.
- **Resolução pública**: `StorefrontResolver` testado sem rota; a rota pública é P2-08.

## Complexity Tracking

Sem violações da constituição.
