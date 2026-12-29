# Feature Specification: Segurança, contrato e handoff da loja (Parte 2 — Ciclo 9)

**Feature Branch**: `feat/parte-2-ciclo-9-seguranca-handoff`

**Created**: 2026-12-28

**Status**: Draft

**Input**: User description: "Ciclo 9 da Parte 2 do plano (docs/backend_parte_2_loja.md): P2-41 a P2-45 — testar isolamento entre tenants em CMS, catálogo público, sessão, carrinho, frete, pedidos e métricas; revisar abuso/rate limit em login, recuperação, carrinho, cupom, cotação e checkout; testar concorrência, idempotência, migrations e falhas entre pedido/reserva/outbox; completar OpenAPI, exemplos e documentação de contratos públicos/Admin; executar a jornada E2E sem gateway e fechar checklist/handoff."

## Contexto

Os Ciclos 1 a 8 entregaram a loja pública e as vendas sem gateway ([ADR-028](../../docs/decisions/ADR-028-conteudo-e-identidade-publica-da-vitrine.md) a [ADR-035](../../docs/decisions/ADR-035-operacao-de-pedidos-expedicao-e-indicadores.md)). Este ciclo não cria funcionalidade comercial: prova que o conjunto é seguro, recuperável e consumível, corrige as lacunas que a revisão encontrar e entrega o relatório que abre a Parte 3, como [saida-parte-1-admin.md](../../docs/saida-parte-1-admin.md) fez para a Parte 1.

Situação encontrada antes da spec:

- Os testes de isolamento existem por contexto, mas não há matriz única das rotas da Parte 2, nem verificação de que uma rota nova entre nela.
- Têm limite por endereço: credenciais, criação de carrinho, cupom, cotação, checkout e pedido com credencial de convidado. As demais rotas públicas não têm limite; os ADRs 029 a 034 deixaram essa decisão para o P2-42.
- Navegadores não conseguem enviar a credencial do pedido de convidado (`X-Order-Token`), porque a liberação entre origens não a inclui.
- Todas as rotas têm contrato, mas muitas operações não têm exemplo, e nada verifica que rotas e contratos continuem iguais.
- Os ADRs registram lacunas aceitas: checkouts em massa podem prender estoque por 72 horas, a vitrine ignora reservas ao informar a disponibilidade e registros vencidos nunca são apagados.

Fora de escopo: pagamento, estorno, e-mail/SMS externo, transportadora (Parte 3); CAPTCHA, WAF ou mitigação distribuída na borda; verificação de e-mail; telas; mudança das regras comerciais dos Ciclos 1 a 8 além das correções decididas nesta spec.

## Clarifications

### Session 2026-12-28

- Q: Qual limite por endereço devem ter as rotas públicas da loja que hoje não têm nenhum? → A: 600 leituras e 120 escritas por minuto por endereço; as cotas existentes de 30 por minuto ficam como estão.
- Q: Como limitar pedidos em série que prendem estoque sem pagar? → A: No máximo 5 pedidos aguardando pagamento por comprador (e-mail de contato ou conta) em cada loja; confirmados, cancelados e vencidos não contam.
- Q: A vitrine deve descontar as reservas ativas ao informar a disponibilidade? → A: Sim, neste ciclo, como o carrinho e o checkout já fazem; o formato da resposta não muda.
- Q: O que fazer com carrinhos, cotações, sessões e tokens de consumidor vencidos? → A: Limpar aos poucos no uso: cada criação apaga um lote pequeno de registros vencidos do mesmo tipo, sem processo novo; pedidos nunca são apagados.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Nenhuma loja alcança dados de outra (Priority: P1)

Quem responde pela plataforma precisa de evidência de que nenhuma pessoa, com ou sem sessão, lê ou altera dados de outra loja usando identificadores válidos dela.

**Why this priority**: é o risco mais grave de um produto com várias lojas e o aceite de P2-41.

**Independent Test**: com duas lojas completas, percorrer todas as rotas da Parte 2 com a sessão de uma e os identificadores da outra, sem sessão e com a credencial do tipo errado; comparar com um identificador inexistente e conferir que nada mudou.

**Acceptance Scenarios**:

1. **Given** um identificador válido da loja B, **When** é usado na loja A em conteúdo, catálogo público, conta, carrinho, frete ou pedido, **Then** a resposta é igual à de um identificador inexistente e nada muda na loja B.
2. **Given** nenhuma credencial, ou uma credencial inválida, **When** uma rota protegida é chamada, **Then** é recusada sem executar a operação.
3. **Given** a sessão de um consumidor, **When** é usada em rota administrativa, ou o inverso, **Then** é recusada.
4. **Given** pedidos nas duas lojas, **When** cada uma consulta listagens e indicadores, **Then** recebe só os próprios números.
5. **Given** um tenant informado livremente em corpo, consulta ou cabeçalho, **Then** ele não muda a loja afetada.
6. **Given** uma rota da Parte 2 que não esteja na matriz, **When** a verificação automática roda, **Then** ela falha.

---

### User Story 2 - A loja resiste a uso abusivo (Priority: P1)

Uma pessoa mal-intencionada não consegue descobrir contas, cupons ou pedidos por tentativa, nem consumir recursos da loja sem limite; clientes comuns não percebem os controles.

**Why this priority**: aceite de P2-42 e condição para expor a loja.

**Independent Test**: repetir cada operação pública até o limite e além, a partir de um endereço, e conferir a recusa com prazo de nova tentativa, a independência entre operações e o acesso normal de outro endereço.

**Acceptance Scenarios**:

1. **Given** qualquer rota pública da loja, **When** um endereço excede o limite documentado, **Then** recebe a recusa padrão com o tempo de espera e a operação não é executada.
2. **Given** um endereço bloqueado em uma operação, **Then** outro endereço e as cotas de outras operações não são afetados.
3. **Given** login, recuperação, cupom ou pedido, **When** o alvo existe e quando não existe, **Then** as respostas não os distinguem, salvo a exceção já aceita do registro (ADR-031).
4. **Given** variações de escrita do mesmo endereço de rota ou de método equivalente, **Then** elas consomem a mesma cota.
5. **Given** o uso normal de uma pessoa navegando, montando o carrinho e comprando, **Then** nenhum limite é atingido.
6. **Given** um comprador com 5 pedidos aguardando pagamento na loja, **When** tenta concluir outro com o mesmo e-mail ou a mesma conta, **Then** é recusado sem reservar estoque, e volta a poder comprar quando um deles é confirmado, cancelado ou vence.
7. **Given** uma variante cujas unidades estão todas reservadas, **When** a vitrine é consultada, **Then** ela aparece como indisponível, e volta a comprável quando a reserva é liberada.

---

### User Story 3 - Falhas não deixam pedido, estoque ou aviso inconsistentes (Priority: P1)

Quando algo falha no meio de um checkout, cancelamento, confirmação ou expedição, a loja encontra tudo feito ou nada feito, e repetir é seguro.

**Why this priority**: aceite de P2-43; inconsistência aqui vira venda perdida ou estoque errado.

**Independent Test**: provocar falha em cada etapa gravada de cada operação e conferir o estado, depois repetir e conferir um único efeito; repetir também operações simultâneas.

**Acceptance Scenarios**:

1. **Given** uma falha em qualquer etapa do checkout, **Then** não sobra pedido, reserva, uso de cupom, carrinho consumido nem aviso, e a repetição com a mesma chave cria exatamente um pedido.
2. **Given** uma falha em qualquer etapa de cancelamento, confirmação, expiração, expedição ou evento de rastreio, **Then** o estado anterior permanece inteiro e a repetição conclui com um único efeito.
3. **Given** a resposta perdida depois de gravar, **When** a operação é repetida, **Then** devolve o resultado original sem duplicar movimento, uso de cupom ou aviso.
4. **Given** checkouts, cancelamentos e expedições simultâneos sobre o mesmo estoque, **Then** a soma de saldo, reservas e movimentos permanece coerente.
5. **Given** uma base vazia e uma base com dados anteriores às mudanças de esquema da Parte 2, **When** as migrations rodam, e rodam de novo, **Then** terminam sem erro e preservam os dados.

---

### User Story 4 - Equipes de frontend trabalham só com os contratos (Priority: P2)

Quem construir a loja ou o painel encontra, em cada operação, campos, erros, limites e exemplos corretos, e consegue chamá-la de um navegador.

**Why this priority**: aceite de P2-44; destrava os frontends, mas depende de os contratos estarem corretos.

**Independent Test**: validar automaticamente contratos, exemplos e correspondência com as rotas, e seguir só a documentação para completar a jornada.

**Acceptance Scenarios**:

1. **Given** todas as rotas e todos os contratos, **Then** cada rota tem contrato e cada contrato tem rota, com verificação automática.
2. **Given** uma operação dos contratos da Parte 2, **Then** ela tem exemplo de requisição e de sucesso, e cada exemplo é válido pelo próprio schema.
3. **Given** uma loja em outra origem autorizada, **When** o navegador envia qualquer cabeçalho exigido pelo contrato, inclusive a credencial do pedido de convidado, **Then** a chamada é permitida.
4. **Given** uma operação com limite, **Then** o contrato documenta a recusa e o cabeçalho de espera.

---

### User Story 5 - A venda inteira funciona e a Parte 3 pode começar (Priority: P2)

Uma pessoa responsável pelo produto acompanha uma venda completa, da publicação do conteúdo aos indicadores, e recebe um relatório de saída que diz o que está pronto, a evidência e o que falta.

**Why this priority**: aceite de P2-45; encerra a parte e depende das demais histórias.

**Independent Test**: executar a jornada só pelas APIs, como convidado e como cliente com conta, e conferir cada item do relatório contra a evidência.

**Acceptance Scenarios**:

1. **Given** uma loja nova, **When** a equipe publica conteúdo e produto com preço e estoque e configura o frete, e um consumidor descobre o produto, monta o carrinho, usa um cupom, cota o frete e conclui o checkout, **Then** o pedido aparece no painel e no aviso, é confirmado e expedido, e os indicadores o contam.
2. **Given** a jornada concluída, **Then** o pagamento continua pendente e nenhuma resposta afirma recebimento ou expõe custo, margem ou saldo.
3. **Given** o relatório de saída, **Then** ele lista APIs, matriz de isolamento, limites, validações com resultado real, lacunas aceitas e pré-requisitos da Parte 3.

### Edge Cases

- Identificador malformado: erro de validação ou "não encontrado" conforme o contrato, nunca erro interno.
- Loja desativada: todas as rotas públicas respondem como loja inexistente, mesmo com credencial válida.
- Banco indisponível durante a verificação de limite: a operação protegida não roda e a resposta é "serviço indisponível".
- Muitos clientes atrás do mesmo endereço (rede móvel, loja renderizada em servidor): os limites de navegação precisam comportá-los.
- Chave de idempotência usada em outra loja: é independente.
- Falha ao gravar o aviso: desfaz a operação inteira; o aviso nunca se perde nem aparece sozinho.
- Comprador que usa um e-mail diferente a cada pedido escapa do limite de pedidos abertos: risco aceito e registrado; o limite por endereço continua valendo.
- Alguém usa o e-mail de outra pessoa para ocupar os 5 pedidos dela: risco aceito; a loja cancela os pedidos pelo painel e o prazo os encerra. A recusa não diz de quem são os pedidos.
- Carrinho mesclado ou consumido por pedido: só é removido depois de vencido, para que repetir a junção ou o checkout continue seguro.
- Fronteira do prazo do pedido durante uma falha: a repetição respeita o prazo.

## Requirements *(mandatory)*

### Functional Requirements

**Isolamento (P2-41)**

- **FR-001**: Uma matriz automatizada MUST cobrir todas as rotas da Parte 2 (conteúdo, publicação, catálogo público, conta, carrinho, frete, pedidos públicos e administrativos, indicadores e avisos de pedido) com: identificador válido de outra loja, identificador inexistente, ausência de credencial e credencial do outro tipo de identidade, quando aplicável à rota.
- **FR-002**: Identificador de outra loja MUST produzir a mesma resposta que o inexistente (status, código e corpo) e MUST NOT alterar dados de nenhuma loja.
- **FR-003**: Leituras agregadas e listagens MUST conter só dados da loja ativa; tenant informado pelo cliente MUST ser ignorado.
- **FR-004**: Uma verificação automática MUST falhar quando existir rota da Parte 2 fora da matriz.
- **FR-005**: Papéis sem permissão MUST ser recusados em cada rota administrativa da Parte 2.

**Abuso (P2-42)**

- **FR-006**: Toda rota pública da loja MUST ter limite por endereço: 600 por minuto para o conjunto das leituras e 120 por minuto para o conjunto das escritas que não têm cota própria. As cotas existentes de credencial, criação de carrinho, cupom, cotação, checkout e pedido de convidado MUST ser mantidas, e essas rotas não consomem as cotas gerais.
- **FR-007**: Escrita alternativa do caminho e métodos equivalentes de leitura MUST NOT escapar da cota.
- **FR-008**: Excesso MUST responder `429` com `Retry-After`; indisponibilidade do contador MUST responder `503` sem executar a operação.
- **FR-009**: Login, recuperação, cupom, pedido e conta MUST NOT revelar existência, salvo a exceção registrada no ADR-031.
- **FR-010**: Um ADR MUST registrar todos os limites, sua justificativa, os riscos aceitos e o que cabe à borda, e MUST atualizar os ADRs que delegaram a decisão ao P2-42.
- **FR-011**: O checkout MUST recusar, com conflito e código próprio, o pedido de um comprador que já tenha 5 pedidos aguardando pagamento e dentro do prazo na loja. O comprador é identificado pelo e-mail de contato sem diferenciar maiúsculas ou, com conta, também pela conta. O limite MUST valer sob concorrência, MUST NOT gravar a chave de idempotência na recusa e MUST NOT impedir a repetição de um checkout já concluído.
- **FR-011a**: A disponibilidade pública do catálogo MUST descontar as reservas ativas, sem revelar quantidade nem mudar o formato da resposta.
- **FR-011b**: Criar carrinho, cotação, sessão de consumidor ou token de recuperação MUST remover um lote limitado de registros do mesmo tipo já sem utilidade. A limpeza MUST NOT alcançar registro válido, pedido ou histórico, e sua falha MUST NOT impedir a operação principal.

**Consistência (P2-43)**

- **FR-012**: Testes MUST provocar falha em cada etapa gravada de checkout, cancelamento, confirmação, expiração, expedição e evento de rastreio, e provar que nada parcial permanece e que a repetição produz um único efeito.
- **FR-013**: Testes MUST cobrir a repetição após resposta perdida e operações simultâneas mistas, conferindo a coerência entre saldo, reservas, movimentos, usos de cupom e avisos.
- **FR-014**: As migrations da Parte 2 MUST ser testadas em base vazia, sobre dados anteriores e em reexecução.
- **FR-015**: Defeito encontrado MUST ser corrigido no contexto dono, com teste que o reproduz.

**Contratos (P2-44)**

- **FR-016**: Uma verificação automática, executada também na integração contínua, MUST falhar quando uma rota não tiver contrato ou um contrato não tiver rota; as rotas de saúde são a única exceção declarada.
- **FR-017**: Toda operação dos contratos da Parte 2 com corpo JSON MUST ter exemplo de requisição e de resposta de sucesso, válidos pelo próprio schema, com dados fictícios.
- **FR-018**: Os contratos MUST documentar limites, erros, cabeçalhos exigidos, idempotência e política de cache de cada operação.
- **FR-019**: Origens autorizadas MUST poder enviar todos os cabeçalhos de requisição exigidos pelos contratos e ler os de resposta de que o cliente depende.

**Jornada e saída (P2-45)**

- **FR-020**: Um teste automatizado MUST executar, só por HTTP e com banco real, a jornada conteúdo → catálogo → preço/estoque → carrinho/cupom → frete → checkout → pedido → aviso → operação administrativa → indicadores, como convidado e como consumidor com conta.
- **FR-021**: A jornada MUST conferir que o pagamento permanece pendente e que as respostas públicas não contêm custo, margem, fornecedor, saldo ou conteúdo em rascunho.
- **FR-022**: Um relatório de saída da Parte 2 MUST listar APIs e permissões, mapa da matriz, limites, dados pessoais e logs, validações com resultado real, cada critério de saída com sua evidência, checklist de início dos frontends, lacunas e pré-requisitos da Parte 3.
- **FR-023**: Nenhuma entrega deste ciclo MUST incluir pagamento, gateway simulado, envio externo novo ou tela.

### Key Entities

- **Matriz de isolamento**: relação entre rota, tipo de identidade, cenários aplicáveis e resultado esperado.
- **Cota de uso**: operação, chave (endereço, ou conta e loja), limite e janela.
- **Pedidos abertos do comprador**: contagem dos pedidos aguardando pagamento e no prazo, por loja e comprador.
- **Relatório de saída**: evidência de cada critério da Parte 2 e pendências para a Parte 3.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: 100% das rotas da Parte 2 estão na matriz e 100% dos acessos cruzados são indistinguíveis de inexistente.
- **SC-002**: 100% das rotas públicas da loja recusam o excesso no limite documentado, e a jornada de compra completa não atinge limite algum.
- **SC-003**: Em 100% das falhas provocadas, nenhum registro parcial permanece e uma repetição produz exatamente um efeito.
- **SC-004**: 100% das rotas têm contrato correspondente e 100% das operações dos contratos da Parte 2 com corpo JSON têm exemplos válidos.
- **SC-005**: As jornadas de convidado e de consumidor passam de ponta a ponta, com pagamento pendente ao final.
- **SC-005a**: Em 20 checkouts simultâneos do mesmo comprador, no máximo 5 pedidos ficam abertos.
- **SC-006**: Cada critério de saída da Parte 2 aponta para uma evidência executável.

## Assumptions

- Contratos da Parte 2 são: loja pública, vitrine administrativa, pedidos, frete, cupons e avisos. Os contratos só da Parte 1 entram na verificação de correspondência com as rotas, mas não ganham exemplos novos neste ciclo.
- "Outbox" no plano corresponde aos eventos da caixa de avisos gravados na transação de origem (ADR-035); não há consumidor externo até a Parte 3.
- Limites por endereço continuam no mecanismo compartilhado existente (ADR-012, ADR-015); atrás de proxy valem os proxies confiáveis configurados.
- As cotas existentes não são afrouxadas.
- Os limites gerais podem ser aumentados só no ambiente local, para testes, como o limite de credenciais (ADR-020).
- Mitigação de ataque distribuído e TLS são da borda e ficam registradas como pré-requisito de exposição pública.
