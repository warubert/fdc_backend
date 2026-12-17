# Decisões autônomas — Ciclo 22 (conclusão, custo real e fechamento do escopo industrial)

Decisões tomadas sem consulta ao usuário depois do clarify, conforme a regra de autonomia da skill `desenvolver-com-speckit`. Cada entrada traz fase, contexto, opções consideradas, escolha e justificativa.

## D1 — Branch do ciclo (Fase 0/1)
- **Contexto**: AGENTS.md exige branch própria por ciclo a partir de `origin/main`; árvore limpa e `origin/main` já contém o Ciclo 21 (PR #85).
- **Opções**: continuar na branch do Ciclo 21; criar branch do ciclo.
- **Escolha**: `feat/parte-1-ciclo-22-conclusao-custo-real`, a partir de `origin/main`, sem upstream (o push definirá o upstream próprio).
- **Justificativa**: regra explícita do projeto; criação de branch não é destrutiva.

## D2 — Valor da saída no estorno de entrega (Fase 4)
- **Contexto**: a spec inicial dizia que o estorno da entrega gera saída "pelo valor exato da entrada original". O ADR-018 recusa custo informado em saída: saídas usam sempre o custo médio vigente.
- **Opções**: criar uma saída com valor informado só para produção (regra nova de valorização no Inventory, risco de valor de estoque negativo se o custo médio caiu); saída pelo custo médio vigente (regra existente).
- **Escolha**: saída `production_output_reversal` valorizada pelo custo médio vigente da variante.
- **Justificativa**: não cria regra nova de valorização; o custo médio do acabado tende ao custo padrão das entradas de produção; a entrada original e a saída ficam rastreáveis.

## D3 — Declaração de conclusão sem `Idempotency-Key` (Fase 4)
- **Contexto**: o ADR-023 exige chave em todo apontamento, inclusive "conclusão". A conclusão tem duas partes: a entrega de peças (apontamento com efeito de estoque) e a declaração da conclusão (transição de estado).
- **Opções**: exigir chave também na declaração; tratá-la como transição idempotente pelo estado de destino, como `start`/`pause`/`resume`.
- **Escolha**: a entrega exige `Idempotency-Key`; a declaração (`POST /complete`) e o encerramento (`POST /close`) são transições — repetir no estado de destino devolve a ordem sem gravação.
- **Justificativa**: a declaração não gera movimento nem registro repetível; a idempotência pelo estado é a mesma das transições do Ciclo 21.

## D4 — Declaração de conclusão só com a ordem em produção (Fase 4)
- **Contexto**: a tabela de transições do ADR-023 tem só `in_progress → completed`; o gatilho do banco também.
- **Escolha**: declarar conclusão de ordem pausada responde `order_not_in_progress` (regra comum dos apontamentos); a ordem precisa ser retomada.
- **Justificativa**: não amplia a tabela de transições do ADR-023.

## D5 — Snapshot do custo real sem FK para a ordem (Fase 4)
- **Contexto**: o Costing guarda o snapshot do custo real de uma ordem de Production.
- **Opções**: FK composta para `production_orders`; `order_id` único por loja sem FK, copiando número, variante e quantidades.
- **Escolha**: sem FK, copiando os dados necessários aos relatórios.
- **Justificativa**: mesmo padrão das reservas do Inventory (ADR-023 D5): o Costing não depende do esquema de Production e os relatórios não leem tabelas de outro contexto.

## D6 — Fronteira Production ↔ Costing (Fase 4)
- **Contexto**: o custo real é do Costing (ADR-017), mas os fatos (apontamentos) são de Production, e o encerramento (Production) precisa congelar o custo real na mesma transação.
- **Escolha**: Production expõe `order_cost_facts_on_connection` com um tipo definido no Costing; o Costing expõe `freeze_actual_cost_on_connection`, chamado pelo encerramento; as consultas do Costing chamam o adapter de fatos de Production. Nenhum dos dois cita tabelas do outro (teste arquitetural).
- **Justificativa**: segue o padrão `*_on_connection` já usado entre contextos e mantém a transação única do encerramento.

## D7 — Custo real de ordem não iniciada (Fase 4)
- **Contexto**: a spec define custo real provisório antes do encerramento, sem dizer o que acontece com ordens que nunca entraram em produção.
- **Escolha**: `409 not_started` para `draft`, `planned`, `released` e `cancelled`.
- **Justificativa**: não há execução a custear; responder zeros sugeriria um custo real que não existe.

## D8 — Testes de integração no arquivo existente (Fase 4)
- **Contexto**: `tests/integration/production_api.rs` já monta a fixture completa (materiais com custo, recursos, taxas, ficha aprovada, custo padrão, ordem liberada).
- **Escolha**: estender `production_api.rs` com as rotas novas de Production e de custo real/relatórios do Costing e o fluxo ponta a ponta; o implementador pode dividir em submódulos se o arquivo ficar difícil de manter, registrando a decisão.
- **Justificativa**: evita duplicar uma fixture de milhares de linhas.

## D9 — Variação derivada do snapshot, não gravada (Fase 6, analyze rodada 2)
- **Contexto**: o data-model tinha colunas curinga para padrão e variação por componente (`standard_*`, `variance_*`), sem nomes exatos citáveis; gravar a variação duplicaria valores deriváveis.
- **Opções**: enumerar 24 colunas de padrão/variação; tabela de componentes; gravar só os componentes reais, os componentes unitários do padrão congelado e as peças boas e derivar a variação.
- **Escolha**: gravar os cinco componentes unitários do padrão (`standard_unit_*`) e `standard_unit_total`; a variação é calculada por `Variance::compute` a partir desses valores congelados.
- **Justificativa**: o resultado é determinístico e imutável (todos os insumos estão congelados), atende FR-021/SC-005 e evita redundância que poderia divergir.

## D10 — Recusa dos motivos `production_output*` na rota manual já garantida pelo contrato (Fase implement, T004/T007)
- **Contexto**: T004 pedia ver falhar o teste HTTP de recusa (`422`) dos motivos novos na rota manual de movimento de variante. A rota desserializa `reason` num enum fechado (`MovementReasonRequest`), que não conhece os motivos novos; o teste passa desde a primeira execução.
- **Opções**: alterar a rota só para ver o teste falhar; manter o enum fechado e registrar o teste como guarda de regressão.
- **Escolha**: manter o enum fechado (nenhuma mudança na rota) e registrar o teste como guarda; o teste de domínio (`production_output_reasons_have_contract_keys`) falhou antes da implementação, como exige o TDD.
- **Justificativa**: a recusa já era o comportamento; mudar código só para produzir um vermelho seria artificial. O teste impede que alguém acrescente os motivos ao enum manual.

## D11 — Testes HTTP do Ciclo 22 em submódulo do alvo `production_api` (Fase implement, T010)
- **Contexto**: D8 manda estender `tests/integration/production_api.rs` (5.400 linhas) e permite dividir em submódulos.
- **Escolha**: `tests/integration/production_api/completion.rs`, declarado com `#[path]` no fim de `production_api.rs`; reutiliza harness, fixture e helpers do arquivo-pai; mesmo comando (`cargo test --locked --test production_api`).
- **Justificativa**: evita duplicar a fixture e mantém os arquivos legíveis; não cria alvo novo no `Cargo.toml`.

## D12 — Soma das entregas lida depois do lock da ordem (Fase implement, T014)
- **Contexto**: em `READ COMMITTED`, uma subconsulta no mesmo `SELECT … FOR UPDATE` que espera o lock usa o snapshot anterior à espera e não vê a entrega confirmada por quem tinha o lock; o teto do planejado poderia ser ultrapassado em entregas simultâneas.
- **Escolha**: a regra usa a soma lida numa consulta própria depois do lock (`delivered_quantity`); a soma exibida na ordem (`good_quantity`, `scrap_quantity`) vem de subconsulta e é usada só para resposta.
- **Justificativa**: garante SC-001 (teste de entregas simultâneas) sem lock adicional.

## D13 — Ordem encerrada antes do congelamento, na mesma transação (Fase implement, T027)
- **Contexto**: o research R8 lista o congelamento antes da gravação de `closed`; o cabeçalho do snapshot exige `closed_at` (`NOT NULL`), e os fatos vêm do adapter de Production.
- **Opções**: passar o instante de encerramento à parte para o Costing; gravar a ordem como `closed` e só então ler os fatos e congelar.
- **Escolha**: liberar reservas → gravar `closed` (autor, instante, nota) → ler os fatos (que já trazem `closed_at`) → congelar → auditar, tudo na mesma transação.
- **Justificativa**: o resultado observável é idêntico (transação única, um snapshot por ordem); evita um parâmetro extra e garante que o snapshot copie exatamente o instante gravado na ordem.

## D14 — Rotas de custo das ordens no teste arquitetural de rotas de Production (Fase implement, T040)
- **Contexto**: o teste `production_routes_exist_only_under_the_admin_production_api` recusava qualquer rota com "production" fora do módulo de Production; as rotas do contrato `GET /api/v1/admin/costing/production-orders/...` e `/costing/reports/production-orders` são do Costing (research R1/R10).
- **Opções**: renomear as rotas do contrato; aceitar no teste rotas com "production" só sob `/api/v1/admin/costing/`.
- **Escolha**: o teste aceita rotas com "production" fora do módulo de Production apenas sob o prefixo do Costing; as contagens de rotas foram atualizadas (Production 30, Costing 11).
- **Justificativa**: mantém o contrato aprovado e a garantia de que Production não registra rotas fora do seu módulo.

## D15 — Período de relatório como tipo compartilhado de datas civis (Fase implement, T034)
- **Contexto**: Costing e Production validam o mesmo período (`from ≤ to`, até 366 dias); `CivilDate` já é o tipo compartilhado de datas em `src/resources.rs`, reexportado por ambos.
- **Escolha**: `ReportPeriod` e `CivilDate::days_since_unix_epoch` em `src/resources.rs`, com testes de unidade; 366 dias contados inclusive (`2025-01-01..2026-01-01` é aceito; `2024-12-31..2026-01-01` é recusado).
- **Justificativa**: evita duplicar a regra; o módulo já é o núcleo compartilhado de datas civis.

## D16 — Corpo opcional do encerramento (Fase implement, T028)
- **Contexto**: o contrato declara o corpo de `POST /close` como opcional; o `serde_json` não é dependência de produção e não pode ser adicionado.
- **Escolha**: o handler usa `Option<Json<CloseOrderRequest>>`: sem `Content-Type` equivale a `{}`; JSON inválido ou com campos extras → `403`/`422` depois da autorização.
- **Justificativa**: atende o contrato sem dependência nova.

## D17 — Matriz cross-tenant verde na primeira execução (Fase implement, T038)
- **Contexto**: T038 pede ver falhar as rotas ainda não cobertas; quando o teste foi escrito todas as rotas novas já existiam e já resolviam o tenant pela sessão.
- **Escolha**: manter o teste como guarda (404 idêntico ao inexistente em 7 rotas × 2 ordens, relatórios vazios para a outra loja), sem alterar código para produzir um vermelho artificial.
- **Justificativa**: o comportamento já era o exigido; o teste impede regressões.

## D18 — Nomes dos componentes OpenAPI ao incorporar o contrato do ciclo (Fase implement, T042)
- **Contexto**: o contrato do ciclo usa nomes genéricos (`ReasonRequest`, `ValidationError`, `Limit` com padrão 50, `CompletionOrderFields`) que diferem dos documentos existentes.
- **Escolha**: em `docs/openapi-admin-production.yaml` o estorno usa `ReverseEntryRequest`, a conclusão `CompleteOrderRequest`, a lista de entregas `EntryLimit`, os relatórios `ReportLimit` (padrão 50), as respostas de ordem `ProductionOrder` (com os campos aditivos) e a validação `Validation`; em `docs/openapi-admin-costing.yaml` as rotas novas usam `ReportLimit`, `OrderId`, `ClosedFrom`, `ClosedTo` e `VariantFilter`; em `docs/openapi-admin-inventory.yaml` a resposta de movimento usa `RecordedMovementReason` (motivos manuais + `production_output*`), mantendo `MovementReason` (pedido) sem os motivos de produção.
- **Justificativa**: reaproveita os componentes existentes com o mesmo significado e mantém o pedido manual sem os motivos exclusivos da produção.

## D19 — Revisão de autorização, PII e logs das rotas novas (Fase implement, T041)
- **Contexto**: FR-029 exige revisar autorização, dados pessoais e logs.
- **Resultado**: rotas de Production novas exigem `production.manage` (entregas, estorno, conclusão, encerramento) ou `production.read` (lista de entregas, relatório de produção), testadas por papel; custo real, variação e relatórios de custo exigem `costing.read` + `production.read` (`CostingOperation::ReadProduction`), testados com papéis sem `costing.read` (`403`) antes de qualquer leitura; respostas de Production verificadas sem campos de custo (`assert_no_cost_fields`); linhas de mão de obra do custo real trazem só `employee_id` (teste de chaves da linha); nenhum `tracing`/log novo nos módulos alterados e nenhum corpo de requisição registrado; `404` de outra loja idêntico ao inexistente (matriz T038).
- **Justificativa**: nenhuma correção foi necessária além do ajuste do teste arquitetural (D14).

## D20 — Tarefas da convergência 1 como testes-guarda (Fase converge, T046–T048)
- **Contexto**: a primeira rodada do converge apontou lacunas só de cobertura de teste (custo médio alterado depois do encerramento, auditoria do estorno de entrega, quantidades inválidas de entrega na rota HTTP); o comportamento já estava implementado.
- **Escolha**: acrescentar os testes em `tests/integration/production_api/completion.rs` sem alterar código de produção; os testes passaram na primeira execução.
- **Justificativa**: não há comportamento novo a implementar; alterar código só para obter um vermelho seria artificial (mesmo critério de D10 e D17).
