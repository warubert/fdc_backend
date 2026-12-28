# Data model — Mídia e leitura pública de conteúdo (Parte 2, Ciclo 2)

Migration nova: `migrations/0038_content_images.sql`. Nada muda no Catalog, Storefront ou Identity.

## ContentImage — tabela `content_images` (Content)

| Coluna | Tipo | Regra |
|---|---|---|
| `id` | UUID PK | gerado por envio; aparece na URL pública |
| `tenant_id` | UUID NOT NULL | FK `tenants(id) ON DELETE CASCADE` |
| `storage_key` | TEXT NOT NULL UNIQUE | `tenants/{tenant}/content/images/{id}`; nunca exposto |
| `content_type` | TEXT NOT NULL | `IN ('image/jpeg','image/png','image/webp')` |
| `size_bytes` | INTEGER NOT NULL | `BETWEEN 1 AND 5242880` |
| `created_at` | TIMESTAMPTZ NOT NULL DEFAULT now() | |
| `created_by_user_id` | UUID NOT NULL | FK `users(id) ON DELETE RESTRICT` |
| | | `UNIQUE (tenant_id, id)` |

Índice: `(tenant_id, created_at)`.

## Alterações em versões

- **ContentBannerVersion.image_id** — `content_banner_versions.image_id UUID NULL`, FK `(tenant_id, image_id) REFERENCES content_images (tenant_id, id) ON DELETE NO ACTION`.
- **ContentStoreInformationVersion.logo_image_id** — `content_store_information_versions.logo_image_id UUID NULL`, FK `(tenant_id, logo_image_id) REFERENCES content_images (tenant_id, id) ON DELETE NO ACTION`.
- Índices: `content_banner_versions (tenant_id, image_id)`, `content_store_information_versions (tenant_id, logo_image_id)`.
- `NO ACTION` (não `RESTRICT`) para preservar a remoção do tenant em cascata (decisão D11 do Ciclo 1).
- CHECK de banner publicado com imagem: `content_banner_versions` com `version_kind = 'published'` MUST ter `image_id IS NOT NULL` (garante no banco a regra "banner publicado tem imagem"). Banners existentes não têm versão publicada (publicação era impossível), então o CHECK é compatível com os dados.

## Domínio (Content)

- `ContentImageId(Uuid)` newtype.
- `ContentImageMetadata { id, format: PhotoFormat, size_bytes: u32, uploaded_at: i64 }` — metadado exposto (sem chave).
- **BannerContent.image**: `BannerContent` ganha `image: Option<ContentImageId>`; `Banner::has_image()` passa a olhar o rascunho; `publish`/`schedule` exigem imagem no rascunho (`BannerImageRequired`). `edit` preserva a imagem do rascunho (o PUT do banner não mexe na imagem). Novos métodos: `set_image(Option<ContentImageId>, now)`.
- **StoreInformation.logo**: `StoreInformation` ganha `logo: Option<ContentImageId>`; o PUT preserva o logo do rascunho; `set_logo` altera só o rascunho; publicar copia.
- Função pura `unreferenced(candidates, still_referenced)` não é necessária no domínio: a coleta de órfãs é consulta da infraestrutura (R3).
- Vigência: `PublicationState::is_live(now)` (existente). Novo: `PublicationState::next_change_after(now) -> Option<i64>` (início futuro ou fim futuro do agendamento).
- `public_max_age(now, next_change_at: Option<i64>) -> u32` = `min(60, next - now)` com piso 0 (R11).

## Projeções públicas (aplicação)

| Projeção | Campos |
|---|---|
| `PublicStoreInformation` | display_name, description, contact_email, contact_phone, address, social_links, seo {title, description}, logo {image_id, content_type} ou null |
| `PublicPageSummary` | slug, title, seo |
| `PublicPage` | slug, title, body (texto puro), seo |
| `PublicBanner` | id, placement, sort_order, title, subtitle, target_url, image {image_id, content_type} |
| `PublicProductSummary` (Catalog) | id, name, slug |
| `PublicHomepage` | sections: lista de `PublicSection` (kind + payload por tipo) |
| `PublicSection` | `hero_banners` {placement, banners[]}; `featured_collection` {title?, collection {slug, name, description, products[]}}; `featured_products` {title?, products[]}; `text` {title?, body} |
| `PublicCollection` | slug, name, description, products[] |
| `PublicRead<T>` | `{ value: T, next_change_at: Option<i64> }` (dica de cache) |

Nenhuma projeção contém tenant, chave de storage, status, autor ou instantes de auditoria.

## Regras de referência e limpeza

Uma linha de `content_images` é removida (e seu objeto apagado depois do commit) quando, ao fim de uma transação que mexeu em referências, nenhuma versão de banner nem de informações da loja a referencia. Operações que podem orfanar: envio/troca/remoção de imagem/logo, publicar/agendar banner, publicar informações, retirar banner, excluir banner.

## Estados

Sem estados novos. Banner: `draft/published/scheduled` (ADR-028), agora publicável com imagem. Coleção `draft/published`; homepage `draft/published`.
