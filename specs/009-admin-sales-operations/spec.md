# Feature Specification: APIs administrativas de vendas e notificações de pedido (Parte 2 — Ciclo 8)

**Feature Branch**: `feat/parte-2-ciclo-8-admin-vendas`

**Created**: 2026-12-28

**Status**: Draft

**Input**: User description: "Ciclo 8 da Parte 2 do plano (docs/backend_parte_2_loja.md): P2-36 a P2-40 — listagem e detalhe administrativo de pedidos com filtros/paginação; operações administrativas válidas (transição, cancelamento e liberação de reserva), auditáveis, idempotentes e sem afirmar pagamento recebido; expedição manual e histórico de tracking informado pelo lojista, sem sobrescrever eventos antigos; eventos para o inbox administrativo em novo pedido/cancelamento, sem duplicar notificação; indicadores agregados por período, quantidade/total, ticket médio, status e produtos mais vendidos, com definições, fuso e filtros documentados. Gate: Admin futuro consegue operar pedidos, acompanhar expedição e obter dados para gráficos por APIs protegidas."

## Contexto

O Ciclo 7 ([ADR-034](../../docs/decisions/ADR-034-checkout-pedidos-e-reservas.md)) entregou o pedido com vários itens e snapshots, os estados separados de pedido (`awaiting_payment`, `cancelled`, `expired`) e pagamento (`pending`, `cancelled`), a reserva de estoque com prazo de 72 horas e a consulta e o cancelamento pelo consumidor. Ficaram para este ciclo a consulta e as operações administrativas, a baixa física do estoque na expedição e os avisos à equipe.

Já existem: papéis e permissões por loja e auditoria ([ADR-003](../../docs/decisions/ADR-003-autorizacao-equipe-auditoria.md)); inbox interna com chave idempotente por evento, gravada na transação de origem ([ADR-010](../../docs/decisions/ADR-010-cupons-notificacoes-internas.md)); movimentos de estoque rastreáveis ([ADR-006](../../docs/decisions/ADR-006-estoque-produtos-acabados.md)); fuso da loja nas configurações ([ADR-028](../../docs/decisions/ADR-028-conteudo-e-identidade-publica-da-vitrine.md)). A arquitetura (§5.15, §5.18, §5.20, §6) separa pedido, pagamento e expedição, dá a expedição ao Shipping, a baixa ao Inventory e trata indicadores como leitura.

Fora de escopo: pagamento, estorno e qualquer afirmação de pagamento recebido (Parte 3); e-mail/SMS ao consumidor ou à equipe (Parte 3); transportadora, etiqueta e rastreio automático; edição de itens, endereço ou valores do pedido; devolução com entrada automática no estoque; margem e custo nos indicadores; telas e gráficos; revisão final de isolamento e abuso (Ciclo 9).

## Clarifications

### Session 2026-12-28

- Q: O que a loja precisa fazer antes de expedir um pedido que aguarda pagamento? → A: Confirmar o pedido: ele passa a "confirmado", para de expirar e mantém a reserva; o pagamento continua "pendente"; só pedido confirmado pode ser expedido.
- Q: Um pedido pode ter mais de uma expedição? → A: Não; uma única expedição por pedido, com o pedido inteiro.
- Q: Quais pedidos contam como venda nos indicadores? → A: Só os confirmados (inclusive expedidos e entregues); a contagem por estado mostra todos.
- Q: Quem pode ver e operar pedidos? → A: Proprietário, administrador e gestor de clientes (`customer_manager`) veem e operam; auditor só lê; os demais papéis não têm acesso.
- Q: O consumidor vê a expedição e o rastreio do próprio pedido? → A: Sim, só leitura: transportadora, código, situação e eventos, sem autor nem observações internas.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Equipe da loja encontra e abre pedidos (Priority: P1)

Uma pessoa da equipe com permissão de leitura lista os pedidos da loja, filtra por estado, expedição, período, número ou cliente, e abre um deles para ver itens, valores, endereço, contato, estados e histórico.

**Why this priority**: sem consulta não há operação; é a base das demais histórias.

**Independent Test**: criar pedidos em duas lojas e em estados diferentes; conferir filtros, paginação, detalhe e que nenhuma pessoa vê pedidos de outra loja ou sem permissão.

**Acceptance Scenarios**:

1. **Given** pedidos em vários estados, **When** a equipe lista com um filtro, **Then** recebe só os que atendem, do mais recente para o mais antigo, paginados, com número, data, nome do contato, estados, quantidade de itens e total.
2. **Given** um pedido da loja, **When** a equipe o abre, **Then** vê os snapshots de itens (com altura), contato, endereço, frete, cupom e totais, os estados e instantes e a expedição, sem credenciais, hashes, chave de idempotência, IDs de conta nem custo.
3. **Given** um pedido vencido ainda não gravado como expirado, **When** é listado, filtrado ou aberto, **Then** aparece como expirado.
4. **Given** um pedido de outra loja ou inexistente, **When** a equipe o abre, **Then** a resposta é o mesmo "não encontrado".
5. **Given** uma pessoa sem a permissão de leitura de pedidos, **When** consulta pedidos ou indicadores, **Then** é recusada.

---

### User Story 2 - Equipe confirma ou cancela um pedido (Priority: P1)

Uma pessoa com permissão de operação confirma um pedido que aguarda pagamento, assumindo a cobrança fora da plataforma, ou cancela um pedido ainda não expedido, informando o motivo. O cancelamento devolve o estoque reservado e o uso do cupom.

**Why this priority**: é o aceite de P2-37 e o que permite operar vendas antes da Parte 3.

**Independent Test**: confirmar um pedido e conferir que ele não expira mais e que o pagamento segue pendente; cancelar outro e conferir reservas, cupom, auditoria e repetição sem efeito.

**Acceptance Scenarios**:

1. **Given** um pedido aguardando pagamento e dentro do prazo, **When** a equipe o confirma, **Then** ele passa a "confirmado", o pagamento continua "pendente", o prazo deixa de valer e a reserva permanece até a expedição ou o cancelamento.
2. **Given** um pedido aguardando ou confirmado e não expedido, **When** a equipe o cancela com um motivo, **Then** pedido e pagamento passam a "cancelado", as reservas são liberadas e o uso do cupom é devolvido, uma única vez.
3. **Given** uma confirmação ou um cancelamento já feito, **When** é repetido, **Then** a resposta devolve o pedido atual sem novo efeito, auditoria ou aviso.
4. **Given** um pedido expirado, cancelado ou expedido, **When** a equipe tenta uma transição não permitida, **Then** ela é recusada como conflito e nada muda.
5. **Given** qualquer operação efetivada, **Then** a auditoria registra quem, quando, qual ação e qual pedido, sem dados pessoais do consumidor.
6. **Given** um pedido confirmado, **When** o consumidor tenta cancelá-lo, **Then** é recusado; só a loja pode cancelar a partir daí.

---

### User Story 3 - Equipe expede o pedido e registra o rastreio (Priority: P1)

Uma pessoa com permissão de operação registra a expedição de um pedido confirmado, com transportadora e código de rastreio opcionais. O estoque físico baixa nesse momento. Depois ela registra os acontecimentos da entrega, que formam um histórico que nunca é reescrito.

**Why this priority**: é o aceite de P2-38 e fecha o ciclo físico da venda.

**Independent Test**: expedir um pedido de dois itens e conferir saldo, movimentos, reservas e estado; registrar eventos até a entrega e conferir o histórico completo e a recusa de eventos inválidos.

**Acceptance Scenarios**:

1. **Given** um pedido confirmado, **When** a equipe o expede, **Then** cada item gera uma saída de estoque rastreável até o pedido, as reservas são encerradas sem alterar o disponível, e a expedição fica "expedida" com o primeiro evento no histórico.
2. **Given** um pedido que não está confirmado, **When** a equipe tenta expedi-lo, **Then** é recusado e nada muda.
3. **Given** um pedido expedido, **When** a equipe registra um acontecimento (em trânsito, saiu para entrega, tentativa sem sucesso, entregue, devolvido ao remetente ou correção de transportadora/código), **Then** ele é acrescentado ao histórico e a situação atual é atualizada; os eventos anteriores permanecem intactos.
4. **Given** uma expedição entregue ou devolvida, **When** a equipe tenta novo acontecimento, **Then** é recusado.
5. **Given** uma expedição ou um acontecimento repetido com a mesma chave e os mesmos dados, **Then** devolve o registro original, sem nova baixa nem novo evento; com dados diferentes, é conflito.
6. **Given** um pedido expedido, **When** o consumidor dono consulta o próprio pedido, **Then** vê transportadora, código, situação e eventos, sem autor nem observação interna.
7. **Given** um item cujo saldo físico foi ajustado para menos do que o pedido precisa, **When** a equipe expede, **Then** é recusado por estoque insuficiente e nenhum item é baixado.

---

### User Story 4 - Equipe é avisada de pedidos novos e cancelados (Priority: P2)

Cada membro da loja recebe no inbox interno um aviso quando um pedido é criado e quando um pedido é cancelado.

**Why this priority**: reduz o tempo de reação, mas a operação funciona sem ela.

**Independent Test**: concluir um checkout, repeti-lo, cancelar e repetir o cancelamento; conferir exatamente um aviso de cada tipo por membro.

**Acceptance Scenarios**:

1. **Given** um checkout concluído, **Then** cada membro da loja recebe um aviso de novo pedido que aponta para o pedido, sem dados pessoais nem valores.
2. **Given** um cancelamento pelo consumidor ou pela loja, **Then** cada membro recebe um aviso de cancelamento.
3. **Given** a repetição do checkout ou do cancelamento, **Then** nenhum aviso novo é criado.
4. **Given** um checkout recusado ou desfeito, **Then** nenhum aviso é criado.

---

### User Story 5 - Loja consulta indicadores de vendas (Priority: P2)

Uma pessoa com permissão de leitura informa um período e recebe quantidade e total de vendas, ticket médio, distribuição por estado, série diária e produtos mais vendidos, no fuso da loja.

**Why this priority**: é o aceite de P2-40 e alimenta gráficos futuros; não bloqueia a operação.

**Independent Test**: criar um conjunto conhecido de pedidos em duas lojas, com instantes próximos da meia-noite local, e conferir cada número calculado à mão.

**Acceptance Scenarios**:

1. **Given** pedidos conhecidos no período, **When** os indicadores são consultados, **Then** quantidade, total, ticket médio, contagem por estado, série diária e ranking conferem com o cálculo manual.
2. **Given** um pedido criado às 23h30 no fuso da loja, **Then** ele conta no dia local, não no dia UTC.
3. **Given** um período sem vendas, **Then** os valores são zero, o ticket médio é ausente e o ranking é vazio.
4. **Given** pedidos de outra loja, **Then** eles nunca entram nos números.

---

### Edge Cases

- Confirmação e expiração, confirmação e cancelamento, ou expedição e cancelamento simultâneos: exatamente uma transição vence; a outra é recusada ou recebe o estado final, sem efeito duplicado.
- Duas expedições simultâneas do mesmo pedido: uma só baixa.
- Confirmação no instante do prazo ou depois: recusada; o pedido está expirado.
- Variante apagada do catálogo depois da compra: a expedição segue e não há saldo a baixar para esse item; o snapshot permanece.
- Expedição que leva o saldo ao limiar de estoque baixo: o aviso de estoque baixo existente é gerado.
- Acontecimento com data futura ou anterior ao último evento: recusado.
- Período invertido, incompleto ou acima de 366 dias: recusado.
- Produto apagado no ranking: aparece com o nome do snapshot e sem referência.
- Pedido vencido ainda não gravado: conta como expirado em filtros e indicadores.
- Loja desativada para o público: a equipe continua operando os pedidos existentes.
- Remoção da loja: expedições e eventos são apagados com ela.

## Requirements *(mandatory)*

### Functional Requirements

**Consulta (P2-36)**

- **FR-001**: O sistema MUST listar os pedidos da loja ativa da sessão, do mais recente para o mais antigo, com paginação limitada como nas demais listagens administrativas, e filtros combináveis por estado do pedido, situação da expedição, período de criação (datas no fuso da loja), número e cliente.
- **FR-002**: O sistema MUST devolver o detalhe com itens (snapshots, altura e referências de produto/variante quando existirem), contato, endereço, frete, cupom, totais, estados, instantes, motivo do cancelamento, referência ao cliente do CRM quando houver, e a expedição com o histórico.
- **FR-003**: As respostas MUST NOT conter credenciais, hashes, chave de idempotência, impressão da requisição, ID da conta do consumidor, custo ou margem, e MUST usar `Cache-Control: no-store`.
- **FR-004**: Pedido vencido MUST aparecer como expirado em listagem, filtro, detalhe e indicadores, ainda que não gravado.
- **FR-005**: Consultar pedidos e indicadores MUST exigir uma permissão de leitura de pedidos; operar pedidos e expedição, uma permissão de gestão; as duas são verificadas no tenant ativo da sessão. Proprietário, administrador e gestor de clientes recebem as duas; o auditor, só a leitura; os demais papéis, nenhuma.
- **FR-006**: Pedido inexistente e de outra loja MUST produzir a mesma resposta `404`.

**Operações (P2-37)**

- **FR-007**: O pedido MUST ganhar o estado "confirmado", alcançado só a partir de "aguardando pagamento", antes do prazo e por ação da loja; o pagamento permanece "pendente" e nenhuma resposta, aviso ou auditoria afirma pagamento recebido.
- **FR-008**: A confirmação MUST encerrar o prazo de expiração do pedido e das reservas, que passam a valer até a expedição ou o cancelamento.
- **FR-009**: A loja MUST poder cancelar pedido aguardando pagamento ou confirmado, enquanto não expedido, com um motivo de uma lista fechada e observação interna opcional de até 500 caracteres; o cancelamento libera as reservas e devolve o uso do cupom na mesma transação. A liberação de reserva acontece só por cancelamento, expiração ou expedição, nunca isolada.
- **FR-010**: Confirmar e cancelar MUST ser idempotentes pelo estado: repetir devolve o pedido atual sem novo efeito.
- **FR-011**: Transições não previstas MUST ser recusadas no domínio e responder `409`; transições concorrentes MUST ter um único vencedor.
- **FR-012**: Confirmação, cancelamento, expedição e acontecimento MUST gravar auditoria (ator, loja, ação, pedido, instante) na mesma transação, sem dados pessoais.
- **FR-013**: O consumidor MUST continuar podendo cancelar só enquanto o pedido aguarda pagamento, e MUST ver o estado "confirmado" na consulta do próprio pedido. A observação interna da loja MUST NOT ser exposta a ele.
- **FR-013a**: O consumidor (sessão ou credencial do pedido) MUST ver no detalhe do próprio pedido a expedição, quando houver: transportadora, código, situação e eventos (tipo, instante e descrição), sem autor, IDs internos ou chaves. A descrição de evento é, portanto, um texto público, e o contrato administrativo MUST dizer isso.

**Expedição e rastreio (P2-38)**

- **FR-014**: A loja MUST poder expedir um pedido confirmado, com transportadora e código de rastreio opcionais; o pedido inteiro vai em uma única expedição.
- **FR-015**: A expedição MUST, em uma transação, registrar uma saída de estoque por item com motivo próprio de venda e rastreável ao pedido, encerrar as reservas e gravar a expedição e seu primeiro evento; se qualquer item não tiver saldo físico, nada é gravado (`409`).
- **FR-016**: O motivo de estoque "venda" MUST NOT ser aceito nos movimentos manuais.
- **FR-017**: A loja MUST poder acrescentar acontecimentos dos tipos em trânsito, saiu para entrega, tentativa sem sucesso, entregue, devolvido ao remetente e correção de transportadora/código, com instante informado e descrição opcional de até 500 caracteres.
- **FR-018**: Eventos de rastreio MUST ser somente de acréscimo; nenhum caminho os altera ou apaga individualmente.
- **FR-019**: O instante do evento MUST NOT ser futuro nem anterior ao último evento; "entregue" e "devolvido" são finais.
- **FR-020**: Expedir e acrescentar evento MUST exigir chave de idempotência com escopo por loja: mesma chave e mesmos dados devolvem o registro original; dados diferentes são `409`.
- **FR-021**: Pedido, pagamento e expedição MUST ter estados separados; a entrega não altera o pagamento.

**Avisos (P2-39)**

- **FR-022**: Um pedido criado e um pedido cancelado (pelo consumidor ou pela loja) MUST gerar cada um exatamente um evento de inbox, gravado na mesma transação da mudança, com uma cópia por membro, apontando para o pedido. A expiração não gera aviso.
- **FR-023**: O aviso MUST conter só o número do pedido e o fato; sem nome, contato, endereço ou valores, porque todos os papéis o recebem.
- **FR-024**: Nenhum envio externo MUST ocorrer; o ADR registra que o e-mail da Parte 3 parte dos eventos persistidos.

**Indicadores (P2-40)**

- **FR-025**: O sistema MUST devolver, para um período de datas inclusivas no fuso da loja e de no máximo 366 dias: quantidade de vendas, total vendido, subtotal, descontos e frete, ticket médio, contagem e total por estado do pedido, série diária sem lacunas e os produtos mais vendidos (padrão 10, máximo 50).
- **FR-026**: As definições MUST ser documentadas: um pedido pertence ao dia da criação; venda é o pedido confirmado; total é o total do pedido com frete; ticket médio é total dividido por quantidade, com duas casas e a regra de arredondamento do ADR-032, ausente quando não há vendas; o ranking ordena por unidades, depois por valor das linhas após desconto.
- **FR-027**: A resposta MUST informar o fuso, o período aplicado e a moeda, e MUST NOT afirmar que o total foi recebido.

**Contrato e segurança**

- **FR-028**: As rotas MUST ficar em `/api/v1/admin/...`, com contrato OpenAPI próprio, exemplos e erros no formato do ADR-016; os contratos públicos e do inbox afetados MUST ser atualizados.
- **FR-029**: Logs MUST omitir nome, e-mail, telefone, endereço, observação e código de rastreio.
- **FR-030**: Um ADR MUST registrar estados, transições, permissões, expedição, avisos e definições dos indicadores, e MUST marcar o que altera nos ADRs 003, 006, 010 e 034.

### Key Entities

- **Pedido (Sales)**: ganha o estado "confirmado", o instante da confirmação, os motivos de cancelamento da loja e a observação interna.
- **Expedição (Shipping)**: uma por pedido; transportadora, código de rastreio, situação atual e instantes.
- **Evento de rastreio (Shipping)**: tipo, instante informado, instante do registro, descrição, transportadora/código quando corrigidos, autor e chave de idempotência; imutável.
- **Reserva (Inventory)**: pode deixar de ter prazo após a confirmação e ganha o encerramento por expedição.
- **Movimento de estoque (Inventory)**: ganha o motivo "venda", com referência ao pedido.
- **Evento de inbox (Notifications)**: ganha os tipos novo pedido e pedido cancelado e o recurso pedido.
- **Indicadores de vendas**: leitura calculada dos pedidos; não é armazenada.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: Em teste com banco real, uma pessoa da equipe leva um pedido de novo a entregue usando só as operações administrativas.
- **SC-002**: 100% dos acessos sem permissão ou a pedidos de outra loja são recusados sem revelar a existência do pedido.
- **SC-003**: Em 20 operações simultâneas sobre o mesmo pedido, há no máximo uma transição, uma baixa por item e um aviso por membro.
- **SC-004**: Depois de expedir, o saldo físico cai exatamente a quantidade vendida e o disponível não muda.
- **SC-005**: 100% dos eventos de rastreio registrados permanecem idênticos após novos acontecimentos.
- **SC-006**: Todos os indicadores de um conjunto conhecido de pedidos conferem centavo a centavo com o cálculo manual, inclusive nos limites do dia local.
- **SC-007**: Nenhuma resposta, aviso ou auditoria deste ciclo informa pagamento recebido.

## Assumptions

- Confirmar é a decisão da loja de atender o pedido e cobrar por fora; a Parte 3 acrescentará a confirmação por pagamento sem mudar esses estados.
- Não há como desfazer confirmação, expedição, entrega ou cancelamento; devolução de mercadoria usa o ajuste de estoque existente com motivo "devolução".
- O ciclo não acrescenta papel novo; as permissões novas são distribuídas aos papéis existentes.
- Avisos vão a todos os membros da loja, como no ADR-010.
- Os indicadores são calculados na consulta, sem tabela derivada; o volume do MVP permite.
- A expedição de um pedido devolvido ao remetente não volta ao estoque sozinha e o pedido segue confirmado; ele continua contando como venda até a Parte 3 definir estorno.
- As permissões de cotação e regras de frete existentes não dão acesso a pedidos.
