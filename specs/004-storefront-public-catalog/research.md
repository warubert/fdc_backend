# Research — Catálogo público e preço (Parte 2, Ciclo 3)

Cada item: Decisão / Justificativa / Alternativas. Respostas do clarify (spec, Clarifications) são tratadas como decisões de produto já tomadas.

## R1. Dono e forma da publicação de produto

- **Decisão**: o Storefront é dono da publicação. Tabela `storefront_product_publications (tenant_id, product_id, published_at, published_by_user_id, PK (tenant_id, product_id))`, FK composta `(tenant_id, product_id)` → `catalog_products (tenant_id, id) ON DELETE CASCADE`. A linha existe só enquanto o produto está publicado; retirar apaga a linha. Visível = linha existe **e** `catalog_products.status = 'active'`.
- **Justificativa**: arquitetura §5.3/§6 ("publicação não altera o cadastro-base"; "Catalog não controla publicação"); ADR-028 já usa FK da vitrine para `catalog_products` (coleções e seções). Uma linha por produto publicado evita estado redundante (`unpublished`) e simplifica "publicado desde". O histórico fica na auditoria.
- **Alternativas**: coluna `published` em `catalog_products` (viola ownership); linha permanente com `status published/unpublished` (estado a mais sem consumidor; histórico já está em `audit_events`).

## R2. Regra de publicabilidade

- **Decisão**: publicar exige produto existente na loja com `status = 'active'`. O Storefront lê o status por adapter do Catalog `product_status_on_connection(conn, tenant, product_id) -> Option<status>` dentro da mesma transação, com `FOR SHARE` na linha do produto para impedir que ele seja arquivado entre a verificação e o commit. `draft`/`archived` → `409 product_not_publishable`; inexistente/outra loja → `404`.
- **Justificativa**: `active` já garante (ADR-027/ADR-005) ao menos uma variante ativa e preço efetivo em todas as variantes ativas — "só variantes e preços válidos são publicáveis" sem duplicar regra do Catalog. `409` segue o padrão de transição inválida/estado (ADR-016).
- **Alternativas**: revalidar variantes/preços no Storefront (duplica a invariante do Catalog); `422` (reservado a validação de entrada no projeto).

## R3. Transições, auditoria, concorrência e idempotência

- **Decisão**: `POST /api/v1/admin/storefront/products/{product_id}/publish` e `POST …/unpublish`, como as coleções (ADR-028). Publicar já publicado = no-op `200` sem auditoria; retirar não publicado = `409 invalid_transition`. Na mesma transação: `SELECT status … FOR SHARE` na linha do produto (adapter do Catalog) e `INSERT … ON CONFLICT (tenant_id, product_id) DO NOTHING` para publicar ou `DELETE … RETURNING` para retirar; o evento de auditoria (`storefront.product.published` / `storefront.product.unpublished`) só é gravado quando uma linha foi de fato inserida/apagada. Ator e instante vêm da sessão e do relógio do serviço.
- **Justificativa**: `ON CONFLICT DO NOTHING`/`DELETE … RETURNING` tornam a mudança atômica e exatamente um evento por mudança efetiva (SC-006) sem lock extra; concorrência coberta por teste com duas publicações simultâneas.
- **Alternativas**: `PUT/DELETE …/publication` (diverge da convenção `publish`/`unpublish` já publicada no contrato admin).

## R4. Permissões

- **Decisão**: publicar/retirar exige `storefront.content.manage`; listar/consultar estado exige `storefront.content.read`. Sem permissão nova.
- **Justificativa**: ADR-028 atribui ao `catalog_manager` o gerenciamento da vitrine; a publicação de produto é parte da vitrine. Evita alterar matriz de papéis (ADR-003).
- **Alternativas**: `storefront.catalog.publish` nova (mudança de ADR-003 sem necessidade).

## R5. Listagem administrativa de publicação

- **Decisão**: `GET /api/v1/admin/storefront/products?limit&offset` lista produtos publicados (ordem `published_at DESC, product_id DESC`), cada um com `product_id`, `name`, `slug`, `catalog_status`, `published_at` (segundos Unix, como ADR-028) e `visible` (`catalog_status == active`). `GET /api/v1/admin/storefront/products/{product_id}` devolve o estado de um produto qualquer da loja (`published: bool`, `published_at|null`, `visible`) e `404` se o produto não existe na loja. Nome/slug/status vêm de adapter do Catalog em lote.
- **Justificativa**: atende US1.7 sem duplicar a listagem do Catalog; o painel cruza com a lista de produtos do Catalog.
- **Alternativas**: acrescentar `published` à listagem do Catalog (Catalog passaria a conhecer publicação — viola §6).

## R6. Leitura pública: ownership das consultas

- **Decisão**: `PublicCatalogService` no Storefront (application), com porta `PublicCatalogReader` implementada por `PgStorefrontRepository`. A implementação abre o snapshot `REPEATABLE READ READ ONLY` já existente, lê os IDs publicados da própria tabela e chama adapters do Catalog (`pub(crate)` em `catalog::infrastructure`): 
  - `public_product_candidates_on_connection(conn, tenant, published_ids, &CandidateFilter{search, category_slug})` → produtos `active` entre os publicados que casam busca/categoria, com variantes `active` (id, preço efetivo, created_at) e metadados de foto do produto e foto principal da primeira variante;
  - `public_product_detail_on_connection(conn, tenant, published_ids?, slug)` → produto ativo + categorias + variantes ativas com opções + fotos ordenadas;
  - `public_categories_on_connection(conn, tenant, published_ids)` → categorias com produto ativo publicado (direto ou descendente) + ancestrais (CTE recursivo);
  - `public_variant_photo_on_connection(conn, tenant, published_ids, photo_id)` / `public_product_photo_on_connection(conn, tenant, published_ids, product_slug)` → chave/formato só se visível.
  Preço, ordenação, filtro de preço, filtro "somente compráveis" e paginação são aplicados na aplicação sobre os candidatos (função pura testável).
- **Justificativa**: segue o padrão dos Ciclos 1–2 (adapters explícitos, Storefront não lê tabela do Catalog e vice-versa; IDs publicados passam como parâmetro). Filtro por disponibilidade exige o Inventory antes da paginação, então paginar em memória após a disponibilidade é o único jeito sem SQL cruzando três contextos. O número de produtos publicados por loja no MVP é da ordem de centenas/milhares; registrado em ADR para revisão de escala (como a lista de páginas do ADR-029).
- **Alternativas**: uma consulta SQL única juntando tabelas de Storefront, Catalog e Inventory (viola fronteiras); view/projeção materializada (complexidade sem necessidade comprovada).

## R7. Disponibilidade (P2-13)

- **Decisão**: porta `VariantAvailabilityReader` no Storefront (application): `purchasable_variants(tenant, &[Uuid]) -> Result<HashSet<Uuid>, _>`, implementada por `PgInventoryRepository` (mesmo padrão de `VariantStockReader`): `SELECT variant_id FROM inventory_stock_balances WHERE tenant_id=$1 AND variant_id = ANY($2) GROUP BY variant_id HAVING SUM(quantity) > 0`. Fora do snapshot (pool próprio). O serviço envolve a chamada em `tokio::time::timeout(AVAILABILITY_TIMEOUT = 2s)`; erro ou timeout → conjunto vazio + flag `availability_degraded = true` → todas as variantes `unavailable`, produto `unavailable`, resposta com `Cache-Control: no-store` e `tracing::warn!` sem dados sensíveis. Com `available_only=true` e degradação, a lista sai vazia (`total = 0`).
- **Justificativa**: clarify Q3; quantidade nunca sai do Inventory (só o conjunto comprável); porta definida pelo consumidor; timeout explícito.
- **Alternativas**: ler saldo dentro do snapshot (falha derrubaria a resposta inteira — contraria clarify); `unknown` (rejeitado no clarify).

## R8. Busca, filtros, ordenação e limites (P2-14)

- **Decisão**:
  - `q`: trim; 2–100 caracteres (contagem de `char`), sem caracteres de controle; casamento `unaccent(lower(name)) LIKE '%' || unaccent(lower($q_escapado)) || '%' ESCAPE '\'`, com `%`, `_`, `\` escapados no Rust. Extensão `unaccent` criada na migration (`CREATE EXTENSION IF NOT EXISTS unaccent`; extensão *trusted* no PostgreSQL ≥13, presente na imagem oficial `postgres:17.5-alpine`).
  - `category`: slug no formato `^[a-z0-9-]{1,80}$` (fora do formato → `422`); inclui descendentes (clarify Q5) via CTE recursivo no Catalog; slug inexistente → lista vazia.
  - `min_price`/`max_price`: decimal não negativo, até 2 casas, ≤ 99999999.99; `min > max` → `422`. Casa se alguma variante ativa tem preço efetivo no intervalo fechado.
  - `available_only`: booleano.
  - `sort`: `newest` (padrão; `published_at DESC`), `name_asc` (nome normalizado `lower`, ASC), `price_asc` (preço mínimo ASC), `price_desc` (preço mínimo DESC); desempate sempre `product_id ASC`.
  - Paginação: `limit` 1–48 (padrão 24), `offset` 0–10 000. Parâmetro desconhecido é ignorado (consistente com as rotas públicas do Ciclo 2); valor inválido de parâmetro conhecido → `422 validation_error`.
- **Justificativa**: limites explícitos impedem carga sem limite (aceite P2-14); `unaccent` atende "sem acentos" sem dependência Rust nova; preço mínimo para ambos os sentidos é a convenção "a partir de".
- **Alternativas**: full-text `tsvector` (excesso para busca por nome); crate de normalização Unicode (dependência nova); cursor (sem necessidade; projeto usa limit/offset).

## R9. Fotos públicas e cache (P2-12)

- **Decisão**: servidas pelo backend, bucket privado, sem URL assinada (como ADR-027/ADR-029):
  - Variante: `GET /api/v1/public/stores/{store_slug}/variant-photos/{photo_id}` → `Cache-Control: public, max-age=31536000, immutable` (URL muda com o `photo_id`).
  - Produto: `GET /api/v1/public/stores/{store_slug}/products/{product_slug}/photo` → `Cache-Control: public, max-age=60` (clarify Q2).
  - Só serve se o produto está visível e, para variante, a variante é `active` e a foto é dela; senão `404 no-store`. Falha de storage → `503 no-store`.
  - JSON referencia as fotos por objeto `{ "id"?, "content_type", "url" }` com URL relativa, como `Image` do Ciclo 2.
- **Justificativa**: consistência com imagens de conteúdo; não expõe storage; política de cache pedida no aceite.
- **Alternativas**: URL assinada/bucket público (rejeitados no ADR-029); URL versionada para foto do produto (rejeitada no clarify).

## R10. Cache das respostas JSON

- **Decisão**: listagem, detalhe e categorias: `Cache-Control: public, max-age=60` (catálogo não tem agendamento); `no-store` quando a disponibilidade degradou; erros `no-store` (já aplicado pelos cabeçalhos de segurança).
- **Justificativa**: FR-023; mesmo teto do conteúdo; checkout (Ciclo 7) é autoritativo para preço/estoque.

## R11. Dinheiro no contrato

- **Decisão**: `{"amount": "129.90", "currency": "BRL"}` com `amount` string decimal sempre com duas casas (`Decimal` com escala forçada a 2 via `round_dp`/`rescale(2)` — valores já têm ≤ 2 casas, então não há arredondamento). Listagem: `price_range: {"min": Money, "max": Money}`.
- **Justificativa**: FR-009, constituição IV; o contrato admin já serializa preço como string decimal.

## R12. Homepage e coleções

- **Decisão**: `eligible_products` (storefront infra) passa a filtrar também por presença em `storefront_product_publications` antes de chamar `active_product_summaries_on_connection`. Nenhum backfill (clarify Q1). ADR-029 recebe nota "alterado pelo ADR-030".

## R13. Validação de slug público de produto

- **Decisão**: o Catalog gera slugs com `slugify` (crate `slug`), que produz só `[a-z0-9-]`, sem limite de tamanho. No caminho público, o slug do produto passa por trim + lowercase e precisa casar `^[a-z0-9-]{1,255}$`; fora disso `404` sem consultar o banco (padrão ADR-029). A busca no banco compara `lower(btrim(slug))`, a mesma normalização do índice único do Catalog. Slugs com mais de 255 caracteres não são acessíveis publicamente (caso irrelevante: nomes reais ficam muito abaixo; registrado no ADR).

## R14. ADR

- **Decisão**: novo `docs/decisions/ADR-030-catalogo-publico-e-publicacao-de-produto.md` registrando R1–R13; ADR-029 e ADR-028 recebem nota de complemento; `arquitetura_plano.md` §5.3 cita o ADR-030.
