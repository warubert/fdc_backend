# ADR-022: Costing — custo estimado, custo padrão e política de overhead

## Status

**Substituído pelo [ADR-027](ADR-027-simplificacao-do-modelo.md) em 26/12/2026.** O escopo descrito aqui foi removido do sistema; o texto abaixo fica como histórico.

Accepted. Complementa o [ADR-003](ADR-003-autorizacao-equipe-auditoria.md) com
as permissões `costing.read` e `costing.manage` e decide as permissões de
custeio deixadas em aberto pelo
[ADR-017](ADR-017-escopo-industrial-parte-1.md). Define a política de overhead
exigida pelo [ADR-019](ADR-019-recursos-produtivos.md). Faz parte do escopo
industrial da Parte 1 (Ciclo 19, P1-90 a P1-94).
O [ADR-023](ADR-023-producao.md) (Ciclo 20) congela na liberação da ordem de
produção a referência ao custo padrão vigente da variante, usada para valorizar
a entrada de acabado (custo padrão com variação apurada no encerramento). O
custo planejado de ordem, citado abaixo como do Ciclo 20, não está no aceite do
Ciclo 20 (P1-95 a P1-99) e não foi implementado: a comparação padrão × real do
Ciclo 22 usa o custo padrão congelado na liberação.

## Contexto

O ADR-017 colocou na Parte 1 o contexto **Costing** (arquitetura §5.12), dono
do custo estimado, padrão e real, da política de overhead e dos snapshots de
custo. Os ciclos anteriores entregaram o custo médio dos materiais
([ADR-018](ADR-018-valorizacao-estoque.md)), as taxas por hora de mão de obra
por centro de trabalho e de máquina com vigência
([ADR-019](ADR-019-recursos-produtivos.md)) e a ficha técnica e o roteiro
versionados por variante ([ADR-021](ADR-021-engenharia-do-produto.md)). O preço
vigente por variante pertence ao Pricing
([ADR-005](ADR-005-preco-e-ativacao-do-catalogo.md)); custo e preço continuam
conceitos distintos.

As decisões de produto vêm da sessão de clarificação de 2026-12-16
(`specs/004-estimated-standard-cost/spec.md`); as decisões técnicas, do
`research.md` (R1 a R15) e do `decisoes-autonomas.md` da mesma pasta.

## Decisões

### Três custos distintos

- **Custo estimado**: custo de **uma unidade** de uma variante, calculado sob
  demanda a partir dos dados vigentes no momento da consulta. Não é guardado;
  cada consulta recalcula.
- **Custo padrão**: uma estimativa **completa** congelada como snapshot
  imutável e escolhida como referência da variante. Uma variante tem no máximo
  um padrão vigente; os anteriores continuam no histórico, sem alteração.
- **Custo real**: apurado a partir das ordens de produção (consumo, tempos,
  perdas e refugo reais) nos Ciclos 20 a 22. Este ADR só o define; o cálculo e
  seus snapshots são decididos nesses ciclos.

### Componentes e fórmulas

Componentes mínimos (§5.12): **materiais diretos** (itens `direct_material` da
ficha), **embalagem** (itens `packaging`, embalagem consumida na fabricação),
**mão de obra**, **máquinas** e **overhead**. Embalagem de expedição não entra
(ADR-021).

O cálculo usa a versão **vigente** (aprovada) da ficha técnica e do roteiro da
variante, o custo médio de cada material na unidade-base (ADR-018) e as taxas
vigentes na data atual em UTC (ADR-019):

- necessidade bruta = quantidade-base × (1 + perda planejada / 100), exata;
- custo do item = necessidade bruta × custo médio do material;
- mão de obra da operação = minutos por unidade × taxa do centro / 60;
- máquina da operação (quando tem máquina) = minutos por unidade × taxa da
  máquina / 60;
- minutos de mão de obra direta = soma dos minutos por unidade de todas as
  operações; overhead = minutos de mão de obra direta × taxa de overhead / 60.

A **perda planejada** entra pela necessidade bruta. Refugo e retrabalho reais
são do custo real (Ciclos 21 e 22).

O **tempo de preparação por lote (setup) não entra** no estimado nem no padrão:
só o tempo por unidade é custeado. A linha da operação mostra o tempo de
preparação apenas como informação. **Consequência para o Ciclo 22**: o custo
real incluirá a preparação, então a comparação padrão × real precisa
considerar essa diferença.

Uma operação com tempo por unidade zero (só preparação) custa zero em mão de
obra e máquina, não exige taxa e não gera pendência.

### Política de overhead

- Overhead é uma **taxa por loja em BRL por hora de mão de obra direta**:
  overhead da unidade = horas de mão de obra direta × taxa.
- A base é **tempo de mão de obra, nunca custo de máquina**. Depreciação,
  energia e manutenção já estão na taxa de cada máquina cadastrada (ADR-019);
  **a taxa de overhead não deve incluir esses custos das máquinas
  cadastradas**, para não contá-los duas vezes. Ela cobre custos indiretos
  como aluguel, administração e energia geral.
- **Vigência por data**, como as taxas do ADR-019: cada taxa tem só a data de
  início (2000-01-01 a 9999-12-31); o fim é derivado do início da próxima taxa
  não cancelada; uma taxa nova começa depois da última não cancelada e, se já
  existe taxa não cancelada, não antes da data atual em UTC; a primeira pode
  começar em qualquer data válida. Taxas nunca são editadas nem apagadas; uma
  taxa que ainda não começou a valer pode ser cancelada (idempotente). A taxa
  vigente numa data é a não cancelada de maior início ≤ data; sem ela, não há
  taxa vigente (nunca zero implícito).
- Valor: decimal exato não negativo, até 6 casas, no máximo
  999.999.999,999999, recusado (nunca arredondado) com casas a mais.
- Inclusões da mesma loja são serializadas por um cabeçalho próprio do Costing
  travado com `FOR UPDATE`; a inclusão exige `Idempotency-Key`.

### Escala e arredondamento

- Dinheiro em decimal exato (BRL), nunca ponto flutuante.
- Cada linha de custo (item, mão de obra, máquina, overhead) é arredondada
  **uma vez** para **6 casas, metade-para-o-par** (ADR-018). Os totais por
  componente são a soma das linhas arredondadas e o total geral é a soma dos
  componentes, de modo que a composição exibida soma exatamente o total.
- Multiplica-se antes de dividir; as horas de mão de obra direta são exibidas
  arredondadas a 6 casas apenas como informação.
- Margens em valor e percentual usam **2 casas**, metade-para-o-par.

### Custo incompleto

- Falta de custo médio de material, de taxa vigente de mão de obra do centro,
  de taxa vigente da máquina ou de taxa de overhead vigente marca a estimativa
  como **incompleta**. Cada falta vira uma pendência (`material_without_cost`,
  `labor_rate_missing`, `machine_rate_missing`, `overhead_rate_missing`) com a
  referência; a linha afetada mostra a origem com custo indisponível; o total
  do componente afetado e o total geral ficam indisponíveis; os demais
  componentes aparecem. A parte faltante nunca é somada como zero.
- Custo ou taxa zero explícito não é pendência.
- Variante sem versão vigente responde explicitamente "sem versão vigente"
  (`no_current_specification`), sem linhas nem totais.

### Snapshots do custo padrão

- Fixar o padrão recalcula a estimativa no backend (o cliente não envia
  valores) e exige estimativa completa; incompleta responde
  `409 incomplete_estimate` (as pendências ficam na consulta de custo da
  variante), sem versão vigente `409 no_current_specification` e variante
  arquivada `409 archived_variant`. Nada é gravado na recusa.
- O snapshot guarda: variante; versão da ficha (identificador e número); data
  de referência das taxas; cada item com material, tipo, quantidade-base,
  unidade-base, perda planejada, necessidade bruta, custo médio e custo; cada
  operação com sequência, nome, centro, máquina, tempos, taxa de mão de obra e
  taxa de máquina usadas (identificador, valor, composição da máquina e início
  da vigência) e custos; a taxa de overhead usada (identificador, valor e
  início), os minutos de mão de obra direta, os totais por componente e o
  total; autor, instante e chave de idempotência.
- Snapshots e suas linhas são imutáveis no banco (gatilhos recusam `UPDATE` e
  `DELETE`); o padrão vigente é apontado por um cabeçalho por variante, então
  fixar um novo padrão só troca o ponteiro. Referências a variante, versão,
  material, centro, máquina e taxas usam FKs compostas por tenant e não podem
  ser removidas enquanto usadas. A remoção do tenant inteiro apaga tudo em
  cascata.
- A consulta do padrão indica se a versão da ficha usada ainda é a vigente.

### Margem

- Calculada contra o **preço vigente** da variante no Pricing (ADR-005), em
  BRL: margem em valor = preço − custo; margem percentual = (preço − custo) /
  preço × 100. Calculada para o estimado (quando completo) e para o padrão
  vigente (quando houver).
- Sem preço, com estimativa incompleta ou sem padrão, a margem é indisponível
  (`null`), nunca zero; com preço zero só a percentual fica indisponível.
  Margem negativa é mostrada como negativa. Markup e sugestão de preço ficam
  fora.

### Permissões, idempotência, concorrência e auditoria

- `costing.read` (consultar estimativa, padrão, histórico, taxa de overhead e
  resumo com margem) e `costing.manage` (fixar padrão, incluir e cancelar taxa
  de overhead). Escrever exige as duas. `owner`, `administrator` e
  `production_manager` recebem ambas; `auditor` recebe só `costing.read`;
  nenhum outro papel recebe. `inventory.costs.read`, `resources.*`,
  `engineering.*` e `catalog.*` não autorizam rotas de Costing.
- **Invariante**: as rotas de Costing mostram custos médios e taxas, então
  **todo papel com `costing.read` também tem `inventory.costs.read` e
  `resources.read`** (ADR-018, ADR-019). A matriz de papéis protege a regra
  por teste.
- Fixar padrão: `Idempotency-Key` (UUID) única por loja; mesma chave e mesma
  variante devolvem o padrão original sem nova auditoria; chave reutilizada em
  outra variante responde `409 idempotency_key_reused`. O cabeçalho da
  variante é criado com `ON CONFLICT DO NOTHING` e travado com `FOR UPDATE`; a
  chave é verificada sob o lock e uma violação de unicidade numa corrida é
  relida e resolvida, nunca erro interno. Fixações simultâneas terminam com
  exatamente um padrão vigente.
- Taxa de overhead: mesma chave e mesmos dados devolvem a original; dados
  diferentes `409 idempotency_key_reused`; a chave é verificada antes das
  regras de vigência.
- Transações curtas `READ COMMITTED`, sem I/O externo; a auditabilidade vem
  das origens guardadas no snapshot.
- Auditoria na mesma transação: `costing.overhead_rate.created`,
  `costing.overhead_rate.cancelled` (tipo `overhead_rate`) e
  `costing.standard_cost.fixed` (tipo `standard_cost`). Repetições
  idempotentes não auditam.

### Contrato HTTP

Rotas somente sob `/api/v1/admin/costing` (OpenAPI em
`docs/openapi-admin-costing.yaml`): `GET /variants/{id}/cost` (estimativa,
padrão vigente, preço e margens), `GET/POST /variants/{id}/standard-costs`,
`GET /standard-costs/{id}`, `GET /products/{id}/cost-summary` (até 100
variantes por ordem de criação, com `truncated`), `GET/POST /overhead-rates`,
`GET /overhead-rates/effective` e `POST /overhead-rates/{id}/cancel`. Ordem de
verificação: `401` → `403` → `422` → chave de idempotência → `404` → regras
(`409`). Recurso de outra loja responde `404` idêntico ao inexistente.
Decimais como texto JSON. Nenhuma resposta existente de outros contextos muda.

### Custo real e variação (Ciclo 22)

- **Dono e fontes**: o custo real da ordem de produção é do Costing (ADR-017).
  Os fatos vêm do adapter de Production (apontamentos não estornados), os
  valores das saídas de material (`|value_delta|`) do Inventory e as taxas de
  overhead das próprias tabelas; o Costing não lê tabelas de Production.
- **Componentes**: materiais diretos e embalagem pelo tipo do snapshot da ordem
  (material fora da ficha conta como material direto), perdas de material,
  mão de obra (`horas × taxa congelada no apontamento`), máquina (idem) e
  overhead (`horas de mão de obra × taxa de overhead vigente na data de cada
  apontamento`). Cada linha é arredondada uma vez a 6 casas metade-para-o-par;
  componente = soma das linhas; total = soma dos componentes; custo por peça =
  `round6(total / peças boas)`; retrabalho é informação separada.
- **Custo incompleto**: saída de material sem valor, apontamento sem taxa ou
  data sem taxa de overhead gera pendência (`material_without_cost`,
  `labor_rate_missing`, `machine_rate_missing`, `overhead_rate_missing`); o
  componente e o total ficam indisponíveis, nunca zero.
- **Provisório e congelado**: ordens `in_progress`, `paused` e `completed` têm
  custo recalculado a cada consulta (`is_provisional = true`); o encerramento
  grava um snapshot imutável (`costing_actual_costs`, linhas e pendências) com
  os componentes unitários do padrão congelado na liberação. Ordens que nunca
  iniciaram respondem `409 not_started`.
- **Variação**: padrão = componentes unitários do padrão congelado × peças boas
  (perdas com padrão 0); variação = real − padrão; percentual =
  `round2(variação / padrão × 100)` metade-para-o-par, nulo com padrão 0; com
  zero peças ou componente indisponível, variação nula. A variação não é
  gravada: é derivada do snapshot (D9), por isso não muda com novos padrões,
  custos ou taxas.
- **Relatórios**: custo por ordem encerrada e custo por variante (incompletas
  contadas à parte e fora das médias; média ponderada `round6(Σ total / Σ
  peças)`; padrão vigente), lidos só dos snapshots, com período de encerramento
  obrigatório de até 366 dias.
- **Permissões**: custo real, variação e relatórios de custo exigem
  `costing.read` e `production.read`; linhas de mão de obra trazem só o
  `employee_id`.

## Fora do escopo

Custo planejado de ordem (Ciclo 20);
sugestão de preço, markup, tabelas de preço e alteração de preço (Pricing);
MRP, capacidade finita, facção, lote/série, contabilidade e fiscal (ADR-017);
embalagem de expedição (ADR-021); estimativa de rascunho, de versão obsoleta ou
para data passada/futura; overhead por produto ou por centro; qualquer rota
pública.

## Alternativas consideradas

- **Overhead percentual sobre materiais ou sobre mão de obra + máquina**:
  rejeitado no clarify; a base em custo de máquina contaria depreciação,
  energia e manutenção duas vezes.
- **Preparação rateada por um lote padrão**: rejeitado no clarify; exigiria um
  tamanho de lote que o produto ainda não define. Fica para o custo real.
- **Permitir padrão com estimativa incompleta**: rejeitado; um padrão
  incompleto não serve de referência.
- **Overhead sem vigência (taxa única editável)**: rejeitado; reescreveria a
  explicação de estimativas e quebraria a paridade com as taxas do ADR-019.
- **Reutilizar `inventory.costs.read`/`resources.read` como permissão de
  custo**: rejeitado no clarify; Costing tem permissões próprias, protegidas
  pela invariante acima.
- **Arredondar linhas a 2 casas ou não arredondar linhas**: rejeitados; perdem
  precisão ou fazem a composição não somar o total.
- **Flag `is_current` no snapshot**: rejeitada; exigiria alterar snapshots
  antigos. O cabeçalho por variante mantém snapshots imutáveis.
- **Isolamento `SERIALIZABLE`/`REPEATABLE READ` ou `FOR SHARE` em saldos**:
  rejeitados; a auditabilidade vem das origens guardadas, e travar saldos
  bloquearia movimentos de estoque.
- **Pendências no corpo do erro da fixação**: rejeitado; mudaria o formato
  comum de erro de todas as APIs. As pendências estão na consulta de custo.

## Consequências

- O Admin consulta, por variante e por produto, quanto custa fabricar uma
  unidade, de onde vem cada valor e a margem contra o preço vigente.
- Os Ciclos 20 a 22 usam o padrão vigente como referência e precisam
  considerar a preparação, que só entra no custo real.
- Um papel novo que receba `costing.read` precisa também de
  `inventory.costs.read` e `resources.read`.
