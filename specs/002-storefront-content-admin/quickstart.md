# Quickstart — validar o Ciclo 1 da Parte 2

## Pré-requisitos

- Serviços locais do Compose ativos: `docker compose up -d` (PostgreSQL é o único necessário para este ciclo).
- Base dedicada de testes `fdc_backend_test` (nunca a base principal), variáveis de aplicação conforme `.env.example`.
- Ambiente virtual fora do repositório com `scripts/requirements-openapi.txt` para validar a OpenAPI (ver README).

```bash
export TEST_DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test
export DATABASE_URL=$TEST_DATABASE_URL
```

## Cenários e comandos

| # | Cenário (spec) | Comando | Resultado esperado |
|---|---|---|---|
| 1 | Máquina de estados, vigência, validações, hostname, fuso, permutação (US1–US4, FR-010/011/014) | `cargo test --locked --lib -- content storefront` | unitários passam sem banco |
| 2 | Matriz de permissões (FR-021) | `cargo test --locked --lib -- identity` | `catalog_manager` sem `storefront.settings.manage`; `auditor` só leitura |
| 3 | Casos de uso com fakes: `banner_image_required`, no-op idempotente, resolução pública (FR-005, FR-010a) | `cargo test --locked --lib -- content::application storefront::application` | passam |
| 4 | Constraints, unicidade global de domínio, FKs tenant-scoped, CHECK de auditoria (SC-004, SC-006) | `cargo test --locked --test migrations -- storefront` | passam com schema isolado |
| 5 | Fluxo HTTP completo: rascunho → agendamento → publicação → retirada; banner recusado; coleção e homepage; 401/403/404 cross-tenant; catálogo inalterado; auditoria (US1–US5, SC-001…SC-005) | `cargo test --locked --test storefront_admin_api` | passa e limpa os dados criados |
| 6 | Fronteiras entre contextos (FR-019) | `cargo test --locked --test architecture_boundaries` | Storefront/Content sem SQL em tabelas de Catalog/Identity/audit |
| 7 | Contrato (FR-023, SC-007) | `python scripts/validate-openapi.py` | todos os `docs/openapi-*.yaml` válidos, inclusive `openapi-admin-storefront.yaml` |

## Gate completo (antes de qualquer push)

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo check --locked
cargo test --locked
cargo audit
python scripts/validate-openapi.py
```

## Verificação manual opcional (API local)

Com a API rodando (`cargo run`) e um token de `owner`:

1. `PUT /api/v1/admin/storefront/store-information` com `display_name` → `draft` preenchido, `published = null`.
2. `POST /api/v1/admin/storefront/store-information/publish` → `published_at` preenchido.
3. `POST /api/v1/admin/storefront/pages` e `POST …/pages/{id}/schedule` com `starts_at` futuro → `status = scheduled`, `is_live = false`.
4. `POST /api/v1/admin/storefront/banners` e `POST …/banners/{id}/publish` → `409 banner_image_required`.
5. `GET /api/v1/admin/audit/events` → eventos `content.store_information.published` e `content.page.scheduled`.
