# ADR-016: Códigos de erro refinados e leitura/substituição das categorias do produto

## Status

Accepted

## Contexto

Ao especificar a etapa de produtos e variantes, o frontend Admin encontrou três
lacunas no contrato de catálogo da Parte 1:

1. `PUT /api/v1/admin/catalog/products/{product_id}/categories` substitui a lista
   inteira de categorias, mas não existe leitura das associações atuais. Sem ela
   o cliente não consegue editar categorias sem arriscar apagar associações.
2. Não existe consulta de um produto individual; a página do produto percorria a
   listagem paginada para localizar nome, slug e estado.
3. SKU duplicado e combinação de opções duplicada respondem o mesmo `409` com
   `code: "conflict"`, embora o repositório já distinga os dois casos pelas
   constraints `catalog_variants_tenant_sku_unique` e
   `catalog_variants_product_options_unique` (ADR-004).

A revisão do `PUT` de categorias também mostrou que duas substituições
simultâneas do mesmo produto, sob `READ COMMITTED`, podiam unir as duas listas
ou responder `409`, em vez de a última substituição prevalecer.

`ApiError` deriva status, código e mensagem somente do enum compartilhado
`ApplicationError`. Distinguir os conflitos de variante exige decidir como um
contexto refina o código sem levar conceitos de catálogo ao módulo
compartilhado.

## Decisões

### Códigos refinados em `ApiError`

- `ApiError::refined(categoria, código, mensagem)` mantém o status HTTP da
  categoria de `ApplicationError` e substitui apenas `code` e `message` do
  corpo. O formato `{"error":{"code","message"}}` não muda.
- Códigos refinados são constantes estáticas em `snake_case`, definidos na
  camada de apresentação do contexto dono da regra e documentados no OpenAPI
  desse contexto. `ApplicationError` não recebe variantes específicas de
  contexto.
- Um código refinado é uma especialização do código genérico da categoria.
  Clientes que não reconhecem o código devem tratar a resposta pelo status
  (`409` como conflito). Mensagens não revelam dados de outro tenant.
- Os primeiros códigos refinados são do Catalog, em `POST` e `PUT` de variantes:
  `duplicate_sku` (SKU já usado no tenant, inclusive por variante arquivada) e
  `duplicate_variant_combination` (outra variante do mesmo produto já tem a
  mesma combinação de opções). Demais conflitos continuam com `conflict`.
- `CatalogApplicationError` passa a ter `DuplicateSku` e
  `DuplicateVariantCombination`. A presentation mapeia os dois para
  `ApiError::refined`.

### Leitura e substituição das categorias do produto

- `GET /api/v1/admin/catalog/products/{product_id}/categories` exige
  `catalog.products.read` e devolve todas as categorias associadas, sem
  paginação, no formato `Category`. A ordem é `lower(name)` ascendente com
  desempate por `id`. Produto inexistente ou de outro tenant responde `404`
  idêntico; produto sem categorias responde `200` com `[]`; o estado do produto
  não altera a leitura.
- A lista não tem teto próprio. Ela é limitada pelas categorias do tenant, e uma
  resposta truncada quebraria a semântica de substituição completa do `PUT`.
- O `PUT` é uma substituição completa e atômica: lista vazia remove todas as
  associações; IDs repetidos são aceitos e considerados uma vez; categoria
  inexistente ou de outro tenant responde `404` sem alterar as associações
  anteriores; corpo malformado responde `422`.
- O `PUT` bloqueia a linha do produto (`SELECT ... FOR UPDATE`) antes de
  substituir. Substituições simultâneas do mesmo produto são serializadas e a
  última confirmada prevalece.

### Produto individual

- `GET /api/v1/admin/catalog/products/{product_id}` exige
  `catalog.products.read` e devolve o mesmo schema `Product` da listagem,
  inclusive `variant_count` (variantes ativas). Produto inexistente ou de outro
  tenant responde `404` idêntico.

## Consequências

- O frontend lê as associações antes de editar e envia a lista completa no
  `PUT`; uma falha mantém o estado anterior.
- Clientes que comparavam `code == "conflict"` nas rotas de variante precisam
  aceitar os dois novos códigos; o status continua `409`.
- Outros contextos podem adotar códigos refinados pelo mesmo mecanismo, desde
  que os documentem no OpenAPI e mantenham o status da categoria.
- Um `PUT` de categorias espera o término de outra transação que bloqueie o
  mesmo produto; a espera dura no máximo uma transação curta de catálogo.

## Alternativas consideradas

- Novas variantes em `ApplicationError` (`DuplicateSku`, ...): rejeitado por
  levar conceitos de um contexto ao módulo compartilhado por todos.
- Campo adicional (`field`, `reason`) no corpo de erro: rejeitado nesta etapa;
  muda o schema comum de todos os contratos sem necessidade comprovada.
- Paginar a leitura de categorias do produto: rejeitado; a lista é base de uma
  substituição completa.
- Ordenar pela ordem de associação: rejeitado; a tabela de associação não guarda
  posição nem data, e o `PUT` não define ordem.
- `SERIALIZABLE` com repetição no `PUT`: rejeitado; o bloqueio da linha do
  produto resolve o caso com uma transação curta e sem laço de repetição.
