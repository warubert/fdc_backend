# Quickstart — validar o catálogo público (Parte 2, Ciclo 3)

## Pré-requisitos

- Serviços locais do Compose (`docker compose up -d postgres seaweedfs`), base de teste dedicada (nunca a principal), variáveis de `.env.example`.
- Dependências do validador OpenAPI instaladas em venv fora do repositório (`scripts/requirements-openapi.txt`).

```bash
export TEST_DATABASE_URL=postgres://DB_USER:DB_PASSWORD@127.0.0.1:5432/fdc_backend_test
export DATABASE_URL=$TEST_DATABASE_URL
```

## Cenários

1. **Migration e constraints** — `cargo test --locked --test migrations -- product_publications`: tabela criada, FK composta impede publicar produto de outro tenant, `unaccent` disponível.
2. **Publicação admin** — `cargo test --locked --test storefront_admin_api -- product_publication`: publicar `active` (200 + 1 evento de auditoria), `draft`/`archived` → 409 `product_not_publishable`, repetir publicar → no-op sem auditoria, retirar não publicado → 409 `invalid_transition`, `auditor` → 403, sem sessão → 401, produto de outra loja → 404, publicações concorrentes → um evento.
3. **Catálogo público** — `cargo test --locked --test storefront_public_api -- catalog`: lista só visíveis da loja; paginação e limites (422); busca sem acento/maiúsculas e com `%`/`_` literais; filtro por categoria com descendentes; faixa de preço; `available_only`; ordenações com desempate; detalhe com preço efetivo, variantes ativas e fotos em ordem; categorias só com produto visível + ancestrais; varredura de campos proibidos (custo, margem, materiais, estoque, storage_key, tenant_id); loja fechada/slug inválido → 404 `no-store`; `Cache-Control` 60 s; homepage/coleções omitem produto `active` não publicado.
4. **Disponibilidade degradada** — testes unitários de `PublicCatalogService` com fake de `VariantAvailabilityReader` que falha/excede o tempo: todas as variantes `unavailable`, flag de `no-store`, `available_only` → lista vazia.
5. **Fotos públicas (SeaweedFS)** —
   ```bash
   TEST_S3_ENDPOINT=http://127.0.0.1:8333 \
   TEST_S3_ACCESS_KEY_ID=fdc-local-access-key \
   TEST_S3_SECRET_ACCESS_KEY=fdc-local-secret-key \
   cargo test --locked --test storefront_public_api public_catalog_photos_are_served_from_object_storage -- --ignored
   ```
   Foto de variante visível com cache imutável; foto do produto com `public, max-age=60`; produto não publicado ou variante arquivada → 404.
6. **Gates do CI** — ver `AGENTS.md` (fmt, clippy, check, test, audit, validate-openapi) e os testes `--ignored` do workflow.

## Resultado esperado

Todos os cenários passam; OpenAPI valida; nenhuma resposta pública contém dado interno.
