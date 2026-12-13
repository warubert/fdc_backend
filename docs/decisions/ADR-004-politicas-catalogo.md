# ADR-004: Identificadores e opções do catálogo

## Status

Accepted

## Contexto

O Ciclo 5 da Parte 1 introduz o catálogo administrativo. O domínio precisa
separar produto, variante, categoria e preço sem assumir que todos os tenants
vendem itens de moda. SKU, slug, hierarquia de categorias e dimensões de variante
precisam de políticas explícitas antes de modelar persistência e APIs.

## Decisões

- Cada variante tem SKU obrigatório. O backend remove espaços nas extremidades,
  armazena o SKU em maiúsculas e exige unicidade por tenant entre todas as
  variantes, inclusive arquivadas.
- Produtos e categorias têm namespaces de slug separados. Cada slug é único por
  tenant dentro do respectivo tipo; uma categoria e um produto podem compartilhar
  o mesmo valor.
- Se o cliente não informar slug, o backend o gera a partir do nome. O cliente
  pode informar ou alterar explicitamente o slug. Alterar o nome não altera o
  slug existente automaticamente; colisões retornam conflito e não recebem
  sufixo automático.
- Categorias são hierárquicas. Uma categoria pode ter no máximo uma categoria
  pai do mesmo tenant; a hierarquia não pode conter ciclos. Produtos podem ser
  associados a várias categorias do mesmo tenant.
- A remoção de categoria é bloqueada enquanto houver produtos associados ou
  subcategorias; nenhuma relação é removida implicitamente.
- As dimensões e valores de variante são configuráveis por produto. O domínio
  não fixa atributos como tamanho ou cor; a combinação dos valores selecionados
  deve ser única dentro do produto.
- Variantes são arquivadas, não excluídas fisicamente no MVP. O SKU permanece
  reservado no tenant e o registro de preço é preservado.
- Slugs e SKUs não concedem publicação na vitrine. Publicação permanece sob
  responsabilidade do contexto Storefront.

## Consequências

- As constraints de SKU, slug, categoria-pai e combinação de opções incluem o
  escopo do tenant ou produto responsável.
- Arquivar uma variante não libera seu SKU para reutilização dentro do tenant;
  a variante arquivada não conta para ativar um produto.
- Renomear um produto ou categoria não muda URLs/identificadores já escolhidos;
  qualquer futura política de redirect pertence ao contexto Storefront.
- Novos segmentos podem definir suas próprias dimensões sem alterar o schema de
  variantes.

## Alternativas consideradas

- SKU opcional ou associado ao produto: rejeitado; o SKU identifica cada unidade
  comercial que pode ser precificada e estocada.
- Slugs em namespace compartilhado: rejeitado por misturar recursos de tipos
  diferentes sem benefício para o catálogo.
- Atualizar slug automaticamente ao renomear: rejeitado para preservar
  identificadores estáveis.
- Campos fixos de tamanho e cor: rejeitados por acoplar o catálogo a moda.
- Categorias planas: rejeitadas; a taxonomia do MVP permite relações pai/filho.
