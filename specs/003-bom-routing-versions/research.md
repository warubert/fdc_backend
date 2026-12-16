# Research: Ficha técnica e roteiro versionados por variante (Ciclo 18)

Cada item: decisão, justificativa e alternativas. Decisões de produto vêm do clarify (spec, sessão 2026-12-16); as técnicas estão também em [decisoes-autonomas.md](decisoes-autonomas.md).

## R1 — Nome e fronteira do contexto

- **Decisão**: módulo `engineering` (Product Engineering, arquitetura §5.9): `src/engineering.rs` (domínio puro), `src/engineering/application.rs` (casos de uso e portas), `src/engineering/infrastructure.rs` (PostgreSQL), `src/presentation/engineering.rs` (HTTP). Tabelas com prefixo `engineering_`. Rotas sob `/api/v1/admin/engineering`. Permissões `engineering.read`/`engineering.manage` (clarify).
- **Justificativa**: segue a convenção dos contextos existentes (`materials`, `resources`) e o nome das permissões decidido no clarify.
- **Alternativas**: `product_engineering` (longo, sem ganho); colocar dentro de `catalog` (viola o ownership do ADR-017).

## R2 — Modelo de versão: ficha e roteiro juntos, cabeçalho por variante

- **Decisão**: uma tabela de cabeçalho por variante, `engineering_variant_specifications (tenant_id, variant_id, next_version_number)`, criada na primeira versão da variante; versões em `engineering_specification_versions` com `version_number` único por variante; itens em `engineering_specification_items`; operações em `engineering_specification_operations`. A versão contém os dois (clarify).
- **Justificativa**: o cabeçalho é a unidade de consistência (agregado "especificação da variante"): numeração sem reaproveitar números (inclusive de rascunhos excluídos) e ponto único de lock para serializar transições (R4).
- **Alternativas**: `MAX(version_number)+1` sem cabeçalho (reaproveitaria número de rascunho excluído e exigiria lock em várias linhas); versões separadas de ficha e roteiro (rejeitada no clarify).

## R3 — Invariantes de estado no banco

- **Decisão**: `status IN ('draft','approved','obsolete')`; índice único parcial `(tenant_id, variant_id) WHERE status = 'approved'` (uma vigente) e `(tenant_id, variant_id) WHERE status = 'draft'` (um rascunho aberto); `CHECK` de coerência entre estado e colunas de aprovação/obsolescência (`approved_at/approved_by` presentes sse status ≠ draft; `obsoleted_at/obsoleted_by` presentes sse status = obsolete).
- **Justificativa**: FR-004 exige que o armazenamento garanta as unicidades mesmo sob concorrência; o `CHECK` impede estados incoerentes.
- **Alternativas**: só verificação na aplicação (insuficiente sob concorrência).

## R4 — Concorrência das transições

- **Decisão**: criar rascunho/revisão/cópia, excluir rascunho, aprovar e tornar obsoleta começam travando a linha do cabeçalho da variante com `SELECT ... FOR UPDATE` (criando-a com `INSERT ... ON CONFLICT DO NOTHING` antes do lock quando ainda não existir). Aprovação: dentro da mesma transação, torna a vigente anterior `obsolete` e depois a nova `approved`, nessa ordem, para nunca violar o índice parcial. Edição de rascunho usa controle otimista por `revision` (R5) e trava só a linha da versão (`FOR UPDATE`).
- **Justificativa**: o lock do cabeçalho serializa todas as transições da variante (FR-010); o índice parcial (R3) é a defesa final. Mesma estratégia do lock da linha do recurso no ADR-019.
- **Alternativas**: `SERIALIZABLE` com retry (mais complexo, novo padrão no projeto); advisory lock (fora da convenção).

## R5 — Edição de rascunho com revisão otimista

- **Decisão**: o rascunho tem `revision` (inteiro ≥ 1, começa em 1). `PUT /specification-versions/{id}` substitui por inteiro observação, itens e operações e exige `revision` igual à atual; sucesso incrementa `revision`. A aprovação também exige `revision` igual à atual (aprova exatamente o conteúdo lido). Diferença → `409 stale_revision`.
- **Justificativa**: FR-011; substituição integral é simples, atômica e evita dezenas de rotas por item.
- **Alternativas**: rotas por item/operação (mais superfície e mais estados parciais); last-write-wins (perde alterações).

## R6 — Idempotência

- **Decisão**: criação de versão (`POST /variants/{id}/specification-versions`, vazia, revisão ou cópia) exige `Idempotency-Key` (UUID), único por loja entre as versões (`creation_idempotency_key`). Mesma chave + mesmo pedido (variante, `source_version_id`, observação) → devolve a versão criada originalmente (`201`, mesmo corpo, inclusive se ela já foi aprovada) sem nova auditoria; mesma chave com pedido diferente → `409 idempotency_key_reused`; se a versão criada com a chave foi excluída, a chave continua consumida e a repetição responde `409 idempotency_key_reused`. A chave é verificada antes das demais regras. Aprovar e tornar obsoleta são idempotentes por estado (FR-028). `PUT` é protegido por `revision`: repetir um `PUT` já aplicado responde `409 stale_revision` e o cliente relê o rascunho (nunca aplica duas vezes). `DELETE` de rascunho inexistente/excluído → `404`.
- **Justificativa**: constituição IV (comandos repetíveis com escopo e resultado definidos); mesmo padrão do ADR-019. Para a chave de versão excluída, guarda-se a chave numa tabela própria `engineering_creation_requests (tenant_id, idempotency_key, variant_id, source_version_id, notes, version_id NULL)` para que excluir o rascunho não libere a chave.
- **Alternativas**: sem chave (retry viraria `409 draft_already_exists` sem garantia de que é o mesmo pedido); chave na própria versão (perdida ao excluir o rascunho).

## R7 — Ordem de verificação e códigos HTTP

- **Decisão**: `401` → `403` → `422` (formato) → `409 idempotency_key_reused` (na criação) → `404` (variante/versão/referências) → `409`/`422` de regra. Códigos refinados (ADR-016):
  - `422 validation_error` com refinamentos: `duplicate_material`, `duplicate_sequence`, `quantity_precision` (quantidade ou conversão com mais de 6 casas), `too_many_entries`.
  - `409`: `draft_already_exists`, `invalid_transition`, `stale_revision`, `inactive_reference`, `archived_variant`, `unit_not_allowed`, `machine_work_center_mismatch`, `incomplete_specification`, `idempotency_key_reused`.
  - `404 not_found` idêntico para inexistente e de outra loja (variante, versão, material, centro, máquina, versão de origem).
- **Justificativa**: segue ADR-016/ADR-019; `unit_not_allowed` e `machine_work_center_mismatch` dependem do estado atual de outro cadastro, por isso `409`.

## R8 — Portas para Catalog, Materials e Resources

- **Decisão**: não há porta de aplicação separada para referências: os métodos transacionais de `EngineeringRepository` (R18) leem as referências chamando funções `pub(crate) ... _on_connection` **dos contextos donos**, na mesma conexão/transação, e montam um relatório de referências (valor de domínio) que as funções puras do domínio avaliam. Adapters:
  - Catalog: `variant_status_on_connection(tenant, variant) -> Option<VariantStatus>` (nova; ao lado de `variant_exists_on_connection`), com `FOR SHARE`.
  - Materials: `material_unit_profile_on_connection(tenant, material, unit) -> Option<{active, base_unit, unit_allowed}>` (nova), com `FOR SHARE` na linha do material.
  - Resources: `work_center_status_on_connection(tenant, wc)` e `machine_profile_on_connection(tenant, machine) -> Option<{active, work_center_id}>` (novas), com `FOR SHARE`.
  A conversão de quantidade usa o domínio do Materials (`UnitOfMeasure::factor_to_reference`) — dependência de domínio para domínio dentro do crate, sem I/O.
- **Justificativa**: constituição I e AGENTS.md (nenhum contexto lê tabela privada de outro); `FOR SHARE` impede que uma inativação concorrente passe entre a verificação e o commit da aprovação. O teste arquitetural garante que `src/engineering/infrastructure.rs` não contém `catalog_variants`, `FROM materials`, `resources_work_centers`, `resources_machines` nem `audit_events`.
- **Alternativas**: chamar os serviços de aplicação dos outros contextos (sem transação compartilhada, sem lock); ler as tabelas diretamente (proibido).

## R9 — Integridade referencial

- **Decisão**: FKs compostas `ON DELETE RESTRICT`: versão → `catalog_variants (tenant_id, id)`; item → `materials (tenant_id, id)` e `materials_unit_conversions (tenant_id, material_id, unit_code)` (a unidade-base sempre existe como conversão `is_base`); operação → `resources_work_centers (tenant_id, id)` e, quando houver, `resources_machines (tenant_id, id)`; item/operação → versão `(tenant_id, version_id)` `ON DELETE CASCADE` (só rascunhos podem ser excluídos, R10). Remover uma conversão usada por item falha por FK e já é mapeado para `409` pelo Materials (contrato existente). Índices iniciados em `tenant_id` para FKs e consultas.
- **Justificativa**: P1-87 ("referências usadas não podem ser removidas deixando órfãos"); FK só declara a relação — não lê dados de outro contexto.
- **Remoção do tenant**: se a remoção de um tenant inteiro falhar porque uma FK `RESTRICT` é verificada antes de a cascata apagar as linhas de Engineering, usar `NO ACTION` (verificada no fim do comando) nessas FKs; a proteção contra remoção isolada da referência continua igual. O teste de migration que remove um tenant com versões aprovadas decide.
- **Alternativas**: verificação de uso por aplicação no Materials (exigiria que Materials consultasse tabela de Engineering).

## R10 — Imutabilidade no banco

- **Decisão**: gatilhos `BEFORE UPDATE OR DELETE` em itens e operações recusam a mudança quando a versão não está em `draft` (exceto exclusão em cascata pela remoção do tenant, detectada como em ADR-019: o gatilho permite quando a versão-mãe já não existe); gatilho em versões recusa: excluir versão não-rascunho; alterar `variant_id`, `version_number`, `source_version_id`, `created_*`, `creation_idempotency_key`; alterar `notes`/`revision` fora de `draft`; qualquer transição que não seja `draft→approved` ou `approved→obsolete`.
- **Justificativa**: FR-006 ("nem mesmo por operação direta no armazenamento").
- **Alternativas**: só regra na aplicação (não atende FR-006).

## R11 — Precisão e representação

- **Decisão**: quantidade informada `NUMERIC(18,6)` > 0 e quantidade na unidade-base `NUMERIC(18,6)` > 0 (≤ 999.999.999.999,999999); perda planejada `NUMERIC(7,4)` em `[0, 100)`; tempos `NUMERIC(12,6)` ≥ 0 em minutos com `CHECK (setup_minutes > 0 OR run_minutes_per_unit > 0)`. Sem arredondamento: entrada com mais casas é recusada (`422 quantity_precision` para quantidade/conversão, `422 validation_error` para perda/tempo). Necessidade bruta = quantidade-base × (1 + perda/100), calculada no domínio e exibida na resposta (`gross_base_quantity`), sem persistir e sem arredondar (até 10 casas). Decimais trafegam como string JSON, como nas APIs existentes.
- **Justificativa**: ADR-007 (seis casas sem arredondar); clarify (percentual com 4 casas; minutos).
- **Alternativas**: persistir a necessidade bruta (dado derivado redundante).

## R12 — Regras de inativo, arquivado e cópia

- **Decisão**: (a) `PUT` de rascunho recusa material, centro ou máquina inativo apenas quando a referência é nova ou trocada em relação ao conteúdo atual do rascunho (para máquina: o par operação-sequência muda de máquina; para item: material novo no rascunho); (b) criar revisão ou cópia copia o conteúdo sem verificar estado ativo (o conteúdo já existia; a aprovação verifica); (c) aprovar exige todas as referências ativas, unidade ainda permitida, máquina pertencente ao centro da operação no momento da aprovação, ≥ 1 item e ≥ 1 operação e variante não arquivada; (d) variante arquivada recusa criação/cópia de destino/aprovação com `409 archived_variant` mas permite consultas, edição de rascunho existente e exclusão de rascunho; (e) tornar obsoleta é permitido mesmo com variante arquivada ou referências inativas.
- **Justificativa**: FR-009, FR-021, FR-022; evita bloquear revisões e cópias por estado atual de cadastros que a aprovação já verifica; tornar obsoleta só reduz o que está vigente.
- **Alternativas**: verificar ativos também na cópia (impediria copiar uma ficha com um material recém-inativado para depois trocá-lo).

## R13 — Limites e paginação

- **Decisão**: até 200 itens e 100 operações por versão (`422 too_many_entries`); listagem de versões por variante paginada com `limit` (padrão 25, máximo 100) e `offset` (máximo 10.000), ordenada por `version_number` crescente; nome da operação 1–100 caracteres sem caracteres de controle e sem espaços nas pontas (aparados); observação da versão opcional até 1.000 caracteres; sequência inteiro de 1 a 9.999.
- **Justificativa**: AGENTS.md (limitar paginação e entradas); mesmos limites de paginação dos contextos existentes.

## R14 — Auditoria

- **Decisão**: ações `engineering.specification_version.created`, `.revised`, `.copied`, `.updated`, `.deleted`, `.approved`, `.obsoleted`; tipo de entidade `specification_version`; na mesma transação, pelo adapter `record_audit_event_on_connection` do Identity. A obsolescência automática da vigente anterior na aprovação gera também `.obsoleted` para a anterior. Repetições idempotentes não auditam. Migration amplia `audit_events_action_check` (e a constraint de tipo de entidade, se houver) copiando a lista vigente da `0022` e acrescentando as novas.
- **Justificativa**: FR-026; padrão do ADR-019.

## R15 — Permissões e papéis

- **Decisão**: `Permission::EngineeringRead` (`engineering.read`) e `Permission::EngineeringManage` (`engineering.manage`); `owner`, `administrator`, `production_manager` recebem ambas; `auditor` recebe `engineering.read`. Escrita exige `engineering.manage` (sem exigir também `engineering.read`, mas todos os papéis que têm manage têm read). Nenhuma permissão de custo envolvida (a ficha não traz custo). Nenhuma mudança na constraint de papéis (nenhum papel novo).
- **Justificativa**: clarify; ADR-003 (permissões no código).

## R16 — Contrato existente afetado

- **Decisão**: `docs/openapi-admin-identity.yaml` não enumera permissões (só exemplos), então não muda; o `README.md` lista as permissões por contexto e ganha as de Engineering (T038); `docs/openapi-admin-materials.yaml` documenta que `DELETE` de conversão também responde `409` quando a unidade está em uso por ficha técnica (mesmo código/forma já existente). Nenhuma API existente muda de comportamento para variantes sem ficha.
- **Justificativa**: constituição IV; FR-020, FR-023.

## R17 — Datas e instantes

- **Decisão**: `created_at`, `approved_at`, `obsoleted_at` como `timestamptz` UTC (default `now()` no banco); trafegam como string RFC 3339 como nas APIs existentes. Sem datas civis neste ciclo.

## R18 — Onde as regras rodam sob lock

- **Decisão**: a aplicação (`EngineeringService`) autoriza, valida o formato e monta o comando de domínio; os métodos transacionais da porta `EngineeringRepository` (criar, substituir conteúdo, excluir, aprovar, tornar obsoleta) abrem a transação, travam o cabeçalho, leem a versão e os perfis das referências pelos adapters dos contextos donos (R8, `FOR SHARE`) e chamam as funções **puras** do domínio (`SpecificationVersion::replace_content`, `approve`, `make_obsolete`, `ApprovalReadiness::check`) antes de gravar. O fake da aplicação usa as mesmas funções de domínio sobre memória.
- **Justificativa**: as verificações de estado (ativo, unidade permitida, máquina no centro, estado da versão, revisão) só são confiáveis dentro da transação que grava; a regra continua no domínio e a infraestrutura só a invoca. Mesmo arranjo do `StockValuationRepository` (ADR-018). Não expõe `sqlx::Transaction` à aplicação.
- **Alternativas**: validar na aplicação antes da transação (janela de corrida com inativação concorrente); Unit of Work genérico (abstração nova sem necessidade).
