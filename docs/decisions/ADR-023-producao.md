# ADR-023: Production — ordens de produção, reservas de materiais e políticas de execução

## Status

**Substituído pelo [ADR-027](ADR-027-simplificacao-do-modelo.md) em 26/12/2026.** O escopo descrito aqui foi removido do sistema; o texto abaixo fica como histórico.

Accepted. Complementa o [ADR-003](ADR-003-autorizacao-equipe-auditoria.md) com
as permissões `production.read` e `production.manage` e decide as permissões de
produção deixadas em aberto pelo
[ADR-017](ADR-017-escopo-industrial-parte-1.md). Acrescenta ao Inventory as
reservas de materiais e a disponibilidade previstas no
[ADR-018](ADR-018-valorizacao-estoque.md) e na arquitetura (§5.8), e usa o
custo padrão do [ADR-022](ADR-022-custeio.md) para valorizar a entrada de
acabado. Faz parte do escopo industrial da Parte 1 (Ciclo 20, P1-95 a P1-99);
as políticas de execução e conclusão aqui definidas são aplicadas nos Ciclos 21
e 22.

## Contexto

O ADR-017 colocou na Parte 1 o contexto **Production** (arquitetura §5.11),
dono das ordens de produção, das operações, do consumo real, dos apontamentos,
das perdas e da conclusão. Production solicita reservas, consumos e entradas ao
**Inventory** por porta e nunca escreve em tabelas de estoque; o Inventory é
dono das reservas ("reserva não é baixa física: disponibilidade considera saldo
menos reservas aplicáveis", §5.8).

Os ciclos anteriores entregaram o custo médio dos materiais (ADR-018), centros
de trabalho, máquinas e taxas ([ADR-019](ADR-019-recursos-produtivos.md)), a
ficha técnica e o roteiro versionados por variante, com versão aprovada
imutável ([ADR-021](ADR-021-engenharia-do-produto.md)), e o custo estimado e o
custo padrão (ADR-022). Este ciclo entrega o **planejamento** da ordem: criar,
planejar (congelando a especificação), liberar reservando materiais e cancelar
liberando reservas.

As decisões de produto vêm da sessão de clarificação de 2026-12-16
(`specs/005-production-orders-reservation/spec.md`); as decisões técnicas, do
`research.md` (R1 a R15) e do `decisoes-autonomas.md` da mesma pasta.

## Decisões

### Estados da ordem e das operações

A ordem tem oito estados: `draft` (rascunho), `planned` (planejada),
`released` (liberada), `in_progress` (em produção), `paused` (pausada),
`completed` (concluída), `closed` (encerrada) e `cancelled` (cancelada). Cada
operação da ordem tem estado próprio, independente do estado da ordem e da
situação do estoque (§5.11): `pending`, `in_progress`, `paused` e
`completed`.

Transições permitidas da ordem e o ciclo que as implementa (todas as demais
falham com `invalid_transition` sem alterar a ordem):

| De \ Para     | planned | released | in_progress | paused | completed | closed | cancelled |
| ------------- | ------- | -------- | ----------- | ------ | --------- | ------ | --------- |
| `draft`       | C20     |          |             |        |           |        | C20       |
| `planned`     |         | C20      |             |        |           |        | C20       |
| `released`    |         |          | C21         |        |           |        | C20       |
| `in_progress` |         |          |             | C21    | C22       |        |           |
| `paused`      |         |          | C21         |        |           |        |           |
| `completed`   |         |          |             |        |           | C22    |           |

Transições das operações (todas no Ciclo 21): `pending → in_progress`,
`in_progress → paused`, `paused → in_progress`, `in_progress → completed`.
Neste ciclo todas as operações ficam em `pending`.

O domínio define a tabela completa (função pura testada como tabela); só as
transições do Ciclo 20 têm caso de uso e rota. O banco também recusa, por
gatilho, transições fora da tabela.

Uma ordem **iniciada** (`in_progress` ou `paused`) não é cancelada: termina por
conclusão e encerramento no Ciclo 22, que libera reservas remanescentes. O
consumo e os apontamentos já registrados não podem ficar sem destino de custo
(D4).

### Criação, edição e especificação da ordem

- A ordem fabrica **uma** variante, em quantidade inteira de 1 a 1.000.000
  unidades (o estoque de acabados é em unidades inteiras, ADR-006), com prazo
  (data) e observação (até 1.000 caracteres) opcionais, e recebe um número
  sequencial por loja, começando em 1 e nunca reaproveitado.
- A criação exige variante ativa (`archived_variant`) com versão vigente da
  ficha (`no_current_specification`); a ordem nasce em `draft` apontando a
  versão vigente no momento e copia o número da versão.
- Em `draft` o gestor altera quantidade, prazo e observação e pode atualizar a
  especificação para a versão vigente atual da variante. Cada edição exige o
  número de edição (`revision`) lido e o incrementa (`stale_revision`). O
  estado é verificado antes do número de edição. Um rascunho de variante
  arquivada ainda pode ter quantidade, prazo e observação editados; atualizar a
  especificação, planejar e liberar recusam `archived_variant` (D13).
- A criação é idempotente por `Idempotency-Key` por loja: mesma chave e mesmo
  pedido devolvem a ordem original; pedido diferente responde
  `idempotency_key_reused`.

### Planejamento e snapshot

Planejar (`draft → planned`) exige o número de edição lido, que a variante não
esteja arquivada e que a versão apontada ainda seja a vigente
(`specification_not_current`; o rascunho precisa ser atualizado). O
planejamento congela na ordem um snapshot da versão:

- **Materiais**: posição, material, tipo (`direct_material` ou `packaging`),
  quantidade-base por unidade, unidade-base, perda planejada e necessidade total
  da ordem.
- **Operações**: sequência, nome, centro, máquina opcional, tempo de
  preparação, tempo por unidade, tempo total planejado e estado `pending`.

A necessidade total é `quantidade-base × (1 + perda / 100) × quantidade`,
calculada em decimal exato multiplicando antes de dividir e **arredondada para
cima** a 6 casas, para nunca reservar menos do que a ficha exige (D9). O tempo
total planejado é `preparação + tempo por unidade × quantidade`, exato.

O snapshot, as operações, a variante, a quantidade, o prazo, a observação e a
versão de uma ordem planejada ou posterior não mudam, nem por operação direta
no banco (gatilhos); mudança de especificação exige cancelar e criar outra
ordem. Uma nova versão aprovada da ficha não altera ordens já planejadas.

### Reservas de materiais e disponibilidade (Inventory)

- A reserva pertence ao **Inventory**: material, origem (`production_order` e o
  id da ordem), quantidade na unidade-base, estado `active` ou `released`,
  autor e instante de criação e, na liberação, autor, instante e motivo. Não
  altera o saldo físico nem gera movimento. Não tem FK para a ordem
  (`origin_kind`/`origin_id`), para que o Inventory não dependa do esquema de
  Production; é única por origem e material (D5).
- Reservas não são editadas nem apagadas; só passam de `active` a `released`.
  O consumo da reserva pertence ao Ciclo 21.
- **Disponibilidade = saldo físico − soma das reservas ativas.** Material sem
  saldo tem saldo físico zero.
- Os movimentos de estoque de material existentes (entrada, saída, ajuste,
  inventário, recebimento) continuam aceitos como hoje, mesmo quando deixam o
  saldo físico abaixo do total reservado: a disponibilidade fica negativa e
  aparece como falta, e novas reservas do material são recusadas enquanto o
  disponível não cobrir a necessidade. Nenhuma resposta ou regra das rotas de
  estoque existentes muda.

### Liberação com reserva

Liberar (`planned → released`) reserva a necessidade total de cada material da
ordem pela porta do Inventory **na mesma transação** da mudança de estado,
tudo-ou-nada: se qualquer material tiver disponível menor que a necessidade,
nada é reservado e a liberação é recusada (`insufficient_availability`). A
liberação recusa material, centro de trabalho ou máquina inativos do snapshot
(`inactive_reference`) e variante arquivada (`archived_variant`), verificados
no momento da liberação (D6), e exige custo padrão vigente da variante
(`no_standard_cost`). Ordem das verificações: lock da ordem → já liberada
(devolve a ordem) → estado ≠ `planned` (`invalid_transition`) → variante →
referências inativas → custo padrão → reserva.

Repetir a liberação de uma ordem já liberada devolve a ordem sem nova reserva,
gravação ou auditoria. Liberar e cancelar não exigem número de edição (D8).

### Concorrência e locks

- Liberações e cancelamentos travam a ordem com `FOR UPDATE`; edição e
  planejamento também, conferindo o número de edição.
- A reserva trava, em ordem crescente de `material_id`, a linha de saldo de
  cada material (`FOR UPDATE`, criando-a com saldo zero se não existir) — o
  mesmo lock dos movimentos de estoque (ADR-018) —, soma as reservas ativas,
  avalia tudo-ou-nada e só então insere. A ordem determinística dos locks evita
  deadlock entre liberações; o lock da linha de saldo serializa reserva e
  movimento sem lock novo.
- O número sequencial usa um contador por loja travado na transação da
  criação; a chave de idempotência da criação é serializada por advisory lock
  transacional, como nos movimentos de estoque.
- Transações curtas `READ COMMITTED`, sem I/O externo.

### Cancelamento e liberação de reservas

O cancelamento é permitido em `draft`, `planned` e `released`, exige motivo (1
a 500 caracteres) e, em `released`, libera todas as reservas ativas da ordem na
mesma transação, com o motivo do cancelamento como motivo da liberação. Repetir
o cancelamento de uma ordem já cancelada devolve a ordem sem nova gravação, nova
liberação nem nova auditoria. Liberação e cancelamento simultâneos da mesma
ordem são serializados pelo lock da ordem: o resultado nunca deixa reservas
ativas em ordem cancelada.

### Conclusão parcial (aplicada no Ciclo 22)

Uma ordem pode ser concluída em várias entregas parciais. A soma das peças boas
entregues nunca passa da quantidade planejada (acima disso, recusado). A ordem
fica `completed` ao atingir a quantidade planejada ou quando o gestor declara a
conclusão com quantidade menor. O encerramento (`completed → closed`) apura o
custo real e libera reservas remanescentes.

### Refugo, retrabalho e perdas (aplicados nos Ciclos 21 e 22)

- **Refugo**: peças registradas com quantidade e motivo; não entram no
  estoque; o material e o tempo gastos ficam no custo real da ordem, divididos
  pelas peças boas.
- **Retrabalho**: tempo e material extras apontados na própria ordem, marcados
  como retrabalho, sem nova ordem.
- **Perda de material** além da planejada: registro de perda com motivo,
  separado do consumo planejado.

### Consumo acima do planejado (aplicado no Ciclo 21)

O consumo baixa primeiro a reserva da própria ordem. O excedente exige motivo,
é marcado como consumo acima do planejado e só é aceito se o saldo físico
cobrir (saldo não negativo, ADR-018) sem invadir reservas de outras ordens
(disponível livre ≥ excedente) (D2).

### Idempotência dos apontamentos (Ciclos 21 e 22)

Todo apontamento (consumo, tempo, perda, refugo, conclusão) exige
`Idempotency-Key` UUID única por loja e por tipo de apontamento; mesma chave e
mesmos dados devolvem o registro original sem nova gravação; dados diferentes
respondem `409 idempotency_key_reused` (D3).

### Valorização da entrada de acabado

**Custo padrão com variação.** A liberação exige custo padrão vigente da
variante (ADR-022) e congela na ordem só a referência a ele
(`standard_cost_id`); a referência não muda se outro padrão for fixado depois.
Na conclusão (Ciclo 22), a entrada de acabado no Inventory usa esse custo
padrão; no encerramento, a variação real − padrão é apurada e reportada, sem
ajustar o estoque nem editar movimentos. O custo planejado da ordem não faz
parte do Ciclo 20 (D11).

### Permissões

| Permissão            | Concede                                                                                    |
| -------------------- | ------------------------------------------------------------------------------------------ |
| `production.read`    | Listar e consultar ordens, snapshot, operações, reservas e disponibilidade da ordem         |
| `production.manage`  | Criar, editar, atualizar especificação, planejar, liberar e cancelar (exige também a leitura) |

`owner`, `administrator` e `production_manager` recebem ambas; `auditor`
recebe só `production.read`; nenhum outro papel recebe. `engineering.*`,
`costing.*`, `resources.*` e `inventory.*` não autorizam rotas de Production.
A consulta de disponibilidade por material do Inventory exige
`inventory.stock.read`. As respostas de ordens e de disponibilidade não trazem
custo, valor de estoque nem taxas; do custo padrão congelado só aparece o
identificador.

### Contrato HTTP e auditoria

Rotas sob `/api/v1/admin/production` (OpenAPI
`docs/openapi-admin-production.yaml`): `POST/GET /orders`,
`GET/PUT /orders/{order_id}`, `POST /orders/{order_id}/refresh-specification`,
`POST /orders/{order_id}/plan`, `GET /orders/{order_id}/availability`,
`POST /orders/{order_id}/release` e `POST /orders/{order_id}/cancel`. O
Inventory ganha `GET /api/v1/admin/inventory/materials/{material_id}/availability`.
Ordem de verificação: `401` → `403` → `422` → chave de idempotência → `404` →
regras (`409`: `invalid_transition`, `stale_revision`,
`no_current_specification`, `specification_not_current`, `archived_variant`,
`inactive_reference`, `no_standard_cost`, `insufficient_availability`,
`not_planned`, `idempotency_key_reused`). A disponibilidade da ordem responde
para ordens planejadas ou posteriores, exceto canceladas (`not_planned`, D7).
Recurso de outra loja responde `404` idêntico ao inexistente. Listas paginadas
(`limit` ≤ 100, `offset` ≤ 10.000) por número decrescente. Decimais como texto
JSON.

Auditoria na mesma transação: `production.order.created`, `updated`,
`specification_refreshed`, `planned`, `released` e `cancelled` (tipo
`production_order`). Repetições idempotentes não auditam. A trilha das reservas
fica nas próprias linhas de reserva (autor, instante e motivo de criação e
liberação) (D12).

### Execução (Ciclo 21)

Aplicada no Ciclo 21 (P1-100 a P1-104; `specs/006-production-execution`).

- **Estados**: a ordem vai de `released` a `in_progress` (início gravado uma
  única vez, com autor), de `in_progress` a `paused` (pausa com motivo
  obrigatório) e de volta a `in_progress` (retomada fecha a pausa aberta). As
  operações vão de `pending` a `in_progress`, alternam com `paused` e terminam
  em `completed`, só com a ordem `in_progress`. Repetir a transição no estado
  de destino devolve o recurso sem nova gravação nem auditoria. As operações
  não seguem sequência obrigatória (clarify): qualquer operação pode ser
  iniciada. As transições de operação não alteram a `revision` da ordem.
- **Apontamentos em operação iniciada**: mão de obra e máquina exigem ordem
  `in_progress` e operação já iniciada (`in_progress`, `paused` ou
  `completed`; `pending` → `409 operation_not_started`). A data de trabalho
  não pode ser futura (UTC) nem anterior ao início da ordem. A máquina precisa
  pertencer ao centro da operação (`409 machine_not_in_work_center`). O refugo
  aceita operação opcional da ordem, sem exigir que tenha começado.
- **Consumo e reserva**: o consumo exige ordem `in_progress`, converte a
  unidade informada para a unidade-base (Materials) e grava uma saída
  valorizada pelo Inventory (motivo `production_consumption`), baixando
  primeiro a reserva da própria ordem (`consumed_quantity` da reserva). O
  excedente exige motivo e disponibilidade livre (D2). A parte coberta pela
  reserva da ordem exige só saldo físico.
- **Perda de material**: saída `production_loss` com motivo, só da
  disponibilidade livre; não baixa a reserva (decisão D3 do ciclo).
- **Material fora da ficha**: aceito como consumo ou perda acima do
  planejado, com motivo e só da disponibilidade livre (clarify; D4).
- **Snapshots de taxa**: os apontamentos de tempo congelam a taxa vigente de mão
  de obra do centro da operação (ADR-019) ou da máquina, com seus três
  componentes, na data de trabalho (Resources);
  sem taxa vigente, o apontamento é aceito e `has_rate = false`. As respostas
  nunca trazem o valor da taxa.
- **Estorno**: total, uma única vez, com motivo e `Idempotency-Key`, só com a
  ordem `in_progress` (clarify). Consumo e perda estornados devolvem o
  material por entrada `production_return` pelo valor da saída original (sem
  valor quando a saída não teve custo, D2 do ciclo); o consumo estornado
  devolve à reserva a parte que veio dela (a reserva segue ativa enquanto a
  ordem está `in_progress`).
  Segundo estorno responde `409 already_reversed`.
- **Uso de materiais**: `GET /orders/{order_id}/material-usage` agrega, por
  material da ficha e por material apontado fora dela, necessidade, reserva,
  consumo da reserva, reserva restante, consumo acima do planejado e perda,
  líquidos de estornos, sem custo.
- **Permissões**: as mesmas `production.read` (listas e uso de materiais) e
  `production.manage` (transições, apontamentos e estornos); o `auditor` só lê.
- **Concorrência**: advisory lock da chave de idempotência → replay → ordem
  `FOR UPDATE` → validações → porta do Inventory (material `FOR SHARE`, saldo
  `FOR UPDATE`, reserva `FOR UPDATE`), em transações curtas `READ COMMITTED`.
- **Rotas**: `POST /orders/{order_id}/start|pause|resume`,
  `POST /orders/{order_id}/operations/{operation_id}/start|pause|resume|complete`,
  `POST/GET /orders/{order_id}/material-consumptions|material-losses|labor-entries|machine-entries|scrap-entries`,
  `POST /orders/{order_id}/{tipo}/{entry_id}/reverse` e
  `GET /orders/{order_id}/material-usage`. Novos `409`: `order_not_in_progress`,
  `operation_not_started`, `reason_required`, `already_reversed`,
  `machine_not_in_work_center`.
- **Auditoria**: `production.order.started|paused|resumed`,
  `production.operation.started|paused|resumed|completed` e
  `production.{tipo}.recorded|reversed` na mesma transação; repetições
  idempotentes não auditam.
- **Alternativas** (clarify Q1–Q5): estorno parcial ou edição de apontamento
  (rejeitados: a trilha fica imutável e o estorno é total); sequência
  obrigatória de operações (rejeitada); apontamento de tempo só em operação em
  andamento (rejeitado: aceita também pausada e concluída); recusar material
  fora da ficha (rejeitado); perda baixando a reserva (rejeitada, D3).

### Conclusão e encerramento (Ciclo 22)

- **Entregas de peças boas** (`POST /orders/{id}/outputs`, `Idempotency-Key`
  obrigatória): só com a ordem `in_progress`; a soma das entregas não estornadas
  não passa da quantidade planejada (`output_exceeds_planned`), lida numa
  consulta própria depois do lock da ordem. Cada entrega grava pela porta do
  Inventory uma entrada `production_output` da variante valorizada por
  `round2(quantidade × custo padrão unitário congelado na liberação)`; a variante
  arquivada continua recebendo a entrada. A entrega que atinge o total exige
  todas as operações concluídas (`operations_not_completed`) e conclui a ordem
  automaticamente (peças boas = planejada, sem motivo).
- **Estorno de entrega** (`POST /orders/{id}/outputs/{entry}/reverse`): total e
  único, com motivo e chave própria, só com a ordem em produção; grava uma
  saída `production_output_reversal` pelo custo médio vigente da variante
  (ADR-018); saldo insuficiente → `insufficient_stock`.
- **Conclusão declarada** (`POST /orders/{id}/complete`, sem chave; transição
  idempotente pelo estado): só `in_progress`, operações concluídas e motivo
  obrigatório (1 a 500) quando as peças boas são menos que as planejadas; zero
  peças é aceito. Repetir em `completed`/`closed` devolve a ordem sem gravação.
- **Encerramento** (`POST /orders/{id}/close`, corpo opcional com nota até 500):
  só `completed` (`invalid_transition` nos demais; repetir em `closed` devolve a
  ordem sem gravação). Numa transação: lock da ordem → liberação das reservas
  remanescentes (motivo = nota ou `production order closed`) → ordem `closed`
  → fatos de custo → congelamento do custo real pelo Costing (ADR-022) →
  auditoria `production.order.closed`. Encerramentos concorrentes produzem um
  snapshot e liberam cada reserva uma vez. O encerramento aceita custo
  incompleto (congelado como incompleto) e não cria nem altera movimentos.
- **Fronteira com o Costing**: Production expõe `order_cost_facts_on_connection`
  (apontamentos não estornados, peças boas, refugo, tipos de material e
  preparação planejada) com o tipo `OrderCostFacts` do Costing e chama
  `freeze_actual_cost_on_connection`; nenhum dos dois contextos cita tabelas do
  outro (teste arquitetural).
- **Relatório de produção** (`GET /reports/output?from&to&variant_id`): peças boas
  e refugadas líquidas de estornos por dia UTC e variante, sem custo, com
  `production.read`; período obrigatório de até 366 dias.
- A resposta da ordem ganha, de forma aditiva, `good_quantity`, `scrap_quantity`,
  `completed_at`, `completed_by_user_id`, `completion_reason`, `closed_at`,
  `closed_by_user_id` e `closing_note`; nenhuma resposta de Production traz custo.
- Auditoria: `production.output.recorded`, `production.output.reversed`,
  `production.order.completed` e `production.order.closed` na mesma transação.

## Fora do escopo

Custo planejado de ordem; MRP e
sugestão de compra, agenda de capacidade finita, facção/terceirização,
lote/série, contabilidade e fiscal (ADR-017); reserva de produto acabado para
pedidos (Parte 2); notificações de falta de material; qualquer rota pública.

## Alternativas consideradas

- **Ajustar a entrada de acabado ao custo real no encerramento**: rejeitado no
  clarify; reescreveria a valorização de movimentos já registrados. O custo
  padrão com variação mantém os movimentos imutáveis.
- **Recusar movimentos que deixem o saldo abaixo do reservado**: rejeitado no
  clarify; mudaria contratos existentes do Inventory. A falta aparece como
  disponibilidade negativa.
- **Reutilizar `engineering.*` ou `costing.*` como permissão de produção**:
  rejeitado no clarify; acoplaria capacidades distintas.
- **Cancelar ordem iniciada**: rejeitado (D4).
- **Reservas dentro de Production ou com FK para a ordem**: rejeitado; o
  Inventory é dono das reservas e não depende do esquema do consumidor (R1, R5,
  D5).
- **`SERIALIZABLE`, advisory lock por material ou coluna de reservado na linha
  de saldo**: rejeitados (R5); o lock da linha de saldo em ordem determinística
  já serializa reserva e movimento.
- **Arredondamento metade-para-o-par da necessidade**: rejeitado; poderia
  reservar menos do que a ficha exige (R6).
- **Snapshot em JSON ou só a referência à versão**: rejeitados; sem FKs nem
  constraints, e as operações precisam de estado próprio (R4).
