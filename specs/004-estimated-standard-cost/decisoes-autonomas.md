# Decisões autônomas — Ciclo 19 (Custo estimado e custo padrão)

Decisões tomadas sem consulta ao usuário depois do clarify, conforme a regra de autonomia da skill `desenvolver-com-speckit`. Cada entrada traz fase, contexto, opções, escolha e justificativa.

## D1 — Pendências fora do corpo do erro (Fase 4, plan)

- **Contexto**: o clarify decidiu recusar a fixação de padrão com estimativa incompleta "identificando as pendências". O formato de erro comum (`ApiError`) só tem `code` e `message`.
- **Opções**: (a) acrescentar `details` ao formato comum de erro; (b) responder `409 incomplete_estimate` e expor as pendências na consulta `GET /variants/{id}/cost`.
- **Escolha**: (b).
- **Justificativa**: (a) muda o contrato de erro de todas as APIs, fora do escopo do ciclo; a consulta de custo já lista as pendências (FR-009). Spec FR-019 e US4 cenário 6 ajustados.

## D2 — Reaproveitar `CivilDate` e `Clock` do Resources, regras próprias de vigência (Fase 4, plan)

- **Contexto**: a taxa de overhead tem vigência por data igual às taxas do ADR-019.
- **Opções**: (a) reutilizar `RateSchedule` do Resources; (b) reutilizar só o tipo de valor `CivilDate` e o `Clock` UTC, com `OverheadSchedule` próprio no Costing; (c) duplicar também a data civil.
- **Escolha**: (b).
- **Justificativa**: `CivilDate`/`Clock` são tipos de valor/infra sem regra de negócio (como os IDs já importados entre contextos); `RateSchedule` devolve erros do Resources e acoplaria semânticas de contextos diferentes.

## D3 — Isolamento `READ COMMITTED` com origens no snapshot (Fase 4, plan)

- **Contexto**: estimativa lê insumos de seis contextos.
- **Opções**: `REPEATABLE READ`; `FOR SHARE` em saldos/taxas; `READ COMMITTED` (padrão) guardando as origens.
- **Escolha**: `READ COMMITTED`; a fixação trava só o cabeçalho de custo da variante.
- **Justificativa**: convenção do projeto (ADR-021 rejeitou isolamento mais forte); a auditabilidade vem de guardar exatamente os valores usados; travar saldos bloquearia movimentos de estoque.

## D4 — Uma rota `GET /variants/{id}/cost` para estimativa + padrão + margem (Fase 4, plan)

- **Opções**: rota `/estimate` separada da consulta com margem; rota única.
- **Escolha**: rota única.
- **Justificativa**: o mesmo cálculo serviria às duas; menos superfície a proteger e documentar.

## D5 — Operação com tempo por unidade zero não exige taxa (Fase 4, plan)

- **Contexto**: com a preparação fora do estimado (clarify), uma operação só de preparação custa zero.
- **Escolha**: custo de mão de obra/máquina zero, sem pendência e sem taxa aplicada (`labor_rate: null`).
- **Justificativa**: exigir taxa para um valor que é zero por construção marcaria incompletas estimativas corretas; o spec (Edge Cases) já declara.

## D6 — Arredondamento por linha em 6 casas e soma (Fase 4, plan)

- **Opções**: 2 casas por linha; sem arredondar linhas; 6 casas por linha e soma.
- **Escolha**: 6 casas metade-para-o-par por linha, totais por soma; margens em 2 casas.
- **Justificativa**: ADR-018 (custo unitário com 6 casas, metade-para-o-par); a composição exibida soma exatamente o total; `CHECK` no snapshot.

## D7 — Número do ADR e da migration (Fase 4, plan)

- **Escolha**: `ADR-022-custeio.md` e `migrations/0025_costing.sql` (último ADR 021, última migration 0024).

## D8 — Cabeçalho próprio para serializar taxas de overhead (Fase 4, plan)

- **Opções**: travar a linha do tenant (Identity); advisory lock; cabeçalho `costing_overhead_schedules` do próprio contexto.
- **Escolha**: cabeçalho próprio criado com `ON CONFLICT DO NOTHING` e travado `FOR UPDATE`.
- **Justificativa**: não trava tabela de outro contexto; mesmo padrão do cabeçalho de variante do ADR-021.

## D9 — `costing.read` só para papéis que já veem custos e taxas (Fase 6, analyze rodada 1)

- **Contexto**: o ADR-019 exige `resources.read` + `inventory.costs.read` para ver valores de taxa; o clarify decidiu que `costing.read` basta para as rotas de Costing, que mostram taxas e custos médios.
- **Opções**: (a) exigir também `inventory.costs.read` e `resources.read` nas rotas de Costing; (b) manter só `costing.read` e garantir por invariante testada que todo papel com `costing.read` já tem as duas.
- **Escolha**: (b).
- **Justificativa**: respeita a decisão do clarify sem ampliar a exposição: os quatro papéis com `costing.read` já têm as duas permissões. O teste da matriz de Identity impede que um papel futuro quebre a regra.

## D10 — Precisão das taxas de overhead validada no domínio, não no banco (Fase 6, analyze rodada 1)

- **Contexto**: `NUMERIC(15,6)` arredonda valores com mais casas em vez de recusá-los.
- **Escolha**: como no ADR-019, a recusa de mais de 6 casas fica no value object `OverheadHourlyRate` (teste de domínio); o banco garante faixa e sinal. O teste de migration não cobra recusa de 7 casas.

## D11 — Migration e adapters entregues por TDD dentro das histórias (Fase 6, analyze rodada 1)

- **Contexto**: o primeiro `tasks.md` escrevia checks, gatilhos e adapters antes dos testes que os exercitam.
- **Escolha**: a tarefa base da migration cria só tabelas, colunas, tipos, chaves, FKs, índices e auditoria (testados antes); checks e gatilhos de cada regra entram na migration 0025 (ainda não publicada) depois do teste Red da história; adapters são criados nas tarefas de implementação de US2/US5, depois dos testes HTTP + PostgreSQL que os exercitam.

## D12 — Exemplo de permissão de custo na arquitetura (Fase implement, T005)

- **Contexto**: `docs/arquitetura_plano.md` §13 citava `costing.costs.read` como exemplo de permissão; o ADR-022 decide `costing.read`/`costing.manage`.
- **Opções**: (a) manter o exemplo antigo; (b) trocar o exemplo para `costing.read`.
- **Escolha**: (b).
- **Justificativa**: T005 exige que arquitetura e ADRs não se contradigam; é só um exemplo ilustrativo, sem efeito de contrato.

## D13 — Adaptação dos testes de matriz de papéis existentes (Fase implement, T006)

- **Contexto**: `tests/unit/identity.rs` tinha a lista exata de permissões do `production_manager` e a contagem das permissões anteriores ao Ciclo 18 por papel; com `costing.*` as duas asserções mudariam.
- **Opções**: (a) relaxar as asserções; (b) acrescentar `costing.*` à lista exata do `production_manager` e excluir `costing.*` da contagem "anterior ao Ciclo 18", além de um teste novo com a contagem anterior ao Ciclo 19.
- **Escolha**: (b).
- **Justificativa**: preserva a força dos testes (lista exata e contagens), sem enfraquecê-los, e prova que nenhuma permissão anterior mudou.

## D14 — Porta `CostingRepository` declarada por história (Fase implement, T012)

- **Contexto**: T012 pede a porta com as operações de US2–US5, mas as de estimativa, padrão e resumo devolvem tipos de domínio (`CostEstimate`, linhas, `StandardCost`) que só podem nascer depois dos testes Red de T020/T026/T034.
- **Opções**: (a) criar esses tipos de domínio já em T012, antes dos testes; (b) declarar em T012 a porta com as operações de taxa de overhead e acrescentar `variant_cost`, `fix_standard_cost`, `list_standard_costs`, `get_standard_cost` e `product_cost_summary` nas tarefas de aplicação de cada história (T025/T029/T037), logo depois do domínio correspondente.
- **Escolha**: (b).
- **Justificativa**: preserva o TDD (nenhum comportamento de domínio antes do teste que falha) sem mudar o desenho da porta; ao fim da Fase 7 a porta tem todas as operações e nenhum retorno provisório.

## D15 — Formatação dos decimais nas respostas (Fase implement, T019/T025)

- **Contexto**: research R10 diz "custos, taxas e minutos com 6 casas; preço e margens com 2"; quantidades e perda planejada não são citadas.
- **Escolha**: custos, custos médios, taxas (inclusive componentes da taxa de máquina), minutos e horas sempre com 6 casas fixas; preço e margens com 2 casas fixas; quantidade-base, perda planejada e necessidade bruta normalizadas (sem zeros à direita), como no contrato de Product Engineering. Taxa de overhead nas rotas de overhead também com 6 casas.
- **Justificativa**: segue R10 literalmente onde ele decide; para quantidades, mantém a mesma representação que o Admin já vê na ficha (ADR-021) e a necessidade bruta exata (R4).

## D16 — Taxa de overhead exigida mesmo sem minutos de mão de obra (Fase implement, T020)

- **Contexto**: D5 dispensa taxa de mão de obra/máquina em operação com tempo por unidade zero. Para o overhead, FR-009 diz sem exceção que a falta de taxa de overhead vigente marca a estimativa como incompleta.
- **Opções**: (a) dispensar a taxa de overhead quando a soma dos minutos é zero; (b) exigir sempre.
- **Escolha**: (b).
- **Justificativa**: segue FR-009 e US3 cenário 1 literalmente (opção conservadora); a exceção de D5 está escrita só para mão de obra e máquina.


## D17 — Pendências sem repetição de tipo e referência (Fase implement, T020/T022)

- **Contexto**: FR-009 pede que a estimativa incompleta "liste cada pendência (tipo e referência)"; duas operações no mesmo centro sem taxa produziriam a mesma pendência duas vezes.
- **Opções**: (a) uma pendência por linha afetada, com repetições; (b) uma pendência por par tipo + referência, na ordem da primeira ocorrência (itens por posição, operações por sequência, overhead).
- **Escolha**: (b).
- **Justificativa**: cada pendência é uma ação de cadastro (custear o material, cadastrar a taxa do centro/máquina, cadastrar a taxa de overhead); repetir a mesma ação não acrescenta informação e as linhas afetadas continuam identificáveis por `cost: null`.


## D18 — Achado de convergência sobre SC-003 tratado como ampliação de teste (Fase converge, rodada 1, T047)

- **Contexto**: SC-003 exige que o padrão fixado continue idêntico depois de mudanças em custos médios, taxas, taxa de overhead, ficha e preço; o teste HTTP do fluxo de padrão mudava só custo médio, taxa de overhead e ficha. Como o snapshot já guarda os valores, a ampliação do teste não tem fase Red observável.
- **Opções**: (a) não registrar achado, porque o comportamento já é garantido pelo armazenamento; (b) anexar T047 e ampliar o teste existente, com asserções de que a segunda fixação enxerga as novas taxas (prova de que a mudança teve efeito), e reportar que o teste passou na primeira execução.
- **Escolha**: (b).
- **Justificativa**: SC-003 pede evidência em 100% dos testes para cada tipo de mudança; ampliar o teste sem alterar código de produção é a menor mudança e não esconde a ausência da fase Red.
