# Contrato — API pública da vitrine (conteúdo)

Fonte publicada: `docs/openapi-public-storefront.yaml` (nova; validada por `scripts/validate-openapi.py`, que lê todos os `docs/openapi-*.yaml`). Prefixo `/api/v1/public/stores/{store_slug}`. Sem autenticação; nenhum parâmetro de tenant é aceito ou lido (cabeçalho, query ou corpo). `store_slug` é normalizado (trim + minúsculas) como no `StorefrontResolver`.

**Loja inexistente, fechada ou não resolvível → `404 not_found` idêntico em todas as rotas, com `Cache-Control: no-store`.** Item inexistente ou não vigente → o mesmo `404`.

## Cache

- Respostas JSON 200: `Cache-Control: public, max-age=N`, `N = min(60, próximo início/fim de agendamento relevante − agora)`; `N = 0` → `Cache-Control: no-cache`.
- Imagens 200: `Cache-Control: public, max-age=31536000, immutable`.
- Erros (`404`, `422`, `503`): `Cache-Control: no-store`.

## Rotas

| Método | Caminho (após o prefixo) | Sucesso | Observações |
|---|---|---|---|
| GET | `/store-information` | 200 `PublicStoreInformation` | versão publicada; sem versão publicada → 404 |
| GET | `/pages?limit&offset` | 200 `{ items: PublicPageSummary[] }` | só vigentes; `limit` 1–100 (50), `offset` 0–10.000; ordem por título, desempate por id |
| GET | `/pages/{page_slug}` | 200 `PublicPage` | só vigente |
| GET | `/banners?placement` | 200 `{ items: PublicBanner[] }` | `placement` opcional ∈ {`home_hero`,`home_secondary`}; vigentes, por posição e `sort_order`, desempate por criação/id; até 50 por posição |
| GET | `/homepage` | 200 `PublicHomepage` | homepage não publicada → `{ sections: [] }` (200, não 404) |
| GET | `/collections/{collection_slug}` | 200 `PublicCollection` | só `published`; produtos `active` no Catalog, em ordem |
| GET | `/images/{image_id}` | 200 binário | só imagem de banner publicado e vigente ou logo publicado da loja |

Parâmetro inválido (placement desconhecido, limit fora da faixa, UUID malformado) → `422 validation_error`.

## Schemas

- `PublicImage`: `{ id: uuid, content_type, url: string }` — `url` é o caminho relativo `/api/v1/public/stores/{store_slug}/images/{id}`.
- `Seo`: `{ title: string|null (≤70), description: string|null (≤160) }`. Fallback documentado: título ausente → usar `display_name`/`title`; descrição ausente → `description` da loja ou nenhuma.
- `PublicStoreInformation`: `display_name`, `description|null`, `contact_email|null`, `contact_phone|null`, `address|null` {street, number, complement, district, city, state, postal_code}, `social_links` {instagram_url, facebook_url, tiktok_url, whatsapp_url, youtube_url}, `seo`, `logo: PublicImage|null`.
- `PublicPageSummary`: `slug`, `title`, `seo`.
- `PublicPage`: `slug`, `title`, `body` (texto puro, o cliente deve escapar ao renderizar), `seo`.
- `PublicBanner`: `id`, `placement`, `sort_order`, `title`, `subtitle|null`, `target_url|null`, `image: PublicImage`.
- `PublicProduct`: `id`, `name`, `slug`.
- `PublicCollection`: `slug`, `name`, `description|null`, `products: PublicProduct[]`.
- `PublicHomepage`: `{ sections: PublicSection[] }`, em ordem.
- `PublicSection` (discriminado por `kind`):
  - `hero_banners`: `{ kind, placement, banners: PublicBanner[] }` — omitida se não houver banner vigente;
  - `featured_collection`: `{ kind, title|null, collection: PublicCollection }` — omitida se a coleção não estiver `published`;
  - `featured_products`: `{ kind, title|null, products: PublicProduct[] }` — omitida se nenhum produto for elegível;
  - `text`: `{ kind, title|null, body }`.

Nenhum schema público contém `tenant_id`, chave de storage, status, autor, `published_at`, rascunho ou dado de custo/estoque.
