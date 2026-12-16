# Feature Specification: Custo estimado e custo padrão por variante

**Feature Branch**: `feat/parte-1-ciclo-19-custo-estimado-padrao`

**Created**: 2026-12-16

**Status**: Draft

**Input**: User description: "Implementar o Ciclo 19 da Parte 1 (P1-90 a P1-94): registrar a decisão de Costing e permitir que o Admin estime sob demanda o custo de cada variante a partir da versão vigente da ficha técnica e do roteiro, do custo médio dos materiais, das taxas vigentes de mão de obra e de máquina e da política de overhead da loja, com composição auditável por componente e por item e indicação de custo incompleto; fixar o custo padrão como snapshot imutável e consultar seu histórico; e consultar o custo por variante e o resumo por produto (menor/maior custo e margem estimada contra o preço vigente), somente em rotas administrativas com permissão de custo."

## Contexto

O ADR-017 colocou na Parte 1 o contexto **Costing** (arquitetura §5.12), dono do custo estimado, padrão e real, da política de overhead e dos snapshots de custo. Ele lê o custo médio dos materiais do Inventory (ADR-018), as taxas de mão de obra por centro de trabalho e de máquina do Resources (ADR-019) e a versão vigente da ficha técnica e do roteiro do Product Engineering (ADR-021) por portas, sem escrever neles. O preço vigente por variante pertence ao Pricing (ADR-005); custo e preço continuam conceitos distintos.

Este ciclo entrega o custo **estimado** (calculado sob demanda) e o custo **padrão** (estimativa congelada como referência). O custo **real** é apurado a partir de ordens de produção nos Ciclos 20 a 22 e fica fora deste ciclo, mas o ADR deste ciclo define os três conceitos para que os próximos ciclos o sigam.

Ficam fora: custo real e variações (Ciclo 22); custo planejado de ordem (Ciclo 20); sugestão de preço, markup, tabelas de preço e alteração de preço (Pricing); MRP, capacidade finita, facção, lote/série, contabilidade e fiscal (ADR-017); embalagem de expedição (ADR-021); qualquer rota pública.

Documentos que autorizam e restringem o trabalho: [plano da Parte 1, Ciclo 19](../../docs/backend_parte_1_admin.md), [arquitetura §5.12 e §5.13](../../docs/arquitetura_plano.md), [ADR-017](../../docs/decisions/ADR-017-escopo-industrial-parte-1.md), [ADR-018](../../docs/decisions/ADR-018-valorizacao-estoque.md) (custo médio, escala e arredondamento metade-para-o-par), [ADR-019](../../docs/decisions/ADR-019-recursos-produtivos.md) (taxas por hora com vigência; overhead não pode contar de novo depreciação, energia e manutenção de máquina), [ADR-021](../../docs/decisions/ADR-021-engenharia-do-produto.md) (versão vigente, perda planejada, tempos em minutos, embalagem de fabricação), [ADR-005](../../docs/decisions/ADR-005-preco-e-ativacao-do-catalogo.md) (preço vigente por variante em BRL), [ADR-003](../../docs/decisions/ADR-003-autorizacao-equipe-auditoria.md) (permissões no código e auditoria), [ADR-016](../../docs/decisions/ADR-016-codigos-de-erro-refinados-e-categorias-do-produto.md) (códigos de erro refinados) e a [constituição](../../.specify/memory/constitution.md).

## Clarifications

### Session 2026-12-16

- Q: Como o overhead é distribuído no custo de cada unidade? → A: Taxa em BRL por hora de mão de obra direta, por loja: overhead = horas de mão de obra direta da unidade × taxa de overhead. A base (horas de mão de obra) nunca inclui custo de máquina.
- Q: Como o tempo de preparação por lote (setup) entra no custo estimado de uma unidade? → A: É ignorado na estimativa e no custo padrão; só o tempo por unidade entra. O setup aparece apenas no custo real das ordens de produção (Ciclo 22).
- Q: Quais permissões e papéis para custos? → A: Duas permissões novas, `costing.read` (consultar estimativa, padrão, histórico, taxa de overhead e resumo com margem) e `costing.manage` (fixar padrão e manter a taxa de overhead). `owner`, `administrator` e `production_manager` recebem ambas; `auditor` recebe só `costing.read`; nenhum outro papel recebe.
- Q: Pode-se fixar o custo padrão com estimativa incompleta? → A: Não. Fixar exige estimativa completa; a recusa identifica as pendências.
- Q: A taxa de overhead tem vigência por data? → A: Sim, como as taxas do ADR-019: data de início, fim derivado do início da próxima taxa não cancelada, sem sobreposição, sem retroagir sobre datas passadas quando já há taxa, cancelamento só antes de começar a valer; a estimativa usa a taxa vigente na data atual (UTC).

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Registrar a decisão de Costing (Priority: P1)

O responsável pelo produto quer uma decisão registrada que diga o que são custo estimado, padrão e real, quais componentes entram no custo, como o overhead é calculado sem contar duas vezes o custo de máquina, como a perda planejada entra, com que precisão e arredondamento os valores são calculados, o que os snapshots guardam, o que é um custo incompleto e como a margem é calculada contra o preço vigente.

**Why this priority**: as regras de cálculo, a política de overhead e as permissões precisam estar definidas antes do modelo, das migrations e das APIs; os Ciclos 20 a 22 também dependem delas.

**Independent Test**: ler o registro de decisão e confirmar que ele responde a cada item do aceite de P1-90 e que o plano da Parte 1, a arquitetura e os ADRs de escopo industrial e de autorização ficaram coerentes com ele.

**Acceptance Scenarios**:

1. **Given** o registro de decisão, **When** é revisado, **Then** define custo estimado, padrão e real e os componentes materiais diretos, mão de obra, máquinas, overhead e embalagem.
2. **Given** o registro de decisão, **When** é revisado, **Then** define a política de overhead (base e taxa por loja, sem dupla contagem com máquina), o tratamento da perda planejada, a escala e o arredondamento, o conteúdo dos snapshots, o custo incompleto e a margem contra o preço vigente por variante.

---

### User Story 2 - Estimar o custo de uma variante (Priority: P1)

O gestor de produção quer saber quanto custa fabricar uma unidade de "Camiseta básica — M — Azul" hoje, a partir da ficha técnica e do roteiro vigentes, vendo quanto vem de cada material, de cada embalagem, de cada operação (mão de obra e máquina) e do overhead, e de onde veio cada valor.

**Why this priority**: é o valor central do ciclo; sem a estimativa não há custo padrão nem margem.

**Independent Test**: para uma variante com versão vigente, materiais com custo médio, centros e máquinas com taxa vigente e taxa de overhead vigente, pedir a estimativa e conferir cada linha e o total contra um cálculo manual.

**Acceptance Scenarios**:

1. **Given** uma variante com versão vigente que usa 1,25 m de malha com 5% de perda e custo médio de R$ 20,000000/m, **When** o gestor pede a estimativa, **Then** a linha da malha mostra necessidade bruta 1,3125 m, custo unitário R$ 20,000000, valor R$ 26,250000 e a origem do custo (custo médio do material na data da estimativa).
2. **Given** uma operação de costura de 12 minutos por unidade no centro `COST` com taxa de mão de obra R$ 30,000000/h e máquina `RETA-01` com taxa R$ 6,000000/h, **When** o gestor pede a estimativa, **Then** a operação mostra mão de obra R$ 6,000000 e máquina R$ 1,200000, cada uma com a taxa usada e a data de início da sua vigência.
3. **Given** uma taxa de overhead vigente de R$ 12,000000/h e operações com 30 minutos por unidade no total, **When** o gestor pede a estimativa, **Then** o overhead aparece como componente próprio, R$ 6,000000, com a taxa usada e a data de início da sua vigência.
8. **Given** uma operação com tempo de preparação de 20 minutos por lote e 12 minutos por unidade, **When** o gestor pede a estimativa, **Then** só os 12 minutos por unidade entram em mão de obra, máquina e base do overhead, e a linha mostra o tempo de preparação como informativo, sem custo.
4. **Given** a estimativa, **When** é apresentada, **Then** traz o total por componente (materiais diretos, embalagem, mão de obra, máquinas, overhead), o total geral e a versão da ficha usada.
5. **Given** um material da ficha sem custo (ADR-018), um centro/máquina sem taxa vigente na data ou a loja sem taxa de overhead vigente, **When** o gestor pede a estimativa, **Then** a estimativa é marcada como incompleta, lista cada pendência e não soma a parte faltante como zero.
6. **Given** uma variante sem versão vigente, **When** o gestor pede a estimativa, **Then** a resposta diz explicitamente que não há versão vigente para estimar.
7. **Given** uma estimativa feita, **When** o custo médio de um material muda depois, **Then** uma nova estimativa reflete o novo custo e nenhum dado guardado é alterado.

---

### User Story 3 - Manter a taxa de overhead da loja (Priority: P1)

O responsável financeiro quer definir quanto de custos indiretos (aluguel, administração, energia geral) cada hora de mão de obra direta carrega, numa taxa única da loja com vigência por data, mantendo o histórico.

**Why this priority**: o overhead é componente mínimo do custo (§5.12) e sem política a estimativa fica incompleta.

**Independent Test**: registrar uma taxa vigente, conferir que ela é usada na próxima estimativa, registrar uma taxa futura e conferir que a atual continua valendo até a data de início da nova, que o histórico guarda as duas e que custos padrão já fixados não mudam.

**Acceptance Scenarios**:

1. **Given** uma loja sem taxa de overhead vigente hoje, **When** o gestor pede uma estimativa, **Then** a estimativa é marcada como incompleta por falta de taxa de overhead.
2. **Given** uma loja, **When** o responsável registra a taxa de R$ 12,000000/h a partir de hoje, **Then** uma variante com 30 minutos de mão de obra direta por unidade recebe overhead de R$ 6,000000, e a inclusão é registrada com autor e instante.
3. **Given** uma taxa de overhead zero, **When** uma estimativa é feita, **Then** o overhead é zero explícito e a estimativa não é incompleta por isso.
4. **Given** uma taxa vigente e uma nova taxa com início no futuro, **When** o histórico é consultado, **Then** as duas aparecem ordenadas por início, a atual continua valendo até o dia anterior ao início da nova, e nenhuma é alterada.
5. **Given** uma taxa com início no futuro, **When** o responsável a cancela antes de começar a valer, **Then** ela fica no histórico como cancelada e deixa de valer; uma taxa vigente ou passada não pode ser cancelada.

---

### User Story 4 - Fixar o custo padrão e consultar o histórico (Priority: P1)

O gestor quer congelar a estimativa atual de uma variante como custo padrão, para usá-la como referência estável (por exemplo, para comparar com o custo real das ordens de produção depois), e consultar os padrões anteriores com a composição exata de cada um.

**Why this priority**: o custo padrão é a referência que os Ciclos 20 a 22 comparam com o real; precisa ser imutável e auditável.

**Independent Test**: fixar o padrão de uma variante, alterar o custo médio de um material e registrar nova taxa de overhead, e conferir que o padrão fixado continua idêntico, com a versão da ficha, as taxas, os custos unitários e o resultado que usou.

**Acceptance Scenarios**:

1. **Given** uma estimativa completa de uma variante, **When** o gestor fixa o custo padrão, **Then** é gravado um snapshot com a versão da ficha, cada custo unitário, cada taxa, a taxa de overhead, a composição e o total, com autor e instante, e ele passa a ser o padrão vigente da variante.
2. **Given** um padrão vigente, **When** o gestor fixa outro, **Then** o novo passa a ser o vigente e o anterior continua no histórico, sem alteração.
3. **Given** um padrão fixado, **When** custos médios, taxas, taxa de overhead ou versão da ficha mudam depois, **Then** o padrão fixado não muda.
4. **Given** um pedido de fixação repetido com a mesma chave de idempotência, **When** é processado, **Then** devolve o padrão originalmente fixado sem criar outro.
5. **Given** fixações simultâneas para a mesma variante, **When** terminam, **Then** a variante tem exatamente um padrão vigente e o histórico é coerente com alguma ordem serial.
6. **Given** uma estimativa incompleta, **When** o gestor tenta fixar o padrão, **Then** a fixação é recusada com o conflito de estimativa incompleta, nada é gravado, e as pendências aparecem na consulta de custo da variante.
7. **Given** o padrão vigente de uma variante cuja versão vigente da ficha mudou depois da fixação, **When** o padrão é consultado, **Then** a resposta indica que ele foi calculado sobre uma versão que não é mais a vigente.

---

### User Story 5 - Consultar custo por variante e resumo por produto com margem (Priority: P2)

O dono da loja quer ver, para o produto "Camiseta básica", o custo de cada variante (estimado e padrão), o menor e o maior custo entre as variantes e a margem estimada de cada variante contra o preço vigente, para saber se algum tamanho está dando prejuízo.

**Why this priority**: entrega a visão de negócio do ciclo, mas depende das histórias anteriores.

**Independent Test**: com um produto com três variantes (uma com estimativa completa, uma incompleta e uma sem ficha) e preços definidos, pedir o resumo e conferir custos, menor/maior, margens e indicações de incompleto ou sem ficha.

**Acceptance Scenarios**:

1. **Given** uma variante com preço vigente R$ 79,90 e custo estimado R$ 39,950000, **When** o resumo é consultado, **Then** a margem estimada é R$ 39,95 e 50,00% do preço.
2. **Given** um produto com variantes, **When** o resumo é consultado, **Then** mostra o menor e o maior custo estimado e o menor e o maior custo padrão entre as variantes com custo completo, indicando quantas variantes ficaram de fora por estarem incompletas ou sem ficha.
3. **Given** uma variante sem preço vigente, **When** o resumo é consultado, **Then** a margem aparece como indisponível, não como zero.
4. **Given** uma variante cuja estimativa está incompleta, **When** o resumo é consultado, **Then** a margem estimada aparece como indisponível e a variante é marcada como incompleta.
5. **Given** um usuário sem `costing.read` (por exemplo `inventory_manager`, que tem `inventory.costs.read`), **When** consulta estimativa, padrão, histórico, taxa de overhead ou resumo, **Then** o acesso é negado.

---

### Edge Cases

- Variante sem versão vigente (só rascunho, só obsoleta ou nenhuma): a estimativa responde explicitamente "sem versão vigente"; não é possível fixar padrão; no resumo a variante aparece como sem ficha.
- Variante arquivada (ADR-004): continua com estimativa, padrão e histórico consultáveis; fixar novo padrão segue FR-020.
- Material da ficha com saldo zero e custo médio anterior mantido (ADR-018): o custo médio mantido é usado; o material não é tratado como sem custo.
- Material, centro ou máquina inativo depois da aprovação da versão vigente: a estimativa usa o custo/taxa existente normalmente (a versão aprovada continua vigente, ADR-021).
- Operação sem máquina: só mão de obra; nenhuma pendência de taxa de máquina.
- Taxa com valor zero (ADR-019): é zero explícito, não pendência.
- Taxa futura já cadastrada (mão de obra, máquina ou overhead): não vale antes da data de início; a taxa usada é a vigente na data da estimativa.
- Operação só com tempo de preparação (tempo por unidade zero, ADR-021): não gera custo de mão de obra, máquina nem horas de overhead na estimativa; não é pendência.
- Inclusão de taxa de overhead com início anterior ou igual ao da última taxa não cancelada, ou anterior à data atual quando já existe taxa: recusada (mesma regra do ADR-019).
- Preço vigente zero: margem em valor é negativa do custo; margem percentual é indisponível (divisão por zero).
- Custo maior que o preço: margem negativa, mostrada como tal.
- Recurso de outra loja (variante, produto, padrão): resposta idêntica à de inexistente.
- Repetição da fixação com a mesma chave e dados diferentes: conflito, sem novo padrão.
- Produto com muitas variantes: o resumo cobre todas as variantes do produto até o limite de FR-026.

## Requirements *(mandatory)*

### Functional Requirements

**Decisão (P1-90)**

- **FR-001**: Deve existir um registro de decisão (ADR) de Costing que cubra cada item do aceite de P1-90 e as decisões deste spec, e o plano da Parte 1, a arquitetura (§5.12) e os ADRs de escopo industrial (ADR-017) e de autorização (ADR-003) devem ser atualizados para referenciá-lo.
- **FR-002**: O ADR define três custos distintos: **estimado** (calculado sob demanda a partir dos dados vigentes, não guardado), **padrão** (uma estimativa congelada como snapshot imutável e escolhida como referência) e **real** (apurado a partir de ordens de produção, nos Ciclos 20 a 22).

**Cálculo do custo estimado (P1-91)**

- **FR-003**: A estimativa é sempre do custo de **uma unidade** da variante e usa a versão **vigente** (aprovada) da ficha técnica e do roteiro da variante, obtida por porta do Product Engineering.
- **FR-004**: Componentes: **materiais diretos** (itens `direct_material`), **embalagem** (itens `packaging`), **mão de obra**, **máquinas** e **overhead**. Embalagem de expedição não entra.
- **FR-005**: Cada item da ficha custa `necessidade bruta na unidade-base × custo médio vigente do material`, em que necessidade bruta = quantidade-base × (1 + perda planejada/100) (ADR-021). O custo médio vem do Inventory por porta, na unidade-base do material (ADR-018).
- **FR-006**: Cada operação custa mão de obra = `tempo da operação em horas × taxa de mão de obra vigente do centro de trabalho` e, quando tem máquina, máquina = `tempo da operação em horas × taxa de máquina vigente da máquina`. As taxas são as vigentes na data da estimativa (data atual em UTC), obtidas do Resources por porta. O tempo da operação é **somente o tempo por unidade** (minutos ÷ 60); o tempo de preparação por lote é ignorado na estimativa e no padrão e aparece na linha apenas como informação, sem custo (fica para o custo real, Ciclo 22).
- **FR-007**: O overhead é `horas de mão de obra direta da unidade × taxa de overhead vigente da loja` (BRL por hora), em que horas de mão de obra direta = soma dos tempos por unidade de todas as operações ÷ 60. A base é tempo de mão de obra, nunca custo de máquina (depreciação, energia e manutenção já estão na taxa de máquina, ADR-019); o ADR orienta que a taxa de overhead não inclua esses custos das máquinas cadastradas.
- **FR-008**: Cada linha da composição informa sua origem: para material, o material, a quantidade-base, a perda planejada, a necessidade bruta, o custo médio usado e a unidade-base; para operação, a sequência, o centro, a máquina, os tempos, a taxa de mão de obra e a taxa de máquina usadas com a data de início da vigência de cada uma; para overhead, as horas de mão de obra direta (base), a taxa de overhead usada e a data de início da sua vigência.
- **FR-009**: Falta de custo médio de material, falta de taxa vigente de mão de obra ou de máquina, ou falta de taxa de overhead vigente marcam a estimativa como **incompleta**. A estimativa incompleta lista cada pendência (tipo e referência), mostra os valores que puderam ser calculados e nunca soma a parte faltante como zero; os totais afetados ficam indisponíveis. Zero explícito (custo ou taxa zero) não é pendência, e uma operação com tempo por unidade zero não exige taxa de mão de obra nem de máquina (custo zero, sem pendência).
- **FR-010**: Valores monetários usam decimal exato, nunca ponto flutuante, em BRL. Custos unitários de linha, totais por componente e total geral por unidade usam 6 casas decimais com arredondamento metade-para-o-par (ADR-018), arredondando cada linha uma vez e somando as linhas arredondadas, de forma determinística. Margens em valor usam 2 casas e margens percentuais usam 2 casas, com o mesmo arredondamento.
- **FR-011**: A estimativa de uma variante sem versão vigente responde explicitamente que não há versão vigente, sem custo.

**Política de overhead e snapshots (P1-92)**

- **FR-012**: A política de overhead da loja é uma taxa em BRL por hora de mão de obra direta, decimal exato não negativo com até 6 casas e no máximo 999.999.999,999999, sem arredondamento (mesma precisão das taxas do ADR-019), com **vigência por data**: cada taxa tem só a data de início (data civil entre 2000-01-01 e 9999-12-31); o fim é derivado (vale até o dia anterior ao início da próxima taxa não cancelada); uma taxa nova precisa começar depois do início da última não cancelada e, se já existe taxa não cancelada, não antes da data atual em UTC; a primeira pode começar em qualquer data válida. Taxas nunca são editadas nem apagadas. Uma taxa com início posterior à data atual pode ser cancelada (idempotente, com autor e instante); vigente ou passada, não. A taxa vigente numa data é a não cancelada de maior início ≤ data; sem ela, a resposta diz que não há taxa vigente, nunca zero implícito. O histórico é ordenado por início e inclui as canceladas. A inclusão exige `Idempotency-Key` (UUID) única por loja; inclusões simultâneas da mesma loja são serializadas.
- **FR-013**: Um custo padrão é um snapshot que guarda: variante, versão da ficha usada (identificador e número), cada linha da composição com seus dados de origem (FR-008), a taxa de overhead usada (identificador, valor e início), os totais por componente, o total geral, a data de referência das taxas, autor e instante. O snapshot nunca é reescrito por mudanças posteriores em custos médios, taxas, taxa de overhead, ficha ou preço, nem por operação direta no armazenamento.
- **FR-014**: O armazenamento impede referência a variante, versão da ficha, material, centro, máquina ou taxa de overhead de outra loja e impede remover uma referência usada por um snapshot.

**Casos de uso (P1-93)**

- **FR-015**: O gestor pode pedir a estimativa de uma variante a qualquer momento; a estimativa não grava nada.
- **FR-016**: O gestor pode fixar o custo padrão de uma variante a partir da estimativa calculada no momento da fixação (o backend recalcula; o cliente não envia valores). O novo padrão passa a ser o vigente da variante e o anterior deixa de ser vigente sem ser alterado.
- **FR-017**: A fixação exige `Idempotency-Key` (UUID) única por loja: mesma chave e mesma variante devolvem o padrão originalmente fixado, sem novo padrão nem auditoria; chave reutilizada para outra variante responde conflito.
- **FR-018**: Fixações simultâneas da mesma variante são serializadas: a variante termina com exatamente um padrão vigente, garantido também pelo armazenamento.
- **FR-019**: Fixar o padrão a partir de estimativa **incompleta** ou de variante sem versão vigente é recusado com conflito cujo código identifica o motivo (estimativa incompleta ou sem versão vigente), sem gravar nada; as pendências da estimativa incompleta são consultadas na consulta de custo da variante (FR-022).
- **FR-020**: Fixar o padrão de variante arquivada é recusado; os padrões existentes continuam consultáveis.
- **FR-021**: O histórico de padrões de uma variante é consultável, ordenado do mais recente para o mais antigo, paginado (`limit` padrão 25, máximo 100; `offset` máximo 10.000), e cada padrão é consultável com a composição completa. A resposta indica se a versão da ficha usada ainda é a vigente da variante.

**Consultas por variante e por produto (P1-94)**

- **FR-022**: A consulta de custo de uma variante devolve a estimativa atual (FR-003 a FR-011), o padrão vigente (se houver) e o preço vigente com as margens.
- **FR-023**: A margem estimada de uma variante é calculada contra o preço vigente do Pricing (ADR-005), obtido por porta: margem em valor = preço − custo; margem percentual = (preço − custo) / preço × 100. É calculada para o custo estimado (quando completo) e para o padrão vigente (quando houver). Sem preço vigente, com estimativa incompleta ou com preço zero (só a percentual), a margem é indisponível (`null`), nunca zero. Margem negativa é apresentada como negativa.
- **FR-024**: O resumo por produto lista cada variante do produto (via porta do Catalog) com custo estimado, padrão vigente, preço e margens, e mostra o menor e o maior custo estimado completo e o menor e o maior custo padrão vigente entre as variantes, com a contagem de variantes incompletas, sem ficha vigente e sem padrão.
- **FR-025**: Nenhuma resposta de Costing devolve custo médio de material ou taxa fora das rotas de Costing com permissão de custo; as respostas existentes de Catalog, Pricing, Inventory, Resources e Product Engineering não mudam.

**Autorização, auditoria e contrato**

- **FR-026**: O resumo por produto cobre no máximo 100 variantes por produto; produtos com mais variantes respondem as primeiras 100 por ordem de criação e indicam que o resultado foi truncado.
- **FR-027**: Ler e alterar custos exige permissões próprias de Costing, atribuídas no código: `costing.read` (consultar estimativa, padrão, histórico, taxa de overhead e resumo com margem) e `costing.manage` (fixar padrão, incluir e cancelar taxa de overhead; exige também `costing.read`). `owner`, `administrator` e `production_manager` recebem ambas; `auditor` recebe só `costing.read`; nenhum outro papel recebe. `inventory.costs.read`, `resources.*`, `engineering.*` e `catalog.*` não autorizam rotas de Costing. Como as rotas de Costing mostram custos médios de materiais e taxas de mão de obra e de máquina, todo papel com `costing.read` também tem `inventory.costs.read` e `resources.read` (ADR-018, ADR-019); essa invariante é protegida por teste.
- **FR-028**: Toda operação usa a loja autorizada pela sessão; `tenant_id` enviado pelo cliente é ignorado e recurso de outra loja responde como inexistente (`404`).
- **FR-029**: Incluir e cancelar taxa de overhead e fixar custo padrão geram evento de auditoria na mesma transação, com autor, loja, ação, tipo e identificador; repetições idempotentes não auditam.
- **FR-030**: As APIs ficam sob `/api/v1/admin`, documentadas em OpenAPI, com testes HTTP, teste de integração HTTP + PostgreSQL e matriz cross-tenant; não há rota pública, e um teste arquitetural impede montar rotas de custo fora do prefixo administrativo.

### Key Entities *(include if feature involves data)*

- **Taxa de overhead**: pertence a uma loja; valor em BRL por hora de mão de obra direta, data de início, situação (ativa ou cancelada), autor e instante de criação e de cancelamento, chave de idempotência; nunca editada nem apagada.
- **Estimativa de custo** (não persistida): variante, versão vigente usada, data de referência, linhas de material/embalagem, linhas de operação (mão de obra e máquina), linha de overhead, totais por componente, total geral, indicação de completa/incompleta e pendências.
- **Custo padrão (snapshot)**: pertence a uma variante da loja; cópia imutável de uma estimativa completa com todas as origens; indica se é o vigente da variante; autor, instante e chave de idempotência.
- **Referências externas** (somente leitura, por portas): variante e produto (Catalog), versão vigente com itens e operações (Product Engineering), custo médio de material (Inventory), taxas vigentes de centro e máquina (Resources), preço vigente (Pricing).

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: Para uma variante com ficha de 10 itens e 5 operações, a estimativa confere em todas as 6 casas decimais com um cálculo manual feito pelas regras do ADR, em 100% dos casos de teste.
- **SC-002**: Em 100% dos testes, nenhuma pendência (custo ou taxa ausente) é somada como zero; toda estimativa com pendência é marcada como incompleta.
- **SC-003**: Em 100% dos testes, um custo padrão fixado continua idêntico depois de mudanças em custos médios, taxas, taxa de overhead, ficha e preço.
- **SC-004**: Sob fixações simultâneas da mesma variante, cada variante termina com exatamente um padrão vigente.
- **SC-005**: Em 100% dos endpoints novos, a matriz cross-tenant mostra que recursos de outra loja respondem igual a inexistentes; usuários sem permissão de custo não veem nenhum valor de custo.
- **SC-006**: O dono da loja identifica, em uma única consulta por produto, a variante de menor e de maior custo e as variantes com margem negativa.
- **SC-007**: Todos os gates do CI do projeto passam e as respostas e contratos existentes não mudam.

## Assumptions

- O custo estimado não é persistido; só o padrão é guardado (P1-92 menciona snapshots do padrão e, no Ciclo 22, do real).
- A data de referência das taxas é a data atual em UTC (ADR-019); não há estimativa para data passada ou futura, porque o custo médio do Inventory só existe para o momento atual.
- A estimativa usa só a versão vigente; estimar rascunho ou versão obsoleta fica fora deste ciclo.
- A perda planejada entra no custo pela necessidade bruta (ADR-021). Refugo e retrabalho reais são do custo real (Ciclos 21 e 22).
- Preço vigente é o preço único por variante do Pricing (ADR-005), em BRL; não há conversão de moeda.
- Margem é calculada sobre o preço (margem), não sobre o custo (markup); markup fica fora (§5.13).
- O overhead é uma taxa por loja, não por produto ou centro, neste ciclo.
- O tempo de preparação por lote não entra no estimado nem no padrão (decisão do clarify); comparar com o real (Ciclo 22) precisará considerar essa diferença.
