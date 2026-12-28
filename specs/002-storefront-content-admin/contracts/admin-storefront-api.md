# Contrato — API administrativa de conteúdo e vitrine

Fonte de verdade publicada: `docs/openapi-admin-storefront.yaml` (criada na implementação a partir deste documento e validada por `scripts/validate-openapi.py`). Todas as rotas: prefixo `/api/v1`, `Authorization: Bearer <JWT>`, tenant resolvido pela sessão (ativo), erros no schema comum `{"error":{"code","message"}}`. Instantes em segundos Unix (UTC). Listagens: `limit` 1–100 (padrão 50), `offset` 0–10.000.

Permissões: **R** = `storefront.content.read`; **C** = `storefront.content.manage`; **S** = `storefront.settings.manage`.

Erros comuns a todas as rotas: `401 unauthenticated`, `403 forbidden`, `422 validation_error`, `503 service_unavailable`. Recurso de outro tenant e inexistente: `404 not_found` (idêntico).

## Informações da loja

| Método | Caminho | Perm. | Sucesso | Erros específicos |
|---|---|---|---|---|
| GET | `/admin/storefront/store-information` | R | 200 `StoreInformationView` | — |
| PUT | `/admin/storefront/store-information` | C | 200 `StoreInformationView` | 422 |
| POST | `/admin/storefront/store-information/publish` | C | 200 `StoreInformationView` | 409 `store_information_draft_missing` |

`StoreInformationView`: `{ draft: StoreInformation|null, published: StoreInformation|null, published_at: int|null, published_by_user_id: uuid|null }`.

`StoreInformation` (request do PUT = mesmo shape sem metadados): `display_name`, `description`, `contact_email`, `contact_phone`, `address: { street, number, complement, district, city, state, postal_code } | null`, `social_links: { instagram_url, facebook_url, tiktok_url, whatsapp_url, youtube_url }`, `seo: { title, description }`; opcionais nulos.

## Páginas

| Método | Caminho | Perm. | Sucesso | Erros específicos |
|---|---|---|---|---|
| GET | `/admin/storefront/pages?status=&limit=&offset=` | R | 200 `{ items: Page[] }` | 422 |
| POST | `/admin/storefront/pages` | C | 201 `Page` | 409 `page_slug_taken` |
| GET | `/admin/storefront/pages/{page_id}` | R | 200 `Page` | 404 |
| PUT | `/admin/storefront/pages/{page_id}` | C | 200 `Page` | 404, 409 `page_slug_taken`, 409 `page_slug_locked` |
| DELETE | `/admin/storefront/pages/{page_id}` | C | 204 | 404, 409 `content_published` |
| POST | `/admin/storefront/pages/{page_id}/publish` | C | 200 `Page` | 404 |
| POST | `/admin/storefront/pages/{page_id}/schedule` | C | 200 `Page` | 404, 422 (período) |
| POST | `/admin/storefront/pages/{page_id}/unpublish` | C | 200 `Page` | 404, 409 `invalid_transition` |

Request de criação/edição: `{ slug, title, body, seo: { title, description } }`. Schedule: `{ starts_at: int, ends_at: int|null }`.

`Page`: `{ id, slug, status: draft|published|scheduled, scheduled_start_at, scheduled_end_at, is_live: bool, draft: PageContent, published: PageContent|null, published_at, published_by_user_id, unpublished_at, unpublished_by_user_id, created_at, updated_at }` com `PageContent = { title, body, seo }`. `is_live` é calculado no instante da resposta.

## Banners

| Método | Caminho | Perm. | Sucesso | Erros específicos |
|---|---|---|---|---|
| GET | `/admin/storefront/banners?status=&placement=&limit=&offset=` | R | 200 `{ items: Banner[] }` | 422 |
| POST | `/admin/storefront/banners` | C | 201 `Banner` | 422 |
| GET | `/admin/storefront/banners/{banner_id}` | R | 200 `Banner` | 404 |
| PUT | `/admin/storefront/banners/{banner_id}` | C | 200 `Banner` | 404 |
| DELETE | `/admin/storefront/banners/{banner_id}` | C | 204 | 404, 409 `content_published` |
| POST | `/admin/storefront/banners/{banner_id}/publish` | C | 200 `Banner` | 404, 409 `banner_image_required` |
| POST | `/admin/storefront/banners/{banner_id}/schedule` | C | 200 `Banner` | 404, 422, 409 `banner_image_required` |
| POST | `/admin/storefront/banners/{banner_id}/unpublish` | C | 200 `Banner` | 404, 409 `invalid_transition` |

Request: `{ placement: home_hero|home_secondary, sort_order: int, title, subtitle, target_url }`. `Banner` = campos de estado de `Page` (sem `slug`) + `placement`, `sort_order`, `has_image: false`, `draft/published: { title, subtitle, target_url }`.

Nota: criação de banner não é idempotente (retry pode criar duplicata excluível em `draft`).

## Coleções

| Método | Caminho | Perm. | Sucesso | Erros específicos |
|---|---|---|---|---|
| GET | `/admin/storefront/collections?status=&limit=&offset=` | R | 200 `{ items: CollectionSummary[] }` | 422 |
| POST | `/admin/storefront/collections` | C | 201 `Collection` | 409 `collection_slug_taken` |
| GET | `/admin/storefront/collections/{collection_id}` | R | 200 `Collection` | 404 |
| PUT | `/admin/storefront/collections/{collection_id}` | C | 200 `Collection` | 404, 409 `collection_slug_taken`, 409 `collection_slug_locked` |
| DELETE | `/admin/storefront/collections/{collection_id}` | C | 204 | 404, 409 `collection_in_use` |
| POST | `/admin/storefront/collections/{collection_id}/publish` | C | 200 `Collection` | 404 |
| POST | `/admin/storefront/collections/{collection_id}/unpublish` | C | 200 `Collection` | 404, 409 `invalid_transition` |
| POST | `/admin/storefront/collections/{collection_id}/products` | C | 200 `Collection` | 404 (coleção ou produto), 409 `collection_product_duplicate`, 422 (limite) |
| DELETE | `/admin/storefront/collections/{collection_id}/products/{product_id}` | C | 200 `Collection` | 404 |
| PUT | `/admin/storefront/collections/{collection_id}/products/order` | C | 200 `Collection` | 404, 422 (não é permutação exata) |

Requests: `{ name, slug, description }`; adicionar `{ product_id }`; ordem `{ product_ids: uuid[] }`. `Collection`: `{ id, name, slug, description, status: draft|published, product_ids: uuid[] (ordem), published_at, published_by_user_id, unpublished_at, unpublished_by_user_id, created_at, updated_at }`. Publicar uma coleção já publicada é no-op (200, sem auditoria); retirar uma coleção em `draft` responde `409 invalid_transition`, como páginas e homepage.

## Homepage

| Método | Caminho | Perm. | Sucesso | Erros específicos |
|---|---|---|---|---|
| GET | `/admin/storefront/homepage` | R | 200 `Homepage` | — |
| POST | `/admin/storefront/homepage/sections` | C | 201 `Section` | 404 (coleção/produto), 422 (limite/tipo) |
| PUT | `/admin/storefront/homepage/sections/{section_id}` | C | 200 `Section` | 404, 422 (mudança de tipo) |
| DELETE | `/admin/storefront/homepage/sections/{section_id}` | C | 204 | 404 |
| PUT | `/admin/storefront/homepage/sections/order` | C | 200 `Homepage` | 422 (não é permutação exata) |
| POST | `/admin/storefront/homepage/publish` | C | 200 `Homepage` | 409 `homepage_empty` |
| POST | `/admin/storefront/homepage/unpublish` | C | 200 `Homepage` | 409 `invalid_transition` |

Rotas de seção operam só no rascunho; `section_id` publicado não é editável (`404`). `Section`: `{ id, position, kind, banner_placement, collection_id, product_ids, title, body }` com campos conforme o tipo (oneOf por `kind` na OpenAPI). `Homepage`: `{ status, draft_sections: Section[], published_sections: Section[], published_at, published_by_user_id, unpublished_at, unpublished_by_user_id }`.

Nota: criação de seção não é idempotente (retry cria outra seção, excluível).

## Configurações e endereço público

| Método | Caminho | Perm. | Sucesso | Erros específicos |
|---|---|---|---|---|
| GET | `/admin/storefront/settings` | R | 200 `Settings` | — |
| PUT | `/admin/storefront/settings` | S | 200 `Settings` | 422 |
| GET | `/admin/storefront/domains` | R | 200 `{ items: Domain[] }` | — |
| POST | `/admin/storefront/domains` | S | 201 `Domain` | 409 `domain_taken`, 422 (malformado ou limite de 5) |
| DELETE | `/admin/storefront/domains/{domain_id}` | S | 204 | 404 |

`Settings`: `{ public_slug, is_open, currency: "BRL", timezone, updated_at|null }`; PUT `{ is_open, timezone }` (`currency` aceito somente `"BRL"`, opcional). `Domain`: `{ id, hostname, status: pending|verified, created_at }`.

## Auditoria (contrato existente, ampliado)

`GET /api/v1/admin/audit/events` (`docs/openapi-admin-identity.yaml`) passa a listar as ações e entidades de [research.md R13](../research.md#r13--auditoria).
