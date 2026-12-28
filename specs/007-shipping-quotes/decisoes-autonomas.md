# Decisões autônomas — 007-shipping-quotes

Decisões tomadas sem consulta ao usuário após o clarify (fase, contexto, opções, escolha, justificativa).

## D1 — Fase 1 (pré-clarify, por regra do projeto): branch do ciclo
- **Contexto**: AGENTS.md exige branch própria por ciclo a partir de `origin/main`; a sessão estava na branch do Ciclo 5 (já integrado em `main` via PR #105), árvore limpa.
- **Escolha**: criada `feat/parte-2-ciclo-6-frete` a partir de `origin/main` (bed1b16).
- **Justificativa**: regra explícita do projeto; nenhuma alteração local descartada.

## D2 — Plan: fuso horário sem dependência nova
- **Opções**: `chrono-tz`; `AT TIME ZONE` no PostgreSQL; tabela de offsets fixos no domínio.
- **Escolha**: offsets fixos para os 16 fusos brasileiros aceitos pela loja; desconhecido → `America/Sao_Paulo`.
- **Justificativa**: Brasil sem horário de verão desde 2019; evita dependência nova e mantém a regra pura e testável. Revisar se o horário de verão voltar (registrado no ADR-033).

## D3 — Plan: sobreposição validada no domínio, sem `EXCLUDE` gist
- **Opções**: constraint `EXCLUDE USING gist` (exige extensão `btree_gist`); validação no domínio sob `FOR UPDATE`.
- **Escolha**: domínio + lock da linha `shipping_settings`; CHECKs de formato e início ≤ fim no banco.
- **Justificativa**: o conjunto é sempre substituído por inteiro numa transação serializada; evita extensão nova.

## D4 — Plan: versões antigas das regras não são guardadas
- **Escolha**: substituição total; só `version` sobe. O snapshot da cotação preserva o histórico.
- **Justificativa**: menor modelo que atende P2-27/P2-29.

## D5 — Plan: `PUT` com conteúdo igual não cria versão
- **Opções**: sempre versionar; versionar só mudança efetiva.
- **Escolha**: só mudança efetiva (sem auditoria e sem invalidar cotações por `rules_changed`).
- **Justificativa**: padrão do Storefront ("auditar só a mudança efetiva"); evita recotações inúteis.

## D6 — Plan: código e reencontro da modalidade
- **Escolha**: `code` = posição 1..5 na região, estável dentro da cotação; na recotação a modalidade escolhida é reencontrada pelo nome.
- **Justificativa**: IDs internos não sobrevivem à substituição total; o nome é único na região.

## D7 — Plan: janela "a partir do dia seguinte"
- **Escolha**: `earliest = D + max(1, preparo + trânsito_mín)`, `latest = D + max(1, preparo + trânsito_máx)`, `D` = data local da emissão.
- **Justificativa**: interpretação direta da resposta do clarify (dias corridos a partir do dia seguinte); prazo zero vira dia seguinte.

## D8 — Plan: validade de 30 minutos e cotação não idempotente
- **Escolha**: 30 min fixos; cada chamada cria uma cotação nova (barata, limitada pela cota `shipping_quote`).
- **Justificativa**: o checkout revalida sempre; idempotência adicionaria chave sem benefício.

## D9 — Plan: permissões
- **Escolha**: `shipping.read`/`shipping.manage`; Owner e Administrator ambas; Auditor só leitura; demais papéis nenhuma.
- **Justificativa**: segue o padrão de Promotions/Storefront; nenhum papel de logística existe.

## D10 — Plan: carrinho com disponibilidade degradada
- **Escolha**: `422 cart_not_quotable` (nenhuma linha `purchasable`).
- **Justificativa**: conservador e coerente com o ADR-032 (degradado = todas `unavailable`).

## D11 — Plan: logs de cotação
- **Escolha**: CEP truncado aos 5 primeiros dígitos; sem token, bearer nem endereço.
- **Justificativa**: minimização de dado pessoal; o prefixo basta para diagnóstico.

## D12 — Analyze rodada 1: erros sem detalhe de campo nem nomes de região  ⚠️ revisar
- **Contexto**: a spec/clarify previa `422` "indicando o campo" e "indicando as duas regiões" sobrepostas; o formato de erro do projeto (`src/presentation/api_error.rs`, ADR-016) só tem código e mensagem estáticos.
- **Opções**: ampliar o formato de erro global com detalhes dinâmicos (mudança de contrato transversal, exige ADR); manter o formato.
- **Escolha**: manter o formato: `422 validation_error` genérico e `422 shipping_regions_overlap` com mensagem estática; os nomes das regiões vão para o log.
- **Justificativa**: mudança de contrato global está fora do escopo do ciclo; a opção mais conservadora preserva todas as APIs existentes. Se o usuário quiser detalhes na resposta, é uma evolução do ADR-016.

## D13 — Analyze rodada 1: código de modalidade inexistente
- **Escolha**: `MethodUnavailable` com a cotação original (nada persistido), em vez de `NotFound`.
- **Justificativa**: alinha contrato e spec US3-6; `NotFound` fica reservado para cotação de outra loja/carrinho.

## D14 — Analyze rodada 1: impressão do carrinho
- **Escolha**: texto canônico puro no domínio de Sales; SHA-256 aplicado na aplicação via `credentials::token_hash`; Sales devolve tipo próprio (`QuoteBasis`) convertido pelo adapter de Shipping.
- **Justificativa**: domínio sem dependência de infraestrutura; Sales não conhece Shipping.

## D15 — Implement: auditoria da configuração de entrega
- **Contexto**: o data-model não citava, mas `audit_events` restringe `action` e `entity_type` por CHECK e a consulta de auditoria valida o tipo.
- **Escolha**: a migration 0042 acrescenta `shipping.settings.updated`/`shipping_settings`; o tipo entra em `AUDIT_ENTITY_TYPES` e em `openapi-admin-identity.yaml`. As contagens do teste da matriz de papéis foram atualizadas para as duas permissões novas (Owner 21, Administrator 20, Auditor 11).
- **Justificativa**: necessário para FR-009 sem contornar as constraints existentes.

## D16 — Implement: porta de gravação das regras
- **Opções**: `replace(tenant, rules, actor, now) -> version` (T010); `replace` recebendo a decisão como função.
- **Escolha**: a porta recebe `RulesChange`, aplicada sob o lock, e devolve a configuração resultante (mesmo padrão de `SettingsChange` do Storefront).
- **Justificativa**: a regra "conteúdo igual não versiona" fica no caso de uso, testável, sem corrida entre comparar e gravar.

## D17 — Implement: teste de arquitetura e auditoria (diverge do texto de T032)
- **Contexto**: T032 proíbe `identity::infrastructure` em `shipping`, mas T010 manda reutilizar a auditoria do Storefront, que é `identity::infrastructure::record_audit_event_on_connection`.
- **Escolha**: o teste proíbe `identity::infrastructure::Pg` (repositórios); a função de auditoria compartilhada é permitida, como em Storefront, Content e Promotions.
- **Justificativa**: mover o mecanismo de auditoria seria refatoração fora do escopo.

## D18 — Implement: detalhes da revalidação
- **Escolha**: ordem: cotação do carrinho → código da modalidade → carrinho sem item (`NotQuotable`) → motivo. `window_changed` compara as datas (mesmo com os mesmos dias); sem a modalidade na nova cotação, `fee_changed` e `window_changed` são `false` (`option = None` é o sinal).
- **Justificativa**: o que o consumidor viu foram datas; sem modalidade não há o que comparar.

## D19 — Converge rodada 1: leitura das regras por CEP
- **Contexto**: a cotação carregava a configuração inteira (até 1000 linhas); o plano e o data-model pedem a leitura da região do CEP pelo índice.
- **Escolha**: porta `ShippingRulesRepository::applicable(tenant, cep)`, em uma única consulta (T037).

## D20 — Implement: desvios do ciclo Red-Green
- T019/T020: teste e implementação da cotação na aplicação foram aplicados no mesmo passo; a falha inicial não foi observada.
- T030 e T032: passaram na primeira execução, porque verificam comportamento já construído pelas tarefas anteriores.
- T037: a falha foi observada no teste de aplicação; a asserção de integração foi escrita antes, mas não executada em separado.

## D21 — Validação: teste de concorrência do carrinho instável sob carga  ⚠️ revisar
- **Contexto**: `cart_api::concurrent_additions_keep_one_line_per_variant_and_the_line_limit` falhou com `503` em 2 execuções da suíte completa e passou na linha de base (T001), na primeira suíte completa, em 9 execuções isoladas do alvo e na terceira suíte completa, já com o código final.
- **Hipótese (não confirmada)**: 60 requisições simultâneas sobre o pool de 10 conexões com `acquire_timeout` de 2 s, com o PostgreSQL local lento em `fsync` (checkpoint com `sync=151s` no log). O caminho de adição ao carrinho não foi alterado neste ciclo.
- **Escolha**: nenhum teste ou limite foi alterado; a rodada válida é a que teve todos os gates verdes juntos.
