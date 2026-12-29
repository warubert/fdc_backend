# Handover — Implementação da Parte 2, Ciclo 8 (operação de pedidos, expedição, avisos e indicadores)

Você é o agente de implementação deste ciclo e **não vê** a conversa que gerou estes artefatos. Você é dono de toda a implementação: roda o implement, valida, roda o converge e repete até convergir.

## Objetivo

Implementar P2-36 a P2-40 de `docs/backend_parte_2_loja.md`: consulta administrativa de pedidos; confirmação e cancelamento pela loja; expedição única com baixa física do estoque e rastreio append-only; avisos na inbox para pedido novo e cancelado; indicadores de vendas no fuso da loja. O consumidor passa a ver a expedição do próprio pedido. Resultado esperado: T001 a T043 concluídas, gates do CI passando, ADR-035 e OpenAPI atualizados, e nenhuma resposta afirmando pagamento recebido.

## Localização

- Raiz: `/home/will/projetos/fdc/fdc_backend`. Branch: `feat/parte-2-ciclo-8-admin-vendas` (criada de `origin/main`, sem upstream). Não troque de branch.
- `FEATURE_DIR`: `specs/009-admin-sales-operations/`, com `spec.md`, `plan.md` (Design Notes com os fluxos e a ordem de travas), `tasks.md`, `research.md` (R1 a R11), `data-model.md`, `contracts/order-admin-api.md`, `quickstart.md` e `decisoes-autonomas.md` (D1 a D12; acrescente as suas a partir de D13).

## Comandos speckit

Leia cada arquivo **inteiro** e siga-o à risca; onde ele pedir confirmação ao usuário, aplique a seção Autonomia:

- implement: `/home/will/projetos/fdc/fdc_backend/.github/skills/speckit-implement/SKILL.md`
- converge: `/home/will/projetos/fdc/fdc_backend/.github/skills/speckit-converge/SKILL.md`

Scripts em `.specify/scripts/bash/`. `.specify/feature.json` já aponta para a feature. Não há `.specify/extensions.yml`.

## Fluxo obrigatório

1. Rode o `implement`: execute as tarefas de `tasks.md` em ordem e marque-as `[X]` ao concluir.
2. Rode os testes e gates do projeto e corrija o que falhar.
3. Rode o `converge`.
4. Se o converge anexou tarefas ou algum gate falhou, volte ao passo 1 (implement sobre as tarefas pendentes). Registre uma linha por rodada no relatório: `Converge rodada N: X tarefas anexadas`.
5. Termine quando o converge reportar **Converged** e todos os gates passarem na mesma rodada, ou ao atingir o limite do passo 6.
6. No máximo 4 rodadas de converge. Se o converge anexar tarefas equivalentes às da rodada anterior por 2 rodadas seguidas, ou se o limite for atingido, escolha uma resolução definitiva, registre-a e encerre com o relatório indicando o que ficou pendente.

## Autonomia

Não pergunte nada ao usuário nem pare para pedir decisão. Decida pela opção mais conservadora e coerente com a documentação, a constituição, os ADRs, o spec e as decisões existentes, e registre cada decisão em `decisoes-autonomas.md` (fase, contexto, opções, escolha, justificativa). Só encerre sem convergir diante de um bloqueio externo impossível de contornar (serviço indisponível, credencial ausente, ferramenta que não pode ser instalada). Nesse caso, faça tudo o que for possível e descreva o bloqueio no relatório.

## Regras que não podem ser violadas

Fontes: `AGENTS.md`, `.specify/memory/constitution.md`, `docs/arquitetura_plano.md` (§5.8, §5.15, §5.18, §5.20, §6) e os ADRs 003, 006, 010, 016, 028, 032 e 034 em `docs/decisions/`.

- **TDD**: escreva o teste, veja-o falhar pelo motivo esperado, implemente o mínimo, refatore. Testes só em `tests/`; unitários espelham `src/` e são ligados por `#[cfg(test)] #[path = "..."] mod tests;`; integração com alvo no `Cargo.toml`.
- **Fronteiras**: domínio sem Axum/SQLx; handlers finos. `sales` não usa `identity::application`, SQL de outros contextos nem o texto `shipping_`. `shipping` não usa `sales::infrastructure`, `inventory::infrastructure` nem tabelas alheias. `src/order_transactions.rs` compõe funções `*_on_connection` e não contém SQL. Os testes de `architecture_boundaries` existentes não podem ser alterados para passar.
- **Rust**: sem `unwrap`, `expect` ou `panic!` em caminhos de entrada, banco ou rede; dinheiro em `Decimal`, nunca float; nenhuma dependência nova.
- **Tenant e integridade**: tenant só da sessão administrativa (ou do slug no público); toda consulta com `tenant_id`; FKs compostas; transações curtas, sem rede; instantes de comparação vindos do `Clock`; `UPDATE` condicional com um único vencedor; saldos travados em ordem de variante.
- **Segurança**: `404` igual para pedido inexistente e de outra loja; sem credencial, hash, chave, conta ou custo nas respostas; logs, auditoria e avisos sem dados pessoais; `no-store`.
- **Migrations**: não edite as anteriores. Em `0044`, ao recriar as constraints de `audit_events`, parta dos valores de `migrations/0042_shipping_rules_quotes.sql`. Nomes gerados a substituir: `sales_orders_status_check`, `sales_orders_check` (pagamento), `sales_orders_check4` (`cancelled_at`), `sales_orders_cancel_reason_check`, `inventory_stock_reservations_release_reason_check`, `inventory_stock_movements_reason_key_check`, `admin_notification_events_event_type_check`, `admin_notification_events_resource_type_check`.

## Decisões do usuário (clarify)

1. A loja confirma o pedido antes de expedir: `confirmed`, pagamento `pending`, sem expiração, reserva mantida.
2. Uma única expedição por pedido, com o pedido inteiro.
3. Só pedidos confirmados (inclusive expedidos e entregues) contam como venda; a contagem por estado mostra todos.
4. `owner`, `administrator` e `customer_manager` veem e operam; `auditor` só lê; os demais, nada.
5. O consumidor vê a expedição e o rastreio do próprio pedido, sem autor nem observação interna.

## Restrições surgidas no plano e no analyze

- O motivo de cancelamento da loja aparece ao consumidor sempre como `store_cancelled`.
- O aviso leva só o número do pedido, em inglês, como os existentes.
- `shipped_at` é conferido contra `confirmed_at` dentro da transação; a recusa desfaz tudo.
- A repetição por chave é verificada antes das regras de estado, inclusive com a expedição encerrada.
- Os testes de T009 sobre arquivos futuros falham até T013, T014 e T028.

## Validação obrigatória

Testes focados do `quickstart.md` e depois os gates de `.github/workflows/ci.yml`:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo check --locked
cargo test --locked
cargo audit
python scripts/validate-openapi.py
```

- PostgreSQL, SeaweedFS e MailCatcher do Compose já estão ativos. Use a base `fdc_backend_p2c8_test`; crie-a se faltar e não toque nas demais bases nem no contêiner `clone-tabnews-ia-postgres-1`, que é de outro projeto. Variáveis da aplicação: bloco `env` do job `tests` do CI, trocando a base (inclui `AUTH_RATE_LIMIT_PER_MINUTE=1000`).
- `cargo-audit` já está instalado. As dependências de `scripts/requirements-openapi.txt` ficam em um virtualenv **fora** do repositório.
- Rode também os testes `--ignored` listados no CI. Um `503` nos testes de foto costuma ser falta de volumes no SeaweedFS por buckets de teste órfãos: não apague buckets; registre como bloqueio de ambiente.
- `scripts/test-compose-persistence.sh` faz parte do CI: leia-o antes e só o rode se ele não afetar os serviços locais em uso; caso contrário, relate como não executado.
- Rode comandos longos em primeiro plano, com timeout alto, e relate o resultado real.

## Limites

- Só P2-36 a P2-40. Nada de pagamento, e-mail/SMS, transportadora, expedição parcial, devolução automática ao estoque, worker, broker ou frontend.
- Sem commit, push, criação ou troca de branch, reset ou limpeza destrutiva.
- Não remover, ignorar nem enfraquecer testes; adaptar um teste existente só quando um contrato documentado mudou, registrando a decisão.
- Não alterar a constituição.
- Marcar `[x]` P2-36 a P2-40 só depois do aceite e dos gates.

## Formato do relatório final

1. Rodadas de implement/converge, uma linha por rodada.
2. Tarefas concluídas (IDs).
3. Tarefas pendentes e o motivo.
4. Arquivos alterados e criados.
5. Migrations.
6. Cada comando de validação da última rodada com o resultado real (contagem de testes) e o que não foi executado, com o motivo.
7. Decisões registradas (IDs e resumo).
8. Bloqueios externos.
