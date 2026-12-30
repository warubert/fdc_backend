# ADR-029: Mídia e leitura pública da vitrine

## Status

Accepted em 27/12/2026 (Parte 2, Ciclo 2; P2-06 a P2-10). Complementa o
[ADR-028](ADR-028-conteudo-e-identidade-publica-da-vitrine.md) e usa o módulo
`media` do [ADR-027](ADR-027-simplificacao-do-modelo.md).

Alterado pelo [ADR-030](ADR-030-catalogo-publico-e-publicacao-de-produto.md)
(Ciclo 3): na homepage e nas coleções, elegível passa a ser o produto publicado
na vitrine **e** `active`; as fotos do catálogo têm rotas e cache próprios.

O limite das rotas públicas, pendente aqui, foi definido no [ADR-036](ADR-036-protecao-da-loja-publica-e-saida-da-parte-2.md).

Complementado pelo [ADR-038](ADR-038-topo-aviso-e-frete-gratis-na-loja.md): leitura pública da
imagem do topo.

## Contexto

O Ciclo 1 preparava e publicava o conteúdo, mas banners não podiam ser
publicados por falta de imagem e nenhuma rota pública lia a vitrine.

## Decisões

### Mídia

- Só o banner (obrigatória para publicar ou agendar) e as informações da loja
  (logo opcional) têm imagem. Formatos, limite de 5 MiB, porta e adapter S3 são
  os de `media`; chaves `tenants/{tenant}/content/images/{id}`.
- Cada envio cria um registro em `content_images` (migration `0038`),
  referenciado por versão (`image_id`, `logo_image_id`) com FK composta por
  tenant. Enviar ou remover muda só o rascunho; publicar copia a referência.
- O objeto é gravado fora de transação. Se a gravação no banco falhar, o caso de
  uso consulta se a imagem foi registrada, porque um erro no commit é ambíguo:
  registrada, a operação teve sucesso e o objeto fica; ausente, o objeto é
  apagado; sem resposta do banco, o objeto fica (no pior caso órfão, nunca uma
  referência quebrada).
  Registros sem nenhuma versão que os referencie são removidos na mesma
  transação da mudança, e os objetos, depois do commit. Falha ao apagar um
  objeto só gera log: ele fica órfão no bucket privado.
- Envio e remoção de imagem não geram evento de auditoria, como nas demais
  fotos; a publicação continua auditada.

### Leitura pública

- Rotas `/api/v1/public/stores/{store_slug}/…`, sem autenticação e sem aceitar
  ID de tenant. Há rotas só por slug: nenhuma operação grava domínio
  `verified`, então a resolução por host fica no `StorefrontResolver`, sem rota.
- Loja inexistente, fechada ou não resolvível e item inexistente ou não vigente
  respondem o mesmo `404`. Slug fora do formato (vazio, longo, com caractere de
  controle como o byte nulo, ou página/coleção fora de `^[a-z0-9-]{1,80}$`) não
  chega ao banco e também responde `404`. Homepage não publicada de loja aberta responde `200`
  com `sections: []`; informações não publicadas respondem `404`.
- Só a versão publicada e vigente é lida. Seções sem conteúdo vigente são
  omitidas. Corpos de página e de seção são texto puro; o cliente os escapa.
- Até a publicação de produto na vitrine (P2-15, Ciclo 3), elegível é o produto
  `active` no Catalog. A projeção pública tem só ID, nome e slug.
- Homepage e coleção são lidas num snapshot `REPEATABLE READ` somente leitura,
  pelos adapters `published_banners_on_connection` e
  `active_product_summaries_on_connection`.

### Imagens públicas

O backend serve a imagem por `…/images/{image_id}` depois de conferir que ela é
de um banner publicado vigente ou é o logo publicado da loja. O bucket continua
privado, sem URL assinada.

### Cache

- JSON: `public, max-age=N`, com `N = min(60, próximo início ou fim de
  agendamento − agora)`; `N = 0` vira `no-cache`.
- Imagens: `public, max-age=31536000, immutable`, pois cada envio gera outro ID.
- Erros: `no-store`.

## Consequências

- Uma imagem já obtida por CDN ou navegador pode continuar sendo servida por
  eles depois que o banner é retirado. O backend passa a responder `404` e as
  respostas de conteúdo deixam de citá-la em até 60 segundos.
- A lista pública de páginas filtra a vigência na aplicação, carregando os
  resumos publicados da loja; rever se o número de páginas crescer.
- Rate limit das rotas públicas fica para o Ciclo 9 (P2-42).
- O Ciclo 3 decide como servir as fotos do catálogo (P2-12) e acrescenta a
  exigência de publicação do produto (P2-15).

## Alternativas consideradas

- Chave de storage em colunas das versões: sem ID estável para a URL pública.
- URL assinada ou bucket público: expõe o storage e complica o cache.
- Cache longo nas respostas de conteúdo: anteciparia ou prolongaria agendamentos.

Contratos: [`openapi-public-storefront.yaml`](../openapi-public-storefront.yaml)
e [`openapi-admin-storefront.yaml`](../openapi-admin-storefront.yaml).
