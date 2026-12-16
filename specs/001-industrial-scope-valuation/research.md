# Research: Escopo industrial e valorização do estoque

Decisões técnicas da Fase 0. As decisões de produto vêm da [spec](spec.md), seção Clarifications. As decisões abaixo vão para o ADR-017 (escopo industrial) e o ADR-018 (valorização) na sessão P1-75/P1-76.

## R1. Onde fica a valorização

- **Decision**: a valorização pertence ao contexto Inventory. O estado vigente (valor em estoque e custo médio) fica nas próprias tabelas de saldo (`inventory_stock_balances` e `inventory_material_stock_balances`), e o valor de cada movimento fica nas tabelas de movimento existentes. As valorizações do saldo existente e as reavaliações ficam em tabelas novas de Inventory, uma por tipo de item.
- **Rationale**: o saldo já é a linha travada com `FOR UPDATE` em toda mudança de quantidade. Colocar valor e custo médio na mesma linha serializa quantidade e valor no mesmo lock, sem lock novo, e cumpre o FR-013 (resultado igual ao de uma execução serial). Inventory continua sendo o único que escreve nessas tabelas (arquitetura §5.8).
- **Alternatives considered**: (a) um contexto Costing separado guardando o custo médio, rejeitado porque exigiria coordenar dois locks e duas fontes da verdade para a mesma linha de estoque; (b) recalcular o custo médio a partir do histórico em cada consulta, rejeitado por custo de leitura e porque o arredondamento a cada passo precisa ficar congelado.

## R2. Representação de "sem custo"

- **Decision**: `stock_value` e `average_unit_cost` são anuláveis nas tabelas de saldo, com `CHECK ((stock_value IS NULL) = (average_unit_cost IS NULL))`. `NULL` significa "sem custo". Nos movimentos, `unit_cost` e `value_delta` são anuláveis juntos. Os movimentos já existentes ficam com `NULL` (sem valor), sem backfill.
- **Rationale**: distingue explicitamente "sem custo" de "custo zero" (US3, cenário 2) e preserva o histórico sem edição (SC-003).
- **Alternatives considered**: guardar zero com uma flag `has_cost`, rejeitado porque abre espaço para somar zero sem indicação.

## R3. Aritmética e arredondamento

- **Decision**: `rust_decimal::Decimal` com `round_dp_with_strategy(_, RoundingStrategy::MidpointNearestEven)`. Valores em 2 casas e custo médio em 6 casas (FR-006a). As regras:
  - entrada com custo: `value_in = round2(qty_input × unit_cost)`, ou o valor já calculado pelo Procurement; `new_value = value + value_in`; `new_avg = round6(new_value / new_qty)`;
  - saída/ajuste negativo: se `new_qty = 0`, então `value_out = value` (o valor restante); senão `value_out = round2(qty × avg)`. O custo médio não muda;
  - entrada ou ajuste positivo sem custo em item valorizado: entra por `round2(qty × avg)`;
  - `unit_cost` informado em saída ou ajuste negativo: recusado (validação);
  - custo unitário gravado na unidade-base, para qualquer entrada com custo: `unit_cost_base = round6(value_in / qty_base)`, em que `value_in` vem da unidade informada (manual) ou do Procurement;
  - item sem custo + entrada com custo (FR-012a): antes da entrada, `opening_value = round2(qty_existing × unit_cost_base)`, com o `unit_cost_base` da própria entrada (já arredondado a 6 casas, inclusive quando a entrada vem do Procurement como `EntryCost::Value`), gravado como valorização automática; depois aplica a entrada;
  - valorização manual de material em unidade que não é a base: `value = round2(qty_existing_input × unit_cost_input)`, em que `qty_existing_input` é o saldo convertido para a unidade informada; grava-se `unit_cost = round6(value / qty_base)`;
  - reavaliação: `new_avg = round6(new_value / qty)`, com `new_value ≥ 0` e 2 casas.
- **Rationale**: o valor em centavos é o que se soma e se compara (SC-001). O custo médio com 6 casas acompanha a precisão de quantidade do ADR-007, e a saída que zera elimina o resíduo.
- **Alternatives considered**: ver a clarificação da spec sobre arredondamento (2 casas para tudo; 8 casas sem arredondamento).

## R4. Custo de aquisição no recebimento (rateio)

- **Decision**: o Procurement calcula o valor de cada linha recebida e o entrega ao Inventory: `value = round2(qty_recebida × unit_cost × total / subtotal)`, em que `total = subtotal + frete + custos adicionais − desconto` (os campos já existentes no pedido). Se `subtotal = 0`, o valor da linha é `0,00` (a entrada tem custo zero, não "sem custo"). Não há reconciliação de centavos entre recebimentos parciais.
- **Rationale**: ratear proporcionalmente ao valor da linha é o mesmo que multiplicar pelo fator `total/subtotal`, que é estável em recebimentos parciais e não exige guardar quanto do frete já foi alocado. O Procurement é dono do custo de aquisição (arquitetura §5.7), e o Inventory só recebe um valor.
- **Alternatives considered**: (a) ratear por quantidade, rejeitado porque mistura unidades diferentes; (b) alocar o resíduo de centavos no último recebimento, adiado por exigir estado extra; o desvio máximo é de R$ 0,005 por linha recebida.

## R5. Contrato HTTP: onde aparece o custo

- **Decision**: as respostas atuais de saldo e de movimento não mudam (sem campos de custo). O custo aparece só em rotas novas sob `/api/v1/admin/inventory/valuation`, e nas rotas por item `/variants/{id}/valuation` e `/materials/{id}/valuation`. As consultas (`GET`) exigem a permissão nova `inventory.costs.read` **e** `inventory.stock.read`, porque devolvem quantidade e histórico de estoque. Os `POST` de movimento aceitam `unit_cost` opcional. Enviar `unit_cost` exige `inventory.costs.read`, além de `inventory.stock.adjust`.
- **Rationale**: cumpre o FR-016 sem respostas cujo formato depende da permissão de quem chama (mais simples de testar e documentar) e o SC-006 (requisições atuais continuam válidas).
- **Alternatives considered**: campos de custo opcionais nas respostas existentes conforme a permissão, rejeitado porque o contrato fica condicional e o risco de vazamento aumenta.

## R6. Permissão e papéis

- **Decision**: nova `Permission::InventoryCostsRead` com chave `inventory.costs.read`, concedida a `owner`, `administrator`, `auditor`, `inventory_manager` e `procurement_manager` (clarificação da spec sobre quem vê custos). A valorização do saldo existente e a reavaliação exigem `inventory.stock.adjust` + `inventory.costs.read`. Não há migration, porque permissões e papéis são definidos no código (ADR-003).
- **Consultas**: exigem `inventory.costs.read` + `inventory.stock.read` (decisão do usuário na 2ª análise). O `procurement_manager` tem custo mas não leitura de estoque, então não usa as consultas de valorização; vê o custo de aquisição nos pedidos de compra. As mutações seguem o precedente dos movimentos atuais (quem ajusta recebe o resultado do próprio ajuste): `unit_cost` exige `inventory.stock.adjust` + `inventory.costs.read`.
- **Rationale**: separa a leitura de custo da leitura de quantidade, como pede a arquitetura (§5.4: não expor custo), e não amplia o acesso do `procurement_manager` ao estoque.
- **Alternatives considered**: reaproveitar `inventory.stock.read`, rejeitado porque exporia custo a qualquer papel com leitura de estoque, sem a decisão explícita da spec sobre quem vê custos.

## R7. Ordem do histórico valorizado (ledger)

- **Decision**: o histórico de valor de um item (GET `.../valuation/entries`) une movimentos, valorizações e reavaliações, ordenados por `occurred_at` e `id`. Os eventos novos usam `clock_timestamp()`, gravado depois do `FOR UPDATE` no saldo, então a ordem de tempo segue a ordem de serialização por item. Cada entrada traz `stock_value_after` e `average_unit_cost_after`.
- **Rationale**: a mesma estratégia já usada nos movimentos (migration 0010) e não exige sequência compartilhada entre tabelas.
- **Alternatives considered**: sequência única compartilhada, rejeitada por mudar as sequências existentes sem necessidade.

## R8. Idempotência

- **Decision**: valorização manual e reavaliação exigem `idempotency_key` UUID única por tenant em suas tabelas, com o mesmo padrão dos movimentos: `pg_advisory_xact_lock` no escopo da chave; mesma chave e mesmos dados → resultado original com `replayed`; dados diferentes → `409`. A valorização automática não tem chave própria: herda a idempotência da entrada de origem (`origin_movement_id` único). Na repetição de movimento, a comparação passa a incluir `unit_cost`.
- **Rationale**: atende ao FR-014 com o padrão já testado no projeto.

## R9. Escopo do ADR-017 (decisões já tomadas)

- Donos: Product Engineering (ficha técnica e roteiro), Resources (recursos e taxas), Production (ordens e apontamentos), Costing (estimado, padrão, real, overhead), Inventory (valorização, reservas, movimentos de produção).
- Ordem: Ciclos 16 → 22 como no plano. A Parte 2 só começa depois dos gates do Ciclo 22 (clarificação da spec).
- Fora: MRP/sugestão de compra, agenda de capacidade finita, facção/terceirização, lote/série e contabilidade/fiscal (clarificação da spec).
- Papéis futuros (`production_manager` e outros) são decididos nos ADRs de cada ciclo (P1-81, P1-85, P1-90, P1-95). Neste ciclo entra só `inventory.costs.read`.

## R10. Rotas públicas

- **Decision**: não existem rotas públicas de estoque na Parte 1. Todas as rotas de valorização ficam montadas só sob `/api/v1/admin/inventory`, e o ADR-018 registra como restrição para a Parte 2 que nenhuma rota pública pode expor `stock_value`, `average_unit_cost`, `unit_cost` ou `value_delta` (FR-017). Um teste arquitetural impede montar as rotas de valorização fora do prefixo administrativo.
- **Rationale**: transforma o FR-017 em algo verificável agora, antes de a Parte 2 criar rotas públicas.
