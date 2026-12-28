# Implementation Plan: Catálogo público e preço (Parte 2 — Ciclo 3)

**Branch**: `feat/parte-2-ciclo-3-catalogo-publico` | **Date**: 2026-12-27 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/004-storefront-public-catalog/spec.md`

## Summary

Entregar P2-11 a P2-15: publicação/retirada de produto na vitrine (Storefront, tabela `storefront_product_publications`, auditada, `storefront.content.manage`), regra única de visibilidade (publicado **e** `active` no Catalog) aplicada ao novo catálogo público e à homepage/coleções do Ciclo 2; rotas públicas `/api/v1/public/stores/{store_slug}/categories`, `/products`, `/products/{product_slug}`, `/products/{product_slug}/photo` e `/variant-photos/{photo_id}` com variantes, preço efetivo (`{"amount":"59.90","currency":"BRL"}`), fotos servidas pelo backend (variante imutável; produto `public, max-age=60`), estado de compra a partir do Inventory por porta própria com timeout e degradação conservadora (`unavailable` + `no-store`), busca sem acento (`unaccent`), filtros, ordenação e limites validados. Novo ADR-030; OpenAPI pública e admin atualizadas.

## Technical Context

**Language/Version**: Rust (toolchain do CI 1.100.1)

**Primary Dependencies**: Axum 0.8, SQLx 0.9, tokio (timeout), rust_decimal, aws-sdk-s3 (adapter `S3PhotoStorage` existente), async-trait, thiserror, uuid, serde. **Nenhuma dependência nova** (`unaccent` é extensão contrib do PostgreSQL).

**Storage**: PostgreSQL 17 — migration `migrations/0039_storefront_product_publications.sql` (tabela + `CREATE EXTENSION IF NOT EXISTS unaccent`); SeaweedFS (S3) local para fotos.

**Testing**: unitários em `tests/unit/` (via `#[path]`); integração em `tests/integration/` com PostgreSQL real (`TEST_DATABASE_URL`); fotos públicas com SeaweedFS em teste `#[ignore]` rodado explicitamente na CI; OpenAPI por `scripts/validate-openapi.py`.

**Target Platform**: servidor Linux (monólito HTTP)

**Project Type**: web-service (backend modular)

**Performance Goals**: cada leitura pública faz um snapshot com um número fixo de consultas (sem N+1 por produto/variante): candidatos em uma consulta, disponibilidade em uma consulta em lote, detalhe da página em lote; disponibilidade com timeout de 2 s.

**Constraints**: tenant só pelo resolvedor (slug); Storefront não lê tabelas do Catalog/Inventory (adapters `*_on_connection` e porta implementada pelo Inventory); nenhuma chamada de storage dentro de transação; nenhum dado interno nas respostas públicas; cache ≤ 60 s no JSON.

**Scale/Scope**: centenas a poucos milhares de produtos publicados por loja; filtro de disponibilidade, preço, ordenação e paginação em memória sobre os candidatos (revisar se crescer — registrado no ADR-030); 4 rotas admin, 5 rotas públicas novas.

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| Princípio | Avaliação | Status |
|---|---|---|
| I. Monólito modular e ownership | Storefront é dono da publicação; Catalog fornece projeções públicas por adapters `pub(crate)` em `catalog::infrastructure` (recebem IDs publicados como parâmetro); Inventory implementa a porta `VariantAvailabilityReader` definida no Storefront (padrão `VariantStockReader`); domínio sem SQLx/Axum; handlers finos | ✅ |
| II. Isolamento e autorização | Admin: sessão + `storefront.content.read/manage`, tenant da membership, 404 cross-tenant; público: tenant só pelo `StorefrontResolver`; FK composta `(tenant_id, product_id)`; projeções sem custo/margem/materiais/estoque/chave/tenant; teste de varredura de campos proibidos | ✅ |
| III. Test-first | Cada tarefa de implementação precedida de teste que falha: domínio (transições, visibilidade, validação de query, money), aplicação com fakes (autorização, auditoria, degradação), migration, HTTP admin/público com PostgreSQL, fotos com SeaweedFS, arquitetura | ✅ |
| IV. Contratos e integridade | `/api/v1/...`; OpenAPI admin e pública; dinheiro decimal string com moeda; `timestamptz`/segundos Unix; publicação atômica (`ON CONFLICT DO NOTHING` / `DELETE RETURNING`) com auditoria só em mudança efetiva e teste concorrente; publicar idempotente (no-op) | ✅ |
| V. Entrega incremental e simplicidade | Só P2-11..P2-15; sem reserva (P2-34), carrinho, rate limit (P2-42), rota por domínio; sem dependências novas | ✅ |

Re-check pós-design (Fase 1): sem violações; nenhuma entrada em Complexity Tracking.

## Project Structure

### Documentation (this feature)

```text
specs/004-storefront-public-catalog/
├── plan.md
├── research.md
├── data-model.md
├── quickstart.md
├── contracts/
│   ├── admin-product-publication.md
│   └── public-catalog-api.md
├── checklists/requirements.md
├── decisoes-autonomas.md
└── tasks.md
```

### Source Code (repository root)

```text
migrations/0039_storefront_product_publications.sql   # tabela de publicação + unaccent

src/
├── storefront.rs                         # domínio: ProductPublication, is_visible, transições/erros de publicação
├── storefront/application.rs             # StorefrontService: publish/unpublish/list/get publicação (autorização, auditoria);
│                                         # porta ProductPublicationRepository (ou métodos no StorefrontRepository existente)
├── storefront/application/public.rs      # homepage/coleção: inalterado na regra (filtro passa a vir da infra)
├── storefront/application/catalog.rs     # NOVO: PublicCatalogService, PublicCatalogQuery (validação), PublicSort, Money,
│                                         # PurchaseState, portas PublicCatalogReader e VariantAvailabilityReader,
│                                         # função pura de filtro/ordenação/paginação, degradação com timeout
├── storefront/infrastructure.rs          # publicação (ON CONFLICT/DELETE RETURNING + auditoria); eligible_products filtra publicados;
│                                         # impl PublicCatalogReader (snapshot + adapters do Catalog)
├── catalog/application.rs                # tipos de projeção pública (candidato, detalhe, categoria, foto) ao lado de PublicProductSummary
├── catalog/infrastructure.rs             # adapters pub(crate): product_status_on_connection (FOR SHARE), publication_product_summaries_on_connection,
│                                         # public_product_candidates_on_connection, public_product_detail_on_connection,
│                                         # public_categories_on_connection, public_variant_photo_on_connection, public_product_photo_on_connection
├── inventory/infrastructure.rs           # impl VariantAvailabilityReader for PgInventoryRepository
├── bootstrap.rs                          # PublicCatalogService no AppState (resolver, reader, availability, PhotoStorage)
├── presentation/storefront.rs            # + mod products (rotas admin de publicação)
├── presentation/storefront/products.rs   # NOVO: rotas admin /api/v1/admin/storefront/products...
└── presentation/public_storefront.rs     # + rotas públicas de catálogo e fotos (dividir em public_storefront/{content,catalog}.rs se passar de ~800 linhas)

tests/
├── unit/storefront.rs                    # transições/visibilidade
├── unit/storefront/application.rs        # publicação com fakes (autorização, auditoria, no-op, 409)
├── unit/storefront/application/catalog.rs # NOVO: validação de query, ordenação, filtros, paginação, money, degradação
├── integration/storefront_admin_api.rs   # rotas admin de publicação, concorrência
├── integration/storefront_public_api.rs  # catálogo público, homepage/coleções com publicação, varredura de campos, cache;
│                                         # + public_catalog_photos_are_served_from_object_storage (#[ignore], SeaweedFS)
├── integration/migrations.rs             # tabela, FK composta, unaccent
└── integration/architecture_boundaries.rs # Storefront não referencia tabelas catalog_/inventory_ fora dos adapters

docs/
├── decisions/ADR-030-catalogo-publico-e-publicacao-de-produto.md   # novo (R1–R13 do research)
├── decisions/ADR-029-midia-e-leitura-publica-da-vitrine.md          # nota "complementado/alterado pelo ADR-030"
├── decisions/ADR-028-conteudo-e-identidade-publica-da-vitrine.md    # nota de complemento
├── openapi-public-storefront.yaml        # rotas e schemas de catálogo/fotos
├── openapi-admin-storefront.yaml         # rotas de publicação
├── arquitetura_plano.md                  # §5.3 cita ADR-030
└── backend_parte_2_loja.md               # [x] P2-11..P2-15 só após aceite
README.md                                 # comandos dos testes novos
.github/workflows/ci.yml                  # roda o teste #[ignore] de fotos públicas com SeaweedFS
```

**Structure Decision**: a leitura pública de catálogo fica no Storefront (dono da publicação e da resolução da loja), num submódulo `application/catalog.rs` para não inchar `application.rs`; as projeções vêm do Catalog por adapters explícitos e a disponibilidade do Inventory por porta definida pelo consumidor.

## Design Notes

- **Fluxo da lista** (research R6/R7): resolver loja → `PublicCatalogReader::product_candidates(tenant, search, category)` (snapshot: IDs publicados → adapter do Catalog) → `VariantAvailabilityReader::purchasable_variants(tenant, todas as variantes candidatas)` com `timeout(2s)` → função pura aplica preço, `available_only`, ordenação e paginação → monta itens com foto/price_range/purchase_state → `PublicRead`/flag `cacheable`.
- **Detalhe**: snapshot → adapter de detalhe → disponibilidade das variantes do produto → projeção. Produto não visível → `None` → 404.
- **Fotos**: reader devolve `PublicPhotoContent` (chave + formato) só se visível; serviço lê do `PhotoStorage` fora de transação; erro de storage → `503`.
- **Cache**: handler escolhe `public, max-age=60` ou `no-store` conforme a flag de degradação; fotos conforme R9.
- **Erros novos**: `409 product_not_publishable`; reutilizar `invalid_transition`, `validation_error`, `not_found`, `service_unavailable` (ADR-016).
- **Homepage/coleções**: `eligible_products` lê os publicados da própria tabela e intersecta antes do adapter de produtos ativos.
- **Sem rate limit novo** (P2-42).

## Complexity Tracking

Sem violações da constituição.
