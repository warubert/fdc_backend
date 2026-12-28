# Feature Specification: Checkout e pedidos sem pagamento integrado (Parte 2 — Ciclo 7)

**Feature Branch**: `feat/parte-2-ciclo-7-checkout`

**Created**: 2026-12-28

**Status**: Draft

**Input**: User description: "Ciclo 7 da Parte 2 do plano (docs/backend_parte_2_loja.md): P2-31 a P2-35 — definir estados/transições de checkout, pedido, pagamento pendente e reserva, com o pedido de vários itens (pedido e pagamento são estados separados; expiração/cancelamento/retry têm regras explícitas; ADR registra o modelo de itens e totais, a decisão sobre foto no pedido e a decisão sobre altura do cliente); implementar checkout para consumidor autenticado e convidado (dados mínimos/endereço validados; tenant, preço, cupom, envio e disponibilidade recalculados); criar pedido com vários itens (produto, variante, quantidade e snapshot de nome, SKU, opções e preço unitário efetivo), endereço e cotação (pedido sem itens rejeitado; variante de outro produto ou tenant rejeitada; mudanças posteriores em catálogo/perfil/frete não reescrevem pedido); integrar reserva de estoque por item, idempotência e transação do pedido (retry não duplica pedido/reserva; concorrência não vende além do disponível em nenhum item; falha em um item não reserva os outros); implementar consulta do próprio pedido/status para consumidor e fluxo básico de cancelamento (autorização por sessão/token opaco segura; pedido de terceiro não pode ser consultado). Gate: jornada de checkout cria pedido aguardando pagamento, consistente e recuperável, sem SDK ou chamada de gateway."

## Contexto

Os Ciclos 1 a 6 da Parte 2 entregaram: a resolução pública da loja por slug, com `404` indistinguível para loja ausente, fechada ou pendente ([ADR-028](../../docs/decisions/ADR-028-conteudo-e-identidade-publica-da-vitrine.md)); o catálogo público com preço efetivo por variante em BRL ([ADR-030](../../docs/decisions/ADR-030-catalogo-publico-e-publicacao-de-produto.md)); a conta do consumidor por loja, com sessão bearer e endereços de entrega no CRM ([ADR-031](../../docs/decisions/ADR-031-identidade-e-conta-do-consumidor.md)); o carrinho de convidado (`X-Cart-Token`) ou da conta, com preço, disponibilidade e cupom recalculados no servidor e um resgate interno de cupom, idempotente e concorrente-seguro, que o checkout chamará na própria transação ([ADR-032](../../docs/decisions/ADR-032-carrinho-e-cupons.md)); e a cotação de frete por regras da loja, com snapshot imutável válido por 30 minutos e uma revalidação interna para o checkout ([ADR-033](../../docs/decisions/ADR-033-frete-e-estimativa-de-entrega.md)).

O modelo do pedido está fixado no plano da Parte 2 e no [ADR-027](../../docs/decisions/ADR-027-simplificacao-do-modelo.md): um pedido tem um ou mais itens, cada um com produto, variante e quantidade, e guarda um snapshot do nome do produto, do nome, do SKU e das opções da variante, do preço unitário efetivo, do desconto atribuído e do total da linha, em BRL com duas casas. A arquitetura (§5.8, §5.15, §7.1, §7.3) exige que a reserva não seja baixa física, que a disponibilidade desconte as reservas aplicáveis, que o checkout seja idempotente e que pedido, pagamento e expedição tenham estados separados.

Hoje o Inventory não tem reservas: a suficiência do carrinho compara a quantidade com o saldo físico.

Este ciclo entrega:

1. o modelo e o ADR de estados e transições do checkout, do pedido, do pagamento pendente e da reserva, dos itens e totais, da foto no pedido e da altura do cliente (P2-31);
2. o checkout para consumidor autenticado e convidado, com contato e endereço validados e tudo recalculado no servidor (P2-32);
3. o pedido com vários itens, endereço e frete como snapshots (P2-33);
4. a reserva de estoque por item, a idempotência e a transação única de pedido, reserva e uso de cupom (P2-34);
5. a consulta do próprio pedido pelo consumidor (sessão ou token opaco do pedido) e o cancelamento básico (P2-35).

Fora de escopo: APIs administrativas de pedidos, transições do lojista, expedição e rastreio, eventos de inbox e indicadores (Ciclo 8); revisão final de abuso e rate limit (P2-42); pagamento, SDK ou endpoint simulado de gateway e e-mail ao consumidor (Parte 3); baixa física do estoque na expedição (Ciclo 8); telas e frontend.

## Clarifications

### Session 2026-12-28

- Q: O pedido aguardando pagamento e a reserva expiram sozinhos? → A: Sim, 72 horas depois da criação sem pagamento: o pedido passa a "expirado", o pagamento a "cancelado", a reserva deixa de contar no disponível e o uso do cupom é devolvido.
- Q: O item do pedido guarda foto? → A: Não; a consulta mostra a foto atual da variante/produto, quando existir.
- Q: Como tratar a altura do cliente? → A: Obrigatória em cada item cujo produto exige altura; o produto tem uma marca "exige altura", ligada por padrão, que o lojista desliga para itens que não precisam.
- Q: O checkout do convidado cria cliente no CRM? → A: Não; o pedido guarda só a cópia do contato e do endereço.
- Q: Unidade e faixa da altura, e se fica no perfil? → A: Centímetros inteiros de 50 a 250; a altura informada pelo consumidor autenticado fica salva no perfil para sugerir na próxima compra.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Convidado conclui a compra e recebe um pedido aguardando pagamento (Priority: P1)

Um visitante sem conta, com um carrinho pronto e uma cotação de frete escolhida, informa nome, e-mail, telefone opcional, endereço de entrega e a altura de quem vai usar cada item cujo produto exige altura, e conclui o checkout. O sistema recalcula preço, cupom, frete e disponibilidade, reserva o estoque de cada item, registra o uso do cupom e cria um pedido aguardando pagamento, com os itens, o endereço e o frete congelados. O visitante recebe o número do pedido e uma credencial opaca para consultá-lo depois.

**Why this priority**: é o gate do ciclo: a jornada de checkout cria um pedido aguardando pagamento, consistente e recuperável, sem gateway.

**Independent Test**: criar um carrinho de convidado com duas variantes de produtos diferentes, aplicar um cupom, cotar o frete, concluir o checkout e conferir o pedido (itens, snapshots, totais, frete, endereço, estado do pedido e do pagamento), a reserva de cada item, o uso do cupom e o carrinho consumido.

**Acceptance Scenarios**:

1. **Given** um carrinho de convidado pronto para checkout, uma cotação válida e uma modalidade escolhida, **When** o visitante envia contato, endereço, cotação e modalidade com uma chave de idempotência, **Then** o sistema cria um pedido com estado "aguardando pagamento", pagamento "pendente" e prazo de expiração de 72 horas, um item por variante com o snapshot de nome, SKU, opções, preço unitário efetivo, quantidade, desconto, total da linha e altura (quando o produto exige), subtotal, desconto, frete e total, e devolve o número do pedido e a credencial de consulta.
2. **Given** um checkout concluído, **When** o lojista muda depois o preço, o nome ou as opções da variante, ou as regras de frete, **Then** o pedido continua mostrando os valores originais.
3. **Given** um checkout concluído, **When** o mesmo carrinho é usado de novo, **Then** ele não existe mais: o visitante precisa de um carrinho novo.
4. **Given** valores de preço, desconto, frete ou total enviados pelo cliente, **When** o checkout é processado, **Then** eles são ignorados e todos os valores vêm do recálculo no servidor.
5. **Given** um item cujo produto exige altura, **When** o checkout é enviado sem altura para ele ou com altura fora de 50 a 250 cm, **Then** o checkout é recusado (`422`) e nada é criado; **Given** um produto com a marca "exige altura" desligada, **Then** a altura não é pedida e, se enviada, é ignorada.
6. **Given** um checkout de convidado concluído, **Then** nenhum cliente é criado nem ligado no CRM.

---

### User Story 2 - Consumidor autenticado conclui a compra com um endereço salvo (Priority: P1)

Um consumidor com sessão na loja conclui o checkout do carrinho da conta usando um endereço salvo ou um endereço informado na hora. O pedido fica ligado ao cliente do CRM e copia nome, contato e endereço no momento da compra; o cupom com limite por consumidor é verificado contra esse cliente.

**Why this priority**: o plano exige os dois fluxos (P2-32); o consumidor autenticado é o caminho de recompra e do limite de cupom por cliente.

**Independent Test**: registrar um consumidor, salvar um endereço, montar o carrinho da conta, cotar com o endereço salvo e concluir o checkout com esse endereço; depois editar o perfil e o endereço e conferir que o pedido não muda.

**Acceptance Scenarios**:

1. **Given** um consumidor autenticado com carrinho pronto e um endereço salvo, **When** conclui o checkout indicando o endereço salvo, **Then** o pedido copia destinatário, logradouro, número, complemento, bairro, cidade, UF, CEP e país desse endereço e o nome, o e-mail e o telefone do perfil, salvo os que ele informar no pedido.
2. **Given** um endereço salvo de outra conta ou de outra loja, **When** o consumidor o indica no checkout, **Then** o checkout é recusado como endereço inexistente, sem revelar a outra conta.
3. **Given** um pedido criado, **When** o consumidor corrige o perfil ou o endereço, ou o lojista anonimiza o cliente, **Then** o pedido mantém os dados copiados.
4. **Given** uma sessão inválida, expirada ou de outra loja, **When** o checkout é chamado com ela, **Then** a resposta é `401`, sem cair para o fluxo de convidado.
5. **Given** um consumidor autenticado que informou altura em um item, **When** o checkout é concluído, **Then** a altura fica salva no perfil dele e passa a ser devolvida na leitura do perfil como sugestão para a próxima compra; a mudança posterior no perfil não altera a altura gravada no pedido.

---

### User Story 3 - O estoque nunca é vendido além do disponível, e a repetição não duplica nada (Priority: P1)

Dois consumidores tentam comprar ao mesmo tempo a última unidade de uma variante; um consumidor repete o mesmo checkout por falha de rede. O sistema reserva cada item em uma transação junto com o pedido e o uso do cupom: se qualquer item não puder ser reservado, nada é reservado nem criado; a repetição com a mesma chave devolve o pedido original.

**Why this priority**: concorrência e idempotência são o aceite de P2-34 e um critério de saída da Parte 2.

**Independent Test**: com saldo de uma unidade, disparar checkouts simultâneos de dois carrinhos e conferir um pedido criado e o outro recusado; com um carrinho de dois itens em que o segundo não tem saldo, conferir que nenhum dos dois ficou reservado; repetir um checkout concluído com a mesma chave e conferir que devolve o mesmo pedido, sem nova reserva nem novo uso de cupom.

**Acceptance Scenarios**:

1. **Given** uma variante com disponível igual a 1 e dois carrinhos com 1 unidade dela, **When** os dois checkouts correm ao mesmo tempo, **Then** exatamente um pedido é criado e o outro checkout é recusado por indisponibilidade, sem pedido, reserva ou uso de cupom.
2. **Given** um carrinho com dois itens em que só o primeiro tem disponível suficiente, **When** o checkout é processado, **Then** ele é recusado por indisponibilidade e nenhuma reserva fica gravada; ao reler o carrinho, o consumidor vê a linha sem saldo como indisponível.
3. **Given** um checkout concluído, **When** a mesma requisição é repetida com a mesma chave de idempotência, **Then** a resposta devolve o mesmo pedido, sem novo pedido, reserva ou uso de cupom.
4. **Given** uma chave de idempotência já usada, **When** ela é enviada com outro carrinho ou outros dados de checkout, **Then** a resposta é conflito e nada é criado.
5. **Given** um pedido com reservas ativas, **When** o carrinho ou a cotação de outro consumidor consultam a disponibilidade, **Then** o disponível considerado é o saldo menos as reservas ativas.

---

### User Story 4 - Consumidor consulta o próprio pedido e o cancela enquanto aguarda pagamento (Priority: P2)

O consumidor autenticado lista os próprios pedidos e abre o detalhe de um deles; o convidado abre o detalhe com a credencial recebida no checkout. Sem pagamento em 72 horas, o pedido expira. Enquanto o pedido aguarda pagamento, o consumidor pode cancelá-lo: o estoque reservado volta a ficar disponível e o uso do cupom é devolvido. Pedido de outra pessoa ou de outra loja nunca é revelado.

**Why this priority**: completa o aceite de P2-35 e o "recuperável" do gate; depende de US1/US2.

**Independent Test**: criar pedidos de duas contas e de um convidado; conferir que cada um vê só o próprio, que a credencial de um convidado não abre outro pedido, que o cancelamento libera as reservas e o uso do cupom e que repetir o cancelamento não muda nada.

**Acceptance Scenarios**:

1. **Given** um consumidor autenticado com pedidos, **When** lista os pedidos, **Then** recebe só os dele nessa loja, do mais recente para o mais antigo, paginados, com número, data, estado do pedido, estado do pagamento e total.
2. **Given** um convidado com a credencial do pedido, **When** consulta o pedido, **Then** recebe o detalhe completo; com credencial ausente, inválida, de outro pedido ou de outra loja, a resposta é o mesmo `404`.
3. **Given** um pedido aguardando pagamento, **When** o dono o cancela, **Then** o pedido passa a "cancelado" com o instante e o motivo, as reservas são liberadas e o uso do cupom deixa de contar no limite.
4. **Given** um pedido já cancelado, **When** o cancelamento é repetido, **Then** a resposta devolve o pedido cancelado sem novo efeito.
5. **Given** um consumidor autenticado, **When** tenta abrir ou cancelar o pedido de outra conta, **Then** a resposta é `404`.
6. **Given** um pedido aguardando pagamento há 72 horas, **When** é consultado, **Then** aparece como "expirado" com pagamento "cancelado"; a reserva já não conta no disponível desde o prazo e o uso do cupom é devolvido; o cancelamento posterior pelo consumidor é recusado (`409`).

---

### User Story 5 - Regras de estado documentadas para os próximos ciclos (Priority: P2)

Quem implementa o Admin (Ciclo 8) e os pagamentos (Parte 3) encontra no ADR os estados do pedido, do pagamento e da reserva, as transições permitidas e quem pode dispará-las, as regras de expiração, cancelamento e repetição, o modelo de itens e totais, a decisão sobre foto no pedido e a decisão sobre altura do cliente.

**Why this priority**: é o aceite de P2-31 e condiciona os ciclos seguintes, mas não entrega comportamento ao consumidor por si só.

**Independent Test**: revisar o ADR contra o código: cada transição implementada aparece no ADR e cada transição proibida é recusada por teste de domínio.

**Acceptance Scenarios**:

1. **Given** o ADR do ciclo, **When** comparado ao domínio implementado, **Then** os estados, as transições e as regras de expiração, cancelamento e repetição coincidem.
2. **Given** uma transição não prevista (por exemplo, cancelado → aguardando pagamento), **When** solicitada, **Then** é recusada.

---

### Edge Cases

- Carrinho vazio, com linha `unavailable` ou `not_purchasable`, ou com disponibilidade degradada: checkout recusado (`422`), nada criado.
- Variante que deixou de ser publicada, ativa ou com preço entre a leitura do carrinho e o checkout: recusada no recálculo, nada criado.
- Variante de outro produto ou de outra loja no carrinho (dado inconsistente): recusada; nenhuma linha de pedido referencia variante de outro tenant.
- Cupom que deixou de valer ou atingiu o limite entre o carrinho e o checkout: checkout recusado com `coupon_not_applicable`, nada criado; o consumidor pode remover o cupom e tentar de novo.
- Cotação expirada, de outro carrinho, de outra loja, inexistente ou com modalidade inexistente: tratada pela revalidação do ADR-033; se a tarifa ou a janela da modalidade escolhida mudou, o checkout é recusado e o consumidor recota para confirmar; se nada relevante mudou, segue com a cotação nova.
- CEP do endereço do pedido diferente do CEP da cotação: a revalidação recota para o CEP do endereço; mudança de tarifa ou janela exige confirmação.
- Total esperado informado pelo cliente diferente do recalculado: checkout recusado, nada criado; o resumo atual vem da leitura do carrinho.
- Conteúdo do carrinho alterado entre o recálculo e a gravação (corrida com outra aba): checkout recusado (`409 cart_changed`), nada criado.
- Dois checkouts simultâneos do mesmo carrinho com chaves diferentes: no máximo um pedido; o outro recebe o carrinho como inexistente.
- Repetição com a mesma chave depois que o carrinho foi consumido: devolve o pedido original.
- Falha de armazenamento no meio do checkout: nenhuma parte fica gravada (pedido, reserva, uso de cupom e consumo do carrinho são atômicos).
- Ajuste administrativo que deixa o saldo físico abaixo das reservas ativas: o ajuste é aceito (o saldo físico reflete a contagem real), o disponível é tratado como zero e as reservas existentes são mantidas para o lojista resolver.
- Pedido aguardando pagamento por 72 horas: expira; no instante do prazo a reserva já não conta no disponível; o pedido aparece como expirado mesmo antes de qualquer rotina gravar a mudança.
- Cancelamento e expiração concorrentes: o pedido termina em um único estado final, com reservas liberadas e uso de cupom devolvido uma única vez.
- Altura informada para variante que não está no carrinho, repetida para a mesma variante ou não inteira: checkout recusado (`422`).
- Carrinho com itens de produtos que exigem e que não exigem altura: só os primeiros pedem altura.
- Consumidor anonimizado pelo lojista: os pedidos permanecem com os dados copiados (ADR-031).
- Remoção da loja: pedidos, itens e reservas são apagados com ela.

## Requirements *(mandatory)*

### Functional Requirements

**Modelo e ADR (P2-31)**

- **FR-001**: O sistema MUST registrar um ADR com os estados do pedido, do pagamento e da reserva, as transições permitidas e seus disparadores, as regras de expiração, cancelamento e repetição, o modelo de itens e totais (com arredondamento), a decisão sobre foto no pedido e a decisão sobre altura do cliente.
- **FR-002**: O pedido MUST ter estado próprio (ao menos "aguardando pagamento", "cancelado" e "expirado" neste ciclo) separado do estado do pagamento (ao menos "pendente" e "cancelado"); nenhuma transição deste ciclo afirma pagamento recebido.
- **FR-003**: As transições MUST ser validadas no domínio; transições não previstas são recusadas.
- **FR-004**: A reserva de estoque MUST ter estado próprio por item (ativa, liberada) e prazo igual ao do pedido e não ser baixa física: o saldo físico e os movimentos de estoque não mudam com a reserva.
- **FR-005**: O pedido MUST NOT guardar foto nem referência a objeto de foto; a consulta pode indicar a foto atual da variante/produto pelos contratos públicos existentes, quando existir, e o ADR registra que ela pode ter mudado.
- **FR-005a**: O pedido aguardando pagamento MUST expirar 72 horas depois da criação: estado do pedido "expirado", pagamento "cancelado", reservas liberadas e uso de cupom devolvido. A partir do instante do prazo, a reserva MUST deixar de contar no disponível e o pedido MUST ser apresentado como expirado, ainda que a mudança não tenha sido gravada; a gravação dos efeitos MUST ser idempotente e acontecer uma única vez.

**Checkout (P2-32)**

- **FR-006**: O checkout MUST resolver a loja pelo slug e o carrinho pela credencial do ADR-032 (`X-Cart-Token` do convidado ou sessão bearer do consumidor); com `Authorization` presente, sessão inválida é `401` sem cair para convidado.
- **FR-007**: O checkout MUST exigir uma chave de idempotência e validar contato (nome obrigatório, e-mail válido obrigatório, telefone opcional; para o consumidor autenticado, o que ele não informar vem do perfil: nome, e-mail da conta e telefone principal) e endereço de entrega (destinatário, logradouro, número, complemento opcional, bairro, cidade, UF válida, CEP de 8 dígitos, país `BR`), ou, para o consumidor autenticado, o ID de um endereço salvo dele.
- **FR-008**: O checkout MUST recalcular no servidor, no momento do pedido, o preço efetivo de cada linha, a elegibilidade e o desconto do cupom, a distribuição do desconto, o frete da modalidade escolhida e a disponibilidade; valores de preço, desconto, frete ou total enviados pelo cliente são ignorados.
- **FR-009**: O checkout MUST recusar (`422`) carrinho sem linhas, com alguma linha não comprável ou indisponível ou com disponibilidade não confirmada.
- **FR-010**: O checkout MUST revalidar a cotação informada para o CEP do endereço do pedido pela operação do ADR-033: seguir quando a cotação vale, ou quando uma recotação não mudou tarifa nem janela da modalidade escolhida; recusar (`409 shipping_quote_changed`) quando mudou tarifa ou janela — a nova cotação fica registrada e o consumidor recota para confirmar; recusar quando a modalidade deixou de existir, o CEP não é atendido ou a cotação não pertence ao carrinho.
- **FR-011**: O checkout MAY receber um total esperado; quando presente e diferente do total recalculado, MUST recusar (`409 checkout_total_changed`) sem criar nada; o consumidor relê o carrinho para ver o resumo atual. O total esperado nunca é usado como valor do pedido.
- **FR-012**: O frete do pedido MUST vir da modalidade revalidada, com frete grátis aplicado conforme o subtotal após o cupom (ADR-033).

**Pedido (P2-33)**

- **FR-013**: O pedido MUST pertencer à loja, ter um ou mais itens e no máximo uma linha por variante; pedido sem itens é recusado.
- **FR-014**: Cada item MUST referenciar produto e variante do mesmo tenant, com a variante pertencente ao produto (garantido também no banco na criação; se o lojista apagar a variante depois, só a referência fica vazia e o snapshot permanece), quantidade inteira de 1 a 99, e snapshot de nome do produto, nome, SKU e opções da variante, preço unitário efetivo, moeda BRL, desconto atribuído e total da linha.
- **FR-015**: O pedido MUST guardar subtotal (soma dos totais das linhas antes do desconto), desconto do cupom, frete e total (subtotal − desconto + frete), em BRL com duas casas, com a regra de arredondamento do ADR-032 e a soma das parcelas de desconto igual ao desconto.
- **FR-016**: O pedido MUST guardar snapshot do contato (nome, e-mail, telefone), do endereço de entrega, do frete (modalidade, tarifa cobrada, janela estimada, marca de estimativa e referência da cotação) e do cupom (código, tipo, valor e desconto), sem chave estrangeira que permita a mudança posterior de catálogo, perfil, endereço, cupom ou regras de frete reescrever o pedido.
- **FR-017**: O pedido MUST ter um número legível sequencial por loja, além do ID público UUID.
- **FR-018**: O pedido do consumidor autenticado MUST referenciar o cliente do CRM e a conta, para autorização e para o Admin (a exibição usa só o snapshot, ADR-031); o pedido do convidado MUST NOT criar nem referenciar cliente ou conta.
- **FR-019**: O produto MUST ter a marca "exige altura", ligada por padrão (inclusive para produtos existentes), editável pelo lojista na API administrativa do catálogo e exposta no catálogo público e nas linhas do carrinho para que a loja saiba quando pedir a altura.
- **FR-019a**: O checkout MUST exigir, para cada item cujo produto exige altura, a altura de quem vai usar, em centímetros inteiros de 50 a 250, e gravá-la como snapshot do item; altura para item que não exige é ignorada; altura ausente, fora da faixa, para variante fora do carrinho ou repetida é `422`.
- **FR-019b**: No checkout do consumidor autenticado com ao menos uma altura informada, a altura do primeiro item, na ordem do carrinho, cujo produto exige altura MUST ser salva no perfil do consumidor (dono: CRM), na mesma transação do pedido, e devolvida na leitura do perfil do consumidor como sugestão; o consumidor MUST poder também alterá-la ou removê-la pelo perfil. A altura do perfil nunca substitui a altura informada no checkout.

**Reserva, idempotência e transação (P2-34)**

- **FR-020**: O checkout MUST gravar, em uma única transação curta, o pedido, os itens, uma reserva por item, o uso do cupom (operação de resgate do ADR-032 com a chave derivada do checkout) e o consumo do carrinho; qualquer falha desfaz tudo.
- **FR-021**: A reserva MUST bloquear os saldos das variantes em ordem determinística e conferir, sob o bloqueio, que o disponível (saldo físico menos reservas ativas) cobre a quantidade de cada item; se qualquer item não couber, nenhum item é reservado e a resposta é `409 items_unavailable`, sem informar saldo; as variantes faltantes vão só para o log e o consumidor as vê como `unavailable` ao reler o carrinho.
- **FR-022**: A disponibilidade usada pelo carrinho e pela cotação MUST passar a descontar as reservas ativas.
- **FR-023**: A chave de idempotência MUST ter escopo por loja; repetir com a mesma chave, o mesmo dono e o mesmo pedido de checkout devolve o pedido original (mesmo ID, número, itens e totais), mesmo depois de o carrinho ter sido consumido — para o convidado, a repetição traz uma credencial nova do pedido e a anterior deixa de valer (FR-026); a mesma chave com carrinho ou dados diferentes é `409`; uma tentativa que falhou sem gravar nada pode ser repetida com a mesma chave.
- **FR-024**: Checkouts concorrentes do mesmo carrinho MUST produzir no máximo um pedido.
- **FR-025**: Nenhuma chamada de rede, gateway ou storage MUST ocorrer dentro da transação do checkout.

**Consulta e cancelamento (P2-35)**

- **FR-026**: O checkout do convidado MUST devolver uma credencial opaca de 256 bits do pedido, mostrada só na resposta que a emite (criação ou repetição idempotente, que a substitui); o banco guarda só o hash da credencial vigente; a credencial nunca aparece em URL, log ou erro.
- **FR-027**: O consumidor autenticado MUST listar os próprios pedidos da loja (paginados, mais recentes primeiro) e abrir o detalhe de cada um; o convidado MUST abrir o detalhe com a credencial do pedido.
- **FR-028**: Pedido inexistente, de outra conta, de outra loja ou com credencial inválida MUST responder o mesmo `404`.
- **FR-029**: O dono MUST poder cancelar o pedido enquanto ele aguarda pagamento e não expirou; o cancelamento muda pedido e pagamento para "cancelado", registra instante e motivo, libera as reservas ativas e devolve o uso do cupom, na mesma transação; repetir em pedido já cancelado é idempotente (sem efeito); pedido expirado não pode ser cancelado (`409 order_not_cancellable`).
- **FR-030**: As respostas públicas de pedido MUST trazer só o necessário ao consumidor (itens, snapshots, totais, frete, endereço, contato, estados e instantes), nunca custo, margem, saldo, IDs de tenant ou de cliente, hash ou credencial (exceto na emissão), e usar `Cache-Control: no-store`.

**Segurança, contrato e observabilidade**

- **FR-031**: O checkout e a consulta do convidado MUST usar o limitador por endereço já existente (ADR-015/ADR-020) com cotas próprias; corpo do checkout limitado.
- **FR-032**: Logs MUST omitir tokens, bearer, e-mail, telefone, endereço e nome; podem levar ID do pedido, número, loja e prefixo de 5 dígitos do CEP.
- **FR-033**: Os contratos MUST ficar em `/api/v1/public/stores/{store_slug}/...` e no OpenAPI público, com exemplos, e os erros no formato do ADR-016.
- **FR-034**: O fluxo MUST funcionar sem SDK, OAuth, endpoint simulado ou chamada de gateway de pagamento.

### Key Entities

- **Pedido (Order)**: pertence a uma loja; número sequencial; estado do pedido; estado do pagamento; snapshots de contato, endereço, frete e cupom; subtotal, desconto, frete e total; referência opcional ao cliente e à conta; hash da credencial do convidado; chave de idempotência; instantes de criação e cancelamento e motivo.
- **Item do pedido (OrderItem)**: produto, variante, quantidade e snapshot de nome do produto, nome/SKU/opções da variante, preço unitário efetivo, desconto, total da linha e altura em cm (quando o produto exige); sem foto.
- **Produto (Catalog)**: ganha a marca "exige altura" (padrão: sim).
- **Perfil do cliente (CRM)**: ganha a altura sugerida, opcional, em cm.
- **Reserva de estoque (StockReservation)**: do Inventory; por loja, variante e pedido; quantidade; estado (ativa, liberada), prazo e instantes.
- **Chave de idempotência do checkout**: guardada no próprio pedido (chave por loja e impressão dos dados de checkout); tentativas recusadas não deixam registro.
- **Uso de cupom (CouponRedemption)**: do Promotions (ADR-032), agora com possibilidade de devolução no cancelamento.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: Um convidado e um consumidor autenticado concluem a jornada carrinho → cotação → checkout → consulta do pedido em teste de integração com banco real, sem nenhum serviço de pagamento.
- **SC-002**: Em 20 checkouts simultâneos disputando N unidades de uma variante, exatamente N pedidos são criados e nenhuma variante fica com reservas ativas acima do saldo físico.
- **SC-003**: 100% das repetições com a mesma chave devolvem o pedido original, sem segundo pedido, reserva ou uso de cupom.
- **SC-004**: Em 100% dos checkouts recusados por indisponibilidade de qualquer item, nenhuma reserva fica gravada.
- **SC-005**: Depois de mudar preço, nome, opções, perfil, endereço e regras de frete, 100% dos campos do snapshot do pedido continuam iguais aos do momento da compra.
- **SC-006**: Nenhuma combinação testada de pedido de outra conta, outra loja, credencial inválida ou ausente revela a existência do pedido (sempre o mesmo `404`).
- **SC-007**: O cancelamento libera 100% das reservas do pedido e devolve o uso do cupom; repetido, não muda nada.
- **SC-008**: Com o relógio avançado 72 horas, 100% dos pedidos aguardando pagamento aparecem expirados e suas unidades voltam ao disponível, sem depender de rotina externa.
- **SC-009**: 100% dos checkouts com item que exige altura e sem altura válida são recusados sem efeito.

## Assumptions

- O carrinho, a cotação e o cupom do pedido seguem integralmente o ADR-032 e o ADR-033; nada deles é redefinido aqui.
- O carrinho consumido pelo checkout deixa de ser acessível (como inexistente) e um novo carrinho é criado na próxima adição; o consumidor autenticado pode ter um novo carrinho ativo.
- O desconto do cupom é distribuído entre os itens como no carrinho (maior resto em centavos) e gravado por item.
- O cancelamento pelo consumidor devolve o uso do cupom: o limite conta apenas usos não devolvidos.
- A baixa física do estoque (consumo da reserva) acontece no fluxo de expedição/pagamento dos ciclos seguintes; este ciclo só cria e libera reservas.
- O número do pedido é sequencial por loja, começando em 1, sem garantia de ausência de lacunas.
- A altura salva no perfil é dado pessoal novo com finalidade única (sugerir a altura na próxima compra); é apagada na anonimização do cliente (ADR-031) e não é exposta em logs. Por minimização, a API administrativa do CRM não a mostra neste ciclo.
- Sem e-mail de confirmação: notificações ao consumidor são da Parte 3; o inbox administrativo é do Ciclo 8.
- O formato de erro segue o ADR-016 (código e mensagem estáticos, sem detalhes dinâmicos); o consumidor obtém o detalhe relendo o carrinho ou recotando o frete.
