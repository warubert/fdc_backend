# Feature Specification: Conclusão da produção, custo real e fechamento do escopo industrial

**Feature Branch**: `feat/parte-1-ciclo-22-conclusao-custo-real`

**Created**: 2026-12-17

**Status**: Draft

**Input**: User description: "Implementar o Ciclo 22 da Parte 1 (P1-105 a P1-110): registrar a produção concluída (conclusão parcial ou total gera entrada de acabado por variante no Inventory, valorizada conforme o ADR-023; idempotente; não ultrapassa a quantidade permitida); apurar o custo real da ordem (materiais consumidos, mão de obra, máquinas, overhead e perdas a partir dos snapshots, com composição por componente; decimal exato e arredondamento do ADR-022); encerrar a ordem (libera reservas remanescentes, congela o custo real e aplica a valorização final do acabado conforme o ADR, sem editar movimentos passados; encerramento repetido ou concorrente seguro); comparar custo padrão com o real (variações por componente e por ordem, histórico preservando os snapshots); expor relatórios administrativos de produção e custos (custo por ordem e por variante, estoque valorizado e produção por período, paginação limitada, permissões de custo, índices com tenant_id; OpenAPI e testes HTTP); e fechar o escopo industrial (matriz cross-tenant em todos os endpoints novos; revisão de autorização, PII de colaboradores e logs; relatório de saída da Parte 1 atualizado; fluxo completo compra → produção → custo real coberto por teste de integração HTTP + PostgreSQL; gates do CI)."

## Contexto

Os Ciclos 20 e 21 entregaram a ordem de produção até a execução: planejamento com snapshot da ficha e do roteiro, liberação com reserva de materiais e referência congelada ao custo padrão vigente da variante, início/pausa/retomada da ordem e das operações, consumo real valorizado pelo custo médio, apontamentos de mão de obra e de máquina com snapshot da taxa vigente, perdas de material, refugo de peças, retrabalho e estornos ([ADR-023](../../docs/decisions/ADR-023-producao.md)). O ADR-023 já decidiu, para este ciclo:

- **Conclusão parcial**: várias entregas parciais; a soma das peças boas nunca passa da quantidade planejada; a ordem fica concluída ao atingir a quantidade planejada ou quando o gestor declara a conclusão com quantidade menor.
- **Valorização da entrada de acabado**: custo padrão com variação — a entrada usa o custo padrão congelado na liberação; no encerramento a variação real − padrão é apurada e reportada, **sem ajustar o estoque nem editar movimentos**.
- **Refugo**: peças refugadas não entram no estoque; o material e o tempo gastos ficam no custo real, divididos pelas peças boas.
- **Encerramento** (`completed → closed`): apura o custo real e libera as reservas remanescentes.
- **Idempotência**: todo apontamento, inclusive a conclusão, exige chave UUID única por loja e por tipo.

O [ADR-022](../../docs/decisions/ADR-022-custeio.md) definiu os componentes (materiais diretos, embalagem, mão de obra, máquinas, overhead), a política de overhead (taxa por loja em BRL por hora de mão de obra direta, com vigência por data), a escala e o arredondamento (linhas a 6 casas metade-para-o-par, totais somando as linhas, margens a 2 casas), o custo incompleto (falta de custo ou taxa nunca vira zero) e avisou que o custo real inclui o tempo de preparação, que o padrão não inclui.

Este ciclo entrega a **conclusão**, o **custo real**, o **encerramento**, a **comparação padrão × real**, os **relatórios** administrativos de produção e custos e o **fechamento** do escopo industrial da Parte 1.

Ficam fora: custo planejado de ordem (ADR-022/ADR-023); ajuste do estoque de acabado ao custo real (rejeitado no ADR-023); MRP, capacidade finita, facção/terceirização, lote/série, contabilidade e fiscal ([ADR-017](../../docs/decisions/ADR-017-escopo-industrial-parte-1.md)); reabertura de ordem encerrada; qualquer rota pública.

Documentos que autorizam e restringem o trabalho: [plano da Parte 1, Ciclo 22](../../docs/backend_parte_1_admin.md), [arquitetura §5.8, §5.11 e §5.12](../../docs/arquitetura_plano.md), [ADR-023](../../docs/decisions/ADR-023-producao.md), [ADR-022](../../docs/decisions/ADR-022-custeio.md), [ADR-018](../../docs/decisions/ADR-018-valorizacao-estoque.md) (entrada com custo, custo médio, arredondamento, motivos de produção só pela porta), [ADR-019](../../docs/decisions/ADR-019-recursos-produtivos.md) (taxas e dados mínimos de colaborador), [ADR-006](../../docs/decisions/ADR-006-estoque-produtos-acabados.md) (estoque de acabados em unidades inteiras), [ADR-017](../../docs/decisions/ADR-017-escopo-industrial-parte-1.md), [ADR-003](../../docs/decisions/ADR-003-autorizacao-equipe-auditoria.md), [ADR-016](../../docs/decisions/ADR-016-codigos-de-erro-refinados-e-categorias-do-produto.md), o [relatório de saída da Parte 1](../../docs/saida-parte-1-admin.md) e a [constituição](../../.specify/memory/constitution.md).

## Clarifications

### Session 2026-12-17

- Q: Quando a soma das peças boas atinge a quantidade planejada (ou o gestor declara a conclusão), o que acontece com operações do roteiro ainda não concluídas? → A: Exigir concluídas: a conclusão automática e a declarada são recusadas (`409 operations_not_completed`) enquanto houver operação não concluída; a entrega que atingiria o total também é recusada.
- Q: O encerramento deve ser permitido com custo real incompleto? → A: Sim: encerra e congela o snapshot marcado como incompleto, com as pendências; total e variação do componente afetado ficam indisponíveis.
- Q: Quais permissões autorizam o custo real, a variação e os relatórios com custo? → A: `costing.read` + `production.read`; o relatório de produção por período (só quantidades) exige só `production.read`; sem permissão nova.
- Q: Deve ser possível declarar a ordem concluída sem nenhuma peça boa entregue? → A: Sim, com motivo; o custo real total é apurado normalmente, mas o custo por peça e a variação ficam indisponíveis.
- Q: O overhead usa a taxa vigente em qual data? → A: A data de trabalho de cada apontamento de mão de obra (mesma regra dos snapshots de taxa do Ciclo 21); sem taxa vigente nessa data, o overhead daquele apontamento fica pendente.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Registrar a produção concluída (Priority: P1)

O gestor de produção quer registrar as peças boas que saem da linha, em uma ou várias entregas, para que entrem no estoque de produtos acabados da variante, e declarar a ordem concluída quando a produção terminar, mesmo com menos peças do que o planejado.

**Why this priority**: sem a entrada de acabado a produção não gera estoque vendável, e o custo real depende da quantidade de peças boas.

**Independent Test**: com uma ordem de 100 camisetas em produção e custo padrão de R$ 25,00 por unidade, registrar 60 e depois 40 peças boas, e conferir que o estoque da variante recebe duas entradas valorizadas pelo custo padrão, que a ordem fica concluída ao atingir 100 e que uma entrega adicional é recusada.

**Acceptance Scenarios**:

1. **Given** uma ordem de 100 unidades em produção com custo padrão congelado de R$ 25,00/un, **When** o gestor registra a entrega de 60 peças boas, **Then** o Inventory registra uma entrada de 60 unidades da variante valorizada em R$ 1.500,00, vinculada à ordem, e a ordem continua em produção com 60 peças entregues.
2. **Given** a mesma ordem, **When** o gestor registra mais 40 peças boas, **Then** a entrada é registrada e a ordem passa automaticamente a concluída (100 de 100), com autor e instante.
3. **Given** uma ordem em produção com 60 peças entregues de 100, **When** o gestor tenta registrar uma entrega que faria a soma passar da quantidade planejada, **Then** é recusada (`output_exceeds_planned`) sem alterar estoque nem ordem.
4. **Given** uma ordem em produção com 90 peças entregues de 100, **When** o gestor declara a conclusão com motivo, **Then** a ordem passa a concluída com 90 peças e nenhuma entrada nova é gerada.
5. **Given** uma entrega já registrada com uma chave, **When** o mesmo pedido é repetido com a mesma chave, **Then** a entrega original é devolvida sem nova entrada; com dados diferentes, `idempotency_key_reused`.
6. **Given** entregas simultâneas da mesma ordem cuja soma passaria da quantidade planejada, **When** são processadas, **Then** só são aceitas as que cabem, como num processamento em série, e o estoque da variante recebe exatamente as peças aceitas.
7. **Given** uma ordem que não está em produção (rascunho, planejada, liberada, pausada, concluída, encerrada ou cancelada), **When** o gestor registra uma entrega, **Then** é recusada (`order_not_in_progress`); **When** declara a conclusão de uma ordem em rascunho, planejada, liberada, pausada ou cancelada, **Then** é recusada (`order_not_in_progress`), e numa ordem já concluída ou encerrada a ordem é devolvida sem nova gravação nem auditoria.
8. **Given** uma entrega registrada por engano numa ordem ainda em produção, **When** o gestor a estorna com motivo, **Then** o Inventory registra a saída das mesmas unidades valorizada pelo custo médio vigente da variante (ADR-018), a contagem de peças entregues volta, e o original permanece consultável marcado como estornado; se o saldo da variante não cobrir a saída, o estorno é recusado (`insufficient_stock`).
9. **Given** uma ordem com operações ainda não concluídas, **When** a soma das peças boas atinge a quantidade planejada ou o gestor declara a conclusão, **Then** a entrega que atingiria a quantidade planejada e a declaração de conclusão são recusadas (`operations_not_completed`) sem alterar estoque nem ordem; entregas parciais que não atingem o total continuam aceitas.

---

### User Story 2 - Apurar o custo real da ordem (Priority: P1)

O gestor de produção e o usuário com leitura de custo querem ver quanto a ordem realmente custou — materiais consumidos, embalagem, mão de obra, máquinas, overhead e perdas — com a origem de cada valor, e o custo real por peça boa.

**Why this priority**: o custo real é o objetivo do escopo industrial e base da variação e dos relatórios.

**Independent Test**: com consumos, perdas, apontamentos de tempo (com e sem taxa) e refugo registrados, consultar o custo real provisório da ordem e conferir cada componente contra os snapshots, o total e o custo por peça boa.

**Acceptance Scenarios**:

1. **Given** uma ordem com consumos de malha valorizados em R$ 1.200,00 e R$ 87,50 (um deles estornado em R$ 87,50), **When** o custo real é apurado, **Then** o componente de materiais diretos soma R$ 1.200,00, líquido de estornos, e cada linha informa a quantidade baixada da reserva e a acima do planejado.
2. **Given** apontamentos de mão de obra de 2,5 h a R$ 30,00/h e de máquina de 1,75 h a R$ 12,00/h, **When** o custo real é apurado, **Then** mão de obra soma R$ 75,000000 e máquina R$ 21,000000, cada linha arredondada a 6 casas e o total do componente igual à soma das linhas.
3. **Given** horas de mão de obra apontadas e uma taxa de overhead vigente, **When** o custo real é apurado, **Then** o overhead é calculado sobre as horas de mão de obra apontadas (incluindo preparação e retrabalho), com a taxa e a data de referência usadas registradas na composição.
4. **Given** perdas de material registradas, **When** o custo real é apurado, **Then** as perdas aparecem como componente próprio, separado do consumo.
5. **Given** refugo de 5 peças e 95 peças boas, **When** o custo real é apurado, **Then** o custo total não muda e o custo real por peça é o total dividido por 95.
6. **Given** um apontamento de tempo sem taxa, um consumo de material sem custo ou falta de taxa de overhead, **When** o custo real é apurado, **Then** o resultado é marcado como incompleto, com a pendência e a referência de cada falta, o componente afetado e o total ficam indisponíveis e nada é somado como zero.
7. **Given** uma ordem ainda não encerrada, **When** o custo real é consultado, **Then** o resultado é provisório e recalculado a cada consulta; **Given** uma ordem encerrada, **Then** devolve o snapshot congelado no encerramento.

---

### User Story 3 - Encerrar a ordem (Priority: P1)

O gestor de produção quer encerrar uma ordem concluída para liberar o material reservado que sobrou e congelar o custo real, de modo que alterações posteriores de custo ou taxa não mudem o resultado.

**Why this priority**: é o fim do ciclo de vida da ordem exigido pelo gate e o ponto em que o custo real fica auditável.

**Independent Test**: encerrar uma ordem concluída com reserva restante de 3 m de malha, conferir a reserva liberada, a disponibilidade recomposta, o snapshot do custo real e a variação; repetir e encerrar em paralelo e conferir que nada é duplicado.

**Acceptance Scenarios**:

1. **Given** uma ordem concluída com reservas ativas restantes, **When** o gestor a encerra, **Then** na mesma transação as reservas remanescentes são liberadas com a nota do encerramento como motivo (ou um motivo padrão quando não há nota), o custo real é congelado num snapshot imutável com sua composição, a variação contra o padrão é congelada e a ordem passa a encerrada, com autor e instante.
2. **Given** uma ordem encerrada, **When** o encerramento é repetido, **Then** a ordem é devolvida sem nova gravação, nova liberação nem nova auditoria.
3. **Given** dois encerramentos simultâneos da mesma ordem, **When** são processados, **Then** existe um único snapshot de custo real e uma única liberação de cada reserva.
4. **Given** uma ordem em qualquer estado diferente de concluída ou encerrada, **When** o gestor tenta encerrá-la, **Then** é recusado (`invalid_transition`) sem alteração.
5. **Given** uma ordem encerrada, **When** um custo médio, uma taxa ou um padrão mudam depois, **Then** o custo real e a variação consultados continuam os do snapshot.
6. **Given** o encerramento, **When** ele é concluído, **Then** nenhum movimento de estoque anterior é editado e nenhum ajuste do estoque de acabado é gerado.
7. **Given** uma ordem concluída cujo custo real está incompleto, **When** o gestor tenta encerrá-la, **Then** a ordem é encerrada e o snapshot do custo real é congelado marcado como incompleto, com as pendências e suas referências; o total, o custo por peça e a variação dos componentes afetados ficam indisponíveis.

---

### User Story 4 - Comparar o custo padrão com o real (Priority: P2)

O usuário com leitura de custo quer ver, por ordem e por componente, quanto o custo real se desviou do custo padrão usado para valorizar o acabado, para entender onde a fábrica gastou mais ou menos.

**Why this priority**: é o aceite de P1-108 e explica a diferença que o ADR-023 decidiu não lançar no estoque.

**Independent Test**: encerrar uma ordem com custo padrão conhecido e conferir, por componente e no total, o padrão para as peças boas, o real e a variação em valor e percentual.

**Acceptance Scenarios**:

1. **Given** uma ordem encerrada com 95 peças boas e custo padrão de R$ 25,00/un, **When** a variação é consultada, **Then** o padrão total é R$ 2.375,00 (padrão unitário × peças boas), e cada componente mostra padrão, real, variação em valor (real − padrão) e em percentual.
2. **Given** a variação, **When** é exibida, **Then** indica que o custo real inclui tempo de preparação, retrabalho, perdas e refugo, que o padrão não inclui; mostra separadamente o valor dos apontamentos marcados como retrabalho e, como informação, o tempo de preparação planejado no snapshot das operações.
3. **Given** o custo real incompleto, **When** a variação é consultada, **Then** a variação do componente afetado e a total ficam indisponíveis, nunca calculadas com zero.
4. **Given** uma ordem encerrada, **When** um novo custo padrão é fixado para a variante, **Then** a variação da ordem continua usando o padrão congelado na liberação.
5. **Given** uma ordem ainda não encerrada, **When** a variação é consultada, **Then** é calculada de forma provisória sobre as peças boas entregues até o momento e identificada como provisória.

---

### User Story 5 - Relatórios administrativos de produção e custos (Priority: P2)

O gestor de produção e o usuário com leitura de custo querem relatórios para acompanhar a fábrica: custo por ordem, custo real médio por variante comparado ao padrão, produção por período e estoque valorizado.

**Why this priority**: aceite de P1-109; depende do custo real e do encerramento.

**Independent Test**: com várias ordens encerradas de variantes diferentes em datas diferentes, consultar cada relatório com filtros e paginação e conferir somas, médias, ordenação, limites e permissões.

**Acceptance Scenarios**:

1. **Given** ordens encerradas, **When** o usuário com leitura de custo lista o custo por ordem filtrando por período de encerramento e variante, **Then** recebe, por ordem, número, variante, peças boas, refugo, custo real total, custo real por peça, padrão e variação, paginado (limite ≤ 100, deslocamento ≤ 10.000).
2. **Given** ordens encerradas de uma variante, **When** o usuário com leitura de custo consulta o custo por variante num período, **Then** recebe as peças boas, o custo real total e o custo real médio ponderado por peça das ordens com custo completo, custo padrão vigente e variação acumulada; ordens com custo incompleto são contadas à parte e não entram nas médias.
3. **Given** entregas de acabado em várias datas, **When** o gestor consulta a produção por período, **Then** recebe, por variante e por dia, as peças boas entregues e as refugadas, líquidas de estornos.
4. **Given** o relatório de estoque valorizado, **When** o usuário com leitura de custo o consulta, **Then** recebe o valor e o custo médio de materiais e de produtos acabados, incluindo a entrada de acabado da produção.
5. **Given** um usuário sem a permissão de custo, **When** acessa um relatório que contém custo, **Then** recebe `403`; um relatório de quantidades de produção exige só a leitura de produção.
6. **Given** um período maior que o permitido ou parâmetros inválidos, **When** o relatório é consultado, **Then** recebe `422`.

---

### User Story 6 - Fechar o escopo industrial da Parte 1 (Priority: P2)

O responsável técnico quer evidência de que todo o escopo industrial está isolado por loja, autorizado, sem vazamento de dados pessoais de colaboradores nem de custo, e que o fluxo completo funciona de ponta a ponta.

**Why this priority**: aceite de P1-110 e gate de saída da Parte 1.

**Independent Test**: executar o teste de ponta a ponta compra → recebimento → ficha técnica → custo padrão → ordem → liberação → consumo/apontamentos → conclusão → encerramento → custo real, e a matriz cross-tenant de todas as rotas novas.

**Acceptance Scenarios**:

1. **Given** duas lojas, **When** um usuário de uma tenta ler ou alterar ordens, entregas, custo real, variação ou relatórios da outra, **Then** recebe `404` idêntico ao de recurso inexistente (ou listas vazias nos relatórios).
2. **Given** o fluxo completo numa loja nova, **When** o teste de integração HTTP + PostgreSQL o executa, **Then** o estoque de material, o estoque de acabado, as reservas, o custo real e a variação batem com os valores calculados à mão.
3. **Given** as respostas e os logs das rotas novas, **When** são inspecionados, **Then** não trazem dados pessoais de colaboradores além do identificador, nem custo em rotas sem permissão de custo.
4. **Given** o relatório de saída da Parte 1, **When** o ciclo termina, **Then** ele lista as APIs industriais, a matriz cross-tenant, a revisão de autorização e as validações executadas.

### Edge Cases

- Entrega de 0 peças, negativa, fracionária ou acima de 1.000.000 é recusada (`422`).
- Declarar conclusão sem nenhuma peça boa entregue é permitido com motivo (clarify); o custo real total é apurado, mas o custo por peça e a variação (que dependem das peças boas) ficam indisponíveis, sem divisão por zero.
- Declarar conclusão exige motivo (1 a 500 caracteres) quando as peças entregues são menos que as planejadas; ao atingir a quantidade planejada a conclusão é automática.
- Estorno de entrega com a ordem fora de produção é recusado (`order_not_in_progress`); segundo estorno da mesma entrega é recusado (`already_reversed`).
- Variante arquivada depois da liberação não impede a entrega de acabado da ordem já liberada (a ordem foi liberada com a variante ativa).
- Encerramento não exige que a reserva tenha sido consumida: a reserva restante é liberada.
- Encerramento de ordem cancelada ou ainda em produção é recusado (`invalid_transition`).
- Custo real ou variação de ordem que nunca entrou em produção (rascunho, planejada, liberada ou cancelada) é recusado (`not_started`).
- Declarar a conclusão de ordem pausada é recusado (`order_not_in_progress`): a ordem precisa ser retomada antes.
- Custo real de ordem sem nenhum apontamento: componentes zerados com origem vazia (nada apontado é custo zero, não pendência) — o overhead é zero quando não há horas de mão de obra.
- Movimento manual de estoque da variante entre a entrega e o estorno pode deixar saldo insuficiente; o estorno é então recusado, sem saldo negativo.
- Custo padrão unitário multiplicado pelas peças é arredondado a 2 casas (valor de movimento, ADR-018).

## Requirements *(mandatory)*

### Functional Requirements

**Conclusão (P1-105)**

- **FR-001**: A entrega de produção MUST registrar uma quantidade inteira positiva (1 a 1.000.000) de peças boas da variante da ordem, com chave de idempotência, somente com a ordem em produção (`order_not_in_progress`).
- **FR-002**: A soma das peças boas entregues (líquida de estornos) MUST NOT ultrapassar a quantidade planejada (`output_exceeds_planned`); entregas concorrentes MUST ser serializadas pela ordem.
- **FR-003**: Cada entrega MUST gerar, pela porta do Inventory e na mesma transação, uma entrada de produto acabado da variante, com motivo de produção vinculado à entrega, valorizada pelo custo padrão congelado na liberação: `valor = round2(quantidade × custo padrão unitário)` (ADR-018/ADR-023). O motivo de produção MUST NOT ser aceito nas rotas manuais de movimento.
- **FR-004**: Ao atingir a quantidade planejada, a ordem MUST passar automaticamente a concluída; o gestor MUST poder declarar a conclusão com quantidade menor, com motivo (1 a 500 caracteres); a conclusão guarda autor, instante e a quantidade de peças boas.
- **FR-005**: A entrega MUST poder ser estornada uma única vez (`already_reversed`), com motivo e chave, somente com a ordem em produção, gerando pela porta do Inventory uma saída da variante valorizada pelo custo médio vigente (regra de saída do ADR-018); se o saldo da variante não cobrir, MUST ser recusada (`insufficient_stock`).
- **FR-006**: A conclusão (automática ou declarada) MUST exigir que todas as operações da ordem estejam concluídas; senão a entrega que atingiria a quantidade planejada e a declaração de conclusão MUST ser recusadas (`operations_not_completed`) sem efeito. Entregas que não atingem o total MUST continuar aceitas com operações abertas.

**Custo real (P1-106)**

- **FR-007**: O custo real MUST ser apurado pelo contexto de custeio a partir dos registros da ordem (consumos, perdas, apontamentos de tempo e seus snapshots de taxa, refugo e entregas), lidos por porta, líquidos de estornos, sem ler tabelas privadas de outros contextos.
- **FR-008**: Componentes: materiais diretos e embalagem (valor das saídas de consumo por tipo do material no snapshot da ordem; material fora da ficha conta como material direto), perdas de material (valor das saídas de perda), mão de obra (horas × taxa do snapshot por apontamento), máquinas (horas × taxa do snapshot por apontamento) e overhead (por apontamento de mão de obra: horas × taxa de overhead vigente na data de trabalho do apontamento, uma linha por apontamento; sem taxa vigente nessa data, a linha fica pendente).
- **FR-009**: Cada linha MUST ser arredondada uma vez a 6 casas metade-para-o-par; totais por componente MUST ser a soma das linhas, e o total geral a soma dos componentes (ADR-022). O custo real por peça boa MUST ser `round6(total / peças boas)`, indisponível com zero peças boas.
- **FR-010**: Falta de taxa num apontamento de tempo, saída sem valor ou falta de taxa de overhead MUST marcar o custo real como incompleto, com pendência por falta (`labor_rate_missing`, `machine_rate_missing`, `overhead_rate_missing`, `material_without_cost`) e referência; o componente afetado e o total MUST ficar indisponíveis; nada é somado como zero.
- **FR-011**: A composição MUST explicar cada valor: para materiais, o material, quantidade e valor de cada saída; para tempo, o apontamento, horas, data de trabalho, taxa usada (identificador e valor) e se é retrabalho; para overhead, a taxa usada e as horas.
- **FR-012**: Antes do encerramento, o custo real MUST ser provisório e recalculado a cada consulta; depois, MUST ser o snapshot congelado.

**Encerramento (P1-107)**

- **FR-013**: Encerrar (`completed → closed`) MUST, na mesma transação, liberar todas as reservas ativas remanescentes da ordem (motivo = nota do encerramento ou motivo padrão), gravar o snapshot imutável do custo real com os valores de que a variação deriva (componentes reais, componentes unitários do padrão congelado e peças boas), e registrar autor, instante e nota opcional (1 a 500 caracteres).
- **FR-014**: O encerramento MUST NOT editar movimentos passados nem gerar ajuste do estoque de acabado; a valorização final do acabado é o custo padrão já lançado, com a variação apenas apurada e reportada (ADR-023).
- **FR-015**: Encerramento repetido MUST devolver a ordem sem nova gravação; encerramentos concorrentes MUST resultar em um único snapshot e uma única liberação.
- **FR-016**: O encerramento com custo real incompleto MUST ser aceito e congelar o snapshot marcado como incompleto, com as pendências e referências; o total, o custo por peça e a variação dos componentes afetados MUST ficar indisponíveis (nunca zero).
- **FR-017**: Snapshots de custo real e suas linhas MUST ser imutáveis no banco, com FKs compostas por tenant.

**Variação (P1-108)**

- **FR-018**: A variação MUST comparar, por componente e no total, o real com o padrão congelado na liberação multiplicado pelas peças boas: `variação = real − padrão`; percentual `= variação / padrão × 100` a 2 casas, indisponível com padrão zero.
- **FR-019**: O mapeamento de componentes MUST ser: materiais diretos ↔ materiais diretos; embalagem ↔ embalagem; mão de obra ↔ mão de obra; máquinas ↔ máquinas; overhead ↔ overhead; perdas de material têm padrão zero (a perda planejada já está no padrão dos materiais).
- **FR-020**: A variação MUST mostrar separadamente o valor dos apontamentos e consumos marcados como retrabalho e, como informação, o tempo de preparação planejado no snapshot das operações, que o padrão não custeia (ADR-022); os apontamentos de tempo não distinguem preparação, então a preparação real não é separada.
- **FR-021**: A variação de ordem encerrada MUST ser a do snapshot e não mudar com novos padrões, custos ou taxas.

**Relatórios (P1-109)**

- **FR-022**: Relatório de custo por ordem: ordens encerradas filtráveis por período de encerramento e variante, com número, variante, peças boas, refugo, custo real total e por peça, padrão, variação e indicação de incompleto; paginado (limite ≤ 100, deslocamento ≤ 10.000).
- **FR-023**: Relatório de custo por variante: por variante num período de encerramento, número de ordens, número de ordens incompletas e, só das ordens completas, peças boas, custo real total, custo médio ponderado por peça (`round6(Σ total / Σ peças)`) e variação acumulada; mais o custo padrão vigente da variante.
- **FR-024**: Relatório de produção por período: por variante e por dia (UTC), peças boas e refugadas, líquidas de estornos, sem custo.
- **FR-025**: Estoque valorizado: o relatório existente do Inventory (ADR-018) MUST continuar servindo como relatório de estoque valorizado, refletindo as entradas de acabado da produção.
- **FR-026**: Períodos MUST ter início e fim obrigatórios com no máximo 366 dias (`422`); as consultas MUST usar índices com `tenant_id`.
- **FR-027**: Custo real, variação e relatórios com custo (por ordem e por variante) MUST exigir `costing.read` e `production.read`; o relatório de produção por período (só quantidades) MUST exigir só `production.read`; o estoque valorizado mantém as permissões do ADR-018. Nenhuma permissão nova: `owner`, `administrator` e `production_manager` têm todas; `auditor` tem as de leitura.

**Fechamento do escopo (P1-110)**

- **FR-028**: Todas as rotas novas MUST ter matriz cross-tenant testada (`404` idêntico; listas sem dados de outra loja).
- **FR-029**: A revisão de autorização MUST confirmar que rotas de custo real, variação e relatórios com custo exigem permissão de custo, que respostas de Production não trazem custo, e que dados pessoais de colaboradores só aparecem nas rotas de Resources com a permissão própria; os logs não registram corpo com dados pessoais.
- **FR-030**: O relatório de saída da Parte 1 MUST ser atualizado com as APIs industriais, a matriz cross-tenant, a revisão e as validações executadas; o plano MUST ter P1-105 a P1-110 marcados só depois do aceite.
- **FR-031**: Um teste de integração HTTP + PostgreSQL MUST cobrir o fluxo compra → recebimento → ficha técnica → custo padrão → ordem → liberação → consumo/apontamentos → conclusão → encerramento → custo real e variação.

**Regras comuns**

- **FR-032**: Entregas, conclusão, estornos e encerramento MUST gerar auditoria na mesma transação; repetições idempotentes não auditam.
- **FR-033**: Rotas sob `/api/v1/admin`, documentadas em OpenAPI, decimais como texto JSON, ordem de verificação `401 → 403 → 422 → chave → 404 → 409`.
- **FR-034**: Mudar ordem, entregas e estornos exige `production.manage`; ler entregas exige `production.read`; nenhuma resposta de Production traz custo.

### Key Entities

- **Entrega de produção**: ordem, quantidade de peças boas, movimento de entrada de acabado, autor, instante, chave, estorno.
- **Conclusão da ordem**: peças boas, autor, instante, motivo (quando abaixo do planejado); as peças refugadas são a soma dos refugos não estornados.
- **Encerramento**: autor, instante, nota opcional, reservas liberadas.
- **Custo real (snapshot)**: ordem, variante, peças boas e refugadas, linhas por componente com origem, totais por componente, total, custo por peça, indicação de incompleto e pendências, taxa de overhead usada, autor e instante do congelamento.
- **Variação (derivada do snapshot)**: referência ao custo padrão congelado, padrão unitário, padrão para as peças boas por componente, real, variação em valor e percentual, tempo de preparação planejado e valor de retrabalho (informação).
- **Entrada de acabado por produção (Inventory)**: movimento de entrada da variante com motivo de produção, valor pelo custo padrão, vinculado à entrega; o estorno é uma saída valorizada pelo custo médio vigente.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: Em 100% dos testes, a soma das peças boas entregues nunca passa da quantidade planejada, inclusive sob entregas concorrentes.
- **SC-002**: Em 100% dos testes de repetição com a mesma chave, existe exatamente uma entrega e uma entrada de estoque.
- **SC-003**: O custo real apurado em teste bate centavo a centavo (6 casas nas linhas) com o cálculo à mão a partir dos snapshots, e a composição soma exatamente o total.
- **SC-004**: Em 100% dos testes de encerramento repetido ou concorrente, existe um único snapshot de custo real e nenhuma reserva ativa remanescente.
- **SC-005**: Depois do encerramento, mudanças de custo médio, taxa ou padrão não alteram o custo real nem a variação consultados (100% dos testes).
- **SC-006**: 100% das rotas novas respondem a recursos de outra loja exatamente como a recursos inexistentes.
- **SC-007**: O fluxo completo compra → produção → custo real executa de ponta a ponta num único teste automatizado.

## Assumptions

- O custo padrão congelado na liberação é sempre completo (ADR-022 exige estimativa completa para fixar o padrão).
- O estoque de acabados é em unidades inteiras (ADR-006); peças boas e refugadas são inteiras.
- Os relatórios usam datas civis em UTC (a loja não tem fuso próprio).
- O estoque valorizado já existe no Inventory (ADR-018) e passa a refletir as entradas de acabado; não há rota nova duplicada para ele.
- Reabrir ordem encerrada e editar snapshot de custo real não fazem parte do MVP.
