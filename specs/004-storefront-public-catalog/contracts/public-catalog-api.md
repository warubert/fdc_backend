# Contrato público — catálogo da vitrine

Base: `/api/v1/public/stores/{store_slug}`. Sem autenticação; loja só pelo slug (`StorefrontResolver`, vitrine aberta). Loja ausente/fechada/slug inválido e item não visível → mesmo `404 not_found` com `Cache-Control: no-store`. Documentar em `docs/openapi-public-storefront.yaml`.

## `GET /categories`

`200 {"items": [{"name": "Roupas", "slug": "roupas", "parent_slug": null}, {"name": "Camisetas", "slug": "camisetas", "parent_slug": "roupas"}]}` — só categorias com produto visível (direto ou em descendente) e seus ancestrais; ordem `lower(name), id`. `Cache-Control: public, max-age=60`.

## `GET /products`

Query: `q` (2–100), `category` (`^[a-z0-9-]+$`, inclui descendentes), `min_price`, `max_price` (decimal ≥ 0, ≤ 2 casas, ≤ 99999999.99, min ≤ max), `available_only` (`true`/`false`), `sort` (`newest` padrão | `name_asc` | `price_asc` | `price_desc`), `limit` (1–48, padrão 24), `offset` (0–10000, padrão 0). Inválido → `422 validation_error` (`no-store`).

```json
{
  "items": [{
    "id": "uuid", "name": "Camiseta Básica", "slug": "camiseta-basica",
    "price_range": {"min": {"amount": "59.90", "currency": "BRL"}, "max": {"amount": "69.90", "currency": "BRL"}},
    "photo": {"content_type": "image/webp", "url": "/api/v1/public/stores/minha-loja/products/camiseta-basica/photo"},
    "purchase_state": "purchasable"
  }],
  "total": 1, "limit": 24, "offset": 0
}
```

`photo` é `null` sem foto; quando vem da variante: `{"id": "uuid", "content_type": "...", "url": "/api/v1/public/stores/minha-loja/variant-photos/{photo_id}"}`. `Cache-Control: public, max-age=60`, ou `no-store` se a disponibilidade degradou.

## `GET /products/{product_slug}`

```json
{
  "id": "uuid", "name": "Camiseta Básica", "slug": "camiseta-basica", "description": "…",
  "categories": [{"name": "Camisetas", "slug": "camisetas"}],
  "photo": {"content_type": "image/jpeg", "url": "/api/v1/public/stores/minha-loja/products/camiseta-basica/photo"},
  "purchase_state": "purchasable",
  "variants": [{
    "id": "uuid", "name": "P Azul", "sku": "CAM-P-AZ",
    "options": [{"name": "Cor", "value": "Azul"}, {"name": "Tamanho", "value": "P"}],
    "price": {"amount": "59.90", "currency": "BRL"},
    "photos": [{"id": "uuid", "content_type": "image/webp", "url": "/api/v1/public/stores/minha-loja/variant-photos/uuid"}],
    "purchase_state": "unavailable"
  }]
}
```

Nunca contém: custo, margem, `labor_cost`, `machine_cost`, `loss_percent`, materiais, fornecedores, `stock_quantity`/saldo, `storage_key`, `tenant_id`, status administrativo, autor/ator. `Cache-Control` como na lista.

## `GET /products/{product_slug}/photo`

Binário da foto do produto visível; `Content-Type` do formato; `Cache-Control: public, max-age=60`; `X-Content-Type-Options: nosniff` (já global). Sem foto ou produto não visível → `404`. Storage indisponível → `503 service_unavailable` (`no-store`).

## `GET /variant-photos/{photo_id}`

Binário da foto de variante `active` de produto visível; `Cache-Control: public, max-age=31536000, immutable`. UUID inválido ou não visível → `404`; storage indisponível → `503`.

## Mudança em rotas existentes

`GET /homepage` e `GET /collections/{collection_slug}`: produtos só aparecem se visíveis (publicados **e** `active`).
