# Decisões autônomas — Ciclo 20 (ordens de produção: planejamento e reserva)

Decisões tomadas sem consulta ao usuário depois do clarify, conforme a regra de autonomia da skill `desenvolver-com-speckit`. Cada entrada traz fase, contexto, opções consideradas, escolha e justificativa.

## D1 — Branch do ciclo (Fase 1)
- **Contexto**: AGENTS.md exige branch própria por ciclo a partir de `origin/main`; árvore limpa e `main` = `origin/main`.
- **Opções**: trabalhar em `main`; criar branch do ciclo.
- **Escolha**: `feat/parte-1-ciclo-20-ordens-producao`, a partir de `origin/main`, no padrão dos ciclos anteriores.
- **Justificativa**: regra explícita do projeto; criação de branch não é destrutiva.

## D2 — Política de consumo acima do planejado (Fase 4, ADR-023)
- **Contexto**: P1-95/P1-100 pedem a política; não foi uma das 5 perguntas do clarify.
- **Opções**: recusar consumo acima da reserva; aceitar consumindo a disponibilidade livre, com motivo; aceitar sem verificação.
- **Escolha**: aceitar no Ciclo 21: o consumo baixa primeiro a reserva da ordem; o excedente exige motivo, é marcado como consumo acima do planejado e só é aceito se o saldo físico cobrir (regra de saldo não negativo do ADR-018), sem invadir reservas de outras ordens (disponível livre ≥ excedente).
- **Justificativa**: registra o consumo real (§5.11), não quebra reservas de outras ordens e mantém auditoria; é a opção mais conservadora que não trava a fábrica.

## D3 — Idempotência dos apontamentos (Fase 4, ADR-023)
- **Contexto**: P1-95 pede a política; aplicada nos Ciclos 21 e 22.
- **Escolha**: todo apontamento (consumo, tempo, perda, refugo, conclusão) exige `Idempotency-Key` UUID única por loja e por tipo de apontamento; mesma chave e mesmos dados devolvem o original sem nova gravação; dados diferentes → `409 idempotency_key_reused`.
- **Justificativa**: mesmo padrão de movimentos de estoque, fixação de custo padrão e criação de ficha (ADR-018/021/022).

## D4 — Ordem iniciada não pode ser cancelada (Fase 4)
- **Contexto**: o plano lista cancelamento; não diz até quando.
- **Opções**: cancelar em qualquer estado aberto; cancelar só antes de iniciar.
- **Escolha**: cancelamento só em `draft`, `planned` e `released`; ordem iniciada termina por conclusão/encerramento (Ciclo 22), que libera reservas remanescentes.
- **Justificativa**: consumo e apontamentos já registrados não podem ficar sem destino de custo; mais conservador.

## D5 — Reserva sem FK para a ordem (Fase 4, research R5)
- **Contexto**: a reserva pertence ao Inventory e aponta a ordem de origem.
- **Opções**: FK composta para `production_orders`; origem genérica (`origin_kind`, `origin_id`) sem FK.
- **Escolha**: origem genérica sem FK, com unicidade por origem e material; integridade garantida pelo adapter do Inventory chamado só pela Production na mesma transação.
- **Justificativa**: evita dependência de esquema do contexto dono (Inventory) para o consumidor (Production); permite outras origens futuras (Parte 2) sem nova FK.

## D6 — Verificação de referências inativas só na liberação (Fase 4)
- **Contexto**: ADR-021 permite que referências fiquem inativas depois da aprovação.
- **Escolha**: criação e planejamento não verificam material/centro/máquina inativos; a liberação verifica (com `FOR SHARE`) e recusa `inactive_reference`.
- **Justificativa**: é na liberação que o material é comprometido; o consumo do Ciclo 21 recusaria material inativo; evita bloquear o planejamento por algo que pode ser reativado.

## D7 — Disponibilidade da ordem só depois de planejada (Fase 4)
- **Contexto**: em rascunho não há snapshot nem necessidade congelada.
- **Escolha**: `GET /orders/{id}/availability` responde para ordens planejadas ou posteriores (exceto canceladas); rascunho e cancelada → `409 not_planned`.
- **Justificativa**: evita calcular a partir de uma versão que ainda pode mudar e mantém um único cálculo (snapshot).

## D8 — Liberação e cancelamento sem `revision` (Fase 4)
- **Contexto**: edição e planejamento usam `revision`; liberação/cancelamento não alteram conteúdo.
- **Escolha**: liberar e cancelar não exigem `revision`; são idempotentes no estado de destino e serializados pelo lock da ordem.
- **Justificativa**: o conteúdo já está congelado no planejamento; repetição segura é mais útil que controle otimista aqui.

## D9 — Necessidade arredondada para cima (Fase 2/4)
- **Contexto**: a necessidade total pode ter mais de 6 casas.
- **Escolha**: arredondar para cima a 6 casas.
- **Justificativa**: nunca reservar menos do que a ficha exige.

## D10 — Número do ADR e detalhe da ordem (Fase 4)
- **Escolha**: ADR-023 (próximo número livre). O detalhe da ordem lista as reservas da ordem ativas e liberadas, com estado, para auditoria; a disponibilidade por material lista só as ativas.
- **Justificativa**: trilha completa no detalhe; disponibilidade só considera ativas (FR-014).

## D11 — Custo planejado de ordem fora do Ciclo 20 (Fase 6, analyze rodada 1)
- **Contexto**: o ADR-022 lista "custo planejado de ordem (Ciclo 20)" no fora do escopo do Ciclo 19, sugerindo que o Ciclo 20 o entregaria; o aceite de P1-95 a P1-99 no plano da Parte 1 não o inclui.
- **Opções**: implementar custo planejado no Ciclo 20; deixar fora e corrigir a nota do ADR-022.
- **Escolha**: deixar fora; a nota de status do ADR-022 registra que o custo planejado de ordem não está no aceite do Ciclo 20 e que a comparação padrão × real do Ciclo 22 usa o custo padrão congelado na liberação.
- **Justificativa**: o plano da Parte 1 é a fonte do aceite; não expandir escopo; a valorização escolhida no clarify (padrão + variação) dispensa um custo planejado separado.

## D12 — Auditoria sem detalhes (Fase 6, analyze rodada 1)
- **Contexto**: `record_audit_event_on_connection` grava só ação, tipo e entidade.
- **Escolha**: eventos da ordem sem detalhes; a trilha das reservas fica nas linhas de `inventory_material_reservations` (autor, instante e motivo de criação/liberação). Nenhuma mudança no adapter do Identity.
- **Justificativa**: não ampliar a tabela de auditoria de outro contexto sem necessidade; a informação já é rastreável.

## D13 — Edição de rascunho com variante arquivada (Fase 6, analyze rodada 1)
- **Escolha**: permitida (quantidade, prazo, observação); atualizar especificação, planejar e liberar são recusados com `archived_variant`.
- **Justificativa**: editar rascunho não compromete material nem especificação; mantém o cancelamento e a correção possíveis.

## D14 — Ordem de execução das tarefas de domínio e aplicação (implement, rodada 1)
- **Fase**: implement.
- **Contexto**: T014 define a porta `ProductionRepository`, que devolve `ProductionOrderRecord` com o agregado `ProductionOrder` de T016; os testes de domínio de liberação (T024) e cancelamento (T035) e os testes de aplicação de US3–US5 (T026, T037, T043) usam a mesma porta.
- **Opções**: seguir a numeração estrita (porta antes do agregado); escrever o domínio completo e os testes de aplicação de todas as histórias em lote, cada lote com Red confirmado antes do Green.
- **Escolha**: T015/T016 antes de T014; T024/T035 escritos e confirmados em Red logo depois de T016 (Green em T025/T036); os testes de aplicação de T017/T026/T037/T043 (parte Production) escritos juntos, Red por compilação e Green com a implementação completa do serviço. Os adapters e rotas de cada história seguiram a ordem das histórias, sempre depois do teste HTTP ou de migration em Red.
- **Justificativa**: a porta depende do tipo do agregado; o ciclo Red → Green foi preservado por lote sem implementar comportamento antes de observar a falha.

## D15 — `revision` incrementado em toda mudança efetiva (implement)
- **Fase**: implement.
- **Contexto**: o data-model define o incremento em `edit`, `refresh_specification` e `plan`; não diz nada sobre `release` e `cancel`.
- **Opções**: incrementar só nas operações de rascunho; incrementar em toda mudança efetiva do agregado.
- **Escolha**: `plan`, `release` e `cancel` efetivos também incrementam; repetições idempotentes (`AlreadyInState`) não alteram nada.
- **Justificativa**: `revision` funciona como versão monotônica do agregado para controle otimista dos ciclos seguintes; não muda o contrato (liberar e cancelar continuam sem `revision`, D8).

## D16 — FKs de referência `NO ACTION` (implement, T013)
- **Fase**: implement.
- **Contexto**: o data-model cita `RESTRICT` para variante, versão, custo padrão, centro e máquina; a remoção do tenant apaga as duas pontas no mesmo comando.
- **Opções**: `RESTRICT` (recusa até na cascata do tenant); `NO ACTION` (verificação no fim do comando).
- **Escolha**: `NO ACTION` para variante, versão, custo padrão, material, centro e máquina; `RESTRICT` só para `users`.
- **Justificativa**: mesma técnica da 0024/0025: remoção isolada continua recusada (testado) e a cascata do tenant funciona (testado).

## D17 — Identificador malformado no caminho (implement, T023/T046)
- **Fase**: implement.
- **Contexto**: R12 fixa a ordem `401 → 403 → 422`; o extractor padrão do Axum responde 400 a um UUID inválido antes da autenticação.
- **Escolha**: as rotas de Production usam `Result<Path<Uuid>, PathRejection>` e respondem `422 validation_error` depois de autenticar e autorizar. *Revisada no converge (D21)*: a nova rota de disponibilidade do Inventory também segue `401 → 403 → 422`.
- **Justificativa**: contrato de Production cumprido; ver D21 para a rota do Inventory.

## D18 — Idempotência da criação comparada com a ordem gravada (implement, T022)
- **Fase**: implement.
- **Contexto**: R8 compara "mesmo pedido (variante, quantidade, prazo, observação)"; a ordem pode ser editada depois de criada.
- **Opções**: guardar uma impressão do pedido original; comparar com os campos atuais da ordem.
- **Escolha**: comparar com os campos atuais; se o rascunho foi editado, repetir a criação com o corpo original responde `409 idempotency_key_reused`.
- **Justificativa**: sem coluna extra; a repetição da criação acontece logo após a resposta perdida, antes de qualquer edição; a resposta conflitante nunca cria uma segunda ordem.

## D19 — Onde ficam os testes HTTP da disponibilidade por material (implement, T045)
- **Fase**: implement.
- **Contexto**: T045 pede os casos da disponibilidade em `tests/integration/inventory_api.rs`; reservas exigem o mundo de Production (ficha, padrão, ordem liberada) e bloqueiam a limpeza do `inventory_api`, que apaga materiais individualmente.
- **Escolha**: `inventory_api` cobre material sem movimento (`on_hand` 0), material de outro tenant e inexistente com `404` idêntico, leitura do auditor e disponibilidade igual ao saldo sem reservas (respostas existentes inalteradas); `production_api` cobre reservas com origem, `production_manager` → `403`, saída manual abaixo do reservado aceita, disponível negativo e nova liberação recusada (FR-024).
- **Justificativa**: cada fluxo roda onde as pré-condições existem, sem enfraquecer a limpeza dos testes existentes.

## D20 — Leituras com fotografia única (implement, T022/T033)
- **Fase**: implement.
- **Contexto**: o detalhe da ordem e a disponibilidade leem ordem, snapshot, reservas e saldos em várias consultas.
- **Escolha**: transação `REPEATABLE READ, READ ONLY` curta nessas leituras.
- **Justificativa**: evita ver estado e snapshot de momentos diferentes durante um planejamento ou liberação concorrente, sem lock.

## D21 — Identificador malformado na disponibilidade por material (converge rodada 1, T054)
- **Fase**: converge.
- **Contexto**: `contracts/inventory-availability.yaml` lista `422` e FR-027 exige `401 → 403 → 422` em toda operação, mas a rota nova do Inventory respondia `400` antes da autenticação (D17) e o OpenAPI publicado omitia o `422`.
- **Opções**: (a) manter a convenção do módulo e corrigir o contrato do spec; (b) aplicar `401 → 403 → 422` só na rota nova, sem mexer nas rotas existentes do Inventory.
- **Escolha**: (b). `InventoryService::reject_malformed_material_availability` autoriza (`inventory.stock.read`) e só então devolve `Validation`; o handler usa `Result<Path<Uuid>, PathRejection>`; `docs/openapi-admin-inventory.yaml` documenta o `422` na rota.
- **Justificativa**: cumpre FR-027 e o contrato do spec; FR-024 proíbe mudar as rotas de estoque existentes, então elas continuam como estão.
