# Decisões autônomas — Ciclo 17 (Recursos produtivos)

Decisões tomadas sem consulta ao usuário depois do clarify, com fase, contexto, opções, escolha e justificativa.

## D1 — Data civil sem dependência nova (Fase 4, plan)

- **Contexto**: a vigência das taxas é uma data civil; o crate não tem `chrono`/`time` e o SQLx não tem essas features.
- **Opções**: adicionar `chrono`/`time`; guardar data como texto; value object próprio com coluna `DATE`.
- **Escolha**: value object de domínio `CivilDate` com parse/format `YYYY-MM-DD`, coluna `DATE` e conversão por texto na infraestrutura; data atual UTC por porta `Clock`.
- **Justificativa**: AGENTS.md proíbe dependências sem necessidade; o projeto já troca instantes como texto; o relógio por porta mantém a regra testável com fakes.

## D2 — Reajuste não pode começar antes de hoje (Fase 4, plan)

- **Contexto**: o spec permitia que uma taxa nova começasse em qualquer data posterior ao início da última taxa, o que poderia encurtar retroativamente uma taxa que já valeu (mudar a taxa de uma data passada).
- **Opções**: permitir retroativo livre; exigir início ≥ hoje (UTC) quando já existe taxa; proibir qualquer data passada, até na primeira taxa.
- **Escolha**: se o recurso já tem taxa não cancelada, o início deve ser ≥ hoje (UTC); a primeira taxa pode ter qualquer data.
- **Justificativa**: o aceite de P1-82 exige que "taxa nova não reescreve a anterior"; a primeira taxa não reescreve nada e permite registrar a taxa praticada antes do cadastro.

## D3 — Nome de centro de trabalho não é único (Fase 4, plan)

- **Contexto**: o spec dizia "nome e código únicos" de forma ambígua.
- **Opções**: nome e código únicos; só código único.
- **Escolha**: só o código é único (por tenant, sem distinção de maiúsculas/minúsculas); o mesmo para máquinas. Funções têm nome único (FR-005).
- **Justificativa**: o código é o identificador de negócio; exigir nome único não protege nenhuma invariante e restringe sem necessidade.

## D4 — Inativar centro com máquinas ativas (Fase 4, plan)

- **Contexto**: o spec não diz o que acontece com as máquinas quando o centro é inativado.
- **Opções**: bloquear; inativar as máquinas em cascata; permitir sem alterar as máquinas.
- **Escolha**: permitir, sem alterar as máquinas; o centro inativo só não aceita novas máquinas nem taxas.
- **Justificativa**: a mesma regra do spec para função inativa com colaboradores; evita efeitos em cascata não pedidos.

## D5 — `production_manager` recebe também `notifications.read` (Fase 4, plan)

- **Contexto**: todos os papéis operacionais existentes recebem `notifications.read` para ler as notificações internas da loja; a resposta do clarify listou as permissões de Resources e `inventory.costs.read`.
- **Opções**: só as permissões do clarify; incluir `notifications.read`.
- **Escolha**: incluir `notifications.read`.
- **Justificativa**: coerência com todos os demais papéis (ADR-010); a permissão não expõe custo nem dado pessoal.

## D6 — Referência inativa mantida num PUT (Fase 4, plan)

- **Contexto**: uma máquina num centro que foi inativado, ou um colaborador numa função inativa, ainda pode precisar ter outros dados corrigidos.
- **Opções**: recusar qualquer `PUT` enquanto a referência estiver inativa; recusar só quando a referência é trocada para uma inativa.
- **Escolha**: recusar (`409 inactive_reference`) só quando o `PUT` aponta para uma referência inativa diferente da atual.
- **Justificativa**: o spec diz que recurso inativo não pode ser referenciado em novos cadastros ou trocas; corrigir o nome de um colaborador não é uma nova referência.

## D7 — Cancelamento de taxa compara com a data UTC (Fase 3/4)

- **Contexto**: "taxa cuja vigência ainda não começou" precisa de uma data de referência.
- **Opções**: data UTC do servidor; data no fuso de São Paulo; data enviada pelo cliente.
- **Escolha**: data atual em UTC.
- **Justificativa**: o projeto não tem fuso por loja e usa UTC em todos os instantes; UTC fica à frente de São Paulo, o que só torna o cancelamento mais restrito (conservador).

## D8 — `hourly_rate` enviado pelo cliente na taxa de máquina (Fase 5, tasks)

- **Contexto**: a taxa total da máquina é calculada; o cliente pode mandar `hourly_rate` no corpo.
- **Opções**: recusar campo desconhecido (`422`); ignorar.
- **Escolha**: ignorar, e responder com a soma calculada.
- **Justificativa**: os DTOs existentes não usam `deny_unknown_fields`; o valor nunca é aceito do cliente, que é o que protege a regra.

## D9 — US5 cenário 2 testado na aplicação (Fase 5, tasks)

- **Contexto**: o cenário "leitura de recursos sem permissão de custo" não corresponde a nenhum papel da matriz decidida no clarify (todos com `resources.read` têm `inventory.costs.read`).
- **Opções**: criar papel de teste; testar com fakes na aplicação.
- **Escolha**: na aplicação (T032), testar a tabela pura de permissões exigidas por operação (`required_permissions`) e o caso `inventory_manager` (custo sem `resources.read`); na integração, conferir que respostas de centros e máquinas não têm campo de taxa.
- **Justificativa**: não cria papel fora da decisão do usuário e mantém a regra coberta para quando um papel assim existir.

## D10 — Exclusão em cascata do tenant atravessa as taxas (Fase implement, T011)

- **Contexto**: os gatilhos de imutabilidade recusam `DELETE` em taxas, mas a remoção de um tenant (purga e limpeza dos testes de integração) apaga as linhas em cascata.
- **Opções**: recusar qualquer `DELETE` (a remoção do tenant passa a falhar); permitir quando o `DELETE` vem de um gatilho de FK (`pg_trigger_depth() > 1`); remover o gatilho de exclusão.
- **Escolha**: `resources_rates_guard_delete()` permite a exclusão só quando disparada por cascata (`pg_trigger_depth() > 1`); a exclusão direta continua recusada.
- **Justificativa**: preserva a imutabilidade contra exclusão direta sem bloquear a remoção do tenant, que já apaga todos os dados de negócio dele.

## D11 — Value objects `*Fields` para validar antes de carregar referências (Fase implement, T020/T028)

- **Contexto**: a ordem de erros é 401 → 403 → 422 → 404 → 409, mas criar uma máquina ou colaborador exige carregar o centro ou a função.
- **Opções**: validar dentro do construtor da entidade (o 404 da referência viria antes do 422); validar os campos num value object antes de carregar a referência.
- **Escolha**: `WorkCenterFields`, `MachineFields`, `JobFunctionFields` e `EmployeeFields` validam primeiro; a entidade recebe os campos já validados.
- **Justificativa**: respeita a ordem de erros do contrato sem duplicar validação.

## D12 — Base local dedicada `fdc_backend_cycle17_test` (Fase implement, gates)

- **Contexto**: a base local `fdc_backend_test` tem histórico de migrations divergente (a versão 13 aplicada lá é outra), e `run_migrations` falha.
- **Opções**: apagar e recriar `fdc_backend_test`; criar uma base dedicada ao ciclo.
- **Escolha**: criar `fdc_backend_cycle17_test` e apontar `DATABASE_URL`/`TEST_DATABASE_URL` locais para ela.
- **Justificativa**: não destrói dados de uma base local compartilhada; a CI usa sua própria base, sem efeito.

## D13 — Testes que passaram na primeira execução (Fase implement, T017/T025/T033/T040/T043)

- **Contexto**: o TDD exige observar a falha inicial, mas a ordem de tasks.md cria a migration 0022 inteira (T011) e o papel `production_manager` (US1) antes dos testes de constraints, de matriz e de convite.
- **Opções**: reordenar ou desfazer trabalho para forçar uma falha artificial; registrar que o comportamento já existia e manter os testes como regressão.
- **Escolha**: registrar. T017, T025 e T033 (constraints) e T043 (convite e troca para `production_manager`) passaram ao serem escritos; T040 passou sem mudança de código, então T041 não alterou nada.
- **Justificativa**: o Red real dessas regras foi observado antes, nos testes de identidade e de migration (papel `production_manager` e tabelas recusados antes da 0022); falha artificial não acrescenta cobertura.

## D14 — Corpo ou consulta malformados respondem 403 antes de 422 (Fase implement, T021/T039)

- **Contexto**: o extractor `Json`/`Query` do Axum rejeita o corpo antes do handler, o que daria 422 a quem não tem permissão.
- **Opções**: aceitar 422 antes de 403; receber a rejeição como `Result` e decidir no handler.
- **Escolha**: o handler autentica, e o helper `rejected()` consulta `ResourcesService::authorize` para responder 403 ou 422. Valores decimais, datas e `Idempotency-Key` chegam ao caso de uso como texto ou `Option`, para serem validados depois da autorização.
- **Justificativa**: mantém a ordem 401 → 403 → 422 sem regra de negócio no handler.

## D15 — Onde entra a verificação de idempotência na inclusão de taxa (Fase implement, T038)

- **Contexto**: uma repetição com a mesma chave pode chegar depois de o recurso ter sido inativado ou de outra taxa ter sido incluída.
- **Opções**: verificar a chave antes de travar o recurso; depois do lock e do 404, mas antes das regras de estado e de vigência; depois de todas as regras.
- **Escolha**: travar o recurso (404 se não existir no tenant), resolver a chave (mesmos dados devolvem a original, dados diferentes `409 idempotency_key_reused`), depois exigir recurso ativo e aplicar `RateSchedule::validate_new_rate`. Os valores são comparados numericamente (`5.0` é igual a `5.00`).
- **Justificativa**: a repetição devolve o resultado original, como o contrato pede, sem revelar a chave de outro tenant e sob o mesmo lock que serializa as inclusões.

## D16 — Cancelamento de taxa em recurso inativo (Fase implement, T038)

- **Contexto**: o spec proíbe incluir taxa em recurso inativo, mas não fala de cancelar uma taxa futura de um recurso inativado depois.
- **Opções**: recusar com `409 inactive_resource`; permitir.
- **Escolha**: permitir. O cancelamento trava o recurso e depois a taxa, como a inclusão.
- **Justificativa**: cancelar só remove um custo futuro e não cria referência nova; a trava no recurso mantém a serialização com inclusões concorrentes.

## D17 — Formato dos decimais nas respostas de taxa (Fase implement, T039)

- **Contexto**: `NUMERIC(15, 6)` volta com escala 6 (`12.000000`); o contrato aceita de 0 a 6 casas e diz "nunca arredondado".
- **Opções**: devolver com 6 casas; normalizar (`12`, `18.5`).
- **Escolha**: normalizar com `Decimal::normalize()`.
- **Justificativa**: é o formato usado em `presentation/procurement.rs` e `presentation/inventory.rs`; normalizar não arredonda.

## D18 — UUID inválido no caminho segue o padrão do Axum (Fase implement, T021/T039)

- **Contexto**: `Path<Uuid>` rejeita IDs malformados com 400 antes do handler.
- **Opções**: tratar a rejeição para responder 404 ou 422; manter o 400 padrão.
- **Escolha**: manter o 400 padrão, como nos outros módulos administrativos.
- **Justificativa**: consistência com as rotas existentes; o 400 não revela dados de outro tenant.

## D19 — Teste de `production_manager` separado no team_management (Fase implement, T043)

- **Contexto**: o fluxo existente de equipe confere contagens exatas de eventos de auditoria do tenant.
- **Opções**: estender o fluxo existente e ajustar as contagens; criar um teste próprio com fixture própria.
- **Escolha**: teste próprio, também `#[ignore]` (exige MailCatcher), que a CI já executa com `--ignored`.
- **Justificativa**: não altera as asserções do teste existente.

## D20 — Posição da seção "Recursos produtivos" no README (Fase implement, T044)

- **Contexto**: as seções de contexto do README são parágrafos sem título dentro de "Desenvolvimento local"; a task pede uma seção com título.
- **Opções**: título no meio dos parágrafos (que passariam a parecer parte dela); título como subseção própria antes de "Acesso aos registries Docker".
- **Escolha**: subseção `### Recursos produtivos` antes de "Acesso aos registries Docker".
- **Justificativa**: atende ao pedido sem mudar a leitura das seções existentes.
