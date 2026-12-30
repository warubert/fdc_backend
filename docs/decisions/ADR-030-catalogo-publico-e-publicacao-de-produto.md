# ADR-030: Catálogo público e publicação de produto

## Status

Accepted em 28/12/2026 (Parte 2, Ciclo 3; P2-11 a P2-15). Complementa o
[ADR-028](ADR-028-conteudo-e-identidade-publica-da-vitrine.md) e altera a
elegibilidade de produto do
[ADR-029](ADR-029-midia-e-leitura-publica-da-vitrine.md).

O limite das rotas públicas, pendente aqui, foi definido no [ADR-036](ADR-036-protecao-da-loja-publica-e-saida-da-parte-2.md), que também
faz a disponibilidade da vitrine descontar as reservas.

Complementado pelo [ADR-037](ADR-037-ajustes-para-o-frontend-da-loja.md): homepage e coleções trazem o mesmo item da listagem.

## Contexto

Os Ciclos 1 e 2 entregaram o conteúdo da vitrine e tratavam como elegível todo
produto `active` no Catalog. A arquitetura (§5.3, §6) diz que cadastrar não é
publicar, que a publicação é do Storefront e que a API pública não expõe custo,
margem, fornecedores nem estoque.

## Decisões

### Publicação

- O Storefront guarda `storefront_product_publications` (migration `0039`), com
  FK composta por tenant para o produto. A linha existe só enquanto o produto
  está publicado; o histórico fica na auditoria
  (`storefront.product.published` e `storefront.product.unpublished`).
- **Visível** = publicado **e** `active`. Vale para catálogo, detalhe, fotos,
  homepage e coleções. Arquivar esconde sem apagar a publicação.
- Publicar exige produto `active` (o Catalog já garante variante ativa e preço
  efetivo), lido com `FOR NO KEY UPDATE` na mesma transação, o que também
  serializa publicar e retirar o mesmo produto; senão `409
  product_not_publishable`. Repetir é no-op sem auditoria; retirar o que não
  está publicado é `409 invalid_transition`. `INSERT … ON CONFLICT DO NOTHING` e
  `DELETE … RETURNING` garantem um evento por mudança efetiva.
- Permissões: `storefront.content.manage` publica e retira;
  `storefront.content.read` consulta. Rotas em
  `/api/v1/admin/storefront/products`.
- O instante da publicação é o do banco (microssegundos), para ordenar
  publicações feitas no mesmo segundo.
- A migration não publica produtos existentes.

### Leitura pública

- Rotas `/api/v1/public/stores/{store_slug}/categories`, `/products`,
  `/products/{product_slug}`, `/products/{product_slug}/photo` e
  `/variant-photos/{photo_id}`, com o mesmo `404` indistinguível do ADR-029.
- O Storefront lê o Catalog por adapters explícitos que recebem os IDs
  publicados, e o Inventory pela porta `VariantAvailabilityReader`, que devolve
  só o conjunto de variantes com saldo. Nenhum contexto lê tabela do outro, e o
  Catalog não conhece publicação.
- Dinheiro: `{"amount": "59.90", "currency": "BRL"}`.
- Categorias: só as com produto visível, nelas ou em descendentes, e seus
  ancestrais. O filtro por categoria inclui as descendentes.
- Slug de produto fora de `^[a-z0-9-]+$` responde `404` sem consulta. O Catalog
  não limita o tamanho de slugs, então a vitrine também não limita (nem o de
  categoria): o limite é o da URL.
- Detalhe, fotos, homepage e coleções conferem só a publicação dos produtos
  pedidos; só a lista e as categorias leem todas as publicações da loja.
- A migration `0039` exige `unaccent` no schema `public` (o código chama
  `public.unaccent`): se a extensão já existe em outro schema, ela falha
  pedindo `ALTER EXTENSION unaccent SET SCHEMA public`.

### Busca, filtros e limites

- `q` (2 a 100 caracteres, sem controle) casa um trecho literal do nome sem
  diferenciar maiúsculas nem acentos (`unaccent` e `strpos`, sem curingas).
- `min_price`/`max_price` (até 99999999.99, duas casas) exigem uma variante
  ativa na faixa; com `available_only`, essa mesma variante precisa ser
  comprável,
  `sort` (`newest`, `name_asc`, `price_asc` e `price_desc`, pelo menor preço;
  desempate por ID), `limit` 1–48 (24) e `offset` 0–10 000. Valor inválido é
  `422`; parâmetro desconhecido é ignorado.

### Disponibilidade

- `purchasable` quando a variante ativa tem saldo maior que zero; o produto,
  quando alguma variante tem. Nunca há quantidade.
- Falha ou mais de 2 s na leitura: `200` com tudo `unavailable` e
  `Cache-Control: no-store`; com `available_only`, a lista sai vazia.

### Fotos e cache

- O backend serve as fotos depois de conferir a visibilidade; o bucket continua
  privado, sem URL assinada.
- Foto de variante: `public, max-age=31536000, immutable`, pois a URL muda com o
  `photo_id`. Foto do produto: `public, max-age=60`, pois a URL é fixa.
- JSON de catálogo: `public, max-age=60`; erros: `no-store`.
- Na lista, a foto é a do produto ou, sem ela, a principal da variante ativa
  mais antiga que tem foto.

## Consequências

- Homepage e coleções ficam sem produtos até o lojista publicá-los.
- Filtro de preço e disponibilidade, ordenação e paginação são feitos em memória
  sobre os produtos publicados, em número fixo de consultas. Adequado a centenas
  ou poucos milhares de produtos por loja; rever (projeção própria) se crescer.
- Uma foto de variante já obtida por CDN ou navegador pode continuar sendo
  servida por eles depois da retirada do produto.
- A disponibilidade é informativa: reserva (P2-34) e checkout continuam
  autoritativos.
- Rate limit das rotas públicas fica para o Ciclo 9 (P2-42).

## Alternativas consideradas

- Coluna de publicação em `catalog_products`: o Catalog passaria a ser dono da
  vitrine.
- Uma consulta SQL juntando Storefront, Catalog e Inventory: quebra as
  fronteiras.
- Estado `unknown` de disponibilidade: o contrato fica com dois estados.
- URL versionada para a foto do produto: rejeitada em favor do cache curto.

Contratos: [`openapi-public-storefront.yaml`](../openapi-public-storefront.yaml)
e [`openapi-admin-storefront.yaml`](../openapi-admin-storefront.yaml).
