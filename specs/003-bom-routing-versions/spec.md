# Feature Specification: Ficha técnica e roteiro versionados por variante

**Feature Branch**: `feat/parte-1-ciclo-18-ficha-tecnica-roteiro`

**Created**: 2026-12-16

**Status**: Draft

**Input**: User description: "Implementar o Ciclo 18 da Parte 1 (P1-85 a P1-89): registrar a decisão de Product Engineering e permitir que o Admin mantenha, por variante, uma ficha técnica (materiais, quantidades, unidade e perda planejada) e um roteiro de fabricação (operações em sequência, centro de trabalho, máquina opcional, tempo de preparação e tempo por unidade) versionados, com rascunho, aprovação, revisão, cópia entre variantes e obsolescência, sem nunca alterar uma versão aprovada, e expor APIs administrativas documentadas com isolamento por loja."

## Contexto

O ADR-017 colocou na Parte 1 o contexto Product Engineering (arquitetura §5.9), dono da ficha técnica e do roteiro por variante, versionados. O Ciclo 16 deu custo médio aos materiais (ADR-018) e o Ciclo 17 criou centros de trabalho, máquinas e taxas (ADR-019). Este ciclo define **o que** uma unidade de cada variante consome e **como** ela é fabricada. Os próximos ciclos dependem disso: o custo estimado e o custo padrão (Ciclo 19) usam a versão vigente da ficha e do roteiro, e a ordem de produção (Ciclo 20) guarda uma cópia exata da versão aprovada que vai fabricar.

Este ciclo não calcula custo, não cria ordens de produção, não reserva nem movimenta estoque e não muda o fato de uma variante poder ser vendida sem ficha técnica (§5.9). Ficam fora: MRP/sugestão de compra, capacidade finita, facção/terceirização, lote/série e fiscal (ADR-017); embalagem de expedição; subprodutos e fichas com subconjuntos (uma ficha referenciando outra ficha ou outra variante).

Documentos que autorizam e restringem o trabalho: [plano da Parte 1, Ciclo 18](../../docs/backend_parte_1_admin.md), [arquitetura §5.9](../../docs/arquitetura_plano.md), [ADR-017](../../docs/decisions/ADR-017-escopo-industrial-parte-1.md), [ADR-007](../../docs/decisions/ADR-007-materias-primas-e-unidades.md) (unidades e seis casas sem arredondar), [ADR-019](../../docs/decisions/ADR-019-recursos-produtivos.md) (centros, máquinas, papel `production_manager`), [ADR-003](../../docs/decisions/ADR-003-autorizacao-equipe-auditoria.md) (permissões no código e auditoria), [ADR-004](../../docs/decisions/ADR-004-politicas-catalogo.md)/[ADR-005](../../docs/decisions/ADR-005-preco-e-ativacao-do-catalogo.md) (variantes arquivadas, não excluídas) e a [constituição](../../.specify/memory/constitution.md).

## Clarifications

### Session 2026-12-16

- Q: Como é informada a perda planejada de um item da ficha? → A: Percentual sobre a quantidade líquida, de 0 (inclusive) a 100 (exclusive), com até 4 casas decimais, sem arredondar. Ex.: 1,25 m com 5% → necessidade bruta de 1,3125 m. A necessidade bruta é derivada (não é informada pelo cliente).
- Q: Como identificar que um item da ficha é embalagem de fabricação? → A: Cada item tem um tipo, `direct_material` (material direto) ou `packaging` (embalagem de fabricação). O mesmo material pode ter tipos diferentes em fichas diferentes. O cadastro do Materials não muda.
- Q: Quais permissões e papéis para ficha técnica e roteiro? → A: Duas permissões novas, `engineering.read` e `engineering.manage` (aprovar, revisar, copiar e tornar obsoleta fazem parte de gerir). `owner`, `administrator` e `production_manager` recebem ambas; `auditor` recebe só `engineering.read`. Nenhum outro papel recebe.
- Q: Ficha técnica e roteiro são versionados juntos ou separados? → A: Juntos. Cada versão contém itens e operações; aprovar a versão aprova os dois; custo e ordem de produção referenciam uma única versão. Mudar só o roteiro cria uma revisão inteira.
- Q: Em que unidade ficam os tempos das operações? → A: Minutos, decimal com até 6 casas, sem arredondar (tempo de preparação por lote e tempo por unidade). O Costing converte para hora ao aplicar as taxas.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Registrar a decisão de Product Engineering (Priority: P1)

O responsável pelo produto quer uma decisão registrada que diga como funcionam as versões da ficha técnica e do roteiro de cada variante, o que cada item e cada operação guardam, como copiar uma versão entre variantes, como a embalagem de fabricação entra na ficha e quem pode ver e alterar cada coisa.

**Why this priority**: as regras de versão, os dados e as permissões precisam estar definidos antes do modelo, das migrations e das APIs; os Ciclos 19 e 20 também dependem delas.

**Independent Test**: ler o registro de decisão e confirmar que ele responde a cada item do aceite de P1-85 e que o plano da Parte 1, a arquitetura e os ADRs de autorização e de escopo industrial ficaram coerentes com ele.

**Acceptance Scenarios**:

1. **Given** o registro de decisão, **When** é revisado, **Then** define a ficha por variante com versões rascunho → aprovada → obsoleta, no máximo uma versão vigente por variante e versão aprovada imutável, em que mudanças criam nova revisão.
2. **Given** o registro de decisão, **When** é revisado, **Then** define os itens (material, quantidade, unidade permitida, perda planejada), o roteiro (operações em sequência, centro de trabalho, máquina opcional, tempo de preparação e tempo por unidade), a cópia de versão entre variantes, a embalagem de fabricação como material (com a de expedição fora) e as permissões, e declara que variante sem ficha continua vendável.

---

### User Story 2 - Montar e aprovar a ficha técnica e o roteiro de uma variante (Priority: P1)

O gestor de produção quer, para cada variante (por exemplo "Camiseta básica — M — Azul"), registrar quanto de cada material uma unidade consome, com a perda planejada, e por quais operações ela passa, em que ordem, em qual centro de trabalho e máquina e com quanto tempo, e depois aprovar essa especificação para que ela passe a ser a vigente.

**Why this priority**: é o valor central do ciclo; sem uma versão vigente aprovada não há custo estimado nem ordem de produção.

**Independent Test**: criar um rascunho para uma variante, incluir dois materiais e três operações, aprovar e conferir que a versão aparece como vigente da variante, com itens e operações na ordem e nas unidades informadas.

**Acceptance Scenarios**:

1. **Given** uma variante sem ficha, **When** o gestor cria um rascunho, **Then** o rascunho recebe o número de versão 1 e a variante continua sem versão vigente.
2. **Given** um rascunho, **When** o gestor inclui "Malha algodão" como material direto com 1,25 m e 5% de perda planejada, **Then** o item guarda a quantidade e a unidade informadas, a quantidade equivalente na unidade-base do material e a necessidade bruta de 1,3125 m, sem arredondamento.
9. **Given** um rascunho, **When** o gestor inclui o material "Tag de papel" com tipo embalagem, 1 unidade e 0% de perda, **Then** o item aparece com tipo embalagem, separado dos materiais diretos.
3. **Given** um rascunho, **When** o gestor define as operações Corte (sequência 10, centro `CORTE`), Costura (sequência 20, centro `COST`, máquina `RETA-01`) e Acabamento (sequência 30, centro `ACAB`) com tempos de preparação e por unidade, **Then** as operações ficam na ordem da sequência.
4. **Given** um rascunho com pelo menos um item e uma operação válidos, **When** o gestor o aprova, **Then** a versão passa a aprovada e vigente da variante, com autor e instante da aprovação.
5. **Given** um rascunho em que o mesmo material aparece duas vezes, **When** o gestor tenta salvá-lo, **Then** a alteração é recusada.
6. **Given** um rascunho em que duas operações têm a mesma sequência, **When** o gestor tenta salvá-lo, **Then** a alteração é recusada.
7. **Given** um rascunho que referencia um material, centro de trabalho ou máquina que ficou inativo, **When** o gestor tenta aprová-lo, **Then** a aprovação é recusada com o código de referência inativa.
8. **Given** uma variante que não tem ficha, **When** qualquer fluxo existente de catálogo, preço ou estoque é usado, **Then** ele continua funcionando como antes.

---

### User Story 3 - Revisar uma ficha aprovada sem alterar o histórico (Priority: P1)

O gestor de produção percebeu que a costura da camiseta M passou a usar menos linha. Ele quer criar uma nova revisão a partir da versão vigente, ajustar e aprovar, e a versão anterior deve continuar consultável exatamente como foi aprovada.

**Why this priority**: a imutabilidade da versão aprovada é o que permite que custos e ordens futuros referenciem uma especificação exata (§5.9, P1-85 e gate do ciclo).

**Independent Test**: aprovar a versão 1, criar a revisão (versão 2), alterar uma quantidade, aprovar, e conferir que a versão 1 ficou obsoleta e idêntica ao que era, e que a versão 2 é a vigente.

**Acceptance Scenarios**:

1. **Given** uma versão aprovada, **When** o gestor tenta alterar um item ou operação dela, **Then** a alteração é recusada.
2. **Given** a versão 1 aprovada e vigente, **When** o gestor pede uma revisão, **Then** surge o rascunho versão 2 com os mesmos itens e operações, e a versão 1 continua vigente até a 2 ser aprovada.
3. **Given** a versão 2 aprovada, **When** a aprovação termina, **Then** a versão 1 passa a obsoleta na mesma operação e a variante continua com exatamente uma versão vigente.
4. **Given** uma versão vigente, **When** o gestor a torna obsoleta, **Then** a variante fica sem versão vigente e continua vendável.
5. **Given** vários pedidos simultâneos de aprovação do mesmo rascunho, ou de criação de rascunho para a mesma variante, **When** todos terminam, **Then** a variante tem no máximo uma versão vigente e um rascunho; os pedidos que perderam a corrida recebem a versão já aprovada (aprovação repetida) ou um conflito, nunca um erro interno.
6. **Given** uma variante que já tem um rascunho aberto, **When** o gestor pede um novo rascunho ou uma revisão, **Then** o pedido é recusado com o código de rascunho já existente, e o rascunho aparece na lista de versões da variante.

---

### User Story 4 - Copiar a especificação de uma variante para outra (Priority: P2)

O gestor de produção montou a ficha da camiseta M e quer partir dela para a G, mudando apenas as quantidades de malha, sem digitar tudo de novo.

**Why this priority**: as variantes de um produto costumam diferir pouco; a cópia reduz retrabalho, mas o ciclo entrega valor sem ela.

**Independent Test**: copiar a versão aprovada da variante M para a variante G e conferir que a G ganha um rascunho com os mesmos itens e operações, independente da origem.

**Acceptance Scenarios**:

1. **Given** uma versão de origem (de qualquer estado) e uma variante de destino sem rascunho aberto, **When** o gestor copia, **Then** a variante de destino ganha um rascunho com o próximo número de versão dela, contendo os mesmos itens e operações, e com a indicação da versão de origem.
2. **Given** uma cópia feita, **When** o gestor altera o rascunho de destino, **Then** a versão de origem não muda.
3. **Given** uma versão de origem de outra loja, **When** o gestor tenta copiá-la, **Then** a resposta é a mesma de uma versão inexistente.

---

### User Story 5 - Consultar fichas e roteiros (Priority: P2)

Quem prepara custos e ordens de produção quer consultar a versão vigente de uma variante, o histórico de versões com seus estados e uma versão específica com todos os itens e operações.

**Why this priority**: necessária para revisar o trabalho e para os Ciclos 19 e 20, mas depende das histórias anteriores.

**Independent Test**: com uma variante com versões obsoleta, vigente e rascunho, consultar a vigente, a lista de versões e cada versão, conferindo estado, autor e instante de cada transição.

**Acceptance Scenarios**:

1. **Given** uma variante com versões, **When** o usuário lista as versões, **Then** recebe todas, ordenadas pelo número de versão, com estado, origem da cópia e instantes de aprovação e obsolescência.
2. **Given** uma variante sem versão vigente, **When** o usuário pede a versão vigente, **Then** a resposta diz explicitamente que não há versão vigente.
3. **Given** um usuário sem a permissão de leitura de ficha técnica, **When** consulta qualquer ficha, **Then** o acesso é negado.

---

### Edge Cases

- Variante arquivada: as fichas continuam consultáveis; não se cria rascunho, revisão, cópia de destino nem aprovação para ela (FR-022).
- Material com conversão permitida removida depois de usada num item: a remoção da conversão é recusada enquanto um item de qualquer versão usar aquela unidade.
- Unidade de outra dimensão ou não habilitada para o material: o item é recusado.
- Quantidade convertida para a unidade-base que exija mais de seis casas decimais: o item é recusado, sem arredondar (ADR-007).
- Quantidade zero ou negativa, perda planejada negativa, igual ou maior que 100% ou com mais de 4 casas, tipo de item desconhecido, tempos negativos ou ambos os tempos zero numa operação: a alteração é recusada.
- Máquina que pertence a um centro diferente do centro da operação: a operação é recusada.
- Material, centro ou máquina que fica inativo depois da aprovação: a versão aprovada não muda e continua vigente; ao salvar rascunho a regra de inativo vale só para referências novas ou trocadas, e ao aprovar vale para todas (FR-021).
- Rascunho sem itens ou sem operações: pode ser salvo, mas não aprovado.
- Tornar obsoleto um rascunho, ou aprovar uma versão obsoleta: recusado como transição inválida. Aprovar uma versão já aprovada ou tornar obsoleta uma já obsoleta é repetição idempotente (FR-028).
- Excluir um rascunho: permitido (é descartável); versões aprovadas e obsoletas nunca são excluídas.
- Pedido repetido de aprovar ou tornar obsoleta a mesma versão: a segunda chamada não cria efeito novo nem auditoria nova.
- Edição simultânea do mesmo rascunho: a alteração que chega com número de edição desatualizado é recusada em vez de sobrescrever a outra; repetir uma alteração que já foi aplicada também recebe esse conflito, e o cliente relê o rascunho.
- Recurso de outra loja (variante, versão, material, centro, máquina): resposta idêntica à de inexistente.
- Lista com muitos itens ou operações: mais de 200 itens ou 100 operações numa versão é recusado (FR-030).

## Requirements *(mandatory)*

### Functional Requirements

**Decisão (P1-85)**

- **FR-001**: Deve existir um registro de decisão (ADR) de Product Engineering que cubra cada item do aceite de P1-85 e as decisões deste spec, e o plano da Parte 1, a arquitetura e os ADRs de escopo industrial e de autorização devem ser atualizados para referenciá-lo.

**Versões**

- **FR-002**: Cada variante pode ter zero ou mais versões de especificação de fabricação; cada versão contém a ficha técnica (itens) e o roteiro (operações) juntos e tem um número sequencial por variante, começando em 1, que nunca se repete nem é reaproveitado.
- **FR-003**: Os estados de uma versão são `draft` (rascunho), `approved` (aprovada) e `obsolete` (obsoleta). As únicas transições permitidas são `draft → approved` e `approved → obsolete`. Qualquer outra transição é recusada com erro de transição inválida.
- **FR-004**: Uma variante tem no máximo uma versão `approved` (a vigente) e no máximo um rascunho aberto, garantidos também pelo armazenamento mesmo sob operações simultâneas.
- **FR-005**: Aprovar um rascunho de uma variante que já tem versão vigente torna a anterior `obsolete` na mesma operação, de forma atômica.
- **FR-006**: Uma versão `approved` ou `obsolete` é imutável: itens, operações e dados da versão não mudam, nem mesmo por operação direta no armazenamento; só a transição `approved → obsolete` e seus dados de auditoria podem ser gravados.
- **FR-007**: O gestor pode criar um rascunho vazio, criar uma revisão (rascunho com cópia de itens e operações) a partir de qualquer versão da mesma variante e excluir um rascunho. Versões aprovadas e obsoletas nunca são excluídas.
- **FR-008**: O gestor pode copiar qualquer versão de uma variante para outra variante da mesma loja (de qualquer produto), criando ali um rascunho com os mesmos itens e operações e com referência à versão de origem; a cópia é independente da origem.
- **FR-009**: Aprovar exige ao menos um item e ao menos uma operação, variante não arquivada, materiais, centros e máquinas existentes, da mesma loja e ativos, cada unidade ainda permitida para o seu material e cada máquina pertencente ao centro da sua operação, tudo verificado no momento da aprovação.
- **FR-010**: Aprovações e mudanças de estado simultâneas da mesma variante são serializadas: o resultado é igual ao de alguma ordem serial, nunca deixando duas versões vigentes nem perdendo uma transição.
- **FR-011**: Alterações de rascunho usam controle de concorrência otimista: cada rascunho tem um número de edição (`revision`, começa em 1 e sobe a cada alteração); o pedido de alteração ou de aprovação informa o número de edição que leu, e um pedido com número desatualizado é recusado como conflito. ("Número de edição" não se confunde com "revisão", que é uma nova versão criada a partir de outra — FR-007.)

**Itens da ficha técnica**

- **FR-012**: Cada item referencia um material da loja, uma quantidade positiva por unidade da variante, uma unidade permitida para aquele material (a unidade-base ou uma conversão habilitada), uma perda planejada e um tipo (FR-015); os itens mantêm a ordem em que foram informados. A perda planejada é um percentual sobre a quantidade líquida, de 0 (inclusive) a 100 (exclusive), com no máximo 4 casas decimais, sem arredondamento; a necessidade bruta (quantidade × (1 + perda/100)) é derivada e nunca informada pelo cliente.
- **FR-013**: O mesmo material não pode aparecer duas vezes na mesma versão.
- **FR-014**: A quantidade aceita no máximo seis casas decimais e nunca é arredondada; o item guarda a quantidade e a unidade informadas e a quantidade equivalente na unidade-base do material, e é recusado se a conversão para a unidade-base precisar de mais de seis casas (ADR-007).
- **FR-015**: A embalagem de fabricação (etiqueta, tag, saquinho que faz parte do produto fabricado) é cadastrada como material e entra na ficha como item. Cada item tem tipo `direct_material` (material direto) ou `packaging` (embalagem de fabricação), escolhido na ficha; o mesmo material pode ter tipos diferentes em fichas diferentes, e o cadastro do Materials não muda. Embalagem de expedição (caixa de envio, envelope de transporte) não entra na ficha.

**Roteiro**

- **FR-016**: Cada operação tem sequência (inteiro de 1 a 9.999, única na versão), nome (1–100 caracteres), centro de trabalho da loja obrigatório, máquina da loja opcional que pertença àquele centro, tempo de preparação por lote e tempo por unidade.
- **FR-017**: Os tempos são decimais exatos, não negativos, com no máximo seis casas, sem arredondamento, em minutos; ao menos um dos dois tempos de cada operação é maior que zero.
- **FR-018**: As operações são apresentadas sempre em ordem crescente de sequência; sequências não precisam ser contíguas.

**Referências e integridade**

- **FR-019**: Product Engineering lê variantes do Catalog, materiais e conversões do Materials e centros e máquinas do Resources somente por portas desses contextos; não lê nem escreve tabelas privadas deles.
- **FR-020**: O armazenamento impede referências de outra loja e impede remover uma variante, material, conversão, centro de trabalho ou máquina referenciado por qualquer versão, sem deixar itens ou operações órfãos; a tentativa de remover uma conversão em uso responde conflito pelo contrato já existente do Materials.
- **FR-021**: Salvar um rascunho recusa material, centro ou máquina inativo **quando a referência é nova ou trocada** em relação ao conteúdo atual do rascunho; aprovar recusa qualquer referência inativa. Versões já aprovadas não mudam quando uma referência fica inativa depois. Criar revisão ou cópia duplica o conteúdo como está, sem verificar se as referências continuam ativas (a aprovação verifica).
- **FR-022**: Variante arquivada não recebe rascunho novo, revisão, cópia (como destino) nem aprovação; suas versões continuam consultáveis, um rascunho já existente pode ser editado ou excluído e a versão vigente pode ser tornada obsoleta.
- **FR-023**: Uma variante sem ficha técnica continua podendo ser cadastrada, precificada, estocada e ativada como hoje; nenhum fluxo existente passa a exigir ficha.

**Autorização, auditoria e contrato**

- **FR-024**: Ler e alterar fichas e roteiros exige permissões próprias de Product Engineering, separadas das de Catalog, Materials e Resources, atribuídas no código a papéis existentes: `engineering.read` (consultar versões, itens e operações) e `engineering.manage` (criar, editar, excluir rascunho, revisar, copiar, aprovar e tornar obsoleta). `owner`, `administrator` e `production_manager` recebem ambas; `auditor` recebe só `engineering.read`; nenhum outro papel recebe. `catalog.products.*`, `materials.*` e `resources.*` não autorizam ficha técnica.
- **FR-025**: Toda operação usa a loja autorizada pela sessão; `tenant_id` enviado pelo cliente é ignorado e recurso de outra loja responde como inexistente (`404`), igual a inexistente.
- **FR-026**: Criação de rascunho, revisão, cópia, alteração, exclusão de rascunho, aprovação e obsolescência geram evento de auditoria na mesma transação, com autor, loja, ação, tipo e identificador da versão.
- **FR-027**: Respostas de ficha e roteiro não trazem custo, valor de estoque nem taxa; não há rota pública.
- **FR-028**: Aprovar ou tornar obsoleta uma versão já no estado de destino é idempotente: devolve a versão no estado atual, sem nova auditoria.
- **FR-029**: As APIs ficam sob `/api/v1`, documentadas em OpenAPI, com testes HTTP, teste de integração HTTP + PostgreSQL e matriz cross-tenant (P1-89).
- **FR-030**: Cada versão aceita no máximo 200 itens e 100 operações; a lista de versões de uma variante é paginada como as demais listas administrativas (`limit` padrão 25, máximo 100; `offset` máximo 10.000).

### Key Entities *(include if feature involves data)*

- **Versão de especificação de fabricação**: pertence a uma variante da loja; tem número sequencial por variante, estado (rascunho, aprovada, obsoleta), número de edição (`revision`), versão de origem opcional (revisão ou cópia), observação opcional, autor e instante de criação, aprovação e obsolescência.
- **Item da ficha técnica**: pertence a uma versão, numa posição; material, quantidade e unidade informadas, quantidade na unidade-base, perda planejada (percentual) e tipo (`direct_material` ou `packaging`).
- **Operação do roteiro**: pertence a uma versão; sequência, nome, centro de trabalho, máquina opcional, tempo de preparação e tempo por unidade, em minutos.
- **Referências externas** (somente leitura): variante (Catalog), material e conversão (Materials), centro de trabalho e máquina (Resources).

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: Um gestor consegue montar, para uma variante, uma ficha com pelo menos 10 itens e um roteiro com pelo menos 5 operações e aprová-la sem consultar outro sistema.
- **SC-002**: Em 100% dos testes, depois de qualquer sequência de aprovações, revisões, cópias e obsolescências (inclusive simultâneas), cada variante tem no máximo uma versão vigente e nenhuma versão aprovada ou obsoleta teve conteúdo alterado.
- **SC-003**: Em 100% dos endpoints novos, a matriz cross-tenant mostra que recursos de outra loja respondem igual a inexistentes e nunca são lidos ou alterados.
- **SC-004**: Copiar uma versão para outra variante leva uma única ação e produz um rascunho idêntico em conteúdo ao de origem.
- **SC-005**: Nenhuma variante existente deixa de ser vendável, precificável ou estocável por não ter ficha técnica (testes existentes continuam passando sem mudança de comportamento).
- **SC-006**: Todos os gates do CI do projeto passam.

## Assumptions

- A ficha técnica e o roteiro são versionados juntos: cada versão contém itens e operações, e a versão vigente define os dois. Isso garante que custo e ordem de produção referenciem uma especificação única.
- As quantidades da ficha são por **uma unidade** da variante; não há rendimento/lote base diferente de 1 neste ciclo.
- Os tempos das operações são em minutos (preparação por lote de produção e tempo por unidade); as taxas do Resources são por hora, e a conversão é responsabilidade do Costing (Ciclo 19).
- Não há aprovação em duas etapas (revisor diferente do autor) neste ciclo; quem tem a permissão de gestão aprova.
- O controle de concorrência otimista no rascunho usa o número de edição (`revision`) devolvido em cada leitura.
- Data/instante usam UTC, como no restante do projeto.
- Ordens de produção (Ciclo 20) passarão a referenciar a versão aprovada; neste ciclo nada consome a ficha além das consultas.
