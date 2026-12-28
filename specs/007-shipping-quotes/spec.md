# Feature Specification: Frete e estimativa de entrega (Parte 2 — Ciclo 6)

**Feature Branch**: `feat/parte-2-ciclo-6-frete`

**Created**: 2026-12-28

**Status**: Draft

**Input**: User description: "Ciclo 6 da Parte 2 do plano (docs/backend_parte_2_loja.md): P2-26 a P2-30 — definir unidade/região/CEP, faixas, tarifa e estimativa de preparo/transporte (ADR define precedência, endereço não atendido, fuso e diferença entre estimativa e garantia); implementar configuração administrativa das regras de entrega por tenant (faixas inválidas/sobrepostas tratadas por regra explícita; mudança não altera cotações antigas); implementar API de cotação pública com preço e janela estimada (itens/endereço validados; resposta identifica tarifa, intervalo e validade sem prometer SLA); persistir cotação e snapshot associado ao pedido/checkout (cotação expirada ou alterada é revalidada; histórico mantém preço e janela originais); testar CEPs de borda, regiões sem cobertura, prazo, expiração e isolamento (testes reproduzem resultados e não dependem de carrier externo). Gate: loja fornece custo e estimativa de entrega por regras próprias; integração com transportadora é futura/Parte 3."

## Contexto

Os Ciclos 1 a 5 da Parte 2 entregaram a resolução pública da loja por slug com `404` indistinguível para loja ausente, fechada ou pendente, e a configuração da loja com fuso horário brasileiro (padrão `America/Sao_Paulo`) ([ADR-028](../../docs/decisions/ADR-028-conteudo-e-identidade-publica-da-vitrine.md)); o catálogo público com preço efetivo por variante em BRL com duas casas ([ADR-030](../../docs/decisions/ADR-030-catalogo-publico-e-publicacao-de-produto.md)); a conta do consumidor com endereços de entrega do CRM (CEP de 8 dígitos, UF válida, país `BR`) e sessão bearer válida só na loja de emissão ([ADR-031](../../docs/decisions/ADR-031-identidade-e-conta-do-consumidor.md)); e o carrinho de convidado (`X-Cart-Token`) ou da conta, com preço, disponibilidade e cupom sempre recalculados no servidor e sem preço guardado como autoridade ([ADR-032](../../docs/decisions/ADR-032-carrinho-e-cupons.md)).

A arquitetura (§5.18 Shipping) atribui a um contexto próprio a cotação, a expedição e o rastreio, com integrações externas atrás de portas, cotação com estados explícitos e endereço do pedido como snapshot. O plano da Parte 2 exige que a cotação use **regras da própria loja**, sem transportadora, sem prometer prazo garantido, e que o checkout (Ciclo 7) recalcule o frete. O catálogo não tem peso nem dimensões de produto (ADR-027), portanto a tarifa não pode depender de peso.

Este ciclo entrega:

1. modelo e ADR das regras de entrega: região por faixa de CEP, tarifa em BRL, estimativa de preparo e transporte, precedência, endereço não atendido, fuso e a diferença entre estimativa e garantia (P2-26);
2. configuração administrativa das regras de entrega por loja, com validação de faixas e efeito só sobre cotações futuras (P2-27);
3. cotação pública para o carrinho e um CEP, com tarifa, janela estimada e validade (P2-28);
4. persistência da cotação com snapshot imutável e uma operação interna que o checkout do Ciclo 7 usará para revalidá-la (P2-29);
5. testes de CEPs de borda, região sem cobertura, prazo, expiração e isolamento entre lojas, todos reproduzíveis sem serviço externo (P2-30).

Fora de escopo: checkout, pedido e gravação do snapshot no pedido (Ciclo 7), expedição manual e rastreio (Ciclo 8), integração com transportadora, Correios ou qualquer serviço de consulta de CEP (Parte 3 ou futura), peso/dimensões de produto, retirada em loja, feriados, revisão final de rate limit (P2-42), telas e frontend, pagamento.

## Clarifications

### Session 2026-12-28

- Q: Se duas faixas de CEP se sobrepõem, o que o sistema faz ao salvar? → A: Recusa a gravação inteira com `422` (código `shipping_regions_overlap`; os nomes das duas regiões vão para o log, pois o formato de erro do ADR-016 só tem mensagem estática — ver decisoes-autonomas.md); todo CEP cai em no máximo uma região, sem regra de precedência.
- Q: A tarifa é só fixa ou existe frete grátis acima de um valor de subtotal? → A: Tarifa fixa e, opcionalmente, um subtotal mínimo a partir do qual o frete daquela modalidade é zero.
- Q: Cada região oferece uma única opção de entrega ou várias modalidades nomeadas? → A: Várias: cada região tem uma ou mais modalidades nomeadas (ex.: "Padrão", "Expressa"), cada uma com tarifa, frete grátis opcional e prazo próprios; a cotação devolve a lista e o checkout recebe a modalidade escolhida.
- Q: Os prazos são contados em dias úteis ou corridos? → A: Dias corridos, começando no dia seguinte à cotação no fuso da loja.
- Q: O mínimo para frete grátis é comparado com qual subtotal? → A: Com o subtotal dos itens compráveis após o desconto do cupom; o mínimo é definido por modalidade.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Lojista configura onde e por quanto entrega (Priority: P1)

O lojista, no painel administrativo, define as regiões que atende por faixas de CEP, as modalidades de entrega de cada região (nome, tarifa, frete grátis opcional acima de um subtotal e prazo de transporte) e o prazo de preparo da loja. Uma configuração inválida é recusada com o motivo, e a configuração vigente pode ser consultada a qualquer momento.

**Why this priority**: sem regras de entrega não há cotação; é a base do gate do ciclo ("loja fornece custo e estimativa por regras próprias").

**Independent Test**: com um usuário com permissão, gravar duas regiões válidas, uma delas com duas modalidades, ler a configuração e conferir os valores; tentar gravar uma faixa invertida, faixas sobrepostas, um CEP malformado, uma tarifa negativa ou uma região sem modalidade e conferir a recusa sem alteração da configuração vigente.

**Acceptance Scenarios**:

1. **Given** um usuário administrativo com permissão de gerenciar entrega, **When** grava a configuração com regiões (nome, CEP inicial, CEP final e modalidades com nome, tarifa, subtotal mínimo opcional para frete grátis e prazo de transporte mínimo e máximo) e o prazo de preparo da loja, **Then** a configuração é salva por inteiro e passa a valer para cotações futuras.
2. **Given** uma configuração salva, **When** um usuário com permissão de leitura a consulta, **Then** recebe todas as regiões e o prazo de preparo, com a versão vigente e quem e quando alterou.
3. **Given** uma região com CEP de tamanho diferente de 8 dígitos, CEP inicial maior que o final, sem modalidade, com nomes de modalidade repetidos, tarifa ou subtotal mínimo negativo ou com mais de duas casas, prazo negativo, mínimo maior que máximo, prazo acima do teto ou nome vazio, **When** a configuração é gravada, **Then** ela é recusada com `422 validation_error` (formato de erro do ADR-016, sem detalhe de campo) e nada muda.
4. **Given** duas regiões cujas faixas de CEP se sobrepõem, **When** a configuração é gravada, **Then** a gravação inteira é recusada com `422 shipping_regions_overlap` e nada muda; os nomes das duas regiões vão para o log da operação, não para a resposta.
5. **Given** um usuário sem a permissão, sem sessão ou de outra loja, **When** tenta ler ou gravar, **Then** recebe `401`/`403` conforme o caso e não vê nem altera regras de outra loja.
6. **Given** uma cotação já emitida, **When** o lojista altera ou remove a região ou a modalidade usada nela, **Then** a cotação emitida mantém tarifa, janela e validade originais.

---

### User Story 2 - Visitante cota o frete do carrinho (Priority: P1)

Um visitante, com carrinho na loja, informa o CEP de entrega (ou, autenticado, escolhe um endereço salvo) e recebe as modalidades de entrega da região, cada uma com tarifa e janela estimada, com prazo de validade da cotação. Se o CEP não é atendido, recebe uma resposta clara de que não há entrega para ele.

**Why this priority**: é a entrega pública do ciclo e a outra metade do gate; o checkout do Ciclo 7 depende dela.

**Independent Test**: numa loja com regiões configuradas e um carrinho com item comprável, cotar um CEP coberto e conferir, para cada modalidade, tarifa (zero quando o subtotal após cupom atinge o mínimo de frete grátis), janela em datas e validade; cotar um CEP fora das faixas e conferir a resposta de não atendido.

**Acceptance Scenarios**:

1. **Given** uma loja aberta com regiões configuradas e um carrinho com ao menos um item comprável, **When** o visitante cota um CEP coberto, **Then** recebe um identificador de cotação, a região aplicada, a lista de modalidades (código, nome, tarifa em BRL com duas casas, se o frete grátis se aplicou, janela estimada em dias corridos mínimo e máximo e as datas correspondentes no fuso da loja), o instante de emissão e o de validade, e uma indicação explícita de que é estimativa e não garantia.
2. **Given** um CEP fora de todas as faixas configuradas, ou uma loja sem regras de entrega, **When** o visitante cota, **Then** a resposta é `422 shipping_not_available`, sem revelar as faixas configuradas.
3. **Given** CEP com hífen (`01310-100`) ou sem (`01310100`), **When** cotado, **Then** ambos são aceitos e normalizados para 8 dígitos; CEP com outro tamanho, letras ou vazio é `422` de validação.
4. **Given** um consumidor autenticado com endereço salvo, **When** cota informando o identificador do endereço, **Then** a cotação usa o CEP desse endereço; endereço de outro consumidor ou de outra loja é `404`.
5. **Given** um carrinho vazio, só com itens não compráveis ou indisponíveis, ou token de carrinho inválido, **When** o visitante cota, **Then** a resposta segue as regras do carrinho (`404` para carrinho inexistente) ou `422 cart_not_quotable` para carrinho sem item comprável.
6. **Given** preço, tarifa, prazo ou total enviados no corpo, **When** a cotação é processada, **Then** esses campos não têm efeito.
7. **Given** uma loja inexistente, fechada ou com domínio pendente, **When** a cotação é chamada, **Then** a resposta é o mesmo `404` das demais rotas públicas.
8. **Given** as mesmas regras, o mesmo carrinho, o mesmo CEP e o mesmo instante de referência, **When** cotado duas vezes, **Then** tarifas e janelas são iguais (resultado reproduzível).
9. **Given** uma modalidade com subtotal mínimo de frete grátis de 200,00, **When** o subtotal dos itens compráveis após o cupom é 199,99, **Then** a tarifa é a configurada; **When** é 200,00 ou mais, **Then** a tarifa é 0,00 e a modalidade indica frete grátis aplicado.

---

### User Story 3 - Cotação guardada e revalidada no checkout (Priority: P2)

A cotação emitida fica registrada com um snapshot do que foi informado (região, modalidades com tarifa e janela, CEP, versão das regras, subtotal após cupom e conteúdo do carrinho). O checkout do Ciclo 7 consulta a cotação pelo identificador: se ainda vale e nada relevante mudou, usa o snapshot; se expirou ou as regras/carrinho mudaram, a cotação é recalculada e a diferença é sinalizada. O histórico nunca é reescrito.

**Why this priority**: atende P2-29 e prepara o Ciclo 7 sem antecipá-lo; depende das Histórias 1 e 2.

**Independent Test**: emitir uma cotação; ler o snapshot pela operação interna e conferir os valores; alterar a tarifa da região e revalidar (cotação nova com o valor novo, original intacta); avançar o relógio além da validade e revalidar (expirada → recalculada).

**Acceptance Scenarios**:

1. **Given** uma cotação válida e nada alterado, **When** a operação interna de revalidação é chamada com o identificador, o carrinho e o CEP, **Then** devolve a mesma cotação e o snapshot da modalidade escolhida.
2. **Given** uma cotação expirada, **When** revalidada, **Then** uma nova cotação é calculada com as regras vigentes e a resposta indica que a anterior expirou; a anterior permanece registrada como estava.
3. **Given** uma cotação válida cujas regras de entrega foram alteradas depois, ou cujo carrinho ou CEP mudou, **When** revalidada, **Then** uma nova cotação é calculada e a resposta indica a mudança e se a tarifa ou a janela da modalidade escolhida ficaram diferentes.
4. **Given** uma cotação de outra loja, de outro carrinho ou inexistente, **When** revalidada, **Then** é tratada como inexistente.
5. **Given** qualquer alteração posterior de regras, **When** uma cotação antiga é lida, **Then** tarifa, janela, CEP e região são os originais.
6. **Given** um código de modalidade que não existe na cotação, ou que deixou de existir nas regras vigentes na recotação, **When** revalidada, **Then** a resposta é modalidade indisponível, com a cotação de referência (a original, quando o código não existe nela; a nova, quando a modalidade deixou de existir) e suas modalidades.

---

### Edge Cases

- CEPs de borda: o CEP inicial e o final de cada faixa são atendidos (intervalo fechado); o CEP imediatamente anterior ao inicial e o imediatamente posterior ao final não são, salvo se cobertos por outra faixa; `00000000` e `99999999` são valores válidos de faixa.
- Faixa de um único CEP (inicial igual ao final) é válida.
- Prazo de preparo e de transporte zero são válidos; a data mínima é então o dia seguinte à cotação no fuso da loja.
- Contagem em dias corridos no fuso da loja, a partir do dia seguinte ao da cotação; a virada do dia no fuso da loja (não em UTC), inclusive cotação perto da meia-noite local, e a virada de mês/ano são testadas.
- Frete grátis: subtotal após cupom exatamente igual ao mínimo dá frete grátis; um centavo abaixo não; cupom que derruba o subtotal abaixo do mínimo remove o frete grátis.
- Cotação exatamente no instante de expiração é tratada como expirada.
- Configuração vazia (nenhuma região) é válida e faz toda cotação responder `shipping_not_available`.
- Tarifa zero é permitida (modalidade sempre grátis); subtotal mínimo zero equivale a sempre grátis.
- Mudança do fuso da loja depois da cotação não altera a janela já emitida.
- Carrinho alterado depois da cotação (item adicionado, removido, quantidade, cupom ou subtotal recalculado diferente) torna a cotação desatualizada para o checkout.
- Mais regiões do que o limite, ou corpo acima do limite, é recusado.
- Requisições concorrentes de gravação da configuração não produzem mistura das duas: vence uma por inteiro.

## Requirements *(mandatory)*

### Functional Requirements

**Modelo e ADR (P2-26)**

- **FR-001**: O sistema MUST representar a área atendida de cada loja como uma lista de regiões; cada região tem nome e faixa fechada de CEP de 8 dígitos (inicial ≤ final) e de 1 a 5 modalidades de entrega.
- **FR-001a**: Cada modalidade MUST ter nome (único na região), tarifa em BRL com duas casas (≥ 0), subtotal mínimo opcional para frete grátis em BRL com duas casas (≥ 0) e prazo de transporte mínimo e máximo em dias corridos (0 ≤ mínimo ≤ máximo ≤ 60).
- **FR-002**: A loja MUST ter um prazo de preparo em dias corridos (0 a 30) aplicado a toda cotação, somado ao prazo de transporte da modalidade; a contagem começa no dia seguinte ao da cotação no fuso da loja.
- **FR-003**: A tarifa de uma modalidade na cotação MUST ser a configurada, ou 0,00 quando houver subtotal mínimo de frete grátis e o subtotal dos itens compráveis do carrinho após o desconto do cupom for maior ou igual a ele.
- **FR-004**: Um ADR MUST registrar: a unidade de região (faixa de CEP), a regra de precedência/sobreposição, a resposta para endereço não atendido, o fuso usado (o da loja) e a contagem em dias corridos, as modalidades e o frete grátis por subtotal após cupom, a validade da cotação e a distinção entre estimativa e garantia (nenhum SLA é prometido).
- **FR-005**: A cotação MUST devolver todas as modalidades da região aplicada, cada uma com um código estável dentro da cotação; a escolha da modalidade é feita no checkout (Ciclo 7) pelo código.

**Configuração administrativa (P2-27)**

- **FR-006**: Usuários administrativos com permissão de gerenciar entrega MUST poder substituir por inteiro a configuração de entrega da sua loja, numa operação atômica; com permissão de leitura, consultá-la.
- **FR-007**: O sistema MUST validar cada região e modalidade (FR-001, FR-001a), o prazo de preparo (FR-002), um máximo de 200 regiões, nomes de região de 1 a 80 caracteres únicos na loja, nomes de modalidade de 1 a 60 caracteres, e recusar a gravação inteira com `422 validation_error` (formato de erro do ADR-016).
- **FR-008**: Faixas de CEP sobrepostas (inclusive compartilhando um único CEP de borda) MUST fazer a gravação inteira ser recusada com `422 shipping_regions_overlap` (nomes das duas regiões registrados em log); assim nenhum CEP pertence a mais de uma região e não há regra de precedência.
- **FR-009**: Cada gravação que muda o conteúdo MUST gerar uma nova versão da configuração com instante e ator, registrados na auditoria administrativa existente; gravação com conteúdo igual ao vigente é idempotente (sem nova versão nem auditoria); cotações já emitidas MUST permanecer inalteradas.
- **FR-010**: A configuração e as rotas administrativas MUST ser isoladas por loja, resolvidas pela identidade e membership do usuário, nunca por identificador enviado pelo cliente.

**Cotação pública (P2-28)**

- **FR-011**: A API pública MUST permitir cotar o frete do carrinho atual (convidado ou autenticado, mesmas regras de identificação do carrinho do ADR-032) para um CEP informado ou para um endereço salvo do consumidor autenticado.
- **FR-012**: O sistema MUST normalizar o CEP (aceitar com ou sem hífen), recusar formatos inválidos com `422` e escolher a única região cuja faixa contém o CEP.
- **FR-013**: A cotação MUST exigir carrinho com ao menos um item comprável; o carrinho é recalculado no servidor e valores enviados pelo cliente são ignorados.
- **FR-014**: A resposta MUST conter identificador opaco da cotação, nome da região, prazo de preparo e a lista de modalidades, cada uma com código, nome, tarifa `{amount, currency}`, indicador de frete grátis aplicado, janela em dias corridos (mínimo e máximo, preparo incluído) e as datas estimadas correspondentes no fuso da loja, instante de emissão, instante de validade e um indicador de que é estimativa, não garantia.
- **FR-015**: CEP não atendido ou loja sem regras MUST responder `422 shipping_not_available`, sem listar as faixas atendidas.
- **FR-016**: A validade de uma cotação MUST ser de 30 minutos a partir da emissão.
- **FR-017**: A rota de cotação MUST usar o limitador por endereço já existente para operações públicas sensíveis, com cota própria, para impedir varredura de CEPs em massa.
- **FR-018**: Respostas de cotação MUST não ser cacheáveis.

**Persistência e revalidação (P2-29)**

- **FR-019**: Cada cotação emitida MUST ser persistida com snapshot imutável: loja, carrinho, CEP normalizado, região (nome e faixa), cada modalidade (código, nome, tarifa configurada, subtotal mínimo de frete grátis, tarifa cotada, prazos e datas estimadas), subtotal após cupom usado, fuso usado, versão da configuração, impressão digital do conteúdo do carrinho (variantes, quantidades e cupom), emissão e validade.
- **FR-020**: O sistema MUST oferecer uma operação interna (sem rota pública), para o checkout do Ciclo 7, que recebe loja, carrinho, CEP, identificador da cotação e código da modalidade escolhida e devolve: a modalidade da cotação original se válida e inalterada; ou uma nova cotação calculada com as regras vigentes, indicando o motivo (expirada, regras alteradas, carrinho alterado, CEP diferente) e se tarifa ou janela da modalidade mudaram; ou modalidade indisponível; ou `shipping_not_available`.
- **FR-021**: Cotações expiradas ou substituídas MUST permanecer registradas com os valores originais; nenhuma operação reescreve uma cotação.
- **FR-022**: Cotação de outra loja, de outro carrinho ou inexistente MUST ser tratada como inexistente.
- **FR-023**: A remoção da loja MUST remover suas cotações; a anonimização do consumidor MUST não deixar dado pessoal na cotação (ela guarda só CEP e referência ao carrinho, que é apagado em cascata conforme ADR-032).

**Testes (P2-30)**

- **FR-024**: Os testes MUST cobrir CEPs de borda (início, fim, vizinhos), faixas sobrepostas, região sem cobertura, configuração vazia, contagem de dias corridos com virada de dia, mês e ano no fuso da loja, frete grátis no limite após cupom, expiração no instante exato, revalidação após mudança de regras/carrinho e isolamento entre lojas, usando relógio controlado e sem serviço externo.

### Key Entities

- **Configuração de entrega da loja**: versão, prazo de preparo, lista de regiões, instante e ator da última alteração. Pertence a uma loja.
- **Região de entrega**: nome, CEP inicial, CEP final. Pertence a uma versão da configuração; tem de 1 a 5 modalidades.
- **Modalidade de entrega**: nome, tarifa, subtotal mínimo opcional para frete grátis, prazo de transporte mínimo e máximo em dias corridos. Pertence a uma região.
- **Cotação de frete**: identificador opaco, loja, carrinho, CEP, snapshot da região e de cada modalidade (tarifa configurada e cotada, frete grátis, prazos, datas), subtotal após cupom, fuso, versão da configuração, impressão do carrinho, emissão, validade. Imutável.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: 100% dos CEPs de borda testados (início, fim e vizinhos imediatos de cada faixa) produzem o resultado esperado de atendido/não atendido.
- **SC-002**: A mesma combinação de regras, carrinho, CEP e instante produz as mesmas tarifas e janelas em 100% das repetições.
- **SC-003**: Nenhuma cotação emitida tem tarifa, janela ou região alterada após mudança de regras (verificado em 100% dos testes de alteração).
- **SC-004**: Nenhuma consulta ou gravação de uma loja lê ou altera regras ou cotações de outra loja (matriz de isolamento sem falhas).
- **SC-005**: O visitante recebe a cotação numa única requisição, sem depender de serviço externo.
- **SC-006**: Nenhuma resposta pública contém as faixas de CEP configuradas, custo interno, saldo de estoque ou promessa de prazo garantido.

## Assumptions

- A região é definida só por faixa de CEP; não há cadastro de cidade/UF nem consulta a serviço de CEP. Um CEP inexistente mas dentro de uma faixa é cotado normalmente.
- Prazos em dias corridos no fuso configurado da loja; a contagem começa no dia seguinte ao da emissão; não há horário de corte nem calendário de feriados.
- Validade da cotação de 30 minutos, alinhada a uma sessão de compra; o checkout revalida de qualquer forma.
- A cotação considera o carrinho inteiro como um único envio; não há divisão por item nem peso. O subtotal comparado com o mínimo de frete grátis é o dos itens compráveis após o cupom, como calculado pelo carrinho (ADR-032).
- Novas permissões administrativas de leitura e gerenciamento de entrega são atribuídas aos papéis Owner e Administrator, e a leitura também ao Auditor, seguindo o padrão das permissões existentes.
- O snapshot no pedido é gravado pelo Ciclo 7 a partir da cotação revalidada; este ciclo entrega a cotação persistida e a operação de revalidação.
