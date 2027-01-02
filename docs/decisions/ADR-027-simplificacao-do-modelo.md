# ADR-027: Simplificação do modelo de catálogo, custos e produção

## Status

Accepted em 26/12/2026. Substitui o
[ADR-017](ADR-017-escopo-industrial-parte-1.md), o
[ADR-018](ADR-018-valorizacao-estoque.md), o
[ADR-019](ADR-019-recursos-produtivos.md), o
[ADR-021](ADR-021-engenharia-do-produto.md), o
[ADR-022](ADR-022-custeio.md) e o [ADR-023](ADR-023-producao.md). Altera o
[ADR-005](ADR-005-preco-e-ativacao-do-catalogo.md) (o preço passa a ser do
produto) e o [ADR-025](ADR-025-identificacao-de-variantes-e-materiais-em-listas.md)
(as listas de custo e produção deixam de existir). A execução está em
[`plano_simplificacao.md`](../plano_simplificacao.md).
Alterado pelo [ADR-042](ADR-042-custo-e-lucro-das-vendas.md): o item do pedido guarda o custo do dia da
venda.

## Contexto

Os Ciclos 16 a 22 da Parte 1 trouxeram para o MVP um modelo industrial
completo: valorização do estoque por custo médio, recursos produtivos com
taxas por vigência, ficha técnica e roteiro versionados, custo estimado,
padrão e real, e ordens de produção com reservas e apontamentos. O produto
ficou mais complexo do que a operação das lojas precisa. O responsável pelo
produto pediu um modelo menor:

- um produto tem nome, descrição, preço, categorias e variantes;
- uma variante tem nome, fotos, estoque, uma lista de materiais, custo de mão
  de obra, custo de máquina e percentual de perda;
- um pedido pode ter vários produtos, cada um com sua variante.

## Decisões

### Removido

- Contextos Resources, Product Engineering, Costing e Production, com suas
  rotas, tabelas, permissões (`resources.*`, `engineering.*`, `costing.*`,
  `production.*`) e eventos de auditoria.
- Reservas de material e a consulta de disponibilidade por material.
- O papel `production_manager`. Memberships existentes passam a `auditor`
  (menor privilégio entre os papéis restantes). Convites pendentes com o papel
  são descartados.
- A valorização do estoque: custo médio, valor do saldo, valorização do saldo
  existente, reavaliação, histórico valorizado, `unit_cost` nos movimentos e a
  permissão `inventory.costs.read`.
- Os dados desses contextos são descartados sem conversão, porque só existiam
  dados de desenvolvimento.

### Mantido

- Materials (categorias, unidades e conversões), Procurement (fornecedores,
  pedidos de compra e recebimentos) e o estoque de materiais com movimentos.
- O estoque de variantes com movimentos rastreáveis.
- Identity, Customers, Promotions e Notifications, sem mudança de escopo.

### Novo modelo

- **Produto:** nome, descrição opcional, preço em BRL, categorias, status e
  variantes. O preço do produto vale para todas as variantes.
- **Variante:** nome, opções estruturadas e SKU (os três continuam), preço
  próprio opcional que substitui o do produto, fotos, estoque, lista de
  materiais, custo de mão de obra e custo de máquina em BRL por peça e
  percentual de perda.
- **Preço efetivo da variante:** o preço próprio, se houver; senão, o preço do
  produto.
- **O preço passa a ser do Catalog (ciclo R3).** O contexto Pricing, que só
  guardava um preço vigente por variante, é absorvido: produto e variante
  guardam o preço em colunas próprias (`NUMERIC`, BRL, até duas casas, nunca
  negativo, sem arredondamento) e a rota
  `/api/v1/admin/catalog/variants/{variant_id}/price` sai. Assim a regra de
  ativação fica dentro de um agregado só. Os preços por variante existentes
  viram o preço próprio da variante, e o nome da variante começa igual ao SKU.
- **Regras de preço do produto:** a descrição é opcional (até 2000
  caracteres) e o preço do produto também, para permitir rascunho gradual. A
  ativação exige pelo menos uma variante ativa e preço efetivo em todas as
  variantes ativas (422 `product_needs_price`). Um produto ativo não pode
  deixar variante ativa sem preço efetivo, seja limpando o preço do produto,
  tirando o preço próprio da variante ou criando variante sem preço (409
  `active_variant_needs_price`). Produtos ativos sem preço efetivo voltam a
  rascunho na migration.
- **Custo unitário do material:** campo do Materials, em BRL por unidade-base
  do material, com até seis casas decimais (`NUMERIC`, nunca negativo), e a
  data da última mudança. Cada recebimento de compra o substitui, na mesma
  transação, pelo valor de aquisição rateado da linha (frete, desconto e outros
  custos do pedido) dividido pela quantidade recebida na unidade-base,
  arredondado a seis casas pela regra do banqueiro. É o último preço, não uma
  média. A repetição idempotente do recebimento não o altera de novo. Pode ser
  editado ou limpo à mão com `materials.manage`; o próximo recebimento
  substitui o valor manual. Para evitar deadlock entre recebimentos
  concorrentes, o recebimento bloqueia as linhas dos materiais, em ordem, antes
  de gravar.
- **Custo da variante**, calculado pelo backend:
  - `custo_materiais = Σ quantidade × custo_unitário`, na unidade-base;
  - `perda = custo_materiais × percentual_perda / 100`; a perda incide só sobre
    os materiais;
  - `custo_total = custo_materiais + perda + mão_de_obra + máquina`;
  - `margem = preço_efetivo − custo_total`.
  - Arredondamento (ciclo R5): cada linha de material e o custo dos materiais
    são arredondados a duas casas, meio para longe do zero. O custo dos
    materiais e a perda usam a soma exata das linhas. O total soma os
    componentes já arredondados, e `margem_% = margem / preço_efetivo × 100`.
  - Material sem custo unitário: o material aparece como pendente, e o custo
    dos materiais, a perda, o total e a margem ficam nulos. O backend não
    trata custo ausente como zero.
  - Contrato (ciclo R5): `GET` e `PUT
    /api/v1/admin/catalog/variants/{variant_id}/costs`. A ficha fica no
    Catalog: colunas `labor_cost`, `machine_cost` e `loss_percent` em
    `catalog_variants` e a tabela `catalog_variant_materials`, com FK composta
    para o material do mesmo tenant. O Catalog lê nome, unidade-base e custo
    unitário do material por uma porta própria (`MaterialCostReader`)
    implementada pelo Materials. O Catalog não lê tabelas do Materials.
- **Estoque da variante:** a leitura da variante traz a quantidade. A edição
  informa a quantidade desejada, e o Inventory grava um movimento de ajuste
  com a diferença, preservando o histórico de quem mudou e quando.
  - Leitura (ciclo R4): a listagem de variantes do Catalog traz
    `stock_quantity`, lida em lote por uma porta do Catalog
    (`VariantStockReader`) implementada pelo Inventory; o Catalog não lê
    tabelas do Inventory. Quem lê o catálogo vê o saldo.
  - Edição: `PUT /api/v1/admin/inventory/variants/{variant_id}/stock` com
    `{"quantity", "note"?}` e `Idempotency-Key`, no contexto Inventory e com
    `inventory.stock.adjust`, como qualquer mudança de saldo. O papel
    `catalog_manager` não muda saldo.
  - Em uma transação, o saldo fica bloqueado, a diferença vira um ajuste
    `inventory_count` (nenhum movimento quando já está no alvo) e o pedido é
    registrado em `inventory_stock_set_requests`. A repetição com a mesma chave
    devolve o resultado original mesmo que o saldo tenha mudado depois. A chave
    é compartilhada com os movimentos manuais, e o uso cruzado responde 409.
- **Fotos da variante:** enviadas ao backend, validadas por tipo e tamanho e
  guardadas no object storage S3. Cada variante tem várias fotos ordenadas, e
  a primeira é a principal.
  - Ciclo R6: o corpo do `POST /api/v1/admin/catalog/variants/{variant_id}/photos`
    é o próprio arquivo. São aceitos JPEG, PNG e WebP, reconhecidos pela
    assinatura do arquivo e não pelo `Content-Type` declarado, com até 5 MiB e
    até 20 fotos por variante. A rota não usa multipart, o que dispensa
    dependências novas.
  - O objeto fica no bucket configurado, com a chave
    `tenants/{tenant}/catalog/variants/{variant}/photos/{foto}`. A tabela
    `catalog_variant_photos` guarda a chave, o formato, o tamanho e a posição.
    A posição 0 é a principal, e a unicidade da posição é verificada no fim da
    transação para permitir reordenar.
  - O envio ao storage acontece fora da transação. Depois, o registro bloqueia a
    variante, confere o limite de novo e grava no fim da lista. Se o registro
    falhar, o objeto é removido. A remoção apaga o registro, fecha a ordem e só
    então apaga o objeto. Uma falha nessa última etapa deixa um objeto órfão,
    registrado no log, sem efeito para o lojista.
  - Exibição: o conteúdo é servido por `GET .../photos/{photo_id}`, com
    autenticação e `catalog.products.read`. O endpoint do storage não é exposto
    nem são geradas URLs assinadas. A exibição pública das fotos é decidida com
    a vitrine, na Parte 2.
- **Foto do material e do produto (ciclo R8):** cada material e cada produto
  podem ter uma foto, opcional, com as mesmas regras de formato e tamanho das
  fotos da variante.
  - Formato, tamanho, a porta do object storage e o adapter S3 saem do Catalog
    para o módulo `media`, que não conhece nenhum contexto. Catalog e Materials
    guardam os próprios registros e decidem a chave do objeto; nenhum dos dois
    depende do outro para fotos.
  - `PUT /api/v1/admin/materials/{material_id}/photo` recebe o arquivo como
    corpo e cria ou substitui a foto (`materials.manage`); `GET` devolve o
    conteúdo (`materials.read`); `DELETE` remove (`materials.manage`). Sem foto,
    `GET` e `DELETE` respondem 404. O material traz `photo` com formato,
    tamanho e instante do envio, ou `null`.
  - O produto segue o mesmo desenho em
    `/api/v1/admin/catalog/products/{product_id}/photo`: `GET` exige
    `catalog.products.read`; `PUT` e `DELETE` exigem `catalog.products.write`.
    O produto traz `photo` na lista e no detalhe. A foto do produto é
    independente das fotos da variante.
  - Como há no máximo uma foto, os metadados ficam em colunas do próprio
    material ou produto (migrations `0035_material_photo.sql` e
    `0036_catalog_product_photo.sql`), preenchidas juntas ou todas nulas. As
    chaves do objeto são `tenants/{tenant}/materials/{material}/photo/{uuid}` e
    `tenants/{tenant}/catalog/products/{product}/photo/{uuid}`, novas a cada
    envio. Os tipos de metadados de foto única ficam em `media`.
  - O envio vai ao storage fora da transação. O registro bloqueia a linha do
    material ou produto, grava a nova chave e devolve a anterior, cujo objeto é apagado
    depois. Envios simultâneos se serializam nesse bloqueio e terminam com um
    único objeto. Se o registro falhar, o objeto enviado é apagado.
  - A URL do conteúdo é fixa e a foto pode ser trocada, então a resposta usa
    `Cache-Control: private, no-cache`, e não o cache de uma hora das fotos da
    variante, cuja URL muda com o `photo_id`.
- **Custos visíveis a quem lê o catálogo:** custo da variante e margem exigem
  `catalog.products.read`; editar materiais e custos da variante exige
  `catalog.products.write`. O custo unitário do material segue as permissões
  do Materials.
- **Pedido:** não é implementado agora. O plano da
  [Parte 2](../backend_parte_2_loja.md) passa a descrever um pedido com vários
  itens, cada um com produto, variante, quantidade e snapshot do preço.

## Consequências

- O frontend precisa remover telas e chamadas de recursos, ficha técnica,
  custos, produção, valorização e disponibilidade, e adotar os contratos novos
  de catálogo. As mudanças estão em
  [`frontend_simplificacao.md`](../frontend_simplificacao.md).
- O custo da variante é uma estimativa calculada na leitura. Ela não congela
  histórico: mudar o custo de um material muda o custo de todas as variantes
  que o usam. O snapshot comercial continua sendo responsabilidade do pedido.
- Sem valorização, o sistema não informa o valor monetário do estoque.
