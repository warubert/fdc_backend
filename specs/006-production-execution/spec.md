# Feature Specification: Execução da produção e apontamentos

**Feature Branch**: `feat/parte-1-ciclo-21-execucao-producao`

**Created**: 2026-12-16

**Status**: Draft

**Input**: User description: "Implementar o Ciclo 21 da Parte 1 (P1-100 a P1-104): registrar o consumo real de materiais (saída valorizada pelo custo médio, pela porta do Inventory, consumindo a reserva da ordem; consumo acima do planejado conforme a política do ADR-023; idempotente por chave); registrar mão de obra e uso de máquina (apontamentos de tempo por operação, colaborador, centro de trabalho e máquina com snapshot da taxa vigente; recurso inativo recusado; idempotente); registrar perdas de material, refugo e retrabalho separadamente do consumo planejado, com motivo e trilha de auditoria; implementar iniciar, pausar e retomar a ordem e as operações (estados independentes da situação do estoque; transições inválidas falham; apontamentos em ordem pausada ou encerrada recusados); e expor as APIs de apontamento com teste de integração HTTP + PostgreSQL cobrindo apontamentos concorrentes e repetidos."

## Contexto

O Ciclo 20 entregou a ordem de produção até a liberação: criação, planejamento com snapshot da ficha e do roteiro, liberação reservando materiais no Inventory e cancelamento liberando reservas ([ADR-023](../../docs/decisions/ADR-023-producao.md)). O ADR-023 já definiu os estados da ordem e das operações, as transições do Ciclo 21 (`released → in_progress`, `in_progress ↔ paused` e as quatro transições das operações), a política de consumo acima do planejado (D2), a idempotência dos apontamentos (D3) e a política de refugo, retrabalho e perda de material.

Este ciclo entrega a **execução**: iniciar, pausar e retomar a ordem e cada operação; registrar o consumo real de materiais (saída valorizada pelo custo médio no Inventory, baixando a reserva da ordem); apontar mão de obra e uso de máquina com o snapshot da taxa vigente; registrar perdas de material, refugo de peças e retrabalho. A **conclusão** (entrada de acabado), o **custo real**, a variação e o **encerramento** pertencem ao Ciclo 22, que usará os snapshots gravados aqui.

Ficam fora: conclusão parcial ou total, entrada de acabado, custo real, variação e encerramento (Ciclo 22); relatórios de custo de produção (Ciclo 22); MRP, capacidade finita, facção/terceirização, lote/série, contabilidade e fiscal (ADR-017); qualquer rota pública.

Documentos que autorizam e restringem o trabalho: [plano da Parte 1, Ciclo 21](../../docs/backend_parte_1_admin.md), [arquitetura §5.8 e §5.11](../../docs/arquitetura_plano.md), [ADR-023](../../docs/decisions/ADR-023-producao.md) (estados, consumo acima do planejado, idempotência, refugo/retrabalho/perda, permissões de produção), [ADR-018](../../docs/decisions/ADR-018-valorizacao-estoque.md) (saída valorizada pelo custo médio, saldo não negativo, material inativo, arredondamento), [ADR-019](../../docs/decisions/ADR-019-recursos-produtivos.md) (taxa de mão de obra por centro, taxa de máquina, vigência, dados mínimos de colaborador e permissões de colaborador), [ADR-007](../../docs/decisions/ADR-007-materias-primas-e-unidades.md) (unidades e conversões de material), [ADR-022](../../docs/decisions/ADR-022-custeio.md) (custo incompleto em vez de zero; preparação só no custo real), [ADR-003](../../docs/decisions/ADR-003-autorizacao-equipe-auditoria.md) (permissões no código e auditoria), [ADR-016](../../docs/decisions/ADR-016-codigos-de-erro-refinados-e-categorias-do-produto.md) (códigos de erro refinados) e a [constituição](../../.specify/memory/constitution.md).

## Clarifications

### Session 2026-12-16

- Q: Como corrigir um apontamento registrado errado (consumo, perda, tempo ou refugo), já que apontamentos são imutáveis? → A: Estorno vinculado: estorno total, uma única vez, com motivo e chave de idempotência; o original permanece. Para consumo e perda, gera entrada de devolução no Inventory pelo mesmo valor da saída original e restaura a reserva consumida. Só com a ordem em produção.
- Q: Qual permissão autoriza iniciar/pausar/retomar a ordem e as operações e registrar apontamentos? → A: Reusar `production.manage` (owner, administrator, production_manager); sem papel novo; auditor só lê com `production.read`.
- Q: As operações do roteiro precisam seguir a sequência? → A: Não: são independentes; qualquer operação pode ser iniciada a qualquer momento com a ordem em produção, e várias podem estar em andamento ao mesmo tempo.
- Q: Em que estado da operação um apontamento de mão de obra ou máquina é aceito (com a ordem em produção)? → A: Em qualquer estado exceto pendente: em andamento, pausada ou concluída (permite lançar horas depois); operação nunca iniciada é recusada.
- Q: O consumo ou a perda de material que não está na ficha congelada da ordem (ex.: substituto) deve ser aceito? → A: Sim, como acima do planejado: qualquer material ativo da loja, com motivo obrigatório, marcado como acima do planejado, usando apenas a disponibilidade livre (sem reserva).

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Iniciar, pausar e retomar a ordem e as operações (Priority: P1)

O gestor de produção quer colocar uma ordem liberada em produção, acompanhar cada operação do roteiro (corte, costura, acabamento) iniciando, pausando, retomando e concluindo cada uma, e pausar a ordem inteira quando a fábrica para.

**Why this priority**: os apontamentos dependem de a ordem estar em produção; sem os estados de execução não há onde registrar consumo nem tempo.

**Independent Test**: liberar uma ordem, iniciá-la, iniciar e concluir uma operação, pausar e retomar a ordem, e conferir que cada transição inválida é recusada sem alterar a ordem nem o estoque.

**Acceptance Scenarios**:

1. **Given** uma ordem liberada, **When** o gestor a inicia, **Then** a ordem passa a em produção, com autor e instante do início, e as reservas e o saldo de estoque não mudam.
2. **Given** uma ordem em produção, **When** o gestor a pausa com motivo e depois a retoma, **Then** a ordem passa a pausada e volta a em produção; cada mudança guarda autor, instante e (na pausa) o motivo.
3. **Given** uma ordem em produção, **When** o gestor inicia uma operação pendente, pausa, retoma e conclui, **Then** a operação passa por em andamento, pausada, em andamento e concluída, sem alterar o estado da ordem; qualquer operação pode ser iniciada sem esperar as anteriores da sequência, e várias podem estar em andamento ao mesmo tempo.
4. **Given** uma ordem em rascunho, planejada, pausada, concluída, encerrada ou cancelada, **When** o gestor tenta iniciá-la, **Then** a mudança é recusada com `invalid_transition` (uma ordem pausada volta por retomada); **and When** tenta mudar o estado de uma operação dessa ordem, **Then** a mudança é recusada com `order_not_in_progress`; em ambos os casos nada é alterado.
5. **Given** uma operação concluída, **When** o gestor tenta iniciá-la ou pausá-la, **Then** a mudança é recusada (`invalid_transition`).
6. **Given** uma ordem já em produção, **When** o pedido de início é repetido, **Then** a ordem é devolvida sem nova gravação nem nova auditoria; o mesmo vale para pausar uma ordem já pausada, retomar uma já em produção e repetir a transição de uma operação que já está no estado de destino.

---

### User Story 2 - Registrar o consumo real de materiais (Priority: P1)

O gestor de produção quer registrar quanto de cada material foi efetivamente usado na ordem, baixando o estoque pelo custo médio e consumindo primeiro o que estava reservado para ela, e registrar com motivo quando a fábrica usa mais do que o planejado.

**Why this priority**: o consumo real é a base do custo real e é o principal efeito da execução sobre o estoque.

**Independent Test**: com uma ordem em produção e 65,625 m de malha reservados, registrar o consumo de 60 m e depois de 10 m com motivo, e conferir as saídas valorizadas no Inventory, a reserva consumida, o excedente marcado e a disponibilidade resultante.

**Acceptance Scenarios**:

1. **Given** uma ordem em produção com 65,625 m de malha reservados e saldo físico de 100 m a R$ 20,00/m, **When** o gestor registra o consumo de 60 m, **Then** o Inventory registra uma saída de 60 m valorizada em R$ 1.200,00, a reserva da ordem fica com 5,625 m restantes, o saldo físico passa a 40 m e a disponibilidade da malha não muda.
2. **Given** a mesma ordem, **When** o gestor registra mais 10 m com motivo, **Then** 5,625 m baixam a reserva (que fica totalmente consumida) e 4,375 m são registrados como consumo acima do planejado, com o motivo, desde que o saldo físico e a disponibilidade livre cubram o excedente.
3. **Given** um consumo que excede a reserva restante, **When** é enviado sem motivo, **Then** é recusado (`reason_required`) sem baixar nada.
4. **Given** um excedente maior que a disponibilidade livre (saldo − reservas ativas de outras ordens) ou que deixaria o saldo físico negativo, **When** o consumo é enviado, **Then** é recusado (`insufficient_availability`) sem baixar nada.
5. **Given** um consumo já registrado com uma chave, **When** o mesmo pedido é repetido com a mesma chave, **Then** o registro original é devolvido sem nova saída; com dados diferentes, a resposta é `idempotency_key_reused`.
6. **Given** dois consumos simultâneos da mesma ordem e material, **When** são processados, **Then** a reserva consumida, o saldo físico e o valor de estoque resultam iguais aos de um processamento em série, e nenhuma baixa invade reserva de outra ordem.
7. **Given** um material inativo, **When** o gestor registra consumo dele, **Then** o consumo é recusado (`inactive_reference`).
8. **Given** um material ativo que não está na ficha congelada da ordem (substituto), **When** o gestor registra o consumo com motivo, **Then** todo o consumo é marcado como acima do planejado, sem baixar reserva, e é aceito se o saldo físico e a disponibilidade livre cobrirem; sem motivo, é recusado (`reason_required`).
9. **Given** um consumo registrado por engano, **When** o gestor o estorna com motivo, **Then** o Inventory registra uma entrada de devolução pelo mesmo valor da saída original, a parte que baixou a reserva volta a ela, o consumo original permanece consultável marcado como estornado, e um segundo estorno do mesmo consumo é recusado (`already_reversed`).

---

### User Story 3 - Apontar mão de obra e uso de máquina (Priority: P1)

O gestor de produção quer registrar quantas horas cada colaborador trabalhou em cada operação e quantas horas cada máquina foi usada, guardando a taxa vigente no dia do trabalho para que o custo real não mude quando as taxas forem alteradas depois.

**Why this priority**: mão de obra e máquina são componentes do custo real (ADR-022) e fazem parte do gate do ciclo.

**Independent Test**: com taxa de mão de obra vigente no centro e taxa de máquina vigente, apontar horas de um colaborador e de uma máquina numa operação em andamento, incluir depois uma taxa nova e conferir que o apontamento mantém a taxa original.

**Acceptance Scenarios**:

1. **Given** uma operação iniciada (em andamento, pausada ou concluída) no centro "Costura" com taxa de mão de obra vigente de R$ 30,00/h, **When** o gestor aponta 2,5 horas da colaboradora Ana nessa operação, numa data de trabalho, **Then** o apontamento guarda operação, colaboradora, centro, horas, data de trabalho e o snapshot da taxa vigente na data de trabalho.
2. **Given** uma máquina ativa com taxa vigente, **When** o gestor aponta 1,75 hora de uso da máquina na operação, **Then** o apontamento guarda operação, máquina, centro, horas, data de trabalho e o snapshot da taxa da máquina (total e componentes).
3. **Given** um colaborador, função, centro ou máquina inativos, **When** o gestor tenta apontar, **Then** o apontamento é recusado (`inactive_reference`).
4. **Given** um centro ou máquina sem taxa vigente na data de trabalho, **When** o gestor aponta, **Then** o apontamento é aceito sem taxa e marcado como sem taxa, nunca com taxa zero implícita.
5. **Given** um apontamento registrado, **When** uma nova taxa passa a valer, **Then** o apontamento continua com a taxa do snapshot.
6. **Given** um apontamento com chave já usada, **When** é repetido com os mesmos dados, **Then** o original é devolvido sem novo registro; com dados diferentes, `idempotency_key_reused`.
7. **Given** uma operação ainda pendente, **When** o gestor aponta horas nela, **Then** o apontamento é recusado (`operation_not_started`).
8. **Given** um apontamento de tempo errado, **When** o gestor o estorna com motivo, **Then** o estorno fica vinculado ao original, que permanece consultável marcado como estornado.

---

### User Story 4 - Registrar perdas de material, refugo de peças e retrabalho (Priority: P2)

O gestor de produção quer registrar, separadamente do consumo planejado, o material perdido além do planejado (por exemplo, malha danificada no corte), as peças refugadas (por exemplo, 3 camisetas com defeito) e o tempo e material gastos em retrabalho, sempre com motivo, para que o custo real do Ciclo 22 seja explicado.

**Why this priority**: completa a rastreabilidade da execução exigida pelo gate, mas depende dos fluxos de consumo e tempo.

**Independent Test**: registrar uma perda de material, um refugo de peças e um apontamento de retrabalho, e conferir que cada um aparece em sua própria lista, com motivo, autor e instante, e que só a perda de material baixa o estoque.

**Acceptance Scenarios**:

1. **Given** uma ordem em produção, **When** o gestor registra perda de 2 m de malha com motivo, **Then** o Inventory registra uma saída valorizada pelo custo médio, usando apenas a disponibilidade livre (a reserva da ordem fica para o consumo planejado), e a perda fica registrada separadamente do consumo, com motivo, autor e instante.
2. **Given** uma ordem em produção, **When** o gestor registra refugo de 3 peças com motivo (opcionalmente numa operação), **Then** o refugo fica registrado com quantidade e motivo e nenhum estoque é alterado.
3. **Given** uma ordem em produção, **When** o gestor aponta tempo ou consumo marcados como retrabalho, **Then** o registro fica identificado como retrabalho, na própria ordem, sem nova ordem.
4. **Given** uma perda ou refugo sem motivo, **When** é enviado, **Then** é recusado como entrada inválida (`422`).
5. **Given** uma perda ou refugo registrado por engano, **When** o gestor o estorna com motivo, **Then** o estorno fica vinculado ao original; o estorno de perda devolve o material ao estoque pelo mesmo valor da saída original.

---

### User Story 5 - Consultar a execução e conviver com concorrência e repetição (Priority: P2)

O gestor e o auditor querem consultar, por ordem, os consumos, apontamentos de tempo, perdas e refugos, e a reserva restante de cada material, com a garantia de que apontamentos simultâneos ou repetidos não geram duplicidade.

**Why this priority**: é o aceite de P1-104 e o gate do ciclo.

**Independent Test**: enviar em paralelo o mesmo apontamento com a mesma chave e apontamentos distintos simultâneos, e conferir pela API que só existe um registro por chave e que os totais batem.

**Acceptance Scenarios**:

1. **Given** uma ordem com apontamentos, **When** o usuário com leitura de produção lista consumos, tempos, perdas e refugos, **Then** recebe listas paginadas por ordem cronológica, sem valores de custo.
2. **Given** dez pedidos simultâneos com a mesma chave, **When** são processados, **Then** existe um único registro e uma única saída de estoque.
3. **Given** uma ordem de outra loja, **When** o usuário tenta ler ou apontar, **Then** a resposta é `404`, idêntica à de ordem inexistente.

---

### Edge Cases

- Apontamento (consumo, tempo, perda, refugo) em ordem que não está em produção — rascunho, planejada, liberada, pausada, concluída, encerrada ou cancelada — é recusado (`order_not_in_progress`).
- Apontamento de tempo em operação pendente é recusado (`operation_not_started`); em operação em andamento, pausada ou concluída é aceito.
- Consumo ou perda de material fora do snapshot da ordem é aceito somente como acima do planejado, com motivo, sem reserva.
- Estorno com a ordem fora de produção é recusado (`order_not_in_progress`); estorno repetido com a mesma chave devolve o estorno original; segundo estorno do mesmo apontamento com outra chave é recusado (`already_reversed`).
- Estorno de consumo ou perda cuja devolução deixaria a reserva consumida negativa não pode ocorrer: a devolução restaura exatamente a parte que o próprio apontamento baixou da reserva.
- Consumo em unidade não habilitada para o material é recusado (`422`); unidade habilitada é convertida para a unidade-base com até 6 casas, sem arredondar silenciosamente.
- Data de trabalho futura (em UTC) ou anterior ao início da ordem é recusada (`422`).
- Horas zero, negativas, acima de 24 por apontamento ou com mais de 4 casas decimais são recusadas (`422`).
- Máquina de outro centro que não o da operação é recusada (`machine_not_in_work_center`).
- Pausa sem motivo é recusada (`422`).
- A saída de estoque que zera o saldo retira exatamente o valor restante (ADR-018); material sem custo sai sem valor no Inventory (ADR-018), e o apontamento continua sem expor custo.
- Movimento manual de estoque que deixa o saldo abaixo das reservas não altera os consumos já registrados; consumos posteriores seguem as regras de saldo e disponibilidade.
- Corrigir um apontamento errado não edita nem apaga o original: é feito por estorno vinculado (FR-031 a FR-034).

## Requirements *(mandatory)*

### Functional Requirements

**Iniciar, pausar e retomar (P1-103)**

- **FR-001**: Iniciar (`released → in_progress`) MUST guardar autor e instante do início e MUST NOT alterar reservas, saldo nem disponibilidade.
- **FR-002**: Pausar (`in_progress → paused`) MUST exigir motivo (1 a 500 caracteres); retomar (`paused → in_progress`) MUST voltar a ordem para em produção; cada mudança MUST guardar autor e instante.
- **FR-003**: As operações MUST ter as transições `pending → in_progress`, `in_progress → paused`, `paused → in_progress` e `in_progress → completed`, permitidas somente com a ordem em produção (`order_not_in_progress`); demais transições MUST falhar com `invalid_transition` sem alterar nada. As operações MUST NOT depender da sequência: qualquer uma pode ser iniciada a qualquer momento e várias podem estar em andamento ao mesmo tempo.
- **FR-004**: O estado da ordem e o de cada operação MUST ser independentes da situação do estoque e entre si: pausar ou retomar a ordem não muda o estado das operações e a mudança de uma operação não muda o estado da ordem.
- **FR-005**: Repetir uma transição cujo destino já é o estado atual (ordem ou operação) MUST devolver o recurso sem nova gravação nem auditoria.
- **FR-006**: Mudanças concorrentes da mesma ordem ou operação MUST ser serializadas; o resultado MUST ser igual a algum processamento em série.

**Consumo real de materiais (P1-100)**

- **FR-007**: O consumo MUST referenciar um material ativo da loja (do snapshot da ordem ou não), quantidade positiva numa unidade habilitada do material, convertida exatamente para a unidade-base com até 6 casas, e marcação opcional de retrabalho.
- **FR-008**: O consumo MUST gerar, pela porta do Inventory e na mesma transação, uma saída de material valorizada pelo custo médio vigente conforme o ADR-018, identificada por um motivo de produção e vinculada ao apontamento da ordem.
- **FR-009**: O consumo MUST baixar primeiro a reserva ativa da ordem para o material, até a quantidade restante da reserva; a reserva MUST guardar a quantidade consumida e nunca ser editada além disso nem apagada.
- **FR-010**: O excedente além da reserva restante — ou todo o consumo, quando o material não está no snapshot da ordem e portanto não tem reserva — MUST exigir motivo (`reason_required`), MUST ser marcado como consumo acima do planejado e MUST ser aceito somente se o saldo físico cobrir e a disponibilidade livre (saldo − reservas ativas restantes de todas as ordens) for ≥ excedente (`insufficient_availability`); senão nada é baixado.
- **FR-011**: Material inativo MUST ser recusado (`inactive_reference`), como nos demais movimentos de quantidade (ADR-007/ADR-018).
- **FR-012**: O consumo MUST guardar quantidade da reserva consumida, quantidade excedente, unidade informada, quantidade-base, motivo (quando houver), referência à saída de estoque, autor e instante.

**Mão de obra e máquina (P1-101)**

- **FR-013**: O apontamento de mão de obra MUST referenciar uma operação da ordem já iniciada — em andamento, pausada ou concluída; pendente é recusada (`operation_not_started`) —, um colaborador ativo com função ativa, horas (> 0, ≤ 24, até 4 casas) e data de trabalho (não futura em UTC e não anterior à data de início da ordem), com marcação opcional de retrabalho; o centro é o da operação.
- **FR-014**: O apontamento de máquina MUST referenciar uma operação da ordem já iniciada (mesma regra de FR-013), uma máquina ativa do centro da operação (`machine_not_in_work_center`), horas e data de trabalho com as mesmas regras, e marcação opcional de retrabalho.
- **FR-015**: Cada apontamento MUST guardar o snapshot da taxa vigente na data de trabalho: a taxa de mão de obra do centro (ADR-019) ou a taxa da máquina com seus três componentes; sem taxa vigente, o apontamento MUST ser aceito marcado como sem taxa (nunca zero implícito, ADR-022). Mudanças posteriores de taxa MUST NOT alterar o snapshot.
- **FR-016**: Colaborador, função, centro ou máquina inativos MUST ser recusados (`inactive_reference`).

**Perdas, refugo e retrabalho (P1-102)**

- **FR-017**: A perda de material MUST referenciar um material ativo da loja (do snapshot da ordem ou não), quantidade positiva em unidade habilitada e motivo obrigatório (1 a 500 caracteres); MUST gerar saída de estoque valorizada pelo custo médio pela porta do Inventory, MUST NOT baixar a reserva da ordem (perda é além do planejado), MUST ser aceita somente se o saldo físico cobrir e a disponibilidade livre for ≥ quantidade (`insufficient_availability`) e MUST ficar registrada separadamente do consumo.
- **FR-018**: O refugo de peças MUST registrar quantidade inteira positiva, motivo obrigatório e operação opcional da ordem; MUST NOT alterar estoque.
- **FR-019**: Retrabalho MUST ser registrado como consumo ou apontamento de tempo marcado como retrabalho, na própria ordem.
- **FR-020**: Perdas e refugos MUST guardar autor e instante e ficar disponíveis como trilha consultável da ordem.

**Regras comuns dos apontamentos**

- **FR-021**: Todo apontamento (consumo, mão de obra, máquina, perda, refugo) MUST exigir ordem em produção (`order_not_in_progress`); ordem pausada, concluída, encerrada ou de qualquer outro estado MUST ser recusada.
- **FR-022**: Todo apontamento MUST exigir chave de idempotência UUID, única por loja e por tipo de apontamento; mesma chave e mesmos dados devolvem o registro original sem nova gravação nem nova saída; dados diferentes respondem `idempotency_key_reused`. A chave é verificada antes das regras de estado.
- **FR-023**: Apontamentos são imutáveis: não são editados nem apagados, inclusive por operação direta no banco; a única correção é o estorno vinculado (FR-031 a FR-034).
- **FR-024**: Apontamentos e mudanças de estado MUST gerar evento de auditoria na mesma transação; repetições idempotentes não auditam.
- **FR-025**: Apontamentos simultâneos da mesma ordem e do mesmo material MUST manter reserva consumida, saldo físico e valor de estoque iguais aos de um processamento em série, e MUST NOT invadir reservas de outras ordens.

**APIs (P1-104)**

- **FR-026**: As rotas de execução e apontamento MUST ficar sob as rotas administrativas de produção, versionadas, documentadas em OpenAPI, com listas paginadas (limite ≤ 100, deslocamento ≤ 10.000) por ordem cronológica.
- **FR-027**: Recurso de outra loja MUST responder `404` idêntico ao inexistente; a ordem de verificação MUST seguir o padrão de Production (`401` → `403` → `422` → chave → `404` → regras `409`).
- **FR-028**: Respostas de Production MUST NOT trazer custo, valor de estoque nem valores de taxa; o consumo e a perda trazem só a referência à saída de estoque, cujo valor é consultável nas rotas de Inventory com permissão de custo.
- **FR-029**: Leitura de execução MUST exigir `production.read`; mudanças de estado, apontamentos e estornos MUST exigir `production.manage` (com `production.read`), sem papel novo: `owner`, `administrator` e `production_manager` executam; `auditor` só lê.
- **FR-030**: Deve existir teste de integração HTTP + PostgreSQL com apontamentos concorrentes e repetidos, e matriz cross-tenant das rotas novas; os gates do CI MUST passar.

**Estorno de apontamentos**

- **FR-031**: Todo apontamento (consumo, perda, mão de obra, máquina, refugo) MUST poder ser estornado totalmente, uma única vez (`already_reversed`), com motivo obrigatório (1 a 500 caracteres), chave de idempotência por loja e por tipo de estorno, e somente com a ordem em produção (`order_not_in_progress`).
- **FR-032**: O estorno de consumo ou perda MUST gerar, pela porta do Inventory e na mesma transação, uma entrada de devolução do material com o mesmo valor da saída original (se a saída original foi sem custo, a devolução entra sem custo informado e segue a regra do ADR-018 para entrada sem custo) e MUST restaurar na reserva da ordem exatamente a quantidade que o apontamento original baixou dela; a parte acima do planejado volta ao estoque livre. Material inativo no momento do estorno MUST ser recusado (`inactive_reference`), como nos demais movimentos de quantidade.
- **FR-033**: O estorno de mão de obra, máquina ou refugo MUST apenas registrar a anulação vinculada ao original, sem efeito em estoque.
- **FR-034**: O apontamento original MUST permanecer consultável, marcado como estornado e com referência ao estorno; o estorno MUST guardar autor, instante e motivo e gerar auditoria na mesma transação.

### Key Entities

- **Ordem de produção (execução)**: ganha autor/instante de início, de pausa (com motivo) e de retomada; estados `in_progress` e `paused` passam a ser alcançáveis.
- **Operação da ordem**: estado próprio (`pending`, `in_progress`, `paused`, `completed`) com autor e instante da última mudança.
- **Consumo de material**: ordem, material, quantidade informada e unidade, quantidade-base, parte baixada da reserva, parte acima do planejado, motivo, retrabalho, saída de estoque de origem, autor, instante, chave.
- **Apontamento de mão de obra**: ordem, operação, colaborador, centro, horas, data de trabalho, retrabalho, snapshot da taxa (ou sem taxa), autor, instante, chave.
- **Apontamento de máquina**: ordem, operação, máquina, centro, horas, data de trabalho, retrabalho, snapshot da taxa e componentes (ou sem taxa), autor, instante, chave.
- **Perda de material**: ordem, material, quantidade, motivo, saída de estoque de origem, autor, instante, chave.
- **Refugo de peças**: ordem, operação opcional, quantidade de peças, motivo, autor, instante, chave.
- **Reserva de material (Inventory)**: ganha a quantidade consumida; restante = reservado − consumido.
- **Saída de material por produção (Inventory)**: movimento de saída valorizado, identificado por um motivo de produção e vinculado ao apontamento da ordem; a devolução por estorno é um movimento de entrada com o mesmo valor da saída original.
- **Estorno**: apontamento estornado, motivo, movimento de devolução (consumo/perda), autor, instante, chave.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: Em 100% dos testes de apontamentos repetidos com a mesma chave, existe exatamente um registro e no máximo uma saída de estoque.
- **SC-002**: Em 100% dos testes de consumos concorrentes, reserva consumida, saldo físico e valor de estoque ficam iguais aos de um processamento em série, e nenhuma reserva de outra ordem é invadida.
- **SC-003**: 100% dos apontamentos de tempo mantêm a taxa do snapshot depois da inclusão de taxas novas.
- **SC-004**: 100% das tentativas de apontar em ordem não iniciada, pausada ou finalizada são recusadas sem efeito.
- **SC-005**: 100% das rotas novas respondem a recursos de outra loja exatamente como a recursos inexistentes.
- **SC-006**: Para 100% das ordens em execução, o gestor obtém, numa única consulta de uso de material da ordem, por material, o necessário, o reservado, o baixado da reserva, o restante reservado, o acima do planejado e o perdido, e numa consulta por tipo de apontamento a lista completa de consumos, perdas, refugos e tempos, todos líquidos dos estornos.

## Assumptions

- A taxa de mão de obra é por centro de trabalho (ADR-019); o colaborador identifica quem trabalhou, não a taxa.
- A data de trabalho é uma data civil em UTC (a loja não tem fuso próprio, ADR-019).
- O valor dos apontamentos (horas × taxa) e o custo real são calculados no Ciclo 22 a partir dos snapshots; este ciclo não expõe valores.
- O refugo não tem limite além de ser inteiro positivo de até 1.000.000; o limite de peças boas é verificado na conclusão (Ciclo 22).
- Rotas e contrato seguem o padrão do Ciclo 20 (prefixo `/api/v1/admin/production`, decimais como texto JSON, OpenAPI `docs/openapi-admin-production.yaml`).
- A devolução parcial de sobra de material não faz parte deste ciclo; o estorno é sempre total.
