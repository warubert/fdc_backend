# Data Model — Conteúdo e edição da vitrine (Parte 2, Ciclo 1)

Migration única: `migrations/0037_storefront_content.sql`. Todas as tabelas de negócio têm `tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE`, IDs `UUID`, instantes `timestamptz` UTC. FKs entre tabelas que não são de cascata usam `NO ACTION`, nunca `RESTRICT`, para que a remoção do tenant em cascata (migration 0024) não falhe. Colunas de autor (`*_by_user_id`) referenciam `users(id) ON DELETE RESTRICT`, como `audit_events.actor_user_id`, para preservar a autoria mesmo depois da remoção da membership.

## Content Management (`content`)

### StoreInformation — `content_store_information_versions`

Uma linha por `(tenant_id, version_kind)`; `version_kind IN ('draft','published')`.

| Campo | Tipo | Regra |
|---|---|---|
| tenant_id | UUID | PK (com version_kind) |
| version_kind | TEXT | `draft` \| `published` |
| display_name | TEXT | obrigatório, 1–120 |
| description | TEXT NULL | até 500 |
| contact_email | TEXT NULL | e-mail válido, até 254, minúsculas |
| contact_phone | TEXT NULL | 8–20 `[0-9 +()-]` |
| address_street, address_number, address_complement, address_district | TEXT NULL | até 120 cada |
| address_city | TEXT NULL | até 120; exige `address_state` |
| address_state | TEXT NULL | sigla UF (27) ; exige `address_city` |
| address_postal_code | TEXT NULL | 8 dígitos normalizados |
| instagram_url, facebook_url, tiktok_url, whatsapp_url, youtube_url | TEXT NULL | `https://`, até 2.048 |
| seo_title | TEXT NULL | até 70 |
| seo_description | TEXT NULL | até 160 |
| updated_at | TIMESTAMPTZ | |
| updated_by_user_id | UUID | FK users |

Metadados de publicação em `content_store_information (tenant_id PK, published_at NULL, published_by_user_id NULL)`.

Operações: gravar rascunho (upsert `draft`), publicar (copia `draft` → `published`; no-op se iguais; exige rascunho existente, senão `409` `store_information_draft_missing`).

### ContentPage — `content_pages` + `content_page_versions`

`content_pages`:

| Campo | Tipo | Regra |
|---|---|---|
| id | UUID | PK; UNIQUE (tenant_id, id) |
| tenant_id | UUID | |
| slug | TEXT | normalizado, 1–80, UNIQUE (tenant_id, slug); muda só em `draft` |
| status | TEXT | `draft` \| `published` \| `scheduled` |
| scheduled_start_at | TIMESTAMPTZ NULL | obrigatório sse `scheduled` |
| scheduled_end_at | TIMESTAMPTZ NULL | só em `scheduled`; `> scheduled_start_at` |
| published_at, published_by_user_id | NULL | última publicação/agendamento; obrigatórios em `published`/`scheduled` |
| unpublished_at, unpublished_by_user_id | NULL | última retirada |
| created_at, updated_at | TIMESTAMPTZ | |

`content_page_versions (page_id, tenant_id, version_kind, title 1–120, body 1–20.000, seo_title ≤70 NULL, seo_description ≤160 NULL, updated_at)`, PK `(page_id, version_kind)`, FK `(tenant_id, page_id) → content_pages (tenant_id, id) ON DELETE CASCADE`. Linha `published` existe sse `status IN ('published','scheduled')` (garantido na aplicação/transação; testado em integração).

CHECKs: `(status = 'scheduled') = (scheduled_start_at IS NOT NULL)`; `scheduled_end_at IS NULL OR (status = 'scheduled' AND scheduled_end_at > scheduled_start_at)`; `(status = 'draft') OR (published_at IS NOT NULL AND published_by_user_id IS NOT NULL)`.

Exclusão: só em `draft` (`409` `content_published` caso contrário).

### Banner — `content_banners` + `content_banner_versions`

`content_banners`: mesmos campos de estado/agendamento/auditoria de `content_pages`, sem slug, mais `placement IN ('home_hero','home_secondary')` (editável; é atributo da entidade, não da versão) e `sort_order INTEGER` (0–1000, ordem dentro da posição).

`content_banner_versions (banner_id, tenant_id, version_kind, title 1–120, subtitle ≤500 NULL, target_url ≤2.048 NULL, updated_at)`.

`target_url`: `https://host/...` ou caminho relativo `/…` (não `//`), sem controle.

Regra (R4): `publish`/`schedule` exigem imagem → neste ciclo sempre `BannerImageRequired` (`409` `banner_image_required`).

### Máquina de estados (páginas e banners)

| De \ Ação | publish | schedule(start, end?) | unpublish | editar rascunho | excluir |
|---|---|---|---|---|---|
| draft | → published | → scheduled | 409 `invalid_transition` | ok | ok |
| published | no-op se igual; senão republica | → scheduled | → draft | ok (só rascunho) | 409 |
| scheduled | → published | reagenda (no-op se igual) | → draft | ok (só rascunho) | 409 |

Validação de `schedule`: `start` e `end` dentro dos limites Unix aceitos; `end > start`; `end > now`. `start` no passado é aceito (vigência imediata, R3). Vigência: `is_live(now)`.

## Storefront (`storefront`)

### StorefrontSettings — `storefront_settings`

| Campo | Tipo | Regra |
|---|---|---|
| tenant_id | UUID | PK |
| is_open | BOOLEAN | padrão FALSE |
| currency | TEXT | CHECK `= 'BRL'` |
| timezone | TEXT | lista de fusos IANA brasileiros; padrão `America/Sao_Paulo` |
| updated_at, updated_by_user_id | | |

Sem linha = padrões. `public_slug` (resposta) = `tenants.slug` via adapter da Identity.

### StoreDomain — `storefront_domains`

| Campo | Tipo | Regra |
|---|---|---|
| id | UUID | PK; UNIQUE (tenant_id, id) |
| tenant_id | UUID | |
| hostname | TEXT | normalizado; UNIQUE global; CHECK `hostname = lower(hostname)` |
| status | TEXT | `pending` \| `verified`; padrão `pending`; nenhum caminho deste ciclo grava `verified` |
| created_at, created_by_user_id | | |

Máximo 5 por tenant: a transação de registro toma `pg_advisory_xact_lock` com chave derivada de `('storefront_domains', tenant_id)`, conta os domínios do tenant e só então insere; registros simultâneos do mesmo tenant são serializados. Remoção física (libera o hostname).

### StoreCollection — `storefront_collections`

`storefront_collections`: `id`, `tenant_id`, `name 1–120`, `slug` (UNIQUE tenant; muda só em `draft`), `description ≤500 NULL`, `status IN ('draft','published')`, `published_at`, `published_by_user_id`, `unpublished_at`, `unpublished_by_user_id`, `created_at`, `updated_at`; UNIQUE (tenant_id, id).

### StoreCollectionItem — `storefront_collection_products`

| Campo | Tipo | Regra |
|---|---|---|
| tenant_id | UUID | |
| collection_id | UUID | FK `(tenant_id, collection_id) → storefront_collections ON DELETE CASCADE` |
| product_id | UUID | FK `(tenant_id, product_id) → catalog_products (tenant_id, id)` `ON DELETE NO ACTION` (verificada no fim do comando, padrão da migration 0024: a remoção isolada continua recusada e a remoção do tenant, que apaga as duas pontas, funciona); PK `(collection_id, product_id)` |
| position | INTEGER | ≥0; UNIQUE `(collection_id, position)` DEFERRABLE INITIALLY DEFERRED |
| added_at | TIMESTAMPTZ | |

Índice `(tenant_id, product_id)`. Máximo 200 itens por coleção.

Operações: criar, editar (nome/descrição/slug), excluir (`409` `collection_in_use` se alguma seção referencia), publicar (no-op se já `published`) e retirar (`409` `invalid_transition` se já `draft`; mesma regra de páginas e homepage), adicionar produto (ao fim; `409` `collection_product_duplicate`; `422` acima de 200), remover produto (`404` se não estiver), reordenar (permutação exata dos produtos atuais, senão `422`).

### Homepage — `storefront_homepages`

`storefront_homepages`: `tenant_id PK`, `status IN ('draft','published')`, `published_at`, `published_by_user_id`, `unpublished_at`, `unpublished_by_user_id`. Criada sob demanda.

### HomepageSection — `storefront_homepage_sections`


| Campo | Tipo | Regra |
|---|---|---|
| id | UUID | PK; UNIQUE (tenant_id, id) |
| tenant_id | UUID | |
| version_kind | TEXT | `draft` \| `published` |
| position | INTEGER | ≥0; UNIQUE (tenant_id, version_kind, position) DEFERRABLE |
| kind | TEXT | `hero_banners` \| `featured_collection` \| `featured_products` \| `text` |
| banner_placement | TEXT NULL | `home_hero` \| `home_secondary`; obrigatório sse `hero_banners` |
| collection_id | UUID NULL | obrigatório sse `featured_collection`; FK `(tenant_id, collection_id) → storefront_collections` `ON DELETE NO ACTION` (verificada no fim do comando, padrão da migration 0024: a remoção isolada continua recusada e a remoção do tenant, que apaga as duas pontas, funciona) |
| title | TEXT NULL | ≤120; permitido em `featured_products`/`featured_collection`/`text` |
| body | TEXT NULL | 1–20.000; obrigatório sse `text` |
| created_at, updated_at | | |

### HomepageSectionProduct — `storefront_homepage_section_products`

| Campo | Tipo | Regra |
|---|---|---|
| tenant_id | UUID | |
| section_id | UUID | FK `(tenant_id, section_id) → storefront_homepage_sections ON DELETE CASCADE` |
| product_id | UUID | FK `(tenant_id, product_id) → catalog_products (tenant_id, id)` `ON DELETE NO ACTION` (verificada no fim do comando, padrão da migration 0024: a remoção isolada continua recusada e a remoção do tenant, que apaga as duas pontas, funciona); PK `(section_id, product_id)` |
| position | INTEGER | ≥0; UNIQUE `(section_id, position)` DEFERRABLE INITIALLY DEFERRED |

1–24 produtos por seção, só em `featured_products`.

Operações: listar rascunho e publicado; criar seção (ao fim; limite 30), editar seção (mesmo tipo; trocar tipo = excluir e criar), excluir seção, reordenar (permutação exata), publicar (substitui `published` por cópia do `draft`; recusa rascunho vazio com `409` `homepage_empty`; no-op se idêntico e já `published`), retirar (apaga `published`, `status = draft`; `409` `invalid_transition` se já `draft`).

## Auditoria — `audit_events` (existente)

Novas ações e entidades listadas em [research.md R13](research.md#r13--auditoria), adicionadas aos CHECKs na migration 0037 e às listas `AUDIT_ACTIONS`/`AUDIT_ENTITY_TYPES`.

## Identidade (existente, leitura via adapter)

- `tenants.slug` (único global, 1–80, `[a-z0-9-]`): slug público da loja.
- Adapters novos em `src/identity/infrastructure.rs`: `tenant_slug_on_connection(tenant_id)` e `tenant_id_by_slug_on_connection(slug)`.

## Catalog (existente, leitura via adapter)

- Adapter novo em `src/catalog/infrastructure.rs`: `product_exists_on_connection(tenant_id, product_id) -> bool`.
