# Feature Specification: Ordens de produção — planejamento e reserva de materiais

**Feature Branch**: `feat/parte-1-ciclo-20-ordens-producao`

**Created**: 2026-12-16

**Status**: Draft

**Input**: User description: "Implementar o Ciclo 20 da Parte 1 (P1-95 a P1-99): registrar a decisão de Production (estados da ordem e das operações, reserva de materiais na liberação, conclusão parcial, cancelamento e liberação de reservas, política de refugo e retrabalho, idempotência dos apontamentos e valorização da entrada de acabado); modelar a ordem de produção e suas operações referenciando variante, quantidade, prazo e o snapshot da versão aprovada da ficha técnica e do roteiro; criar as migrations de Production e das reservas de materiais no Inventory (reserva não altera saldo físico; disponibilidade = saldo − reservas); implementar criação, planejamento, liberação com reserva na mesma transação (sem reservar além do disponível sob concorrência) e cancelamento com liberação idempotente das reservas; e expor as APIs administrativas de ordens de produção."

## Contexto

O ADR-017 colocou na Parte 1 o contexto **Production** (arquitetura §5.11), dono das ordens de produção, das operações, do consumo real, dos apontamentos, das perdas e da conclusão. Production solicita reservas, consumos e entradas ao **Inventory** por porta e nunca escreve em tabelas de estoque; o Inventory é dono das reservas de materiais para produção (ADR-017, arquitetura §5.8: "reserva não é baixa física: disponibilidade considera saldo menos reservas aplicáveis").

Os ciclos anteriores entregaram o custo médio dos materiais (ADR-018), centros de trabalho, máquinas e taxas (ADR-019), a ficha técnica e o roteiro versionados por variante, com versão aprovada imutável (ADR-021), e o custo estimado e o custo padrão (ADR-022). Este ciclo entrega o **planejamento** da ordem: criar, planejar (congelando a especificação), liberar reservando materiais e cancelar liberando reservas. A **execução** (iniciar, pausar, retomar, consumo, apontamentos, perdas) é do Ciclo 21; a **conclusão**, o custo real e o encerramento são do Ciclo 22. O registro de decisão deste ciclo define, porém, as políticas que esses ciclos seguirão (estados completos, conclusão parcial, refugo e retrabalho, idempotência dos apontamentos e valorização da entrada de acabado), como pede o aceite de P1-95.

Ficam fora: execução, apontamentos, consumo real, conclusão, custo real e encerramento (Ciclos 21 e 22); custo planejado da ordem; MRP/sugestão de compra, agenda de capacidade finita, facção/terceirização, lote/série, contabilidade e fiscal (ADR-017); reserva de produto acabado para pedidos (Parte 2); qualquer rota pública.

Documentos que autorizam e restringem o trabalho: [plano da Parte 1, Ciclo 20](../../docs/backend_parte_1_admin.md), [arquitetura §5.8, §5.9, §5.11 e §5.12](../../docs/arquitetura_plano.md), [ADR-017](../../docs/decisions/ADR-017-escopo-industrial-parte-1.md) (contextos donos, portas, permissões por ciclo), [ADR-018](../../docs/decisions/ADR-018-valorizacao-estoque.md) (saldos de material, unidade-base, material inativo), [ADR-019](../../docs/decisions/ADR-019-recursos-produtivos.md) (centros, máquinas e papel `production_manager`), [ADR-021](../../docs/decisions/ADR-021-engenharia-do-produto.md) (versão aprovada imutável, perda planejada, necessidade bruta, variante arquivada), [ADR-022](../../docs/decisions/ADR-022-custeio.md) (custo padrão, preparação só no custo real), [ADR-006](../../docs/decisions/ADR-006-estoque-produtos-acabados.md) (estoque de acabados em unidades inteiras, local único), [ADR-003](../../docs/decisions/ADR-003-autorizacao-equipe-auditoria.md) (permissões no código e auditoria), [ADR-016](../../docs/decisions/ADR-016-codigos-de-erro-refinados-e-categorias-do-produto.md) (códigos de erro refinados) e a [constituição](../../.specify/memory/constitution.md).

## Clarifications

### Session 2026-12-16

- Q: Por qual custo o produto acabado entra no estoque na conclusão da ordem? → A: Custo padrão com variação: a entrada usa o custo padrão vigente da variante, congelado na liberação da ordem; no encerramento a diferença real − padrão é calculada e reportada como variação, sem ajustar o estoque nem editar movimentos. Liberar exige custo padrão vigente.
- Q: O que acontece quando uma saída manual, ajuste negativo ou contagem de inventário deixa o saldo físico de um material abaixo do total reservado? → A: Os movimentos existentes continuam aceitos como hoje; a disponibilidade pode ficar negativa e aparece como falta; novas reservas desse material são recusadas enquanto faltar. Nenhum contrato existente muda.
- Q: Quais permissões e papéis controlam as ordens de produção e a disponibilidade de materiais? → A: Novas `production.read` e `production.manage`; `owner`, `administrator` e `production_manager` recebem ambas; `auditor` recebe só `production.read`; nenhum outro papel recebe. A disponibilidade da própria ordem sai com `production.read`; a consulta por material no Inventory exige `inventory.stock.read`.
- Q: Quanto pode ser concluído numa ordem (conclusão parcial e limite)? → A: Conclusões parciais em várias entregas; a soma de peças boas não passa da quantidade planejada (acima disso, recusado); a ordem fica concluída ao atingir o planejado ou quando o gestor declara a conclusão com quantidade menor.
- Q: Como tratar refugo e retrabalho? → A: Refugo: peças registradas com quantidade e motivo, não entram no estoque, e seu material e tempo ficam no custo real da ordem, divididos pelas peças boas. Retrabalho: tempo e material extras apontados na própria ordem, marcados como retrabalho, sem nova ordem. Perda de material além da planejada vira registro de perda com motivo.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Registrar a decisão de Production (Priority: P1)

O responsável pelo produto quer uma decisão registrada que diga quais estados uma ordem de produção e cada operação podem ter e como passam de um para outro, quando os materiais são reservados e liberados, como funcionam a conclusão parcial e o cancelamento, qual é a política de refugo e retrabalho, como os apontamentos evitam duplicidade e como a entrada do produto acabado é valorizada.

**Why this priority**: as regras de estado, reserva e valorização precisam estar definidas antes do modelo, das migrations e das APIs deste ciclo, e os Ciclos 21 e 22 dependem delas.

**Independent Test**: ler o registro de decisão e confirmar que ele responde a cada item do aceite de P1-95 e que o plano da Parte 1, a arquitetura e os ADRs de escopo industrial e de autorização ficaram coerentes com ele.

**Acceptance Scenarios**:

1. **Given** o registro de decisão, **When** é revisado, **Then** define os estados da ordem (rascunho, planejada, liberada, em produção, pausada, concluída, encerrada, cancelada), os estados das operações e todas as transições permitidas.
2. **Given** o registro de decisão, **When** é revisado, **Then** define a reserva de materiais na liberação, a conclusão parcial, o cancelamento com liberação de reservas, a política de refugo e retrabalho, a idempotência dos apontamentos e a valorização da entrada de acabado.

---

### User Story 2 - Criar e planejar uma ordem de produção (Priority: P1)

O gestor de produção quer abrir uma ordem para fabricar 50 unidades de "Camiseta básica — M — Azul" até uma data, conferir os materiais e as operações que ela vai usar e planejá-la, congelando a especificação de fabricação que será seguida.

**Why this priority**: sem a ordem planejada não há reserva, execução nem custo real.

**Independent Test**: para uma variante com versão vigente, criar uma ordem, conferir que ela aponta a versão vigente, planejar e conferir que a necessidade de cada material e as operações foram calculadas a partir daquela versão e não mudam quando uma nova versão é aprovada depois.

**Acceptance Scenarios**:

1. **Given** uma variante ativa com versão vigente, **When** o gestor cria uma ordem de 50 unidades com prazo, **Then** a ordem nasce em rascunho, com número sequencial da loja, a variante, a quantidade, o prazo e a versão vigente da ficha e do roteiro.
2. **Given** uma variante sem versão vigente ou arquivada, **When** o gestor tenta criar uma ordem, **Then** a criação é recusada com o motivo.
3. **Given** uma ordem em rascunho, **When** o gestor altera quantidade, prazo ou observação, **Then** a alteração é aplicada; e quando pede para atualizar a especificação, a ordem passa a apontar a versão vigente atual da variante.
4. **Given** uma ordem em rascunho cuja versão de origem ainda é aprovada, **When** o gestor a planeja, **Then** a ordem passa a planejada e guarda um snapshot com cada material (quantidade-base por unidade, unidade-base, perda planejada e necessidade total da ordem) e cada operação (sequência, nome, centro, máquina, tempo de preparação, tempo por unidade e tempo total planejado), cada operação no estado inicial.
5. **Given** uma ordem planejada, **When** uma nova versão da ficha é aprovada para a variante, **Then** a ordem continua com o snapshot planejado, sem alteração silenciosa.
6. **Given** uma ordem em rascunho cuja versão apontada ficou obsoleta, **When** o gestor tenta planejá-la, **Then** o planejamento é recusado (`specification_not_current`) e a ordem precisa ser atualizada para a versão vigente.

---

### User Story 3 - Liberar a ordem reservando materiais (Priority: P1)

O gestor de produção quer liberar a ordem para a fábrica com a garantia de que os materiais necessários ficam separados para ela, sem que outra ordem os use, e quer ver antes quanto de cada material está disponível.

**Why this priority**: é o gate do ciclo; a reserva impede que duas ordens contem com o mesmo material.

**Independent Test**: com saldo suficiente para uma ordem e insuficiente para duas, liberar as duas ao mesmo tempo e conferir que só uma fica liberada, que o saldo físico não mudou e que a disponibilidade caiu exatamente pelo reservado.

**Acceptance Scenarios**:

1. **Given** uma ordem planejada que precisa de 65,625 m de malha e um saldo de 100 m sem reservas, **When** o gestor consulta a disponibilidade da ordem, **Then** vê, por material, a necessidade, o saldo físico, o já reservado por outras ordens, o disponível e a falta (zero).
2. **Given** a mesma ordem, **When** o gestor a libera, **Then** a ordem passa a liberada, o Inventory registra uma reserva de 65,625 m de malha para a ordem, o saldo físico continua 100 m e a disponibilidade da malha passa a 34,375 m.
3. **Given** um material com disponível menor que a necessidade, **When** o gestor tenta liberar a ordem, **Then** a liberação é recusada por disponibilidade insuficiente, nenhuma reserva é criada e a ordem continua planejada.
4. **Given** duas ordens planejadas que juntas precisam de mais que o disponível de um material, **When** as duas são liberadas ao mesmo tempo, **Then** exatamente uma é liberada e a outra é recusada; o total reservado nunca passa do saldo físico.
5. **Given** uma ordem planejada com um material ou um centro de trabalho inativo, ou cuja variante foi arquivada, **When** o gestor tenta liberá-la, **Then** a liberação é recusada com o motivo.
6. **Given** uma ordem já liberada, **When** a liberação é repetida, **Then** a resposta devolve a ordem liberada sem reservar de novo.
7. **Given** uma ordem planejada de uma variante sem custo padrão vigente, **When** o gestor tenta liberá-la, **Then** a liberação é recusada por falta de custo padrão e nada é reservado; **Given** uma variante com padrão vigente, **When** a ordem é liberada, **Then** a ordem guarda a referência ao padrão vigente naquele momento, que não muda se outro padrão for fixado depois.

---

### User Story 4 - Cancelar uma ordem e liberar as reservas (Priority: P1)

O gestor de produção quer cancelar uma ordem que não será mais fabricada e devolver à disponibilidade os materiais reservados para ela.

**Why this priority**: sem cancelamento as reservas ficariam presas e bloqueariam outras ordens.

**Independent Test**: liberar uma ordem, cancelá-la duas vezes e conferir que as reservas ficaram liberadas uma única vez e que a disponibilidade voltou ao valor anterior à liberação.

**Acceptance Scenarios**:

1. **Given** uma ordem em rascunho ou planejada, **When** o gestor a cancela com um motivo, **Then** a ordem passa a cancelada.
2. **Given** uma ordem liberada com reservas, **When** o gestor a cancela, **Then** a ordem passa a cancelada e todas as suas reservas são liberadas na mesma operação; a disponibilidade dos materiais volta a considerar essas quantidades.
3. **Given** uma ordem já cancelada, **When** o cancelamento é repetido, **Then** a resposta devolve a ordem cancelada sem nova gravação nem nova liberação.
4. **Given** uma ordem cancelada, **When** o gestor tenta editá-la, planejá-la ou liberá-la, **Then** a operação é recusada como transição inválida.

---

### User Story 5 - Consultar ordens e disponibilidade de materiais (Priority: P2)

O gestor de produção e o auditor querem listar as ordens da loja por estado, variante e prazo, abrir uma ordem com seu snapshot, operações e reservas, e o responsável pelo estoque quer ver, por material, quanto do saldo está reservado e quanto está disponível.

**Why this priority**: a consulta é necessária para operar e auditar, mas depende das operações anteriores.

**Independent Test**: criar ordens em estados diferentes, filtrar a lista e conferir que só aparecem as da loja; consultar a disponibilidade de um material com reservas e conferir saldo, reservado e disponível.

**Acceptance Scenarios**:

1. **Given** ordens em vários estados, **When** o gestor lista filtrando por estado, variante ou intervalo de prazo, **Then** recebe só as ordens da loja que atendem ao filtro, paginadas.
2. **Given** uma ordem liberada, **When** o gestor a abre, **Then** vê variante, quantidade, prazo, estado, versão da especificação, snapshot de materiais e operações, as reservas da ordem (ativas e liberadas, com o estado de cada uma) e a trilha de autor e instante de cada transição.
3. **Given** um material com reservas de duas ordens, **When** o responsável pelo estoque consulta sua disponibilidade, **Then** vê saldo físico, total reservado, disponível e as reservas ativas com a ordem de origem.
4. **Given** uma ordem, material ou variante de outra loja, **When** qualquer consulta ou mutação é feita, **Then** a resposta é idêntica à de recurso inexistente.

### Edge Cases

- Necessidade total com mais de 6 casas decimais (quantidade-base × (1 + perda/100) × quantidade da ordem): a reserva usa a necessidade arredondada **para cima** a 6 casas, para nunca reservar menos do que a ficha exige; o snapshot guarda o valor arredondado usado.
- Material sem saldo (nenhum movimento): saldo físico zero; a liberação é recusada se houver necessidade.
- Saída manual, ajuste negativo ou inventário que reduz o saldo físico abaixo do reservado: o movimento é aceito como hoje; a disponibilidade fica negativa e aparece como falta; novas liberações que precisem do material são recusadas (FR-024).
- Material da ficha que ficou inativo depois da aprovação da versão: a ordem pode ser criada e planejada, mas a liberação é recusada (`inactive_reference`), porque o consumo do Ciclo 21 recusaria o material inativo.
- Variante arquivada depois da criação: rascunho e planejada podem ser cancelados; o rascunho ainda pode ter quantidade, prazo e observação editados; atualizar especificação, planejar e liberar são recusados (`archived_variant`).
- Duas liberações simultâneas da mesma ordem: exatamente uma reserva é criada; a outra devolve a ordem liberada.
- Cancelamento simultâneo à liberação da mesma ordem: as operações são serializadas; o resultado final nunca deixa reservas ativas em ordem cancelada.
- Edição concorrente do rascunho: a segunda edição com número de edição desatualizado é recusada (`stale_revision`).
- Criação repetida com a mesma chave de idempotência: devolve a ordem criada originalmente; mesma chave com pedido diferente é recusada.
- Ordem com versão cujo roteiro tem operação com tempo por unidade zero: a operação entra no snapshot normalmente (tempo total = preparação).
- Lista com `limit` ou `offset` acima do máximo, ou com `due_from` posterior a `due_to`: recusada com `422`, como nas demais listas.

## Requirements *(mandatory)*

### Functional Requirements

**Registro de decisão (P1-95)**

- **FR-001**: O projeto MUST ter um registro de decisão de Production que defina os estados da ordem (`draft`, `planned`, `released`, `in_progress`, `paused`, `completed`, `closed`, `cancelled`), os estados das operações, todas as transições permitidas e quais são implementadas em cada ciclo (20, 21 e 22).
- **FR-002**: O registro MUST definir a reserva de materiais na liberação, a conclusão parcial (várias entregas; peças boas acumuladas nunca acima da quantidade planejada; ordem concluída ao atingir o planejado ou por declaração do gestor com quantidade menor), o cancelamento com liberação de reservas, a política de refugo e retrabalho (refugo com quantidade e motivo, fora do estoque, absorvido no custo real das peças boas; retrabalho apontado na própria ordem, marcado como retrabalho; perda de material além da planejada registrada com motivo), a idempotência dos apontamentos, a política de consumo acima do planejado e a valorização da entrada de acabado (custo padrão vigente congelado na liberação; variação real − padrão apurada e reportada no encerramento, sem ajustar estoque nem editar movimentos).
- **FR-003**: O registro MUST definir as permissões de Production e os papéis que as recebem, e o plano da Parte 1, a arquitetura (§5.8, §5.11), o ADR-003 (permissões), o ADR-017 (permissões por ciclo), o ADR-018 (reservas e disponibilidade no Inventory) e o ADR-022 (padrão congelado na liberação; custo planejado de ordem fora do Ciclo 20) MUST ser atualizados para apontar para ele.

**Ordem e operações (P1-96)**

- **FR-004**: Uma ordem MUST referenciar uma variante da loja, uma quantidade inteira de 1 a 1.000.000 unidades, um prazo (data) opcional, uma observação opcional (até 1.000 caracteres) e a versão aprovada da ficha e do roteiro que ela usa.
- **FR-005**: Cada ordem MUST ter um número sequencial por loja, começando em 1 e nunca reaproveitado.
- **FR-006**: A criação MUST exigir variante ativa (`archived_variant`) com versão vigente (`no_current_specification`); a ordem nasce em `draft` apontando a versão vigente no momento.
- **FR-007**: Em `draft`, o gestor MUST poder alterar quantidade, prazo e observação e atualizar a versão apontada para a vigente atual (exige variante ativa, `archived_variant`, com versão vigente, `no_current_specification`); cada edição MUST exigir o número de edição lido e incrementá-lo; número desatualizado é recusado (`stale_revision`).
- **FR-008**: Planejar (`draft → planned`) MUST exigir o número de edição lido, que a versão apontada ainda seja a vigente (`specification_not_current`) e que a variante não esteja arquivada (`archived_variant`), e MUST congelar na ordem um snapshot com os materiais (material, tipo, quantidade-base por unidade, unidade-base, perda planejada, necessidade total da ordem) e as operações (sequência, nome, centro, máquina, tempo de preparação, tempo por unidade, tempo total planejado = preparação + tempo por unidade × quantidade). Quantidade e prazo não mudam depois de planejada.
- **FR-009**: A necessidade total de cada material MUST ser quantidade-base × (1 + perda planejada / 100) × quantidade da ordem, calculada exatamente e arredondada para cima a 6 casas.
- **FR-010**: As operações da ordem MUST ter estado próprio, independente do estado da ordem e da situação do estoque; neste ciclo todas ficam no estado inicial `pending`.
- **FR-011**: Transições não previstas MUST falhar (`invalid_transition`) sem alterar a ordem. Neste ciclo são implementadas: `draft → planned`, `planned → released`, `draft | planned | released → cancelled`. As transições de execução, conclusão e encerramento ficam definidas no registro de decisão, mas não são expostas.
- **FR-012**: O snapshot, as operações e a versão de uma ordem planejada ou posterior MUST NOT mudar, nem por operação direta no banco; mudanças de especificação exigem cancelar e criar outra ordem.

**Reservas no Inventory (P1-97)**

- **FR-013**: A reserva de material MUST pertencer ao Inventory, referenciar a ordem de origem, o material e a quantidade na unidade-base, e MUST NOT alterar o saldo físico nem gerar movimento de estoque.
- **FR-014**: A disponibilidade de um material MUST ser saldo físico − soma das reservas ativas.
- **FR-015**: Uma reserva MUST ser criada ativa e só pode passar a liberada (com autor, instante e motivo; no cancelamento da ordem o motivo da liberação é o motivo do cancelamento); reservas não são editadas nem apagadas. O consumo da reserva pertence ao Ciclo 21.

**Casos de uso (P1-98)**

- **FR-016**: A liberação (`planned → released`) MUST reservar a necessidade total de cada material da ordem pela porta do Inventory, na mesma transação da mudança de estado.
- **FR-017**: A liberação MUST ser tudo-ou-nada: se qualquer material tiver disponível menor que a necessidade, nada é reservado e a liberação é recusada (`insufficient_availability`).
- **FR-018**: Liberações concorrentes MUST NOT reservar além do saldo físico de nenhum material; o caso concorrente MUST ser coberto por teste com PostgreSQL real.
- **FR-019**: A liberação MUST recusar material inativo, centro de trabalho ou máquina inativos do snapshot (`inactive_reference`) e variante arquivada (`archived_variant`), verificados no momento da liberação.
- **FR-019a**: A liberação MUST exigir que a variante tenha custo padrão vigente (ADR-022) e MUST congelar na ordem a referência a esse custo padrão, usada na valorização da entrada de acabado no Ciclo 22; sem custo padrão vigente a liberação é recusada (`no_standard_cost`) sem reservar nada. A referência congelada não muda se outro padrão for fixado depois.
- **FR-020**: O cancelamento MUST ser permitido somente em `draft`, `planned` e `released` (ordem iniciada termina por conclusão/encerramento nos Ciclos 21–22), exigir motivo (1 a 500 caracteres), e em `released` MUST liberar todas as reservas ativas da ordem na mesma transação.
- **FR-021**: Repetir a liberação de uma ordem já liberada ou o cancelamento de uma ordem já cancelada MUST devolver a ordem sem nova gravação, nova reserva, nova liberação nem nova auditoria.
- **FR-022**: A criação MUST exigir chave de idempotência por loja; mesma chave e mesmo pedido devolvem a ordem original, chave reutilizada com pedido diferente é recusada (`idempotency_key_reused`).
- **FR-023**: Criação, alteração, planejamento, liberação e cancelamento MUST gerar evento de auditoria na mesma transação; repetições idempotentes não auditam.
- **FR-024**: Os movimentos de estoque de material existentes (entrada, saída, ajuste, inventário, recebimento) MUST continuar aceitos como hoje, mesmo quando deixam o saldo físico abaixo do total reservado; nesse caso a disponibilidade fica negativa e é exibida como falta, e novas reservas do material são recusadas enquanto o disponível não cobrir a necessidade. Nenhuma resposta ou regra das rotas de estoque existentes muda.

**APIs administrativas (P1-99)**

- **FR-025**: O sistema MUST expor, somente em rotas administrativas versionadas, criar, listar (filtros por estado, variante e intervalo de prazo; paginação limitada como as demais listas), consultar, editar rascunho, atualizar especificação, planejar, consultar disponibilidade da ordem, liberar e cancelar ordens.
- **FR-025a**: A consulta de disponibilidade da ordem MUST responder para ordens planejadas ou posteriores (exceto canceladas), mostrando por material a necessidade, o saldo físico, o reservado por outras ordens, o reservado para a própria ordem, o disponível para a ordem e a falta; rascunho e cancelada respondem `not_planned`.
- **FR-026**: O Inventory MUST expor uma consulta administrativa de disponibilidade por material (saldo físico, reservado, disponível e reservas ativas com a ordem de origem).
- **FR-027**: Toda operação MUST usar a loja autorizada pela sessão; ordem, variante ou material de outra loja MUST responder como inexistente (`404`); a ordem de verificação MUST ser `401` → `403` → `422` → chave de idempotência → `404` → regras (`409`).
- **FR-028**: O sistema MUST criar as permissões `production.read` (listar e consultar ordens, snapshot, operações, reservas e disponibilidade da ordem) e `production.manage` (criar, editar, atualizar especificação, planejar, liberar e cancelar); escrever exige as duas. `owner`, `administrator` e `production_manager` recebem ambas; `auditor` recebe só `production.read`; nenhum outro papel recebe. `engineering.*`, `costing.*`, `resources.*` e `inventory.*` não autorizam rotas de Production. A consulta de disponibilidade por material do Inventory exige `inventory.stock.read`.
- **FR-029**: As respostas de ordens e de disponibilidade MUST NOT trazer custo, valor de estoque nem taxas; da referência ao custo padrão congelada na liberação só o identificador aparece, nunca valores.
- **FR-030**: O contrato MUST ser documentado em OpenAPI e coberto por testes HTTP, teste de integração HTTP + PostgreSQL (incluindo a liberação concorrente) e matriz cross-tenant; os gates do CI MUST passar.

### Key Entities *(include if feature involves data)*

- **Ordem de produção**: pedido interno da loja para fabricar uma quantidade de uma variante até um prazo; tem número sequencial, estado, versão da especificação usada, referência ao custo padrão congelada na liberação, número de edição, observação e trilha de autor/instante de criação, planejamento, liberação e cancelamento (com motivo).
- **Material planejado da ordem**: linha do snapshot congelado no planejamento — material, tipo (material direto ou embalagem), quantidade-base por unidade, unidade-base, perda planejada e necessidade total da ordem.
- **Operação da ordem**: linha do snapshot do roteiro — sequência, nome, centro, máquina opcional, tempos planejados — com estado próprio.
- **Reserva de material** (Inventory): quantidade de um material separada para uma ordem; ativa ou liberada; não altera o saldo físico.
- **Disponibilidade de material** (Inventory, derivada): saldo físico − reservas ativas.
- **Chave de idempotência de criação**: identifica a criação de uma ordem por loja.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: Em 100% dos testes de liberação concorrente, o total reservado de cada material nunca ultrapassa o saldo físico e exatamente as ordens que cabem no disponível são liberadas.
- **SC-002**: Em 100% dos casos, liberar e cancelar uma ordem deixa a disponibilidade de cada material igual à anterior à liberação, e o saldo físico não muda em nenhum momento do ciclo.
- **SC-003**: 100% das ordens planejadas mantêm o mesmo snapshot depois da aprovação de novas versões da ficha da variante.
- **SC-004**: 100% das rotas novas respondem a recursos de outra loja exatamente como a recursos inexistentes.
- **SC-005**: Repetir qualquer criação (mesma chave), liberação ou cancelamento não cria registros nem eventos de auditoria adicionais em 100% dos casos.
- **SC-006**: O gestor consegue criar, planejar e liberar uma ordem e saber, antes de liberar, qual material falta e quanto, sem consultar outra tela que não a da ordem.

## Assumptions

- A ordem fabrica uma única variante; a quantidade é inteira, porque o estoque de acabados é em unidades inteiras (ADR-006).
- Existe um único local de estoque (ADR-006); reservas não têm local.
- O tempo de preparação entra no snapshot das operações apenas como tempo planejado. O custo planejado da ordem não faz parte deste ciclo: não está no aceite de P1-95 a P1-99, e a comparação padrão × real do Ciclo 22 usa o custo padrão congelado na liberação (decisão D11; o ADR-022 é atualizado).
- A reserva é feita pela necessidade bruta total (com a perda planejada), arredondada para cima a 6 casas na unidade-base do material.
- A edição de uma ordem só é possível em rascunho; depois de planejada, mudança de quantidade, prazo ou especificação exige cancelar e criar outra ordem.
- A consulta de disponibilidade da ordem mostra quantidades de estoque (sem custo) para quem tem leitura de produção.
- Rotas e contrato seguem o padrão dos contextos industriais anteriores (prefixo `/api/v1/admin/production`, decimais como texto JSON, OpenAPI próprio).
- Notificações internas de falta de material ficam fora deste ciclo.
