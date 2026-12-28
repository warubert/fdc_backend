# Quickstart — validar o Ciclo 2 da Parte 2

## Pré-requisitos

- Compose local ativo: `docker compose up -d` (PostgreSQL e SeaweedFS).
- Base dedicada de testes (nunca a principal) e SeaweedFS local para os testes de imagem:

```bash
export TEST_DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test
export TEST_S3_ENDPOINT=http://127.0.0.1:8333
export TEST_S3_ACCESS_KEY_ID=fdc-local-access-key
export TEST_S3_SECRET_ACCESS_KEY=fdc-local-secret-key
```

- Ambiente virtual fora do repositório com `scripts/requirements-openapi.txt` (README).
- Se testes de imagem responderem 503 no upload, ver buckets de teste órfãos no SeaweedFS (apagar só `fdc-*` criados por testes).

## Cenários e comandos

| # | Cenário (spec) | Comando | Resultado esperado |
|---|---|---|---|
| 1 | Banner publicável com imagem; logo versionado; `next_change_after`; `public_max_age` (US1, US4, FR-004/008/021) | `cargo test --locked --lib -- content` | unitários passam sem I/O |
| 2 | Casos de uso com fakes: validação antes do storage, falha de storage sem referência, limpeza do objeto enviado em erro, autorização R/C, leitura pública só vigente, loja fechada = 404 (US1–US3, FR-003/006/007/011/014) | `cargo test --locked --lib -- content::application storefront::application` | passam |
| 3 | Migration: FKs compostas de imagem, CHECK de banner publicado com imagem, cascata do tenant (FR-002) | `cargo test --locked --test migrations -- content_images` | passam |
| 4 | Leitura pública com PostgreSQL: rascunho/agendado/coleção draft/produto não ativo ausentes; 404 idêntico; Cache-Control; sem campos privados (US2–US4, SC-001/002/005) | `cargo test --locked --test storefront_public_api` | passa e limpa os dados |
| 5 | Imagens com SeaweedFS real: envio, troca, publicação, imagem pública imutável, imagem não vigente 404, cross-tenant 404, concorrência (US1, SC-003/004) | `cargo test --locked --test storefront_admin_api content_images_are_stored_in_object_storage -- --ignored` | passa; bucket temporário removido |
| 6 | Fronteiras: Storefront só usa adapters do Content/Catalog; domínios não se importam | `cargo test --locked --test architecture_boundaries` | passa |
| 7 | Contratos | `python scripts/validate-openapi.py` | todos válidos, inclusive `openapi-public-storefront.yaml` |

## Gate completo (antes de push)

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo check --locked
cargo test --locked
cargo audit
python scripts/validate-openapi.py
```

O teste ignorado do cenário 5 MUST ser acrescentado ao job de integração em `.github/workflows/ci.yml`, ao lado dos testes de foto existentes.

## Verificação manual opcional

1. Abrir a vitrine (`PUT /api/v1/admin/storefront/settings` com `is_open: true`).
2. `PUT /api/v1/admin/storefront/banners/{id}/image` com um PNG → 200; `POST …/publish` → 200.
3. `GET /api/v1/public/stores/{slug}/banners` → banner com `image.url`; `GET` dessa URL → PNG com `Cache-Control: public, max-age=31536000, immutable`.
4. Fechar a vitrine → todas as rotas públicas `404` com `no-store`.
