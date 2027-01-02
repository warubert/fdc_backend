# ADR-042: Custo e lucro nos indicadores de vendas

## Status

Accepted em 02/01/2027 (depois da Parte 2, Ciclo 9). Altera o
[ADR-035](ADR-035-operacao-de-pedidos-expedicao-e-indicadores.md) ("não há custo nem margem" nos
indicadores) e o [ADR-027](ADR-027-simplificacao-do-modelo.md) (nenhum snapshot de custo).

## Contexto

O lojista pediu custos, lucro e faturamento na Visão geral do painel. O custo da variante é
calculado na leitura, com o custo atual dos materiais: usá-lo nas vendas passadas mudaria o lucro
de meses fechados a cada compra de material. E a maioria das peças ainda não tem custo cadastrado,
então somar só o que existe faria o lucro parecer maior do que é.

## Decisão

- **Snapshot:** cada item do pedido guarda `unit_cost`, o custo total da variante no momento do
  checkout (materiais, perda, mão de obra e máquina), junto com o preço. Mudar o cadastro não muda
  o que já foi vendido.
- **Sem custo:** é nulo quando falta o custo de algum material ou quando o custo soma zero, que é o
  de uma peça nunca preenchida. Nunca é gravado como zero.
- **Pedidos anteriores** ficam sem custo. Não há preenchimento retroativo: o custo de hoje não é o
  do dia da venda.
- **Origem:** o Sales lê o custo por uma porta (`ItemCostReader`) que o Catalog implementa, antes da
  transação. Se a leitura falhar, a venda segue sem custo e a falha vai para o log.
- **Lucro estimado:** valor das peças com custo, após desconto e sem frete, menos o custo delas.
  Peças sem custo ficam fora dos dois lados da conta e são contadas em `units_without_cost`. Sem
  nenhuma peça com custo, o lucro é nulo, não zero.
- **Margem:** lucro ÷ o valor dessas mesmas peças, duas casas, metade para longe de zero; nula se
  esse valor for zero.
- **O que não entra:** taxas de pagamento, impostos, custo real do frete e despesas da loja. Como no
  ADR-035, nenhum número significa dinheiro recebido.
- **Quem vê:** custo e lucro exigem `sales.orders.read` **e** `catalog.products.read`, a permissão
  que já mostra o custo da variante. O gestor de clientes recebe `costs` nulo e os demais números.
- **Nunca público:** nenhuma resposta ao comprador nem o detalhe do pedido traz o custo.

## Consequências

- Migration `0052_order_item_cost.sql`: coluna nova e nula. Não muda pedido existente.
- `GET /api/v1/admin/sales/metrics` ganha `units` e `costs` (no período, por dia e por produto). Um
  painel anterior ignora os campos; o painel novo precisa deste backend no ar antes.
- O checkout faz de duas a três leituras curtas por variante do carrinho, fora da transação.

## Alternativas rejeitadas

- **Custo atual sobre vendas passadas:** o lucro de um mês fechado mudaria sozinho.
- **Peça sem custo valendo zero:** o lucro seria o preço inteiro.
- **Não mostrar nada enquanto faltar custo em alguma peça:** uma peça sem cadastro esconderia o
  resultado de todas.

Contrato: [`openapi-admin-orders.yaml`](../openapi-admin-orders.yaml).
