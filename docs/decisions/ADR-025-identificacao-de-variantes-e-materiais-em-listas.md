# ADR-025: Identificação de variantes e materiais nas listas de custo, produção e estoque valorizado

## Status

**Alterado pelo [ADR-027](ADR-027-simplificacao-do-modelo.md) em 26/12/2026.** Veja ali o que deixa de valer.

Accepted. Complementa o [ADR-011](ADR-011-consultas-operacionais-e-fronteiras.md)
para as quatro listas abaixo: elas passam a compor os rótulos atuais do Catalog
e de Materials. A fronteira entre contextos continua a do ADR-011: a leitura
passa pelas portas internas dos contextos donos, e não por SQL das tabelas
deles no contexto consumidor. Os ADRs 013 e 024 estão reservados para decisões
do repositório do frontend Admin.

## Contexto

O painel Admin precisa mostrar qual produto ou SKU corresponde a cada linha de:

- `GET /api/v1/admin/inventory/valuation` (`ValuationList`, ADR-018);
- `GET /api/v1/admin/costing/reports/production-orders` e
  `GET /api/v1/admin/costing/reports/variants` (ADR-022);
- `GET /api/v1/admin/production/reports/output` (ADR-023).

Essas respostas traziam só `variant_id` (ou `item_id`) e, como o catálogo não
tem consulta de variante por id, o painel não conseguia identificar a linha sem
listar produtos e variantes inteiros. As linhas de material do estoque
valorizado também não traziam o nome do material. Além disso, a lista de
estoque valorizado já fazia uma consulta ao cadastro de materiais para cada
linha de material, só para descobrir a unidade-base.

O ADR-011 registrou que os endpoints operacionais devolvem só identificadores do
contexto dono e proibiu joins de apresentação entre contextos. O teste
`architecture_boundaries` impede que Inventory, Costing e Production toquem
`catalog_*` e `materials`.

## Decisões

### Campos

- Cada linha com variante das três listas de custo e produção ganha `sku`,
  `product_id` e `product_name`, todos obrigatórios e não nulos.
- `ItemValuation` (linha de `ValuationList`, e também a resposta de
  `GET .../inventory/{variants|materials}/{id}/valuation`, que precisa ser igual
  à linha da lista) ganha `sku`, `product_id`, `product_name`, `material_name` e
  `base_unit`, sempre presentes. Os campos do outro tipo de item vêm `null`.
  `base_unit` repete `unit` nas linhas de material e existe para o painel
  tratá-la como identificação.
- Os valores são os atuais do cadastro, não snapshots. Variante ou produto
  arquivado e material inativo continuam aparecendo com os dados que tiverem.
  Renomear um produto muda o rótulo de linhas antigas, mas não muda custos nem
  quantidades, que seguem vindo dos snapshots de Costing e Production.
- A mudança só acrescenta campos: inventory passa de 1.3.0 para 1.4.0,
  costing de 1.1.0 para 1.2.0 e production de 1.2.0 para 1.3.0. As permissões
  não mudam, e nenhum campo de custo aparece onde antes não aparecia.

### Leitura sem N+1 e sem atravessar a fronteira

- O Catalog oferece `variant_references_on_connection(tenant, variant_ids)` e
  Materials oferece `material_references_on_connection(tenant, material_ids)`.
  São portas internas que recebem a conexão já aberta, como as do ADR-011, e
  cada uma faz uma única consulta com `tenant_id = $1 AND id = ANY($2)` para a
  página inteira (variante com join no seu produto, dentro do Catalog). IDs
  repetidos são removidos antes da consulta, e uma lista vazia não consulta nada.
- Cada relatório lê sua página e depois chama a porta uma vez com os IDs da
  página, na mesma transação de leitura (`REPEATABLE READ, READ ONLY`). A lista
  de estoque valorizado passa a usar essa transação também para os totais. O
  custo é fixo: no máximo uma consulta de rótulos por tipo de item por página,
  qualquer que seja o tamanho da página. Isso também elimina a consulta por
  linha de material que a lista de estoque valorizado já fazia.
- O pedido original sugeria um join direto na consulta do relatório. Ele foi
  substituído por essa leitura em lote para manter o SQL de `catalog_*` e
  `materials` dentro dos seus contextos (ADR-011). O resultado para quem consome
  a API é o mesmo: os rótulos vêm na mesma resposta, sem N+1.
- A busca é sempre filtrada pelo tenant autorizado. As FKs compostas
  `(tenant_id, variant_id)` e `(tenant_id, material_id)` das tabelas de origem
  garantem que toda linha tenha rótulo no próprio tenant. Se um rótulo faltar,
  o estado é inconsistente e o adapter responde como falha de armazenamento,
  sem inventar valores. Variantes, produtos e materiais não são apagados, só
  arquivados ou inativados. A remoção do tenant apaga tudo junto.
- A consulta de um item (`GET .../valuation` por variante ou material) usa a
  mesma porta para confirmar que o item existe: item de outro tenant ou
  inexistente continua respondendo `404`, igual ao de ID desconhecido.
- Os índices únicos `(tenant_id, id)` de `catalog_variants`,
  `catalog_products` e `materials` já atendem à busca. Nenhuma migration é
  necessária.

## Consequências

- O painel identifica as linhas sem chamadas extras e sem consulta de variante
  por id.
- O ADR-011 continua valendo para as demais listas (por exemplo, baixo estoque
  e compras pendentes), que seguem sem nomes de outros contextos até uma
  decisão própria.
- O teste arquitetural exige que os adapters dos quatro relatórios usem as
  portas em lote e não toquem as tabelas do Catalog e de Materials. Os testes
  HTTP + PostgreSQL cobrem os campos novos, o produto arquivado e o isolamento
  por loja.
