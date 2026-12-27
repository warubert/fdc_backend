# ADR-008: Fornecedores, compras e recebimentos

## Status

**Alterado pelo [ADR-027](ADR-027-simplificacao-do-modelo.md) em 26/12/2026
(ciclo R2).** O recebimento não valoriza mais o estoque: na mesma transação,
substitui o `unit_cost` do material (Materials) pelo valor de aquisição rateado
da linha dividido pela quantidade recebida na unidade-base (último preço, não
média). O registro e a referência ao ADR-018 abaixo ficam como histórico.

Accepted. Alterado pelo [ADR-018](ADR-018-valorizacao-estoque.md)
(Ciclo 16): o recebimento passa a valorizar a entrada de material pelo custo
de aquisição com frete, outros custos e desconto rateados, na mesma transação.
A decisão abaixo que adiava valuation e custo médio no Inventory foi
substituída.

## Contexto

O Ciclo 8 da Parte 1 adiciona fornecedores e compras de matérias-primas.
Receber uma compra precisa preservar o histórico comercial e atualizar o saldo
de `Inventory` sem acesso direto de `Procurement` às tabelas de estoque.

## Decisões

- Fornecedores pertencem ao tenant. O cadastro mínimo inclui nome, pessoa de
  contato, e-mail, telefone e observação; todos os campos além do nome são
  opcionais. Não armazenar documento fiscal ou endereço neste ciclo.
- Fornecedor não é removido fisicamente. A inativação impede novos pedidos,
  mas não altera pedidos ou recebimentos históricos.
- O pedido usa BRL, com quantidades `NUMERIC` de até seis casas decimais,
  custos unitários e componentes monetários `NUMERIC` com até duas casas.
  Linhas registram material, unidade permitida, quantidade e custo unitário.
  Frete, desconto e outros custos de aquisição ficam em campos explícitos no
  pedido e fazem parte do total calculado. Extensões e totais preservam o
  produto decimal exato até oito casas, sem arredondamento.
- Valores e unidades são snapshots do Procurement. Não há valuation nem custo
  médio no saldo de Inventory neste ciclo.
- Os estados são `draft`, `approved`, `partially_received`, `received` e
  `cancelled`. Somente pedidos aprovados ou parcialmente recebidos aceitam
  novos recebimentos. Cancelar encerra somente a quantidade ainda aberta; os
  recebimentos anteriores e seus movimentos permanecem válidos. Pedidos
  totalmente recebidos não podem ser cancelados.
- Recebimentos são append-only e idempotentes por chave UUID única no tenant.
  A mesma chave e os mesmos itens/quantidades retornam o recebimento original;
  reutilizar a chave com dados diferentes conflita.
- O adapter de Procurement coordena uma única transação PostgreSQL e delega a
  gravação do movimento ao adapter de Inventory, na mesma conexão. Atualização
  do pedido, recibo, saldo e movimento confirmam ou revertem juntos. A entrada
  usa o motivo `purchase_receipt` e mantém referência ao pedido/recibo.
- O recebimento exige `procurement.orders.manage` e `inventory.stock.adjust`.
  O papel `procurement_manager` recebe `inventory.stock.adjust`, o que também
  permite ajustes manuais de outros saldos de Inventory. A permissão não é
  limitada a recebimentos neste ciclo.
- Criar itens de pedido exige `materials.read`; `procurement_manager` recebe
  essa permissão, sem permissão para alterar materiais.

## Consequências

- Uma falha ao persistir qualquer movimento reverte o recebimento inteiro e
  mantém quantidades e histórico de Procurement consistentes com Inventory.
- A política de moeda e precisão é explícita para o MVP brasileiro; suportar
  moeda estrangeira exige decisão e mudança de contrato.
- O modelo preserva o custo de compra, mas não atualiza valuation de estoque.
- O papel `procurement_manager` tem acesso de ajuste de estoque mais amplo que
  o necessário para recebimento; uma permissão específica poderá substituí-lo
  quando a matriz de autorização for revista.

## Alternativas consideradas

- Permitir cancelamento depois do recebimento total: rejeitado por não haver
  política de estorno físico neste ciclo.
- Remover fornecedor referenciado por pedido: rejeitado para preservar
  integridade e histórico; usa-se inativação.
- Armazenar custos diretamente no saldo de Inventory: adiado; a decisão de
  valuation não faz parte deste ciclo.
- Fazer o movimento em transação separada: rejeitado porque poderia deixar
  saldo e histórico de compra divergentes.
- Conceder `inventory.stock.adjust` somente em tempo de recebimento: rejeitado
  por não existir autorização contextual por operação na matriz atual.
