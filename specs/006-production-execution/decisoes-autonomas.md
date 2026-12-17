# Decisões autônomas — Ciclo 21 (execução da produção e apontamentos)

Decisões tomadas sem consulta ao usuário depois do clarify, conforme a regra de autonomia da skill `desenvolver-com-speckit`. Cada entrada traz fase, contexto, opções consideradas, escolha e justificativa.

## D1 — Branch do ciclo (Fase 1)
- **Contexto**: AGENTS.md exige branch própria por ciclo a partir de `origin/main`; árvore limpa e `main` = `origin/main` (inclui o Ciclo 20).
- **Opções**: trabalhar em `main`; criar branch do ciclo.
- **Escolha**: `feat/parte-1-ciclo-21-execucao-producao`, a partir de `origin/main`.
- **Justificativa**: regra explícita do projeto; criação de branch não é destrutiva.

## D2 — Devolução de saída sem custo (Fase 4)
- **Contexto**: o estorno de consumo/perda devolve "pelo mesmo valor da saída original" (clarify Q1); se a saída original foi sem custo (material sem custo), não há valor a devolver.
- **Opções**: devolver sem valor sempre; devolver como entrada sem custo informado, seguindo o ADR-018 (entra pelo custo médio se o item tiver custo naquele momento, senão sem valor).
- **Escolha**: entrada sem custo informado, regra do ADR-018.
- **Justificativa**: não cria regra nova de valorização no Inventory; mantém a invariável de que entrada sem custo em item valorizado usa o custo médio.

## D3 — Perda de material não baixa a reserva (Fase 4)
- **Contexto**: ADR-023 diz que perda além da planejada é registrada separadamente do consumo planejado; não diz de onde sai.
- **Opções**: baixar a reserva da ordem primeiro; usar só a disponibilidade livre.
- **Escolha**: a perda usa só a disponibilidade livre e o saldo físico, como o excedente do consumo (D2 do ADR-023); a reserva continua para o consumo planejado.
- **Justificativa**: perda é além do planejado; baixar a reserva faria o consumo planejado posterior parecer excedente e distorceria a comparação padrão × real do Ciclo 22.

## D4 — Material fora da ficha (Fase 3 → spec)
- **Contexto**: o clarify decidiu aceitar consumo/perda de material fora do snapshot como acima do planejado.
- **Escolha**: o código `material_not_in_order` não existe; o caso é tratado pela regra de excedente (`reason_required`, `insufficient_availability`). A ordem continua sem reserva para esse material.
- **Justificativa**: decisão do usuário; menor superfície de erro.

## D5 — Parte coberta pela reserva exige só saldo físico (Fase 5, implement T006)
- **Contexto**: o consumo baixa primeiro a reserva da ordem; o excedente exige disponibilidade livre (D2 do ADR-023). Não estava explícito o que se exige da parte coberta pela reserva.
- **Opções**: exigir disponibilidade livre também para a parte reservada; exigir só saldo físico ≥ quantidade.
- **Escolha**: `ConsumptionSplit::evaluate` exige `on_hand ≥ quantidade total` e `disponível livre ≥ excedente`.
- **Justificativa**: a parte reservada já está separada para a ordem; exigir disponibilidade livre para ela contaria a reserva duas vezes.

## D6 — `TransitionOutcome::AlreadyInState` (Fase 5, implement T011)
- **Contexto**: os artefatos falavam em resultado "Unchanged" para repetição de transição; o domínio do Ciclo 20 já tinha `TransitionOutcome::{Applied, AlreadyInState}`.
- **Escolha**: reutilizar `AlreadyInState`.
- **Justificativa**: evita um segundo tipo com o mesmo significado.

## D7 — PK `(tenant_id, id)` nas tabelas novas (Fase 5, implement T002)
- **Contexto**: as tabelas de apontamento precisam de FKs compostas para impedir referência cruzada entre lojas.
- **Escolha**: PK `(tenant_id, id)` em pausas e nas cinco tabelas de apontamento, com FKs compostas para ordem e operação.
- **Justificativa**: mesmo padrão das tabelas de Production do Ciclo 20; a constraint protege o tenant scope no banco.

## D8 — Posição dos `422` dependentes de dados (Fase 5, implement T020/T026)
- **Contexto**: a ordem `401 → 403 → 422 → chave → 404 → 409` vale para o formato. Unidade não habilitada no material e data de trabalho anterior ao início da ordem só podem ser avaliadas depois de achar o material/ordem/recurso.
- **Opções**: responder `404` antes; responder `422` antes de checar existência.
- **Escolha**: o `422` dependente de dados vem depois dos `404` (ordem, operação, recurso, material) e antes dos `409`.
- **Justificativa**: não revela dados de outra loja (um material estrangeiro responde `404`, nunca `422` sobre sua unidade) e mantém os `409` de regra por último.

## D9 — Transições de operação não alteram a `revision` da ordem (Fase 5, implement T013)
- **Contexto**: a `revision` do Ciclo 20 protege a edição do rascunho.
- **Escolha**: start/pause/resume da ordem e transições de operação não incrementam a `revision`.
- **Justificativa**: só o rascunho é editável por revisão; incrementá-la na execução não protege nada e quebraria clientes que guardam a revisão do planejamento.

## D10 — `consumed_quantity` exposto nas reservas (Fase 5, implement T009)
- **Contexto**: a disponibilidade passou a descontar só o restante da reserva.
- **Escolha**: as respostas de reserva (ordem e disponibilidade do Inventory) ganham `consumed_quantity`, campo aditivo.
- **Justificativa**: sem ele, `quantity` e `reserved` deixariam de fechar a conta para o cliente.

## D11 — Formato das operações (Fase 5, implement T013/T014)
- **Contexto**: o contrato do ciclo define `OrderOperation` para a resposta das transições de operação; as operações dentro da ordem já tinham os campos do Ciclo 20.
- **Escolha**: as operações dentro da ordem mantêm os campos do Ciclo 20 e ganham `started_at`, `completed_at` e `status_changed_at`; a resposta das transições de operação é exatamente `OrderOperation`. No OpenAPI publicado, o `ExecutionOrder` do contrato do ciclo foi incorporado como campos aditivos de `ProductionOrder`.
- **Justificativa**: mudança aditiva, sem quebrar o contrato do Ciclo 20.

## D12 — Submódulos `infrastructure/{execution, entries}.rs` (Fase 5, implement)
- **Contexto**: `src/production/infrastructure.rs` já tinha mais de mil linhas.
- **Escolha**: as transições ficam em `src/production/infrastructure/execution.rs` e os apontamentos em `src/production/infrastructure/entries.rs`, ambos privados ao adapter.
- **Justificativa**: coesão sem novas abstrações; o teste arquitetural (T039) cobre os dois arquivos.

## D13 — Estorno de material inativo (Fase 5, implement T021)
- **Contexto**: o registro de movimento do Inventory recusa material inativo.
- **Escolha**: o estorno de consumo/perda de material inativo responde `409 inactive_reference`, sem gravar nada.
- **Justificativa**: respeita a regra do dono (Inventory/Materials); reativar o material permite o estorno.

## D14 — Refugo não exige operação iniciada (Fase 5, implement T032)
- **Contexto**: o refugo aceita operação opcional.
- **Escolha**: exige ordem `in_progress` e, quando informada, uma operação da ordem, em qualquer estado.
- **Justificativa**: refugo é contagem de peças, não apontamento de tempo; a regra de operação iniciada vale só para mão de obra e máquina (clarify).

## D15 — Uso de materiais (Fase 5, implement T038)
- **Contexto**: o contrato pede linhas por material da ficha e por material apontado fora dela, líquidas de estornos.
- **Escolha**: as linhas da ficha vêm na posição do snapshot; as de fora, depois, ordenadas por identificador. Material fora da ficha cujos apontamentos foram todos estornados continua listado com totais zero. `consumed_from_reservation` vem de `consumed_quantity` da reserva (já líquido de estornos); `remaining_reserved` só conta reservas ativas.
- **Justificativa**: ordem determinística e trilha visível; uma consulta agregada, sem N+1.

## D16 — OpenAPI dos motivos de movimento de material (Fase 6, polish T040)
- **Contexto**: T040 pedia os motivos `production_*` em `docs/openapi-admin-inventory.yaml`, mas os movimentos de material estão documentados em `docs/openapi-admin-materials.yaml` (`MovementReason`).
- **Escolha**: os motivos foram adicionados a `MovementReason` em `openapi-admin-materials.yaml` (a `UserMovementReason` da rota manual não muda); `openapi-admin-inventory.yaml` ganhou `consumed_quantity` e a nova fórmula da disponibilidade.
- **Justificativa**: documentar onde o contrato está de fato.

## D17 — Cobertura de Inventory em T019 (Fase 5, implement)
- **Contexto**: T019 previa verificar a listagem de movimentos com `production_consumption` e a disponibilidade.
- **Escolha**: coberto em `tests/integration/production_api.rs` (`consumption_takes_the_reservation_first_and_reverses_exactly`, `availability_counts_only_the_remaining_reservation`), que exercitam as rotas reais do Inventory; `inventory_api.rs` ganhou o teste de guarda T037.
- **Justificativa**: o cenário precisa de uma ordem em andamento, cujo fixture está em `production_api`.

## D18 — Artefato `src/production/infrastructure/17` (Fase 5, retomada)
- **Contexto**: o coordenador mencionou um arquivo não rastreado `src/production/infrastructure/17`.
- **Escolha**: verificado; o arquivo não existe. O diretório contém só `execution.rs` e `entries.rs`, intencionais.
- **Justificativa**: nada a remover.

## D19 — Contagem de rotas do teste arquitetural (Fase 5, implement T039)
- **Contexto**: `production_routes_exist_only_under_the_admin_production_api` fixava 7 caminhos (Ciclo 20).
- **Escolha**: atualizado para `7 + 18`, com o detalhamento das rotas do Ciclo 21 no comentário.
- **Justificativa**: o teste conta caminhos registrados; a mudança acompanha o contrato aprovado, sem enfraquecer a verificação de prefixo.

## D20 — Ordem das verificações do estorno (Fase 5, converge rodada 1 → T044)
- **Contexto**: o converge encontrou que o estorno checava a ordem `in_progress` (`409`) antes de achar o apontamento (`404`), contra a ordem `404 → 409` de FR-027.
- **Opções**: manter (sem vazamento entre lojas, pois a ordem já é do tenant); reordenar.
- **Escolha**: reordenar: ordem (`404`) → apontamento na ordem (`404`) → `order_not_in_progress` → `already_reversed`.
- **Justificativa**: alinha o estorno aos demais apontamentos e ao contrato; coberto por teste HTTP que falhou antes da correção.

## Rodadas do converge
- Converge rodada 1: 1 tarefas anexadas (T044, FR-027, ordem 404 → 409 no estorno)
- Converge rodada 2: 0 tarefas anexadas (Converged; `tasks.md` byte a byte inalterado; todos os gates verdes na mesma rodada)
