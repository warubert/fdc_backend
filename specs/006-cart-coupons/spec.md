# Feature Specification: Carrinho, promoções e cupons (Parte 2 — Ciclo 5)

**Feature Branch**: `feat/parte-2-ciclo-5-carrinho-cupons`

**Created**: 2026-12-28

**Status**: Draft

**Input**: User description: "Ciclo 5 da Parte 2 do plano (docs/backend_parte_2_loja.md): P2-21 a P2-25 — modelar carrinho de convidado/autenticado com vínculo ao tenant e expiração (identificador opaco; carrinho de uma loja não contém item de outra); adicionar, atualizar e remover item (produto, variante, quantidade) com variante pertencente ao produto e ao tenant, quantidade inteira positiva e soma de quantidade para a mesma variante; recalcular preço/subtotal no backend e verificar disponibilidade (preço do consumidor ignorado; alterações de preço/estoque refletidas antes da confirmação); avaliar cupom criado na Parte 1 (vigência, elegibilidade e limites; regras e prioridade documentadas; desconto como snapshot sem mudar preço-base); proteger resgate e limites contra concorrência e duplicidade (limites não excedidos por requests simultâneos; repetição idempotente não duplica resgate). Gate: carrinho e desconto recalculados no servidor; nenhum total do cliente é autoridade."

## Contexto

Os Ciclos 1 a 4 da Parte 2 entregaram a resolução pública da loja pelo slug com `404` indistinguível para loja ausente, fechada ou pendente ([ADR-028](../../docs/decisions/ADR-028-conteudo-e-identidade-publica-da-vitrine.md), [ADR-029](../../docs/decisions/ADR-029-midia-e-leitura-publica-da-vitrine.md)), o catálogo público com publicação, preço efetivo por variante (`{"amount": "59.90", "currency": "BRL"}`) e disponibilidade comprável/indisponível sem quantidade lida pela porta `VariantAvailabilityReader` do Inventory ([ADR-030](../../docs/decisions/ADR-030-catalogo-publico-e-publicacao-de-produto.md)), e a conta do consumidor com sessão por token opaco bearer válida só na loja de emissão ([ADR-031](../../docs/decisions/ADR-031-identidade-e-conta-do-consumidor.md)).

A Parte 1 entregou o cadastro administrativo de cupons no contexto `Promotions` ([ADR-010](../../docs/decisions/ADR-010-cupons-notificacoes-internas.md)): código normalizado e único por tenant; desconto percentual (0 < p ≤ 100, duas casas) ou fixo em BRL (duas casas); vigência opcional; limite global e por consumidor opcionais; status `draft`/`active`/`inactive`/`archived`; no máximo um cupom por pedido, sem acumular; prioridade numérica maior precede a menor, empate pela criação mais recente e depois pelo ID. O ADR-010 diz explicitamente que a Parte 1 não conta usos nem valida/resgata cupons: isso é deste ciclo.

O modelo de pedido ([ADR-027](../../docs/decisions/ADR-027-simplificacao-do-modelo.md), `docs/backend_parte_2_loja.md` §"Modelo do pedido") estabelece: item = produto + variante desse produto + quantidade inteira > 0; a mesma variante aparece no máximo uma vez, com quantidades somadas no carrinho; preço unitário efetivo = preço da variante ou, sem ele, o do produto; moeda BRL; só variantes ativas de produtos ativos e publicados podem ser compradas; o backend recalcula tudo e ignora preço, desconto e total do cliente; o item guarda o desconto atribuído e o total da linha; totais com duas casas e regra de arredondamento documentada.

A arquitetura (§5.5 Promotions, §5.15 Sales) define: `Sales` é dono de carrinho, checkout e pedidos; `Promotions` valida cupom, calcula descontos elegíveis e registra utilização e limites; promoção não altera o preço-base; o desconto aplicado fica no pedido como snapshot; duas requisições concorrentes não podem ultrapassar limites de uso.

Este ciclo entrega:

1. carrinho por loja, para convidado e consumidor autenticado, com identificador opaco e expiração (P2-21);
2. adicionar, alterar quantidade e remover itens, com validação de produto, variante e tenant (P2-22);
3. resumo do carrinho recalculado no servidor a cada leitura ou alteração, com preço atual e disponibilidade atual por item (P2-23);
4. aplicar e remover um código de cupom no carrinho, com avaliação de status, vigência, elegibilidade e limites, cálculo de desconto e sua distribuição por item, documentados em ADR (P2-24);
5. registro de resgate de cupom concorrente-seguro e idempotente, sem exceder limites (P2-25).

Fora de escopo: checkout, pedido e seus snapshots persistidos (Ciclo 7), reserva de estoque (P2-34), frete e cotação (Ciclo 6), promoções automáticas sem código e campanhas, acúmulo de cupons, revisão final de rate limit das rotas públicas (P2-42), telas e frontend, pagamento.

## Clarifications

### Session 2026-12-28

- Q: Ao entrar na conta com um carrinho de convidado, já existindo carrinho da conta naquela loja, o que acontece? → A: Juntar: as quantidades da mesma variante são somadas (respeitando o máximo por linha e o máximo de linhas), o carrinho de convidado deixa de valer e, se ele tinha cupom, esse cupom passa a valer no carrinho da conta (senão fica o da conta). Sem carrinho da conta, o carrinho de convidado passa a ser o da conta.
- Q: Cupom com limite por consumidor pode ser usado por convidado? → A: Não: cupom com limite por consumidor só é aplicável com consumidor autenticado; para convidado é recusado como não aplicável. O limite é contado pelo cliente vinculado à conta.
- Q: Como fica o resgate de cupom neste ciclo, se o checkout é do Ciclo 7? → A: Só operação interna do Promotions (porta, persistência, idempotência e testes concorrentes em PostgreSQL), sem rota pública; o checkout do Ciclo 7 a chamará na transação do pedido. Aplicar cupom no carrinho não consome uso.
- Q: A API pública informa o motivo de um cupom não aplicável? → A: Não: sempre o mesmo `422 coupon_not_applicable` (inexistente, outra loja, status, vigência, limite esgotado, exige conta ou formato inválido), para não permitir enumerar códigos; o motivo só aparece em log sem o código nem dado pessoal.
- Q: Quantidade pedida maior que o saldo disponível? → A: Aceitar e marcar: adicionar exige só variante comprável; na leitura, a linha fica `unavailable` se a quantidade exceder o saldo e o carrinho não fica pronto para confirmação; o saldo nunca é revelado; a checagem autoritativa é a reserva do Ciclo 7.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Visitante monta um carrinho na loja (Priority: P1)

Um visitante da loja pública, com ou sem conta, cria um carrinho, adiciona variantes de produtos publicados com a quantidade desejada, altera quantidades e remove itens. A cada operação recebe o resumo do carrinho com preço unitário atual, total de cada linha, subtotal e estado de compra de cada item, sempre calculados pela loja.

**Why this priority**: sem carrinho não há cupom, frete nem checkout; é o núcleo do gate do ciclo ("nenhum total do cliente é autoridade").

**Independent Test**: numa loja aberta com dois produtos publicados, criar um carrinho como convidado, adicionar duas variantes, adicionar de novo a primeira, alterar a quantidade da segunda, remover a primeira e conferir que cada resposta traz linhas e subtotal recalculados, ignorando qualquer preço enviado.

**Acceptance Scenarios**:

1. **Given** uma loja aberta, **When** um visitante cria um carrinho, **Then** recebe um identificador opaco, imprevisível e válido só naquela loja, e o carrinho vazio com subtotal `0.00 BRL`.
2. **Given** um carrinho, **When** o visitante adiciona uma variante ativa de produto publicado e `active` da mesma loja com quantidade inteira positiva, **Then** o item entra no carrinho com o preço efetivo atual da variante, e a resposta traz linhas, total por linha e subtotal calculados pela loja.
3. **Given** um item com a variante X, **When** o visitante adiciona a mesma variante X de novo, **Then** a quantidade é somada na linha existente e não surge uma segunda linha.
4. **Given** uma requisição com preço, desconto, total ou subtotal no corpo, **When** é processada, **Then** esses campos não têm efeito sobre o carrinho.
5. **Given** uma variante que não pertence ao produto informado, uma variante ou produto de outra loja, um produto não publicado, inativo ou arquivado, ou uma variante inativa, **When** o visitante tenta adicioná-la, **Then** a operação é recusada com erro de item não comprável, sem revelar se o item existe em outra loja, e o carrinho não muda.
6. **Given** quantidade zero, negativa, não inteira ou acima do máximo por linha, **When** o visitante adiciona ou altera um item, **Then** a operação é recusada com `422` e o carrinho não muda.
7. **Given** um item no carrinho, **When** o visitante define uma nova quantidade inteira positiva, **Then** a linha passa a ter exatamente essa quantidade; **When** o visitante remove o item, **Then** a linha deixa de existir.
8. **Given** um identificador de carrinho de outra loja, inexistente, malformado ou expirado, **When** é usado, **Then** a resposta é o mesmo `404` para todos os casos.
9. **Given** uma loja inexistente, fechada ou com domínio pendente, **When** qualquer rota de carrinho é chamada, **Then** a resposta é o mesmo `404` indistinguível das demais rotas públicas.

---

### User Story 2 - Carrinho reflete preço e estoque atuais (Priority: P1)

Entre adicionar um item e chegar à confirmação, o preço ou o estoque podem mudar, o produto pode ser retirado da vitrine ou a variante desativada. Toda leitura do carrinho recalcula o preço com o valor atual e informa o estado de compra atual de cada item, para que o consumidor veja a mudança antes de confirmar.

**Why this priority**: é a outra metade do gate ("alterações de preço/estoque são refletidas antes da confirmação"); sem ela o carrinho exibiria valores obsoletos.

**Independent Test**: adicionar um item, alterar o preço da variante pelo Admin, zerar o estoque de outra variante e retirar um terceiro produto da vitrine; ler o carrinho e conferir o novo preço, o item indisponível e o item não comprável, com o subtotal considerando só os itens compráveis.

**Acceptance Scenarios**:

1. **Given** um item adicionado a 59,90, **When** o lojista muda o preço para 49,90 e o carrinho é lido, **Then** a linha mostra 49,90 e o subtotal é recalculado; o carrinho não guarda preço como autoridade.
2. **Given** um item cuja variante ficou sem saldo, **When** o carrinho é lido, **Then** o item aparece como indisponível, sem qualquer quantidade de estoque na resposta, e o carrinho sinaliza que não está pronto para confirmação.
3. **Given** um item cujo produto foi retirado da vitrine, arquivado ou cuja variante foi desativada, **When** o carrinho é lido, **Then** o item continua listado como não comprável (para o consumidor removê-lo), não entra no subtotal e o carrinho sinaliza que não está pronto para confirmação.
4. **Given** uma falha ou demora na leitura da disponibilidade, **When** o carrinho é lido, **Then** os itens são tratados conservadoramente como indisponíveis e a resposta não é cacheada (mesmo critério do catálogo público, ADR-030).
5. **Given** um carrinho, **When** é lido duas vezes sem mudanças no catálogo, estoque ou cupom, **Then** os dois resumos são iguais.

---

### User Story 3 - Consumidor aplica um cupom (Priority: P2)

O consumidor informa um código de cupom no carrinho. A loja verifica se o cupom pode ser usado agora por esse consumidor e, se puder, mostra o desconto calculado sobre o subtotal atual, distribuído entre os itens, sem alterar o preço-base de nenhum produto. O consumidor pode remover o cupom ou trocá-lo por outro; só um cupom vale por carrinho.

**Why this priority**: o cupom depende do carrinho e do recálculo (US1, US2) e é pré-requisito do checkout.

**Independent Test**: criar pelo Admin um cupom percentual ativo e vigente; aplicá-lo ao carrinho e conferir desconto, distribuição por item e total; aplicar um cupom expirado, um rascunho e um inexistente e conferir as recusas; trocar por um cupom fixo maior que o subtotal e conferir que o desconto fica limitado ao subtotal.

**Acceptance Scenarios**:

1. **Given** um cupom `active`, vigente, dentro dos limites e um carrinho com itens compráveis, **When** o consumidor aplica o código (sem diferenciar maiúsculas e ignorando espaços nas pontas), **Then** o carrinho passa a mostrar o código, o desconto calculado, o desconto atribuído a cada linha e o total após desconto; o preço unitário dos itens não muda.
2. **Given** um cupom percentual, **When** o desconto é calculado, **Then** ele incide sobre o subtotal dos itens compráveis com a regra de arredondamento documentada, e a soma dos descontos por linha é exatamente igual ao desconto total.
3. **Given** um cupom de valor fixo maior que o subtotal, **When** é aplicado, **Then** o desconto fica limitado ao subtotal e o total nunca é negativo.
4. **Given** um código inexistente, de outra loja, em `draft`, `inactive` ou `archived`, fora da vigência, ou com limite global ou por consumidor esgotado, **When** o consumidor o aplica, **Then** o carrinho não muda e a resposta é sempre o mesmo `422 coupon_not_applicable`, sem revelar o motivo; um cupom com limite por consumidor aplicado em carrinho de convidado recebe a mesma resposta.
5. **Given** um carrinho com cupom aplicado, **When** o consumidor aplica outro código válido, **Then** o novo substitui o anterior; **When** remove o cupom, **Then** o carrinho volta a não ter desconto.
6. **Given** um carrinho com cupom aplicado, **When** o cupom deixa de ser aplicável (expirou, foi desativado, arquivado ou esgotou) e o carrinho é lido, **Then** o desconto deixa de ser aplicado, o carrinho informa que o cupom não é mais aplicável e o total é recalculado sem ele.
7. **Given** um carrinho com cupom e itens alterados, **When** o carrinho é lido, **Then** desconto e distribuição são recalculados sobre o subtotal atual.

---

### User Story 4 - Limites de uso do cupom são respeitados sob concorrência (Priority: P2)

Quando um pedido for confirmado (Ciclo 7), o uso do cupom será registrado. Este ciclo entrega essa operação de resgate no contexto Promotions, de forma que requisições simultâneas nunca ultrapassem o limite global nem o limite por consumidor, e que a repetição da mesma operação não conte dois usos.

**Why this priority**: o aceite do P2-25 exige a proteção agora, embora o chamador (checkout) venha no Ciclo 7.

**Independent Test**: em PostgreSQL real, com um cupom de limite global 1, disparar N resgates simultâneos com chaves distintas e conferir exatamente um sucesso; repetir o mesmo resgate com a mesma chave e conferir que o uso não é contado de novo e que o resultado é o da operação original; repetir com a mesma chave e dados diferentes e conferir a recusa.

**Acceptance Scenarios**:

1. **Given** um cupom com limite global N e N usos registrados, **When** chega outro resgate, **Then** ele é recusado como limite esgotado.
2. **Given** um cupom com limite global 1, **When** vários resgates com chaves distintas chegam ao mesmo tempo, **Then** exatamente um é aceito e os demais são recusados como limite esgotado.
3. **Given** um cupom com limite por consumidor K, **When** o mesmo consumidor tenta o resgate K+1 (inclusive simultaneamente), **Then** o excedente é recusado, e outro consumidor ainda pode resgatar se houver limite global.
4. **Given** um resgate aceito com a chave de idempotência C, **When** o mesmo resgate é repetido com a chave C, **Then** a resposta é a do resgate original e o uso não é contado de novo; **When** a chave C é repetida com cupom, consumidor ou valor diferente, **Then** a operação é recusada como conflito de idempotência e nada muda.
5. **Given** um cupom não aplicável no instante do resgate (status, vigência, limite), **When** o resgate é tentado, **Then** ele é recusado com o mesmo critério de avaliação da US3, porque a avaliação é repetida dentro da operação de resgate.
6. **Given** um resgate registrado, **When** o cupom é consultado no Admin ou a contagem de usos é lida, **Then** o uso aparece, tenant-scoped, e o resgate guarda o desconto aplicado como snapshot.

---

### User Story 5 - Carrinho do consumidor autenticado (Priority: P3)

Um consumidor com conta tem o carrinho associado à sua conta naquela loja e o encontra de novo depois de sair e entrar, ou em outro dispositivo. O carrinho montado como convidado antes do login segue a regra documentada de associação.

**Why this priority**: melhora a experiência e alimenta o limite por consumidor, mas o fluxo de convidado (US1–US3) já entrega o gate.

**Independent Test**: como convidado, criar um carrinho; entrar com uma conta e aplicar a regra de associação; sair, entrar de novo e recuperar o carrinho; com a sessão de outro consumidor, tentar ler o carrinho e receber `404`.

**Acceptance Scenarios**:

1. **Given** um consumidor autenticado na loja, **When** ele abre o próprio carrinho (operação de obter ou criar), **Then** recebe o carrinho ativo associado à sua conta naquela loja, criado se não existir; a simples leitura sem carrinho existente responde como recurso inexistente.
2. **Given** um carrinho associado à conta A, **When** a sessão da conta B ou um convidado tenta usá-lo, **Then** a resposta é `404`.
3. **Given** um carrinho de convidado e um consumidor que entra na loja, **When** ele associa o carrinho à conta, **Then** os dois carrinhos são juntados: quantidades da mesma variante são somadas até o máximo por linha, linhas novas entram até o máximo de linhas, o cupom do carrinho de convidado (se houver) prevalece, e o carrinho de convidado deixa de ser acessível (`404`); sem carrinho da conta, o carrinho de convidado passa a ser o da conta.
5. **Given** a junção ultrapassaria o máximo por linha ou de linhas, **When** os carrinhos são juntados, **Then** a quantidade fica limitada ao máximo por linha e as linhas excedentes do carrinho de convidado são descartadas por regra determinística documentada, informada na resposta.
4. **Given** uma sessão de consumidor de outra loja, **When** é usada no carrinho desta loja, **Then** é recusada como na conta do consumidor (ADR-031).

---

### Edge Cases

- Carrinho com o número máximo de linhas recebe uma variante nova: recusado com erro específico; somar quantidade a uma linha existente continua permitido até o máximo por linha.
- Soma de quantidade que ultrapassa o máximo por linha: recusada com `422`, a linha mantém a quantidade anterior.
- Quantidade pedida maior que o saldo disponível: a adição é aceita (a variante tem saldo > 0), a linha aparece como `unavailable` na leitura e o carrinho não fica pronto para confirmação; nenhuma quantidade de estoque é revelada, nem por mensagem de erro.
- Variante sem saldo nenhum no momento da adição: a adição é aceita como item comprável no Catalog/Storefront e a linha aparece `unavailable` (mesma regra; a resposta não diferencia sem saldo de saldo insuficiente).
- Duas requisições simultâneas adicionando a mesma variante ao mesmo carrinho: a linha termina com a soma das duas quantidades, sem duplicar a linha nem perder uma das adições.
- Carrinho expirado: todas as operações respondem `404`; o consumidor cria outro.
- Cupom aplicado a carrinho vazio ou só com itens não compráveis: o desconto calculado é `0.00` e o carrinho continua mostrando o código.
- Cupom percentual de 100%: desconto igual ao subtotal, total `0.00`.
- Arredondamento: desconto percentual que gera terceira casa decimal; distribuição entre linhas que não fecha exatamente: a diferença de centavos é atribuída por regra determinística documentada.
- Cupom com vigência exatamente no limite (instante igual a `starts_at` ou `expires_at`): regra de fronteira documentada (início inclusivo, fim exclusivo).
- Código de cupom com caracteres fora do formato aceito ou acima de 64 caracteres: tratado como cupom não aplicável sem consulta, com a mesma resposta.
- Cupom com limite por consumidor em carrinho de convidado: recusado com o mesmo `422 coupon_not_applicable`; depois que o carrinho é associado a uma conta, o cupom pode ser aplicado de novo.
- Se o consumidor sair da conta, o carrinho da conta não fica acessível sem a sessão (nem pelo token de convidado que lhe deu origem).
- Repetição de resgate com a mesma chave depois de o cupom ter sido arquivado: devolve o resultado original.
- Anonimização do cliente ou remoção da conta: o carrinho associado deixa de ser acessível pela conta; resgates já registrados permanecem como histórico sem dado pessoal além da referência necessária ao limite.

## Requirements *(mandatory)*

### Functional Requirements

**Carrinho (P2-21)**

- **FR-001**: O sistema MUST permitir criar um carrinho numa loja pública aberta, para convidado ou consumidor autenticado, resolvendo a loja apenas pelo slug, nunca por tenant informado pelo cliente.
- **FR-002**: O identificador do carrinho MUST ser opaco e imprevisível (no mínimo 128 bits aleatórios), válido apenas na loja em que foi criado; como funciona como credencial de acesso do convidado, MUST ser guardado apenas como hash e nunca registrado em logs nem devolvido fora da criação.
- **FR-003**: Um carrinho MUST pertencer a exatamente uma loja; o sistema MUST impedir, também por constraint de banco, que contenha item de outra loja.
- **FR-004**: O carrinho MUST expirar após um período de inatividade documentado; carrinho expirado MUST ser tratado como inexistente.
- **FR-005**: Carrinho inexistente, malformado, expirado, de outra loja ou de outra conta MUST responder com o mesmo `404`.

**Itens (P2-22)**

- **FR-006**: O sistema MUST permitir adicionar item informando produto, variante e quantidade; a variante MUST pertencer ao produto informado e à loja do carrinho, e o produto MUST estar publicado na vitrine e `active`, e a variante `active`.
- **FR-007**: A quantidade MUST ser um inteiro positivo até o máximo por linha documentado; o carrinho MUST ter no máximo um número documentado de linhas.
- **FR-008**: Adicionar uma variante já presente MUST somar a quantidade na linha existente; a mesma variante MUST aparecer no máximo uma vez por carrinho, garantido também por constraint de banco e sob concorrência.
- **FR-009**: O sistema MUST permitir definir a quantidade de uma linha existente e remover uma linha.
- **FR-010**: Campos de preço, desconto, subtotal ou total enviados pelo cliente MUST ser ignorados.
- **FR-011**: Item não comprável (variante de outro produto ou loja, produto não publicado, inativo ou arquivado, variante inativa ou inexistente) MUST ser recusado com um erro único, sem revelar existência em outra loja.

**Recálculo e disponibilidade (P2-23)**

- **FR-012**: Toda resposta com o carrinho MUST trazer, recalculados no servidor no momento da resposta: por linha, produto, variante (nome, SKU e opções), quantidade, preço unitário efetivo atual, total da linha e estado de compra; e no carrinho, subtotal, desconto, total e um indicador de prontidão para confirmação.
- **FR-013**: O preço unitário MUST ser o preço efetivo atual da variante no Catalog (o da variante ou, sem ele, o do produto); o carrinho MUST NOT persistir preço como autoridade.
- **FR-014**: Cada linha MUST ter um estado de compra entre `purchasable`, `unavailable` (saldo menor que a quantidade da linha, ou leitura de disponibilidade falhou) e `not_purchasable` (produto retirado/inativo, variante inativa); só linhas `purchasable` entram no subtotal; o carrinho só está pronto para confirmação se tiver ao menos uma linha e todas forem `purchasable`.
- **FR-015**: A disponibilidade MUST vir do Inventory por porta que responda, para cada (variante, quantidade), se o saldo é suficiente, sem expor quantidade de estoque; adicionar ou alterar quantidade acima do saldo MUST ser aceito e refletido como `unavailable`, sem mensagem que revele o saldo; falha ou demora MUST ser tratada como indisponível e a resposta MUST NOT ser cacheável.
- **FR-016**: Valores monetários MUST usar decimal exato, moeda BRL explícita e duas casas na resposta, no formato `{"amount": "59.90", "currency": "BRL"}`.
- **FR-017**: A resposta pública MUST NOT expor custo, margem, materiais, fornecedor, quantidade de estoque, IDs de tenant ou de cliente.

**Cupom (P2-24)**

- **FR-018**: O consumidor MUST poder aplicar um código de cupom ao carrinho e removê-lo; no máximo um cupom por carrinho; aplicar outro substitui o anterior.
- **FR-019**: O código MUST ser normalizado como no cadastro (aparado, maiúsculas ASCII) antes da busca, sempre na loja do carrinho.
- **FR-020**: Um cupom é aplicável somente se estiver `active`, dentro da vigência (início inclusivo, fim exclusivo, instantes UTC do servidor), com usos registrados abaixo do limite global e, se tiver limite por consumidor, somente para consumidor autenticado com usos abaixo desse limite; em carrinho de convidado, cupom com limite por consumidor não é aplicável.
- **FR-021**: O desconto percentual MUST ser calculado sobre o subtotal das linhas compráveis e arredondado para duas casas com a regra documentada; o desconto fixo MUST ser limitado ao subtotal; o total MUST NOT ser negativo.
- **FR-022**: O desconto total MUST ser distribuído entre as linhas compráveis proporcionalmente ao total de cada linha, com a diferença de centavos atribuída por regra determinística documentada, de modo que a soma das parcelas seja exatamente o desconto total.
- **FR-023**: Aplicar cupom MUST NOT alterar o preço-base de produto ou variante; o desconto é um valor derivado e, no resgate, um snapshot.
- **FR-024**: Cupom não aplicável, por qualquer motivo (inexistente, outra loja, formato inválido, status, vigência, limite esgotado, exige conta), MUST ser recusado com o mesmo `422 coupon_not_applicable`, sem alterar o carrinho; o motivo pode ir para log interno sem o código digitado nem dado pessoal.
- **FR-025**: Ao ler um carrinho com cupom que deixou de ser aplicável, o sistema MUST deixar de aplicar o desconto e informar o fato no resumo.
- **FR-026**: As regras de avaliação, prioridade, arredondamento, distribuição e fronteira de vigência MUST ser registradas em ADR; como só um cupom por carrinho é informado pelo consumidor, o ADR MUST explicar como a prioridade do ADR-010 se aplica (ou não) neste ciclo.

**Resgate (P2-25)**

- **FR-027**: O contexto Promotions MUST oferecer uma operação de resgate de cupom, chamável por outro contexto por porta, que repete a avaliação de aplicabilidade e registra o uso numa única transação curta.
- **FR-028**: O resgate MUST ser protegido de forma que requisições simultâneas nunca excedam o limite global nem o limite por consumidor, com teste concorrente em PostgreSQL real.
- **FR-029**: O resgate MUST exigir uma chave de idempotência com escopo por loja; repetir a chave com os mesmos dados MUST devolver o resultado original sem contar outro uso; repetir com dados diferentes MUST ser recusado como conflito.
- **FR-030**: Cada resgate MUST guardar, tenant-scoped, o cupom, o consumidor quando houver, a chave de idempotência, o desconto aplicado como snapshot e o instante; neste ciclo o resgate é só uma operação interna do Promotions (porta, persistência e testes), sem rota pública; o checkout do Ciclo 7 a chamará na transação do pedido; aplicar cupom ao carrinho não consome uso.
- **FR-031**: A contagem de usos MUST ficar disponível ao Admin de cupons sem alterar o contrato existente de forma incompatível.

**Consumidor autenticado**

- **FR-032**: Um consumidor autenticado (ADR-031) MUST ter no máximo um carrinho ativo por loja, associado à conta; só a própria conta o acessa.
- **FR-033**: O consumidor autenticado MUST poder associar um carrinho de convidado à conta; se já houver carrinho da conta, os dois MUST ser juntados (soma por variante limitada ao máximo por linha, linhas novas até o máximo de linhas, descarte determinístico do excedente informado na resposta, cupom do carrinho de convidado prevalece) e o carrinho de convidado MUST deixar de ser acessível; a operação MUST ser segura sob repetição e concorrência.

**Segurança e contrato**

- **FR-034**: Todas as rotas MUST ficar em `/api/v1/public/stores/{store_slug}/…`, responder `Cache-Control: no-store`, limitar o corpo da requisição e devolver erros sem SQL, stack trace ou dados de outra loja.
- **FR-035**: OpenAPI pública MUST descrever as rotas, esquemas e erros do carrinho e do cupom; o contrato Admin de cupons MUST ser atualizado se passar a mostrar usos.
- **FR-036**: Sales MUST ler Catalog, Storefront (publicação), Inventory e Promotions apenas por portas ou adapters explícitos; nenhum contexto MUST ler tabela privada de outro.
- **FR-037**: Cada comando do carrinho MUST ter comportamento de repetição definido e documentado: criar carrinho de convidado não é idempotente (cada chamada cria outro carrinho, sem efeito sobre os existentes); obter/criar o carrinho da conta é idempotente; adicionar item é aditivo e não idempotente (repetir soma de novo), e o cliente que precisa de repetição segura usa definir quantidade; definir quantidade é idempotente; remover item repetido responde inexistente sem efeito; aplicar o mesmo cupom e remover cupom são idempotentes; a junção é idempotente para a mesma conta.

### Key Entities *(include if feature involves data)*

- **Carrinho**: pertence a uma loja; identificador opaco; opcionalmente associado a uma conta de consumidor; código de cupom aplicado opcional; instantes de criação, última atividade e expiração. Não guarda preço nem total como autoridade.
- **Linha do carrinho**: carrinho, produto, variante (única por carrinho) e quantidade inteira positiva; pertence à mesma loja do carrinho.
- **Resumo do carrinho** (derivado, não persistido como autoridade): linhas com preço efetivo atual, total da linha, desconto atribuído e estado de compra; subtotal, desconto, total, cupom e prontidão.
- **Cupom** (existente, Promotions): código, desconto, vigência, limites, prioridade e status.
- **Resgate de cupom**: loja, cupom, consumidor (quando houver), chave de idempotência única por loja, desconto aplicado (snapshot), instante. Base da contagem de usos.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: Em 100% dos testes, preço, desconto, subtotal ou total enviados pelo cliente não alteram nenhum valor do carrinho.
- **SC-002**: Após mudança de preço, retirada de produto ou falta de saldo, a próxima leitura do carrinho reflete a mudança em 100% dos casos testados.
- **SC-003**: Em teste concorrente com pelo menos 20 resgates simultâneos de um cupom com limite global 1, exatamente 1 é aceito; o mesmo vale para o limite por consumidor.
- **SC-004**: Repetir um resgate com a mesma chave de idempotência 10 vezes resulta em exatamente 1 uso contado.
- **SC-005**: Em 100% dos casos testados, a soma dos descontos por linha é exatamente igual ao desconto total e o total nunca é negativo.
- **SC-006**: Nenhuma resposta pública de carrinho contém quantidade de estoque, custo, margem, ID de tenant ou de cliente (verificado por teste de contrato).
- **SC-007**: Toda tentativa de acessar carrinho, item ou cupom de outra loja recebe a mesma resposta de recurso inexistente.

## Assumptions

- O carrinho pertence a um novo contexto `sales` (arquitetura §5.15), em módulo próprio do monólito.
- O preço vem dos mesmos dados públicos do catálogo (ADR-030): variante ativa de produto publicado e `active`.
- Expiração padrão: carrinho de convidado expira após 30 dias sem atividade; o carrinho da conta segue a mesma regra. Limpeza periódica de carrinhos expirados fica fora deste ciclo (tratados como inexistentes).
- Limites padrão: até 99 unidades por linha e até 50 linhas por carrinho.
- Arredondamento padrão: meio para cima (half-up) em duas casas para o desconto percentual; distribuição proporcional pelo maior resto, desempate pela ordem de inclusão da linha.
- A prioridade do ADR-010 só desempata quando houver mais de um cupom candidato; como o consumidor informa um único código e códigos são únicos por loja, ela não altera a avaliação neste ciclo (registrado no ADR).
- A contagem de usos considera só resgates registrados; aplicar cupom ao carrinho não consome uso.
- Rate limit fino das rotas de carrinho e cupom fica para o P2-42; este ciclo aplica limite de corpo e os limites de carrinho acima.
