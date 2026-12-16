# Feature Specification: Recursos produtivos

**Feature Branch**: `feat/parte-1-ciclo-17-recursos-produtivos`

**Created**: 2026-12-15

**Status**: Draft

**Input**: User description: "Implementar o Ciclo 17 da Parte 1 (P1-81 a P1-84): registrar a decisão de Resources e permitir que o Admin mantenha colaboradores, funções, centros de trabalho e máquinas, com taxas de mão de obra e de máquina com vigência e histórico, acesso restrito a dados de colaboradores e APIs administrativas documentadas."

## Contexto

O Ciclo 16 deu valor ao estoque e registrou no ADR-017 que o contexto Resources (arquitetura §5.10) é dono de colaboradores, funções, centros de trabalho, máquinas e suas taxas com vigência. Os ciclos seguintes dependem desses cadastros: o roteiro da ficha técnica (Ciclo 18) referencia centro de trabalho e máquina; o custo estimado (Ciclo 19) usa as taxas vigentes; os apontamentos de produção (Ciclo 21) guardam a taxa vigente na data do trabalho. Este ciclo só cadastra recursos e taxas: não registra utilização, não calcula custo de produto, não define overhead e não agenda capacidade (capacidade finita está fora da Parte 1 pelo ADR-017).

## Clarifications

### Session 2026-12-15

- Q: A que se vincula a taxa de mão de obra (R$/hora)? → A: Ao centro de trabalho. Cada centro tem sua taxa de mão de obra com vigência; custo estimado e apontamentos usam a taxa do centro. Não há taxa por função nem por colaborador, e o sistema não guarda remuneração individual.
- Q: Quais permissões e papéis criar? → A: Quatro permissões novas: `resources.read`, `resources.manage`, `resources.employees.read` e `resources.employees.manage`. Novo papel `production_manager` recebe as quatro e `inventory.costs.read` (para ver e registrar taxas). `owner` e `administrator` recebem as quatro. `auditor` recebe só `resources.read`, sem dados de colaboradores.
- Q: Quais dados pessoais o colaborador guarda? → A: Nome, função e matrícula interna opcional (única na loja). Sem CPF, contato, endereço ou salário.
- Q: Como corrigir uma taxa registrada com erro? → A: Uma taxa cuja vigência ainda não começou pode ser cancelada; o cancelamento é auditado e a taxa continua no histórico como cancelada. Taxa vigente ou passada nunca muda; corrige-se com uma taxa nova a partir de data posterior.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Registrar a decisão de Resources (Priority: P1)

O responsável pelo produto quer uma decisão registrada que diga o que é colaborador, função, centro de trabalho e máquina, como são as taxas de mão de obra e de máquina, como o custo de máquina é composto sem contar duas vezes o que será overhead, e quem pode ver e alterar cada coisa, inclusive os dados de colaboradores.

**Why this priority**: os cadastros, as taxas e as permissões dependem dessas regras; os ciclos 18, 19 e 21 também.

**Independent Test**: ler o registro de decisão e confirmar que ele responde a cada item do aceite de P1-81 e que o plano da Parte 1 e o ADR de autorização ficaram coerentes com ele.

**Acceptance Scenarios**:

1. **Given** o registro de decisão, **When** é revisado, **Then** define colaborador com dados pessoais mínimos e sem exigir usuário do sistema, função, centro de trabalho, máquina, unidade de tempo e vigência das taxas, componentes do custo de máquina e as permissões, inclusive o acesso restrito a dados de colaboradores.
2. **Given** o registro de decisão, **When** é revisado, **Then** declara que depreciação, energia e manutenção atribuídas a uma máquina não podem ser incluídas também no overhead do Ciclo 19.

---

### User Story 2 - Manter centros de trabalho e máquinas (Priority: P1)

O gestor de produção quer cadastrar os centros de trabalho da fábrica (por exemplo, corte, costura, acabamento) e as máquinas de cada centro, corrigir seus dados e inativá-los quando saírem de uso, sem perder o histórico.

**Why this priority**: o roteiro do Ciclo 18 referencia centro de trabalho e máquina; sem eles não há roteiro.

**Independent Test**: criar um centro de trabalho, criar uma máquina nele, editar ambos, inativar a máquina e conferir que ela continua consultável, aparece como inativa e não pode ser criada outra com o mesmo código na loja.

**Acceptance Scenarios**:

1. **Given** uma loja sem centros de trabalho, **When** o gestor cria o centro "Costura" com código `COST`, **Then** o centro fica ativo e aparece na listagem.
2. **Given** o centro `COST`, **When** o gestor cria a máquina "Reta industrial 01" com código `RETA-01` nesse centro, **Then** a máquina fica ativa, vinculada ao centro.
3. **Given** um centro com código `COST`, **When** o gestor tenta criar outro centro com código `cost`, **Then** a criação é recusada por código duplicado.
4. **Given** uma máquina ativa, **When** o gestor a inativa, **Then** ela continua consultável, aparece como inativa e pode ser reativada depois.
5. **Given** um centro inativo, **When** o gestor tenta criar uma máquina nele, **Then** a criação é recusada.

---

### User Story 3 - Manter colaboradores e funções com acesso restrito (Priority: P1)

O gestor quer cadastrar as funções da fábrica (por exemplo, costureira, cortador) e os colaboradores que trabalham na produção, mesmo que não usem o sistema. Os dados pessoais dos colaboradores só podem ser vistos e alterados por quem tem a permissão própria.

**Why this priority**: os apontamentos de mão de obra do Ciclo 21 são por colaborador, e dados pessoais exigem proteção desde o primeiro cadastro.

**Independent Test**: com um usuário `production_manager`, criar uma função e um colaborador nela; com um usuário `auditor` (só leitura de recursos), conferir que não consegue ler nem alterar colaboradores.

**Acceptance Scenarios**:

1. **Given** a função "Costureira", **When** o gestor com permissão de colaboradores cria a colaboradora "Ana Souza" com matrícula `M-001` nessa função, **Then** ela fica ativa, sem precisar de usuário ou login no sistema.
2. **Given** um usuário sem a permissão de colaboradores, **When** tenta listar, ler ou alterar colaboradores, **Then** recebe recusa por falta de permissão e nenhum dado pessoal é revelado.
3. **Given** uma colaboradora ativa, **When** o gestor a inativa, **Then** ela continua consultável para quem tem permissão e aparece como inativa.
4. **Given** uma função com colaboradores, **When** o gestor a inativa, **Then** os colaboradores existentes não mudam, mas a função não pode ser atribuída a novos colaboradores.
5. **Given** uma colaboradora com matrícula `M-001`, **When** o gestor cria outro colaborador com matrícula `m-001`, **Then** a criação é recusada por matrícula duplicada.

---

### User Story 4 - Registrar taxas com vigência e histórico (Priority: P1)

O gestor quer registrar quanto custa a hora de mão de obra e a hora de cada máquina, a partir de uma data, e quer que um reajuste crie uma nova taxa em vez de apagar a anterior, para que custos e apontamentos passados continuem explicáveis.

**Why this priority**: o custo estimado e o custo real dos ciclos 19 e 21 dependem da taxa vigente em cada data.

**Independent Test**: registrar para uma máquina a taxa de R$ 12,00/h a partir de 01/01 e um reajuste para R$ 15,00/h a partir de 01/03 (data futura no momento do registro), e consultar a taxa em 15/02 (R$ 12,00/h) e em 10/03 (R$ 15,00/h); conferir que a primeira taxa continua no histórico sem alteração.

**Acceptance Scenarios**:

1. **Given** uma máquina sem taxa, **When** o gestor registra uma taxa com depreciação R$ 5,00/h, energia R$ 4,00/h e manutenção R$ 3,00/h a partir de 01/01, **Then** a taxa total da máquina vigente a partir de 01/01 é R$ 12,00/h e a composição fica registrada.
2. **Given** a taxa de R$ 12,00/h desde 01/01 e hoje anterior a 01/03, **When** o gestor registra R$ 15,00/h a partir de 01/03, **Then** a consulta da taxa em 15/02 retorna R$ 12,00/h, em 10/03 retorna R$ 15,00/h e o histórico mostra as duas taxas, com a primeira inalterada.
3. **Given** a taxa de R$ 15,00/h a partir de 01/03, **When** o gestor tenta registrar outra taxa para o mesmo recurso a partir de 01/03 ou de uma data anterior a 01/03, **Then** o registro é recusado por sobreposição de vigência, sem alterar as taxas existentes.
4. **Given** um recurso sem taxa vigente em 10/12, **When** o gestor consulta a taxa em 10/12, **Then** a resposta indica explicitamente que não há taxa vigente, sem assumir zero.
5. **Given** uma taxa de mão de obra de R$ 18,50/h do centro "Costura" vigente a partir de 01/02, **When** o gestor consulta a taxa de mão de obra do centro em 01/02, **Then** recebe R$ 18,50/h.
6. **Given** uma taxa de máquina com início em data futura, **When** o gestor a cancela, **Then** ela continua no histórico marcada como cancelada, deixa de valer e a taxa anterior continua vigente; **And** uma taxa já vigente não pode ser cancelada.

---

### User Story 5 - Consultar recursos para os próximos ciclos (Priority: P2)

Quem planeja roteiros e custos quer listar centros de trabalho e máquinas ativos e consultar a taxa vigente numa data, sem precisar ver dados pessoais de colaboradores.

**Why this priority**: os ciclos 18 e 19 consomem essas leituras; elas não precisam de dados pessoais.

**Independent Test**: com um usuário que tem leitura de recursos e leitura de custos, mas não a permissão de colaboradores, listar centros e máquinas e consultar a taxa vigente de uma máquina; conferir que nenhuma resposta traz dado pessoal.

**Acceptance Scenarios**:

1. **Given** centros e máquinas ativos e inativos, **When** o usuário lista filtrando por ativos, **Then** recebe apenas os ativos, com paginação limitada.
2. **Given** um usuário com leitura de recursos sem permissão de custo, **When** consulta máquinas, **Then** vê os cadastros, mas nenhum valor de taxa.

---

### Edge Cases

- Recurso de outra loja: leitura, alteração, inativação, inclusão de taxa e consulta de taxa respondem como recurso inexistente, sem revelar que ele existe.
- Taxa com valor negativo, com mais casas decimais que o permitido ou com componente ausente: recusada sem alterar o recurso.
- Taxa total zero (por exemplo, máquina já depreciada e sem custo de energia ou manutenção): aceita como valor explícito, diferente de "sem taxa vigente".
- Taxa registrada para recurso inativo: recusada; reative o recurso antes.
- Consulta de taxa numa data anterior à primeira vigência: responde "sem taxa vigente".
- Data fora do formato `AAAA-MM-DD`, inexistente no calendário (ex.: 29/02 em ano não bissexto) ou fora da faixa de 01/01/2000 a 31/12/9999: recusada como entrada inválida, em inclusões e consultas.
- Taxa com início no futuro: aceita; até essa data, a taxa anterior continua vigente.
- Reajuste com início anterior à data atual (UTC) num recurso que já tem taxa: recusado, porque mudaria a taxa de datas já passadas.
- Pedidos simultâneos de inclusão de taxa para o mesmo recurso com vigências que se sobrepõem: no máximo um é aceito; o outro é recusado por sobreposição.
- Repetição de uma criação de taxa com a mesma chave de idempotência e os mesmos dados: retorna o resultado original; com dados diferentes, conflito.
- Inativação repetida de um recurso já inativo (ou reativação de um ativo): não altera nada e responde com o estado atual.
- Máquina movida para outro centro de trabalho: permitido somente para centro ativo da mesma loja; as taxas da máquina não mudam.
- Código duplicado com diferença só de maiúsculas/minúsculas ou espaços nas pontas: tratado como o mesmo código.
- Colaborador com função inativa: continua válido; a função só não pode ser atribuída em novas criações ou trocas.
- Exclusão física de recurso ou de taxa: não existe; recursos são inativados e taxas não são apagadas nem editadas.
- Cancelamento de taxa já cancelada: não altera nada e responde com o estado atual. Cancelamento de taxa com início hoje ou no passado: recusado.
- Depois do cancelamento de uma taxa futura, uma nova taxa pode ser registrada a partir da mesma data ou de outra posterior ao início da última taxa não cancelada.
- Usuário com `resources.read` mas sem `resources.employees.read` (ex.: `auditor`): recebe recusa por falta de permissão nas rotas de colaboradores, sem dado pessoal na resposta.

## Requirements *(mandatory)*

### Functional Requirements

**Decisão (P1-81)**

- **FR-001**: Deve existir um registro de decisão de Resources que defina colaborador (dados pessoais mínimos, sem exigir usuário do sistema), função, centro de trabalho e máquina; as taxas de mão de obra e de máquina, com unidade de tempo, precisão, arredondamento e vigência; os componentes do custo de máquina (depreciação, energia e manutenção) e a regra de não contá-los também no overhead; as permissões e papéis, inclusive o acesso restrito a dados de colaboradores; e as alternativas consideradas.
- **FR-002**: O plano da Parte 1 e o registro de decisão de autorização devem ficar coerentes com as permissões e papéis definidos.

**Cadastros (P1-82, P1-83)**

- **FR-003**: O Admin deve criar, listar, consultar, editar, inativar e reativar centros de trabalho, com nome, código único na loja (sem distinção de maiúsculas/minúsculas e sem espaços nas pontas) e descrição opcional. O nome não precisa ser único.
- **FR-004**: O Admin deve criar, listar, consultar, editar, inativar e reativar máquinas, com nome, código único na loja (mesma regra do centro) e centro de trabalho obrigatório, ativo e da mesma loja.
- **FR-005**: O Admin deve criar, listar, consultar, editar, inativar e reativar funções, com nome único na loja sem distinção de maiúsculas/minúsculas.
- **FR-006**: O Admin com a permissão de gestão de colaboradores deve criar, editar, inativar e reativar colaboradores, e quem tem a permissão de leitura de colaboradores deve listá-los e consultá-los. O colaborador guarda somente nome, função ativa da loja e matrícula interna opcional, única na loja quando informada (sem distinção de maiúsculas/minúsculas e sem espaços nas pontas). Não guarda CPF, contato, endereço, data de nascimento nem remuneração. O colaborador não precisa ter usuário do sistema.
- **FR-007**: Recursos não são excluídos fisicamente; inativar mantém o recurso consultável e o histórico de taxas. Recurso inativo não recebe taxa nova nem pode ser referenciado em novos cadastros (máquina em centro inativo, colaborador em função inativa). Inativar ou reativar um recurso já nesse estado não altera nada.

**Taxas (P1-82, P1-83)**

- **FR-008**: O Admin deve registrar taxas de mão de obra em BRL por hora, com data de início de vigência, vinculadas ao centro de trabalho. É a taxa que o custo estimado (Ciclo 19) e os apontamentos (Ciclo 21) usarão. Não há taxa de mão de obra por função nem por colaborador.
- **FR-009**: O Admin deve registrar taxas de máquina em BRL por hora, com data de início de vigência e composição por depreciação, energia e manutenção; a taxa total é a soma dos componentes.
- **FR-010**: Valores de taxa são decimais exatos, não negativos, com no máximo 6 casas decimais, sem arredondamento silencioso: valor com mais casas é recusado.
- **FR-011**: Taxas do mesmo tipo e do mesmo recurso (mão de obra do centro; máquina) não podem ter vigências sobrepostas. Cada taxa não cancelada vale do seu início até o dia anterior ao início da taxa não cancelada seguinte do mesmo tipo e recurso; a última vale sem fim. Uma taxa nova só pode começar depois do início da última taxa não cancelada do mesmo tipo e recurso e, se o recurso já tiver taxa não cancelada, não antes da data atual (UTC), para não encurtar retroativamente o período de uma taxa que já valeu. A primeira taxa de um recurso pode começar em qualquer data, inclusive passada.
- **FR-012**: Taxas são imutáveis: incluir uma taxa nova não edita, apaga nem reescreve a anterior, e não há edição ou exclusão de taxa.
- **FR-012a**: Uma taxa cuja data de início é posterior à data atual (UTC) pode ser cancelada por quem pode registrar taxas. O cancelamento é idempotente, auditado, guarda autor e instante, mantém a taxa no histórico marcada como cancelada e a exclui da consulta de taxa vigente. Taxa vigente ou passada não pode ser cancelada.
- **FR-013**: O Admin deve consultar a taxa vigente de um recurso numa data; sem taxa vigente nessa data, a resposta indica isso explicitamente, sem assumir zero.
- **FR-014**: O Admin deve consultar o histórico de taxas de um recurso, ordenado por início de vigência.
- **FR-015**: A inclusão de taxa usa chave de idempotência: repetir com a mesma chave e os mesmos dados devolve o resultado original sem nova taxa; a mesma chave com dados diferentes é recusada como conflito.
- **FR-016**: Inclusões simultâneas de taxas do mesmo recurso devem terminar com vigências sem sobreposição, iguais às de alguma ordem serial.

**Acesso e contrato (P1-83, P1-84)**

- **FR-017**: Ficam criadas as permissões `resources.read` (ler centros, máquinas e funções), `resources.manage` (alterar centros, máquinas e funções e, com a permissão de custo, registrar e cancelar taxas), `resources.employees.read` (ler colaboradores) e `resources.employees.manage` (alterar colaboradores). Elas são concedidas assim: `owner` e `administrator` recebem as quatro; o novo papel `production_manager` recebe as quatro, `inventory.costs.read` e `notifications.read`; `auditor` recebe só `resources.read`. Nenhum outro papel recebe permissões de Resources. A leitura e a alteração de colaboradores nunca são autorizadas por `resources.read` ou `resources.manage`.
- **FR-018**: Valores de taxa (taxa vigente, histórico e composição) só aparecem para quem tem também a permissão de custo da loja, além da permissão de leitura de recursos; registrar e cancelar taxa exige a permissão de gestão de recursos e a permissão de custo.
- **FR-019**: Toda consulta e mutação fica restrita à loja autorizada pela sessão; recurso de outra loja recebe a mesma resposta de recurso inexistente; `tenant_id` enviado pelo cliente nunca é aceito.
- **FR-020**: Criações, alterações, inativações, reativações, inclusões de taxa e cancelamentos de taxa ficam registrados na trilha de auditoria com autor, loja, ação, tipo e identificador do recurso e instante, sem dados pessoais do colaborador.
- **FR-021**: As listagens têm paginação limitada como as existentes e filtro por estado (ativo/inativo).
- **FR-022**: O contrato das APIs novas fica documentado no padrão das APIs administrativas existentes, versionadas em `/api/v1`, e nenhuma rota pública expõe recursos, taxas ou colaboradores.

### Key Entities

- **Decisão de Resources**: registro das regras de recursos, taxas, custo de máquina e permissões.
- **Centro de trabalho**: setor ou etapa da fábrica onde operações acontecem; nome, código, descrição opcional, estado ativo/inativo.
- **Máquina**: equipamento produtivo pertencente a um centro de trabalho; nome, código, centro, estado.
- **Função**: papel produtivo de um colaborador (ex.: costureira); nome, estado.
- **Colaborador**: pessoa que trabalha na produção, com ou sem usuário do sistema; nome, função, matrícula interna opcional, estado. Dados restritos à permissão de colaboradores.
- **Taxa de mão de obra**: valor em BRL por hora de um centro de trabalho, com início de vigência; imutável; pode estar cancelada (somente se cancelada antes de começar a valer).
- **Taxa de máquina**: valor em BRL por hora de uma máquina, com início de vigência e composição (depreciação, energia, manutenção); imutável; pode estar cancelada nas mesmas condições.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: Para qualquer recurso e data, a consulta de taxa vigente retorna exatamente uma taxa ou "sem taxa vigente" em 100% dos cenários de teste, inclusive nos limites de vigência.
- **SC-002**: Depois de qualquer sequência de reajustes, todas as taxas anteriores continuam consultáveis com os valores originais (0 taxas alteradas ou apagadas).
- **SC-003**: Em inclusões simultâneas de taxas sobrepostas para o mesmo recurso, 100% das execuções do teste concorrente terminam sem sobreposição.
- **SC-004**: Nenhuma resposta a usuário sem a permissão de colaboradores contém dado de colaborador, e nenhuma resposta a usuário sem a permissão de custo contém valor de taxa (verificado em todos os endpoints novos).
- **SC-005**: Tentativas de ler ou alterar recursos ou taxas de outra loja falham sem revelar a existência do recurso em 100% dos casos da matriz entre lojas.
- **SC-006**: O Admin consegue montar a estrutura produtiva de uma loja (centros, máquinas, funções, colaboradores e taxas) apenas pelas APIs administrativas documentadas.

## Assumptions

- A moeda é BRL, como no restante do sistema; não há conversão cambial.
- A unidade de tempo das taxas é a hora; os apontamentos do Ciclo 21 converterão minutos em horas sem arredondar a taxa.
- A vigência é por data civil (dia inteiro), sem hora: o Admin informa a data e as consultas recebem a data explicitamente, sem conversão de fuso. A "data atual" usada nas regras de reajuste (FR-011) e de cancelamento (FR-012a) é a data em UTC.
- Turnos, calendários, disponibilidade e capacidade finita ficam fora deste ciclo (ADR-017).
- Overhead e sua política pertencem ao Ciclo 19 (Costing); este ciclo apenas registra a regra de não dupla contagem.
- Colaborador não é usuário do sistema; vincular colaborador a um usuário administrativo fica fora deste ciclo.
- Não há exclusão física de recursos nem anonimização de colaboradores neste ciclo; se for necessária, será tratada por decisão própria (como a anonimização de clientes no ADR-009).
