# Feature Specification: Escopo industrial e valorização do estoque

**Feature Branch**: `feat/parte-1-ciclo-16-escopo-industrial-valorizacao`

**Created**: 2026-12-15

**Status**: Draft

**Input**: User description: "Implementar o Ciclo 16 da Parte 1 (P1-75 a P1-80): registrar a decisão de trazer produção e custeio industrial para a Parte 1 e dar valor ao estoque de matérias-primas e produtos acabados por custo médio ponderado móvel, valorizando recebimentos de compra, saídas, ajustes e o saldo já existente, com consulta administrativa de custo médio e estoque valorizado."

## Contexto

Hoje o estoque de matérias-primas e de produtos acabados só tem quantidade. O custo de compra fica registrado no pedido de compra, mas não chega ao estoque. Sem valor no estoque não é possível calcular o custo dos produtos nos ciclos seguintes (ficha técnica, ordens de produção e custo real). Este ciclo é a base desses ciclos: registra a decisão de escopo industrial e faz cada movimento de estoque carregar valor.

## Clarifications

### Session 2026-12-15

- Q: O que continua fora da Parte 1 no escopo industrial? → A: Sugestão de compra (MRP), agenda de capacidade finita, facção/terceirização, lote/série e contabilidade/fiscal ficam fora.
- Q: A Parte 2 espera os ciclos 16 a 22? → A: Sim; a Parte 2 só começa depois dos gates dos ciclos 16 a 22.
- Q: Quais papéis recebem a permissão de ver custos? → A: `owner`, `administrator`, `auditor`, `inventory_manager` e `procurement_manager`.
- Q: As consultas de valorização mostram quantidade e histórico de estoque; quem não tem leitura de estoque (`procurement_manager`) pode usá-las? → A: Não. As consultas de valorização exigem a permissão de custo e a leitura de estoque; o `procurement_manager` vê custo de aquisição no pedido de compra, mas não as consultas de valorização.
- Q: Quando um item tem saldo sem custo e chega uma entrada com custo, o que acontece com o saldo antigo? → A: A entrada valoriza também o saldo antigo pelo mesmo custo unitário, com um registro automático e auditável de valorização do saldo existente (autor, momento, origem).
- Q: Com quantas casas guardar custo médio e valores, e quem fica com a sobra de arredondamento? → A: Valores de movimento e de estoque em centavos (2 casas), arredondamento metade para o par; custo médio com 6 casas; a saída que zera o saldo leva exatamente o valor restante.
- Q: O lojista pode corrigir só o valor de um item que já tem custo, sem mexer na quantidade? → A: Sim, por uma reavaliação só de valor com motivo obrigatório, autor, momento e chave de idempotência, exigindo permissão de ajuste de estoque e de ver custos.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Recebimento de compra atualiza o custo do material (Priority: P1)

Ao receber, total ou parcialmente, uma compra de matéria-prima, o lojista quer que o custo pago, incluindo frete e descontos da compra, passe a compor o custo médio do material em estoque, sem nenhum passo manual a mais.

**Why this priority**: o recebimento é a principal fonte de custo dos insumos. Sem ele, nenhum custo de produto pode ser calculado.

**Independent Test**: receber uma compra de um material sem saldo e depois uma segunda compra com preço diferente, e conferir que o custo médio e o valor em estoque do material refletem exatamente as duas entradas.

**Acceptance Scenarios**:

1. **Given** um material sem saldo, **When** o lojista recebe 10 m a R$ 20,00/m, **Then** o custo médio do material é R$ 20,00/m e o valor em estoque é R$ 200,00.
2. **Given** o material com 10 m a custo médio de R$ 20,00/m, **When** recebe mais 30 m a R$ 24,00/m, **Then** o custo médio passa a R$ 23,00/m e o valor em estoque a R$ 920,00.
3. **Given** uma compra com frete e desconto no pedido, **When** os itens são recebidos, **Then** frete e desconto são distribuídos entre os itens da compra conforme a regra registrada, e o custo do material reflete o valor distribuído.
4. **Given** um recebimento já registrado, **When** o mesmo recebimento é reenviado com a mesma chave de idempotência, **Then** o custo médio e o valor em estoque não mudam.
5. **Given** dois recebimentos simultâneos do mesmo material, **When** ambos são confirmados, **Then** saldo, valor e custo médio finais são os mesmos que seriam obtidos se fossem registrados um após o outro.

---

### User Story 2 - Saídas e ajustes são valorizados (Priority: P1)

O lojista quer que saídas e ajustes de estoque, de matérias-primas e de produtos acabados, retirem valor do estoque pelo custo médio vigente, para que o valor em estoque continue coerente com a quantidade.

**Why this priority**: sem valorizar saídas e ajustes, o valor em estoque diverge da quantidade a partir do primeiro movimento.

**Independent Test**: com um item valorizado, registrar uma saída e um ajuste negativo e conferir que o valor removido é a quantidade vezes o custo médio vigente e que o custo médio não muda.

**Acceptance Scenarios**:

1. **Given** um material com 40 m a R$ 23,00/m, **When** o lojista registra saída de 5 m, **Then** o movimento registra valor de R$ 115,00, o valor em estoque passa a R$ 805,00 e o custo médio continua R$ 23,00/m.
2. **Given** um item valorizado, **When** um ajuste positivo de contagem é registrado sem custo informado, **Then** a entrada é valorizada pelo custo médio vigente.
3. **Given** um item com saldo zerado, **When** o saldo volta a ser positivo por uma nova entrada com custo, **Then** o custo médio passa a ser o da nova entrada.
4. **Given** um produto acabado, **When** o lojista registra entrada manual informando custo unitário, **Then** o custo médio da variante é recalculado com esse custo.
5. **Given** qualquer sequência de movimentos de um item, **When** o valor em estoque é consultado, **Then** ele é exatamente a soma dos valores de todos os movimentos, valorizações de saldo existente e reavaliações do item, sem diferença de arredondamento acumulada.

---

### User Story 3 - Valorizar o estoque que já existe (Priority: P2)

Lojas que já usam o sistema têm saldo de materiais e produtos acabados sem custo. O lojista quer informar o custo desse saldo uma única vez, de forma auditável, sem alterar o histórico de movimentos.

**Why this priority**: sem isso, o estoque atual de quem já opera fica sem valor e todos os custos derivados ficam incompletos.

**Independent Test**: com um item que tem saldo e nenhum custo, registrar a valorização do saldo existente e conferir que custo médio e valor passam a existir, que o histórico anterior não foi alterado e que a operação fica registrada com autor e momento.

**Acceptance Scenarios**:

1. **Given** um item com saldo e sem custo, **When** o lojista informa o custo unitário do saldo existente, **Then** o item passa a ter custo médio e valor, e um registro auditável da operação é criado.
2. **Given** um item com saldo e sem custo, **When** o lojista consulta o estoque valorizado, **Then** o item aparece explicitamente como "sem custo" e não é somado como zero sem indicação.
3. **Given** um item com 10 m sem custo, **When** o lojista recebe 30 m a R$ 24,00/m, **Then** o sistema grava automaticamente a valorização dos 10 m existentes a R$ 24,00/m, com autor, momento e o recebimento como origem, e o item passa a ter 40 m a R$ 24,00/m, valor de R$ 960,00.
4. **Given** um item que já tem custo, **When** o lojista tenta valorizar o saldo existente, **Then** a operação é recusada; correções posteriores de custo são feitas por reavaliação.
5. **Given** um item com 40 m e valor de R$ 960,00, **When** um usuário com permissão de ajuste de estoque e de ver custos registra uma reavaliação para R$ 880,00 com motivo, **Then** a quantidade continua 40 m, o valor passa a R$ 880,00, o custo médio a R$ 22,000000/m, e a reavaliação fica registrada com autor, momento, motivo e diferença de valor (−R$ 80,00).

---

### User Story 4 - Consultar custo médio e estoque valorizado (Priority: P2)

O dono da loja e quem tem permissão de ver custos querem consultar o custo médio e o valor em estoque por material, por variante e no total da loja, e ver o valor de cada movimento no histórico.

**Why this priority**: torna a valorização verificável e é a base para as decisões de custo e preço.

**Independent Test**: consultar o valor total e por item depois de uma sequência conhecida de movimentos e conferir os números; repetir a consulta com um usuário sem permissão de custo e com um usuário de outra loja.

**Acceptance Scenarios**:

1. **Given** um usuário com permissão de ver custos e de ler estoque, **When** consulta o estoque valorizado, **Then** vê por item a quantidade, o custo médio, o valor e a indicação de itens sem custo, além do total da loja.
2. **Given** um usuário sem permissão de ver custos, **When** consulta saldos ou movimentos, **Then** vê quantidades como hoje, mas nenhum custo ou valor.
3. **Given** um usuário de outra loja, **When** tenta consultar o custo de um item que não é da sua loja, **Then** recebe a mesma resposta de item inexistente.
4. **Given** um usuário com permissão de ver custos mas sem leitura de estoque (`procurement_manager`), **When** consulta o estoque valorizado ou o histórico valorizado, **Then** o acesso é negado.

---

### User Story 5 - Registrar a decisão de escopo industrial (Priority: P1)

O time precisa de um registro de decisão que traga produção e custeio industrial para a Parte 1. O registro define quais contextos são donos de cada parte, a ordem dos ciclos, as permissões e os papéis novos, o que continua fora e se a Parte 2 espera esses ciclos. Também registra a decisão de valorização usada nas histórias acima.

**Why this priority**: os ciclos 16 a 22 e a constituição do projeto dependem dessas decisões; sem elas a implementação inventaria política.

**Independent Test**: revisar o registro e conferir que cada item do aceite de P1-75 e P1-76 tem uma decisão e as alternativas consideradas.

**Acceptance Scenarios**:

1. **Given** o plano da Parte 1 e a arquitetura, **When** o registro de escopo é publicado, **Then** ele define donos (Product Engineering, Resources, Production, Costing e valorização em Inventory), ordem dos ciclos, permissões/papéis, exclusões e a relação com a Parte 2.
2. **Given** o registro de valorização, **When** publicado, **Then** ele define método, precisão e arredondamento, rateio de frete e desconto, saldo zero, ajustes, saídas, estoque sem custo e entradas manuais, e declara que altera a decisão anterior de compras que adiava a valorização.

---

### Edge Cases

- Saída ou ajuste negativo de item sem custo: o movimento é aceito (a regra de saldo não negativo continua valendo) e registrado como sem valor; o item continua "sem custo".
- Entrada sem custo informado em item já valorizado: entra pelo custo médio vigente.
- Saída ou ajuste negativo com custo unitário informado: recusado como entrada inválida, sem alterar o item.
- Entrada sem custo informado em item sem custo médio: o item continua "sem custo" e a quantidade entra sem valor; a consulta indica o item como incompleto.
- Saída que zera o saldo: retira exatamente o valor restante, e o valor em estoque vai a zero, sem resíduo de arredondamento.
- Custo médio não exato (ex.: R$ 100,00 por 3 m): o custo médio é R$ 33,333333/m; uma saída de 1 m retira R$ 33,33 (quantidade × custo médio arredondado a centavos); a saída dos 2 m restantes retira R$ 66,67, o valor restante.
- Recebimento com desconto maior que o valor dos itens: recusado pela regra existente de totais de compra; o custo de um item nunca fica negativo.
- Repetição de uma valorização do saldo existente com a mesma chave: retorna o resultado original; com dados diferentes, conflito.
- Cancelamento de compra parcialmente recebida: o que já foi recebido mantém o custo registrado; a quantidade aberta não afeta o estoque.
- Reavaliação de item com saldo zero ou sem custo: recusada; item sem custo usa a valorização do saldo existente.
- Reavaliação para valor negativo, igual ao atual ou sem motivo: recusada sem alterar o item.
- Movimentos concorrentes de saída e entrada no mesmo item: o resultado final é igual ao de alguma ordem serial dos movimentos.

## Requirements *(mandatory)*

### Functional Requirements

**Decisões (P1-75, P1-76)**

- **FR-001**: Deve existir um registro de decisão do escopo industrial na Parte 1 com contextos donos, ordem dos ciclos, permissões e papéis novos, exclusões remanescentes (sugestão de compra/MRP, agenda de capacidade finita, facção/terceirização, lote/série e contabilidade/fiscal ficam fora da Parte 1) e a relação com o início da Parte 2 (a Parte 2 só começa depois dos gates dos ciclos 16 a 22).
- **FR-002**: Deve existir um registro de decisão de valorização com método (custo médio ponderado móvel por material e por variante acabada), precisão e arredondamento em BRL, rateio de frete e desconto, saldo zero, ajustes, saídas, estoque sem custo e entradas manuais, e com as alternativas consideradas. O registro altera explicitamente a decisão de compras que adiava a valorização.
- **FR-003**: O plano da Parte 1, a arquitetura e a constituição devem estar coerentes com as decisões registradas.

**Valorização (P1-77 a P1-79)**

- **FR-004**: Cada movimento de estoque de matéria-prima e de produto acabado deve registrar custo unitário e valor, ou indicar explicitamente que não tem valor, sem alterar movimentos anteriores.
- **FR-005**: O custo médio de um item deve ser recalculado a cada entrada com custo, como (valor em estoque + valor da entrada) ÷ (saldo + quantidade da entrada), na unidade-base do material ou em unidades da variante.
- **FR-006**: Saídas e ajustes negativos devem retirar valor pelo custo médio vigente, sem alterar o custo médio. A saída ou ajuste que zera o saldo retira exatamente o valor restante do item.
- **FR-006a**: Valores de movimento, de valorização e de estoque são registrados em centavos de BRL (2 casas). O custo médio é registrado com 6 casas. Todo arredondamento usa metade para o par. O valor de uma entrada com custo unitário informado é quantidade × custo unitário arredondado a centavos.
- **FR-007**: Entradas e ajustes positivos sem custo informado devem entrar pelo custo médio vigente; se o item não tiver custo, entram sem valor. Custo unitário informado em saída ou ajuste negativo deve ser recusado como entrada inválida, porque saídas sempre usam o custo médio.
- **FR-008**: O recebimento de compra deve valorizar a entrada pelo custo de aquisição do item com frete e desconto distribuídos pela regra registrada, na mesma operação atômica que já grava o recebimento e o movimento.
- **FR-009**: Entradas manuais de produto acabado e de matéria-prima devem aceitar custo unitário opcional; quem envia movimentos sem custo continua funcionando como hoje.
- **FR-010**: O valor em estoque de um item deve ser sempre igual à soma dos valores de seus movimentos, valorizações de saldo existente e reavaliações; um saldo zero corresponde a valor zero.
- **FR-011**: Quando o saldo chega a zero, a próxima entrada com custo define o novo custo médio.
- **FR-012**: Deve existir uma operação auditável, com autor, instante e chave de idempotência, para valorizar uma única vez o saldo existente de um item sem custo.
- **FR-012a**: Quando um item com saldo sem custo recebe uma entrada com custo (recebimento, entrada manual ou ajuste com custo informado), o saldo sem custo deve ser valorizado pelo custo unitário dessa entrada, na mesma operação atômica, com um registro automático de valorização do saldo existente que identifica autor, instante e a entrada de origem. Assim, o valor em estoque continua igual à soma dos valores registrados.
- **FR-012b**: Deve existir uma reavaliação que altera só o valor em estoque (e, portanto, o custo médio) de um item com saldo positivo e custo, sem mudar a quantidade. Ela exige motivo, registra autor, instante, valor anterior, valor novo e diferença, usa chave de idempotência e exige a permissão de ajuste de estoque e a permissão de custo. O valor novo não pode ser negativo e deve ser diferente do valor atual.
- **FR-013**: Movimentos concorrentes no mesmo item devem produzir saldo, valor e custo médio iguais aos de alguma execução serial.
- **FR-014**: Repetir um movimento, recebimento, valorização ou reavaliação com a mesma chave e os mesmos dados não deve alterar valores; a mesma chave com dados diferentes deve ser recusada como conflito.

**Consulta e acesso (P1-80)**

- **FR-015**: Usuários com a permissão de custo e a permissão de leitura de estoque (hoje `owner`, `administrator`, `auditor` e `inventory_manager`) devem consultar, por material, por variante e no total da loja, saldo, custo médio, valor e indicação de "sem custo", e ver o valor de cada movimento no histórico.
- **FR-016**: Usuários sem a permissão de custo não devem ver custo nem valor de estoque (custo médio, valor em estoque, valor ou custo de movimento) em nenhuma resposta; as consultas de quantidade continuam disponíveis como hoje. O custo de aquisição nos pedidos de compra continua regido pelas permissões de Procurement.
- **FR-016a**: A permissão de custo é concedida a `owner`, `administrator`, `auditor`, `inventory_manager` e `procurement_manager`. Junto com a permissão de ajuste, ela autoriza informar custo em entradas, valorizar o saldo existente e reavaliar. Ela não substitui a leitura de estoque nas consultas.
- **FR-017**: Custo e valor nunca devem aparecer em rotas públicas.
- **FR-018**: Toda consulta e mutação deve ficar restrita à loja autorizada; recurso de outra loja recebe a mesma resposta de recurso inexistente.
- **FR-019**: O contrato público das APIs alteradas deve ser documentado, e as listagens novas devem ter paginação limitada como as existentes.

### Key Entities

- **Decisão de escopo industrial**: registro que define contextos, ordem dos ciclos, permissões, papéis, exclusões e relação com a Parte 2.
- **Decisão de valorização**: registro da política de custo médio e de suas regras.
- **Valorização do item em estoque**: para cada material ou variante da loja, o saldo, o valor em estoque, o custo médio e a indicação "sem custo".
- **Movimento valorizado**: o movimento de estoque já existente, agora com custo unitário e valor (ou sem valor), imutável.
- **Valorização do saldo existente**: operação única por item que atribui custo ao saldo sem custo, com autor e instante. Pode ser manual (com chave de idempotência) ou automática, quando uma entrada com custo chega a um item sem custo (com referência à entrada de origem).
- **Reavaliação**: correção só de valor de um item com saldo e custo, com motivo, autor, instante, valor anterior, valor novo e diferença; imutável.
- **Permissão de custo**: capacidade de ver e informar custos e valores de estoque, separada da leitura de quantidades; nas consultas, exige também a leitura de estoque, e nas mutações, a permissão de ajuste.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: Em 100% dos cenários de teste, o valor em estoque de cada item é igual à soma dos valores de seus movimentos, valorizações de saldo existente e reavaliações, com diferença de R$ 0,00.
- **SC-002**: Depois de qualquer sequência de recebimentos, saídas e ajustes simultâneos no mesmo item, saldo, valor e custo médio coincidem com o resultado serial em 100% das execuções do teste concorrente.
- **SC-003**: Uma loja que já tinha saldo sem custo consegue deixar todos os itens valorizados sem apagar ou editar nenhum movimento anterior.
- **SC-004**: Nenhuma resposta para usuário sem permissão de custo, nem nenhuma rota pública, contém custo ou valor de estoque, e nenhuma consulta de valorização responde a quem não tem leitura de estoque (verificado em todos os endpoints alterados).
- **SC-005**: Tentativas de ler ou alterar valorização de outra loja falham sem revelar existência do recurso em 100% dos casos da matriz entre lojas.
- **SC-006**: Clientes atuais das APIs de movimento e recebimento continuam funcionando sem mudança nas requisições.

## Assumptions

- Frete, desconto e outros custos de aquisição do pedido são distribuídos entre os itens proporcionalmente ao valor de cada linha recebida.
- O custo médio é por loja e por item no único local de estoque existente; múltiplos locais continuam fora.
- Correções de custo depois que o item já tem valor são feitas por reavaliação, nunca por edição de movimento.
- A moeda é BRL, como no restante do sistema; não há conversão cambial.
- Reservas, consumo de produção e entrada de produção não fazem parte deste ciclo; elas usarão estas regras nos ciclos 20 a 22.
- A permissão de custo é nova e separada das permissões de leitura de estoque.
