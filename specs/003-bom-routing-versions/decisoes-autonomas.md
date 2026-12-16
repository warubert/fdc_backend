# Decisões autônomas — Ciclo 18 (Ficha técnica e roteiro versionados por variante)

Decisões tomadas sem consulta ao usuário depois do clarify, com fase, contexto, opções, escolha e justificativa.

## D1 — Cabeçalho por variante para numerar e serializar (Fase 4, plan)

- **Contexto**: FR-002 exige números de versão nunca reaproveitados e FR-010 exige transições serializadas por variante.
- **Opções**: `MAX(version_number)+1`; tabela de cabeçalho por variante com contador e lock; isolamento `SERIALIZABLE`.
- **Escolha**: tabela `engineering_variant_specifications` com `next_version_number`, travada com `FOR UPDATE` em toda transição (R2, R4).
- **Justificativa**: não reaproveita número de rascunho excluído, dá um único ponto de lock (mesmo padrão do lock de linha do ADR-019) e o índice parcial continua como defesa final.

## D2 — Edição de rascunho por substituição integral com revisão otimista (Fase 4, plan)

- **Contexto**: FR-011 pede controle otimista; o spec não fixa a granularidade da edição.
- **Opções**: rotas por item/operação; `PUT` integral com `revision`.
- **Escolha**: `PUT` integral (observação, itens, operações) com `revision`; aprovação também exige `revision` (R5).
- **Justificativa**: menor superfície HTTP, alteração atômica e a aprovação confirma exatamente o conteúdo lido.

## D3 — Idempotency-Key na criação de versões (Fase 4, plan)

- **Contexto**: criar rascunho/revisão/cópia é um comando repetível; a constituição exige escopo e resultado de idempotência.
- **Opções**: sem chave (retry vira `409 draft_already_exists`); chave guardada na versão; chave guardada em tabela própria.
- **Escolha**: `Idempotency-Key` obrigatório, guardado em `engineering_creation_requests` para sobreviver à exclusão do rascunho; repetição igual devolve a versão original, diferente ou após exclusão → `409 idempotency_key_reused` (R6).
- **Justificativa**: mesmo padrão do ADR-019 e nunca trata duplicidade como sucesso sem verificar o pedido original.

## D4 — Revisão e cópia não verificam referências ativas (Fase 4, plan)

- **Contexto**: FR-021 recusa referências inativas novas ao salvar; não estava claro se a cópia conta como "nova".
- **Opções**: verificar na cópia; copiar como está e verificar na aprovação.
- **Escolha**: copiar como está; o `PUT` verifica só o que for novo/trocado e a aprovação verifica tudo (R12). FR-021 foi atualizado.
- **Justificativa**: permite copiar uma ficha com um material recém-inativado para então trocá-lo; nenhuma versão com referência inativa chega a ser aprovada.

## D5 — Máquina deve pertencer ao centro da operação, verificado no salvamento e na aprovação (Fase 4, plan)

- **Contexto**: máquina pertence a um centro (ADR-019) e pode mudar de centro.
- **Opções**: FK `(machine, work_center)` no banco; verificação pelo adapter do Resources.
- **Escolha**: verificação pelo adapter (`machine_profile_on_connection`) ao salvar máquina nova/trocada e ao aprovar; FK só `(tenant_id, machine_id)`. Versão aprovada não muda se a máquina mudar de centro depois.
- **Justificativa**: uma FK composta impediria a troca de centro já permitida pelo ADR-019; a versão aprovada é um registro histórico.

## D6 — Regras executadas sob lock dentro do repositório, chamando o domínio puro (Fase 4, plan)

- **Contexto**: estado ativo, unidade permitida e estado da versão só são confiáveis dentro da transação que grava.
- **Opções**: validar na aplicação antes da transação; Unit of Work genérico; repositório transacional que chama funções puras do domínio.
- **Escolha**: repositório transacional chamando as funções puras do domínio (R18), como o `StockValuationRepository`.
- **Justificativa**: evita janela de corrida sem expor `sqlx::Transaction` à aplicação e sem abstração nova.

## D7 — Limites, códigos HTTP e ADR-021 (Fase 4, plan)

- **Contexto**: o spec fixa 200 itens/100 operações; códigos refinados e número do ADR não estavam definidos.
- **Escolha**: códigos de R7; sequência 1–9.999; nome de operação 1–100; observação ≤ 1.000; paginação padrão 25/máx. 100 como os demais contextos; o ADR novo é o ADR-021 (o ADR-020 já existe).
- **Justificativa**: coerência com ADR-016/ADR-019 e convenções vigentes.

## D8 — Variante arquivada (Fase 4, plan)

- **Contexto**: FR-022 recusa rascunho, revisão, cópia e aprovação; não diz nada sobre editar ou excluir um rascunho já existente nem sobre tornar obsoleta.
- **Opções**: bloquear tudo; bloquear só criação e aprovação.
- **Escolha**: bloquear criação (inclusive como destino de cópia) e aprovação; permitir consulta, edição e exclusão de rascunho existente e tornar obsoleta (R12).
- **Justificativa**: nenhuma dessas operações torna vigente algo para uma variante arquivada; tornar obsoleta só reduz o que está vigente.

## D9 — Repetição de `PUT` e terminologia "número de edição" (Fase 6, analyze rodada 1)

- **Contexto**: o analyze apontou que "revisão" era usada para o contador de edição e para a nova versão, e que a repetição de um `PUT` já aplicado não tinha resultado definido.
- **Opções**: renomear o campo da API; manter `revision` na API e chamar de "número de edição" no texto; tornar o `PUT` idempotente por chave.
- **Escolha**: manter `revision` na API, "número de edição" no spec; repetir um `PUT` já aplicado responde `409 stale_revision` e o cliente relê.
- **Justificativa**: menor mudança; o controle otimista já impede aplicar duas vezes, e o resultado da repetição passa a ser explícito.

## D10 — `source_version_id` nulo após excluir a origem e `NO ACTION` como alternativa na remoção do tenant (Fase 6, analyze rodada 1)

- **Contexto**: o `CHECK` de origem do data-model contradizia a nota de exclusão da origem; e FKs `RESTRICT` podem impedir a remoção do tenant em cascata.
- **Escolha**: `CHECK (origin <> 'empty' OR source_version_id IS NULL)`, `ON DELETE SET NULL (source_version_id)` e o gatilho de imutabilidade permite só essa alteração em versões aprovadas/obsoletas; se o teste de remoção do tenant falhar com `RESTRICT`, usar `NO ACTION` nessas FKs.
- **Justificativa**: excluir rascunho é permitido (FR-007) e não pode deixar referência órfã; `NO ACTION` mantém a proteção contra remoção isolada e é verificada no fim do comando.

## D11 — Teste de permissões exatas do `production_manager` (Fase implement, T010)

- **Contexto**: `tests/unit/identity.rs` já fixava a lista exata de permissões do `production_manager` (Ciclo 17); ADR-021/R15 acrescentam `engineering.read` e `engineering.manage` a esse papel.
- **Opções**: manter o teste antigo e criar outro; adaptar a lista exata do teste existente.
- **Escolha**: adaptar a lista exata (acrescentando as duas permissões) e criar testes novos para as chaves, a matriz do ADR-021 e a ausência de mudança nas permissões dos demais papéis.
- **Justificativa**: a lista exata continua exata (não foi enfraquecida); só passa a refletir a decisão registrada no ADR-021.

## D12 — "Referência nova ou trocada" no `PUT` (Fase implement, T020)

- **Contexto**: FR-021 aceita manter no rascunho uma referência que ficou inativa, mas recusa incluir ou trocar para referência inativa; não define a comparação.
- **Opções**: comparar por posição/sequência; comparar pelo ID presente em qualquer entrada do conteúdo atual.
- **Escolha**: material, centro ou máquina é "novo" quando o ID não aparece em nenhuma entrada do conteúdo atual do rascunho; a coerência máquina × centro é exigida quando o par (centro, máquina) não existe no conteúdo atual. A aprovação verifica tudo.
- **Justificativa**: reordenar ou renumerar operações não pode bloquear um rascunho que já continha a referência; a aprovação continua com a verificação completa (FR-009).

## D13 — Observação de revisão e cópia (Fase implement, T027)

- **Contexto**: o contrato aceita `notes` opcional na criação; não diz o que acontece quando uma revisão/cópia não informa `notes`.
- **Escolha**: sem `notes` no pedido, a revisão/cópia herda a observação da versão de origem; com `notes`, usa a informada.
- **Justificativa**: revisão e cópia duplicam o conteúdo "como está" (FR-008); a observação faz parte do conteúdo substituído no `PUT`.

## D14 — Coluna `base_unit_code` nos itens (Fase implement, T006)

- **Contexto**: o contrato expõe `Item.base_unit`, mas o data-model não guardava a unidade-base do item; ler a unidade-base atual do Materials no `GET` faria Engineering depender do estado atual de outro contexto para exibir histórico.
- **Opções**: consultar Materials a cada leitura; guardar a unidade-base no item.
- **Escolha**: `engineering_specification_items.base_unit_code` gravado com o item, com FK composta para a conversão-base do material (RESTRICT); `data-model.md` atualizado.
- **Justificativa**: a versão aprovada é um snapshot imutável (FR-006) e a leitura não toca tabelas de outro contexto.

## D15 — Referência inexistente no relatório do domínio (Fase implement, T020)

- **Contexto**: o relatório de referências é montado pelos adapters; uma referência de outro tenant ou inexistente simplesmente não aparece nele.
- **Escolha**: erro de domínio `ReferenceNotFound`, mapeado para `NotFound` (`404` idêntico ao de ID inexistente), verificado antes das regras de estado das referências.
- **Justificativa**: FR-025/SC-003 exigem que recursos de outro tenant, inclusive no corpo, respondam como inexistentes.

## D16 — Remoção do tenant com insumos nos testes (Fase implement, T018/T019)

> Superada por D20: a remoção do tenant com insumos foi corrigida nesta PR (migration 0024).

- **Contexto**: `materials` não referencia `tenants` diretamente (só via `materials_categories`, com `RESTRICT`), então a remoção de um tenant com insumos já falhava antes deste ciclo; o teste de remoção do tenant (R9) não podia usar insumos, e a limpeza dos testes HTTP não podia depender da cascata.
- **Opções**: alterar o schema de Materials (fora do escopo); trocar FKs de Engineering para `NO ACTION` (não resolve o problema de Materials); testar a cascata de Engineering com um tenant sem insumos e limpar os testes HTTP explicitamente.
- **Escolha**: o teste de migration remove um tenant com versões aprovadas/obsoletas, operações, cabeçalho e pedido de criação (sem insumos) e confirma que Engineering não bloqueia a cascata, sem precisar de `NO ACTION` (D10 fica sem efeito). A limpeza de `engineering_api` remove as linhas de Engineering numa transação com `session_replication_role = replica` (base dedicada de teste) e os insumos explicitamente, como `inventory_api`.
- **Justificativa**: mantém o escopo do ciclo e a proteção contra exclusão direta; a lacuna de Materials é anterior e fica registrada como limitação.

## D17 — Base dedicada do ciclo para os testes locais (Fase implement, T018)

- **Contexto**: a base local `fdc_backend_test` está parada na migration 0013 e a 0021 falha nela (estado antigo do ambiente, não deste ciclo); os ciclos anteriores usaram bases dedicadas por ciclo (`fdc_backend_cycle17_test` etc.).
- **Escolha**: criar a base vazia `fdc_backend_cycle18_test` no PostgreSQL do Compose e usá-la em `TEST_DATABASE_URL`/`DATABASE_URL`; nenhuma base existente foi alterada.
- **Justificativa**: não destrutivo e reproduzível; segue o padrão dos ciclos anteriores.

## D18 — Ordem TDD em US3/US4 (Fase implement, T024–T032)

- **Contexto**: `make_obsolete`, `is_deletable` e `derive_from` foram escritos junto com o domínio da US2 (T020) porque o fake da US2 já precisava de revisão para o teste de aprovação; a cópia (US4) usa o mesmo caminho de criação implementado em T022/T029.
- **Escolha**: os testes de T024, T030 e T031 foram escritos e, como passaram de imediato, validados por mutação (quebrar `is_deletable`, a origem do `derive_from` e o repasse de `source_version_id` fez os testes falharem; código restaurado). Os testes de T025, T026 e T033/T034 foram observados em Red (métodos/rotas ausentes) antes da implementação.
- **Justificativa**: registra com honestidade onde o Red não foi observado e demonstra que os testes detectam a regressão.

## D19 — Leituras sem lock e aprovação repetida (Fase implement, T022/T035)

- **Contexto**: listar, obter e obter vigente não mudam estado; aprovar uma versão já aprovada deve devolver a versão sem evento (FR-028), mas o pedido traz `revision`.
- **Escolha**: leituras usam `variant_exists_on_connection` (sem lock) e consultas simples; aprovar versão já aprovada devolve a versão sem verificar `revision` (o número de edição só vale para rascunho); tornar obsoleta uma versão já obsoleta idem.
- **Justificativa**: menor contenção nas leituras; a repetição de um comando aplicado é idempotente por estado (R5), como no contrato.

## D20 — Remoção do tenant com insumos corrigida nesta PR (pedido do usuário, após o converge)

- **Contexto**: a limitação registrada em D16 (remover um tenant com insumos falhava) foi incluída nesta PR por pedido explícito do usuário. D16 fica superada.
- **Opções**: só acrescentar FKs `tenant_id → tenants ON DELETE CASCADE` (insuficiente: FKs `RESTRICT` internas são verificadas antes de a cascata alcançar as linhas que referenciam); trocar FKs para `CASCADE` (permitiria apagar um insumo em uso e levar o histórico junto); acrescentar as FKs de tenant e trocar as FKs internas `RESTRICT` da cadeia para `NO ACTION`.
- **Escolha**: migration `0024_tenant_removal_cascade.sql` acrescenta `tenant_id → tenants ON DELETE CASCADE` a 11 tabelas (insumos, conversões, estoque de insumos, valorizações, limites, pedidos, itens, recebimentos e itens de recebimento) e troca as FKs `RESTRICT` internas dessa cadeia e as de Engineering para material/conversão por `NO ACTION`. FKs para `users` não mudam.
- **Justificativa**: `NO ACTION` é verificada no fim do comando: a remoção isolada de um insumo, categoria ou conversão em uso continua recusada (testado), e só a remoção do tenant inteiro, que apaga as duas pontas no mesmo comando, é aceita. Teste novo `tenant_removal_cascades_through_materials_inventory_procurement_and_engineering`; a limpeza de `engineering_api` deixou de usar `session_replication_role = replica`.
