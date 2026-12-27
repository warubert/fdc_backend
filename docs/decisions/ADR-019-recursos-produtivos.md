# ADR-019: Recursos produtivos e taxas com vigência

## Status

**Substituído pelo [ADR-027](ADR-027-simplificacao-do-modelo.md) em 26/12/2026.** O escopo descrito aqui foi removido do sistema; o texto abaixo fica como histórico.

Accepted. Complementa o [ADR-003](ADR-003-autorizacao-equipe-auditoria.md) com
as permissões `resources.read`, `resources.manage`, `resources.employees.read` e
`resources.employees.manage` e o papel `production_manager`, e decide os papéis
de Resources deixados em aberto pelo
[ADR-017](ADR-017-escopo-industrial-parte-1.md). Faz parte do escopo industrial
da Parte 1 (Ciclo 17, P1-81 a P1-84).
A política de overhead que exclui depreciação, energia e manutenção das
máquinas cadastradas foi definida pelo [ADR-022](ADR-022-custeio.md)
(Ciclo 19): taxa por loja em BRL por hora de mão de obra direta.

## Contexto

O ADR-017 define o contexto **Resources** (arquitetura §5.10) como dono de
colaboradores, funções, centros de trabalho, máquinas e suas taxas com
vigência. Os ciclos seguintes dependem desses cadastros: o roteiro da ficha
técnica (Ciclo 18) referencia centro de trabalho e máquina; o custo estimado
(Ciclo 19) usa as taxas vigentes; os apontamentos de produção (Ciclo 21)
guardam a taxa vigente na data do trabalho. Este ciclo só cadastra recursos e
taxas: não registra utilização, não calcula custo de produto, não define
overhead e não agenda capacidade.

As decisões de produto vêm da sessão de clarificação de 2026-12-15
(`specs/002-productive-resources/spec.md`); as decisões técnicas, do
`research.md` (R1 a R12) e do `decisoes-autonomas.md` da mesma pasta.

## Decisões

### Conceitos e dados

- **Centro de trabalho**: setor ou etapa da fábrica onde operações acontecem
  (por exemplo corte, costura, acabamento). Guarda nome (1–100 caracteres),
  código (1–30 caracteres, sem espaços nas pontas e sem caracteres de
  controle), descrição opcional (até 500 caracteres) e estado. Só o código é
  único na loja, sem distinção de maiúsculas e minúsculas; o nome não precisa
  ser único.
- **Máquina**: equipamento produtivo de um centro de trabalho. Guarda nome,
  código (mesma regra e unicidade própria das máquinas), centro de trabalho
  obrigatório, ativo e da mesma loja, e estado. Pode mudar de centro para outro
  centro ativo; suas taxas não mudam.
- **Função**: papel produtivo de um colaborador (por exemplo costureira,
  cortador). Guarda nome (1–100 caracteres, único na loja sem distinção de
  maiúsculas e minúsculas) e estado.
- **Colaborador**: pessoa que trabalha na produção, com ou sem usuário do
  sistema; o colaborador **não exige** usuário nem login. Guarda somente nome
  (1–200 caracteres), função ativa da loja e matrícula interna opcional (mesma
  regra do código; única na loja quando informada; vazia significa ausente).
  Não guarda CPF, contato, endereço, data de nascimento nem remuneração.
  Vincular colaborador a um usuário administrativo fica fora deste ciclo.
- Todos os recursos são `active` ou `inactive`. Não há exclusão física: inativar
  mantém o recurso consultável, com o histórico de taxas. Inativar ou reativar
  um recurso já nesse estado não altera nada nem gera auditoria.
- Recurso inativo não pode ser referenciado em novas criações ou trocas
  (máquina em centro inativo, colaborador em função inativa) e não recebe taxa
  nova. Corrigir outros dados de uma máquina ou de um colaborador cuja
  referência atual ficou inativa continua permitido.
- Inativar um centro não altera suas máquinas; inativar uma função não altera
  seus colaboradores.

### Taxas

- **Taxa de mão de obra**: valor em BRL por hora **por centro de trabalho**.
  É a taxa que o custo estimado (Ciclo 19) e os apontamentos (Ciclo 21) usarão.
  Não há taxa por função nem por colaborador, e o sistema não guarda
  remuneração individual.
- **Taxa de máquina**: valor em BRL por hora por máquina, composto por
  depreciação, energia e manutenção, todos obrigatórios. A taxa total é a soma
  exata dos três componentes, calculada no backend e protegida por constraint;
  o cliente nunca informa o total.
- **Unidade e precisão**: a unidade de tempo é a hora. Valores são decimais
  exatos (`NUMERIC(15,6)`), não negativos, com até 6 casas decimais e no máximo
  999.999.999,999999. Não há arredondamento: valor com mais casas é recusado.
  Zero é um valor válido e explícito, diferente de "sem taxa vigente". O
  arredondamento a centavos só acontece no cálculo de valores dos Ciclos 19 e
  21 (ADR-018).
- **Vigência**: cada taxa tem só a data de início (`effective_from`, data civil
  `AAAA-MM-DD` entre 2000-01-01 e 9999-12-31, sem fuso). O fim é derivado: a
  taxa vale até o dia anterior ao início da próxima taxa não cancelada do mesmo
  tipo e recurso; a última vale sem fim. Assim não há sobreposição por
  construção.
- **Inclusão**: uma taxa nova precisa começar depois do início da última taxa
  não cancelada do recurso. Se o recurso já tem taxa não cancelada, o início
  também não pode ser anterior à data atual em UTC, para não encurtar
  retroativamente uma taxa que já valeu. A primeira taxa pode começar em
  qualquer data válida, inclusive passada.
- **Imutabilidade**: taxas nunca são editadas nem apagadas. Incluir uma taxa
  não altera a anterior. Gatilhos no banco recusam alteração de valor, data,
  recurso ou chave de idempotência, recusam desfazer um cancelamento e recusam
  exclusão direta (a remoção do tenant inteiro continua apagando em cascata).
- **Cancelamento**: uma taxa cujo início é posterior à data atual em UTC pode
  ser cancelada por quem pode registrar taxas. O cancelamento guarda autor e
  instante, é idempotente e auditado; a taxa continua no histórico como
  `cancelled` e deixa de valer e de contar nas regras de inclusão. Taxa vigente
  ou passada não pode ser cancelada; corrige-se com uma taxa nova a partir de
  data posterior.
- **Consulta**: a taxa vigente numa data é a taxa não cancelada de maior início
  menor ou igual à data; sem ela, a resposta diz explicitamente que não há taxa
  vigente (`rate: null`), nunca zero implícito. O histórico é ordenado por
  início e inclui as canceladas.
- **Idempotência**: a inclusão exige o cabeçalho `Idempotency-Key` (UUID),
  único por loja e tipo de taxa. Repetir com a mesma chave e os mesmos dados
  devolve a taxa original sem nova taxa nem auditoria; com dados diferentes,
  conflito `idempotency_key_reused`. A chave é verificada antes das regras de
  vigência.
- **Concorrência**: a inclusão trava a linha do centro ou da máquina com
  `SELECT ... FOR UPDATE` antes de ler as taxas, e um índice único parcial
  (recurso, início) entre as taxas não canceladas protege o banco. Inclusões
  simultâneas terminam como numa ordem serial.
- "Data atual" é sempre a data em UTC; a loja não tem fuso próprio neste ciclo.

### Custo de máquina e overhead

- Os componentes do custo de máquina são exatamente depreciação, energia e
  manutenção. Não há componente "outros".
- **Depreciação, energia e manutenção atribuídas a uma máquina não podem ser
  incluídas também no overhead do Ciclo 19.** A política de overhead do Costing
  (P1-90) precisa excluir esses custos da sua base para não contá-los duas
  vezes.

### Permissões e papéis

- Permissões novas: `resources.read` (ler centros, máquinas e funções),
  `resources.manage` (alterar centros, máquinas e funções e, com a permissão de
  custo, registrar e cancelar taxas), `resources.employees.read` (ler
  colaboradores) e `resources.employees.manage` (alterar colaboradores).
- Dados de colaboradores só com as permissões próprias: `resources.read` e
  `resources.manage` nunca autorizam ler ou alterar colaboradores.
- Valores de taxa (histórico, taxa vigente e composição) exigem
  `resources.read` **e** `inventory.costs.read`; registrar e cancelar taxa
  exigem `resources.manage` **e** `inventory.costs.read`. Respostas de centros,
  máquinas e funções nunca trazem valores de taxa.
- `owner` e `administrator` recebem as quatro permissões. O papel novo
  `production_manager` recebe as quatro, `inventory.costs.read` e
  `notifications.read` (como os demais papéis operacionais). `auditor` recebe só
  `resources.read`. Nenhum outro papel recebe permissões de Resources.
- `production_manager` pode ser atribuído por convite e por troca de papel, como
  os demais papéis exceto `owner`.
- Como no ADR-003, papéis e permissões são definidos no código. Toda operação
  usa a loja autorizada pela sessão; `tenant_id` do cliente é ignorado e recurso
  de outra loja responde como inexistente (`404`). Não há rota pública.

### Auditoria

- Criações, alterações, mudanças de estado, inclusões e cancelamentos de taxa
  geram eventos na trilha de auditoria, na mesma transação, pelo adapter
  `record_audit_event_on_connection` do Identity: ações
  `resources.work_center.*`, `resources.machine.*`, `resources.job_function.*`
  e `resources.employee.*` (`created`, `updated`, `status_changed`),
  `resources.labor_rate.*` e `resources.machine_rate.*` (`created`,
  `cancelled`), com os tipos de entidade `work_center`, `machine`,
  `job_function`, `employee`, `labor_rate` e `machine_rate`.
- O evento guarda autor, loja, ação, tipo, identificador e instante. Não guarda
  nome nem matrícula de colaborador; logs e mensagens de erro também não.

### Fora do escopo

Turnos, calendários, disponibilidade e capacidade finita (ADR-017);
apontamentos de utilização (Ciclo 21); overhead e custo de produto (Ciclo 19);
remuneração individual; vínculo entre colaborador e usuário; exclusão física e
anonimização de colaboradores (se necessária, terá decisão própria, como a
anonimização de clientes no ADR-009).

## Consequências

- Os Ciclos 18, 19 e 21 leem centros, máquinas e taxas vigentes por portas do
  Resources, sem acessar suas tabelas.
- Custos e apontamentos passados continuam explicáveis porque nenhuma taxa é
  reescrita.
- Um usuário com `resources.read` sem `inventory.costs.read` vê os cadastros mas
  nenhum valor de taxa; nenhum papel atual tem essa combinação, mas a regra está
  na tabela de permissões por operação.
- A remoção de um colaborador por exigência de privacidade ainda não é
  suportada; os dados guardados são mínimos para reduzir esse risco.

## Alternativas consideradas

- **Taxa de mão de obra por função ou por colaborador**: rejeitada no clarify;
  exigiria guardar remuneração individual. A taxa por centro basta ao custo
  estimado e aos apontamentos.
- **Permissões só `resources.read`/`resources.manage`, sem permissões de
  colaborador**: rejeitada; dados pessoais exigem permissão própria (§5.10).
- **Reaproveitar permissões de Materials ou Inventory**: rejeitada; mistura
  capacidades de contextos diferentes.
- **Guardar CPF, contato ou salário do colaborador**: rejeitada; não há uso no
  escopo e aumenta o risco de dados pessoais.
- **Editar ou excluir taxa com erro**: rejeitada; o cancelamento antes da
  vigência e a taxa nova preservam o histórico.
- **Vigência com intervalos `daterange` e `EXCLUDE USING gist`**: rejeitada;
  exigiria editar o fim da taxa anterior e a extensão `btree_gist`.
- **Reajuste retroativo livre**: rejeitado; mudaria a taxa de datas já
  passadas.
- **Taxa por minuto ou com 2 casas decimais**: rejeitadas; perdem legibilidade
  ou forçam arredondamento antes do cálculo.
- **Componente "outros" no custo de máquina**: rejeitado; abriria espaço para
  dupla contagem com overhead.
- **Dependência `chrono`/`time` para datas**: rejeitada; um tipo de data civil
  próprio com coluna `DATE` basta.
- **Data atual no fuso de São Paulo ou enviada pelo cliente**: rejeitadas; o
  projeto usa UTC e o cliente não decide regras de vigência.
- **Inativar máquinas em cascata ao inativar o centro**: rejeitado; efeito não
  pedido, igual à regra de função com colaboradores.
