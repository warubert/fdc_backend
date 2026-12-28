# Data Model — Catálogo público e preço (Parte 2, Ciclo 3)

## Persistência nova (migration `migrations/0039_storefront_product_publications.sql`)

```text
CREATE EXTENSION IF NOT EXISTS unaccent;

storefront_product_publications
  tenant_id     UUID        NOT NULL
  product_id    UUID        NOT NULL
  published_at  TIMESTAMPTZ NOT NULL DEFAULT now()
  published_by_user_id UUID NOT NULL REFERENCES users (id) ON DELETE RESTRICT  -- ator; padrão da migration 0037; não exposto publicamente
  PRIMARY KEY (tenant_id, product_id)
  FOREIGN KEY (tenant_id, product_id) REFERENCES catalog_products (tenant_id, id) ON DELETE CASCADE
  INDEX (tenant_id, published_at DESC, product_id DESC)
```

- Sem backfill: nenhum produto nasce publicado (clarify Q1).
- A linha existe somente enquanto o produto está publicado; retirar apaga a linha (histórico em `audit_events`).
- `ON DELETE CASCADE` acompanha a remoção do produto (hoje o Catalog não exclui produto, só arquiva).

## Domínio (Storefront, `src/storefront.rs` ou submódulo)

- **ProductPublication** (valor): `product_id: Uuid`, `published_at: i64` (segundos Unix UTC), `published_by_user_id: Uuid`.
- **Visibilidade**: `visible = publicado && catalog_status == active` — função pura `is_visible(published: bool, status: CatalogProductStatus) -> bool` testável sem I/O.
- **Transições**: `not_published --publish(active)--> published`; `published --publish--> published` (no-op, sem auditoria); `published --unpublish--> not_published`; `not_published --unpublish--> 409 invalid_transition`; `publish` com status `draft`/`archived` → `409 product_not_publishable`.

## Domínio de consulta pública (Storefront application, funções puras)

- **PublicCatalogQuery** (validado): `search: Option<SearchTerm>` (2–100 chars, sem controle), `category_slug: Option<String>` (`^[a-z0-9-]+$`), `min_price/max_price: Option<Decimal>` (≥ 0, ≤ 2 casas, ≤ 99999999.99, min ≤ max), `available_only: bool`, `sort: PublicSort {Newest, NameAsc, PriceAsc, PriceDesc}`, `limit: 1..=48 (24)`, `offset: 0..=10000 (0)`. Erros → `PublicCatalogQueryError` → `422 validation_error`.
- **Money**: `amount: Decimal` com escala 2, `currency: "BRL"`.
- **PurchaseState**: `Purchasable | Unavailable`.

## Projeções (lidas por adapters do Catalog; nunca contêm custo, materiais, estoque, chave de storage exposta)

- **ProductCandidate** (interna, para lista): `id`, `name`, `slug`, `published_at`, `variants: Vec<(variant_id, effective_price: Decimal)>` só ativas e com preço efetivo, `photo: Option<ListPhoto>` (foto do produto ou, sem ela, foto principal — posição 0 — da variante ativa mais antiga que tem foto). `ListPhoto = Product | Variant{photo_id}` + `format`.
- **PublicProductListItem**: `id`, `name`, `slug`, `price_range {min, max}: Money` (mínimo e máximo dos preços efetivos das variantes ativas), `photo: Option<PublicPhoto>`, `purchase_state: PurchaseState`.
- **PublicProductDetail**: `id`, `name`, `slug`, `description: Option<String>`, `categories: Vec<{name, slug}>` (ordenadas por nome), `photo: Option<PublicPhoto>`, `variants: Vec<PublicVariant>` (ordem `created_at ASC, id ASC`), `purchase_state`.
- **PublicVariant**: `id`, `name`, `sku`, `options: Vec<{name, value}>` (ordem do Catalog por `option_name_key`), `price: Money`, `photos: Vec<PublicPhoto>` (ordem `position`), `purchase_state`.
- **PublicCategory**: `name`, `slug`, `parent_slug: Option<String>`; ordenadas por `lower(name), id`.
- **PublicPhoto**: `content_type`, `url` (relativa: `/api/v1/public/stores/{store}/products/{slug}/photo` ou `/api/v1/public/stores/{store}/variant-photos/{photo_id}`), `id` só para foto de variante.
- **PublicPhotoContent** (interna): `storage_key`, `format` — usada só para ler do storage.

## Invariantes

- Toda leitura pública recebe `TenantId` resolvido pelo `StorefrontResolver` (slug, vitrine aberta) e passa os IDs publicados aos adapters; nenhum adapter aceita ID de tenant vindo do cliente.
- Variantes sem preço efetivo não existem em produto `active` (ADR-027); defensivamente, adapters omitem variante ativa sem preço efetivo.
- Disponibilidade nunca sai como número: a porta do Inventory devolve só o conjunto de variantes compráveis.
- Produto da lista sem nenhuma variante ativa com preço é omitido (defensivo; não deveria ocorrer em `active`).
