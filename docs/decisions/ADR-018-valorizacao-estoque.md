# ADR-018: Valorização do estoque por custo médio ponderado móvel

## Status

**Substituído pelo [ADR-027](ADR-027-simplificacao-do-modelo.md) em 26/12/2026.** A remoção foi executada no ciclo R2 do [plano de simplificação](../plano_simplificacao.md) (migration `0030_remove_stock_valuation_add_material_unit_cost.sql`): tabelas, colunas, rotas, `unit_cost` nos movimentos e a permissão `inventory.costs.read` não existem mais. O custo do material passou a ser o `unit_cost` do Materials, atualizado pelo último recebimento. O texto abaixo fica só como histórico.

Accepted. Altera o [ADR-008](ADR-008-fornecedores-compras-recebimentos.md),
que adiava a valorização do estoque, e complementa o
[ADR-003](ADR-003-autorizacao-equipe-auditoria.md) com a permissão
`inventory.costs.read`. Faz parte do escopo industrial do
[ADR-017](ADR-017-escopo-industrial-parte-1.md).
Reservas de materiais para produção e disponibilidade (saldo físico − reservas
ativas) acrescentadas ao Inventory pelo [ADR-023](ADR-023-producao.md)
(Ciclo 20): a reserva usa o mesmo lock da linha de saldo dos movimentos, não
altera o saldo físico nem o custo médio, e nenhuma resposta ou regra existente
de estoque muda.

## Contexto

O estoque de matérias-primas e de produtos acabados só tem quantidade. O custo
de compra fica no pedido de compra (ADR-008), mas não chega ao estoque. Os
ciclos seguintes (ficha técnica, custo estimado e custo real) precisam do custo
de cada material em estoque. As decisões de produto vêm da sessão de
clarificação de 2026-12-15 (`specs/001-industrial-scope-valuation/spec.md`);
as decisões técnicas, do `research.md` (R1 a R8 e R10) da mesma pasta.

## Decisões

### Método e dono

- O método é o **custo médio ponderado móvel**, por tenant e por item (cada
  material e cada variante acabada), no único local de estoque existente
  (ADR-006). Múltiplos locais continuam fora.
- A valorização pertence ao **Inventory**. O estado vigente (`stock_value` e
  `average_unit_cost`) fica na própria linha de saldo
  (`inventory_stock_balances` e `inventory_material_stock_balances`), que já é
  travada com `FOR UPDATE` a cada movimento. Quantidade e valor são
  serializados pelo mesmo lock, sem lock novo. Cada movimento guarda
  `unit_cost`, `value_delta`, `stock_value_after` e
  `average_unit_cost_after`.
- Valorizações do saldo existente e reavaliações ficam em tabelas próprias do
  Inventory, uma por tipo de item. Movimentos, valorizações e reavaliações são
  append-only e nunca são editados.

### "Sem custo"

- `stock_value` e `average_unit_cost` são anuláveis juntos; `NULL` significa
  "sem custo" e é diferente de custo zero. Item sem linha de saldo também é
  "sem custo". Nos movimentos, `unit_cost` e `value_delta` são anuláveis juntos.
- Os movimentos anteriores a este ciclo ficam sem valor (`NULL`), sem backfill.
- As consultas mostram item sem custo com `has_cost = false` e campos de custo
  `null`; ele nunca é somado como zero sem indicação.

### Precisão e arredondamento (BRL)

- Valores de movimento, de valorização, de reavaliação e de estoque ficam em
  centavos (2 casas). Custo unitário e custo médio ficam com 6 casas, na
  unidade da variante ou na unidade-base do material.
- Todo arredondamento usa **metade para o par** (`MidpointNearestEven`).
  Nenhum cálculo usa ponto flutuante.
- O valor é a fonte da verdade; o custo unitário gravado é derivado dele:
  `unit_cost = round6(valor / quantidade na unidade-base)`.

### Regras por operação

- **Entrada com custo** (entrada manual ou ajuste positivo com `unit_cost`, ou
  recebimento): `valor_entrada = round2(quantidade informada × custo
  informado)`, ou o valor já calculado pelo Procurement. `novo_valor = valor +
  valor_entrada`; `novo_custo_médio = round6(novo_valor / nova_quantidade)`.
- **Saída e ajuste negativo** usam o custo médio vigente e não mudam o custo
  médio: `valor_saída = round2(quantidade × custo_médio)`. A saída ou ajuste
  que zera o saldo retira exatamente o valor restante, sem resíduo.
- **Entrada ou ajuste positivo sem custo** em item valorizado entra pelo custo
  médio vigente (`round2(quantidade × custo_médio)`). Em item sem custo, a
  quantidade entra sem valor e o item continua "sem custo".
- **Custo informado em saída ou ajuste negativo** é recusado como entrada
  inválida (`422`).
- **Saldo zero**: valor zero; o custo médio anterior é mantido como referência
  até a próxima entrada com custo, que define o novo custo médio.
- **Saída de item sem custo** é aceita (a regra de saldo não negativo continua
  valendo) e registrada sem valor.
- Exemplo: R$ 100,00 por 3 m → custo médio R$ 33,333333/m; saída de 1 m
  retira R$ 33,33; a saída dos 2 m restantes retira R$ 66,67.

### Movimentos da produção (Ciclo 21, ADR-023)

- O consumo (`production_consumption`) e a perda (`production_loss`) de
  material apontados pela Production são saídas valorizadas pelo custo médio
  vigente, como qualquer saída. O estorno grava uma entrada
  `production_return` pelo valor exato da saída original (`|value_delta|`),
  que recompõe o custo médio; se a saída original não teve valor, a entrada
  segue a regra de entrada sem custo acima. Esses motivos só nascem pela
  porta do Inventory usada pela Production; a rota manual de movimento os
  recusa (`422`).
- A reserva de material guarda `consumed_quantity` (parte já consumida pela
  origem). A disponibilidade passa a ser `saldo físico − Σ(quantidade −
  consumed_quantity)` das reservas ativas; a valorização não muda.

### Entrada de acabado da produção (Ciclo 22, ADR-023)

- A entrega de peças boas grava uma entrada de variante `production_output`
  valorizada por `round2(quantidade × custo padrão unitário congelado na
  liberação da ordem)` (custo padrão; a variação é apurada pelo Costing no
  encerramento). O estorno da entrega grava uma saída
  `production_output_reversal` pelo custo médio vigente, como qualquer saída;
  saldo insuficiente é recusado.
- Os dois motivos só nascem pela porta do Inventory usada pela Production; a
  rota manual de movimento de variante os recusa (`422`). O relatório de
  estoque valorizado existente reflete essas entradas.

### Saldo existente sem custo

- **Valorização automática**: quando um item com saldo sem custo recebe uma
  entrada com custo (recebimento, entrada manual ou ajuste com custo), o saldo
  antigo é valorizado pelo custo unitário-base da própria entrada
  (`round2(saldo × unit_cost_base)`), na mesma transação, com um registro
  `automatic` que guarda autor, instante e o movimento de origem
  (`origin_movement_id`). Depois a entrada é aplicada. Exemplo: 10 m sem custo
  + 30 m a R$ 24,00 → 40 m e R$ 960,00.
- **Valorização manual**: operação única por item, com chave de idempotência,
  para informar o custo do saldo de um item com saldo e sem custo. Para
  material, o custo pode ser informado em uma unidade habilitada; o valor é
  `round2(saldo na unidade informada × custo)`. Item que já tem custo recusa a
  operação (`409`); item sem saldo também (`409`).
- Cada item só sai de "sem custo" uma vez (unicidade por item na tabela de
  valorizações). Os movimentos anteriores à valorização não são alterados.

### Reavaliação

- Altera só o valor em estoque de um item com saldo positivo e custo, sem mudar
  a quantidade: `novo_custo_médio = round6(novo_valor / quantidade)`.
- Exige motivo (até 500 caracteres), chave de idempotência e as permissões
  `inventory.stock.adjust` e `inventory.costs.read`. Registra autor, instante,
  valor anterior, valor novo e diferença.
- O valor novo tem até 2 casas, não pode ser negativo e precisa ser diferente
  do atual (`422`). Item sem saldo ou sem custo recusa (`409`).

### Material inativo

- A valorização manual do saldo existente e a reavaliação **aceitam material
  inativo** (decisão do usuário em 2026-12-15). As duas operações não mudam a
  quantidade, e o caso típico é baixar o valor de material parado ou obsoleto
  sem precisar reativá-lo.
- Movimentos de quantidade (entrada, saída, ajuste e recebimento) continuam
  recusando material inativo com `409`, como no ADR-007.
- Alternativa rejeitada: recusar material inativo também nessas operações,
  porque obrigaria reativar, corrigir e inativar de novo, ou deixaria o valor
  errado até a saída do saldo.

### Custo de aquisição no recebimento (rateio)

- O Procurement calcula o valor de cada linha recebida e o entrega ao
  Inventory na mesma transação do recebimento:
  `valor = round2(quantidade_recebida × custo_unitário × total / subtotal)`,
  em que `total = subtotal + frete + outros custos − desconto`. Isso rateia
  frete, desconto e outros custos proporcionalmente ao valor de cada linha.
- Se o subtotal for zero, o valor da linha é R$ 0,00 (custo zero, não "sem
  custo").
- Não há reconciliação de centavos entre recebimentos parciais da mesma linha;
  o desvio máximo é de R$ 0,005 por linha recebida.
- Cancelar uma compra parcialmente recebida não altera o valor do que já foi
  recebido.

### Permissões (complementa o ADR-003)

| Operação | Permissões exigidas |
| -------- | ------------------- |
| Consultas de valorização e histórico valorizado (`GET`) | `inventory.costs.read` + `inventory.stock.read` |
| `unit_cost` em movimento manual | `inventory.costs.read` + `inventory.stock.adjust` |
| Valorização do saldo existente e reavaliação | `inventory.costs.read` + `inventory.stock.adjust` |
| Recebimento de compra (valorização automática) | as do ADR-008 (`procurement.orders.manage` + `inventory.stock.adjust`) |

- `inventory.costs.read` é concedida a `owner`, `administrator`, `auditor`,
  `inventory_manager` e `procurement_manager`; não é concedida a
  `catalog_manager`, `materials_manager` nem `customer_manager`.
- `procurement_manager` tem a permissão de custo, mas não
  `inventory.stock.read`; por isso não usa as consultas de valorização e
  continua vendo o custo de aquisição nos pedidos de compra.

### Contrato HTTP

- As respostas atuais de saldo e de movimento não mudam e não têm campos de
  custo. Requisições atuais sem `unit_cost` continuam válidas.
- O custo aparece só em rotas novas sob `/api/v1/admin/inventory`: a lista
  `/valuation` com totais, `/{variants|materials}/{id}/valuation`, o histórico
  `/{variants|materials}/{id}/valuation/entries`, e as mutações
  `/{variants|materials}/{id}/opening-valuation` e `.../revaluations`.
- Valores são strings decimais. Recurso de outro tenant recebe a mesma resposta
  de recurso inexistente (`404`). Listagens usam a paginação limitada existente
  (`limit` ≤ 100, `offset` ≤ 10.000).
- O histórico valorizado une movimentos, valorizações e reavaliações em ordem
  de `occurred_at` e `id`. Os registros novos usam `clock_timestamp()` gravado
  depois do lock do saldo, então a ordem de tempo segue a ordem de serialização
  do item.

### Idempotência

- Valorização manual e reavaliação exigem `Idempotency-Key` UUID única por
  tenant entre todas as operações manuais de valorização (de variante e de
  material), com `pg_advisory_xact_lock` no escopo da chave. Mesma operação,
  mesma chave e mesmos dados retornam o resultado original (`200`); dados
  diferentes, ou a chave já usada por outra operação manual de valorização,
  retornam `409`.
- A valorização automática herda a idempotência da entrada de origem
  (`origin_movement_id` único).
- A repetição de movimento compara também o custo informado.

### Rotas públicas (restrição para a Parte 2)

- Não existem rotas públicas de estoque na Parte 1. Nenhuma rota pública da
  Parte 2 pode expor `stock_value`, `average_unit_cost`, `unit_cost` ou
  `value_delta`. Um teste arquitetural impede montar as rotas de valorização
  fora do prefixo administrativo.

## Consequências

- Todo movimento novo tem valor rastreável, e o valor em estoque de cada item é
  a soma dos valores de seus movimentos, valorizações e reavaliações.
- Cada movimento faz uma escrita a mais, na mesma transação e no mesmo lock.
- Os movimentos antigos continuam sem valor; o valor do item passa a existir a
  partir da primeira valorização (automática ou manual).
- `procurement_manager` pode informar custo em movimentos manuais, porque já
  tem `inventory.stock.adjust` (ADR-008) e passa a ter a permissão de custo.
- O desvio de centavos entre recebimentos parciais é aceito e documentado.

## Alternativas consideradas

- **Contexto Costing separado guardando o custo médio**: rejeitada; exigiria
  coordenar dois locks e duas fontes da verdade para a mesma linha de estoque.
- **Recalcular o custo médio a partir do histórico em cada consulta**:
  rejeitada pelo custo de leitura e porque o arredondamento de cada passo
  precisa ficar congelado.
- **Custo zero com flag `has_cost`**: rejeitada; facilita somar zero sem
  indicação.
- **Arredondar tudo a 2 casas** ou **guardar 8 casas sem arredondar**:
  rejeitadas na clarificação; centavos para valores e 6 casas para o custo
  médio acompanham a precisão de quantidade do ADR-007, e a saída que zera
  elimina o resíduo.
- **Ratear frete e desconto por quantidade**: rejeitada; mistura unidades
  diferentes.
- **Alocar o resíduo de centavos no último recebimento**: adiada; exige estado
  extra no pedido.
- **Campos de custo opcionais nas respostas atuais conforme a permissão**:
  rejeitada; o contrato fica condicional e o risco de vazamento aumenta.
- **Reaproveitar `inventory.stock.read` para ver custo**: rejeitada; exporia
  custo a qualquer papel com leitura de estoque.
- **Consultas de valorização só com `inventory.costs.read`**: rejeitada; as
  consultas devolvem quantidade e histórico de estoque, que exigem leitura de
  estoque.
- **Sequência única compartilhada para ordenar o histórico**: rejeitada; mudaria
  as sequências existentes sem necessidade.
- **Recusar a entrada com custo em item com saldo sem custo**: rejeitada na
  clarificação; o saldo antigo é valorizado automaticamente.
