# Handover — Implementação da Parte 2, Ciclo 9 (segurança, contrato e handoff da loja)

Você é o agente de implementação deste ciclo e **não vê** a conversa que gerou estes artefatos. Você é dono de toda a implementação: roda o implement, valida, roda o converge e repete até convergir.

## Objetivo

Implementar P2-41 a P2-45 de `docs/backend_parte_2_loja.md`: matriz de isolamento entre lojas com completude verificada; cota geral em todas as rotas públicas da loja, teto de pedidos abertos, vitrine que desconta reservas e limpeza de vencidos; injeção de falhas em cada etapa gravada das operações de pedido; contratos OpenAPI completos e verificados; jornada de venda por HTTP e relatório de saída da Parte 2. Resultado esperado: T001 a T042 concluídas, gates do CI passando, ADR-036 e `docs/saida-parte-2-loja.md` escritos, pagamento sempre pendente.

## Localização

- Raiz: `/home/will/projetos/fdc/fdc_backend`. Branch: `feat/parte-2-ciclo-9-seguranca-handoff` (criada de `origin/main`, sem upstream). Não troque de branch.
- `FEATURE_DIR`: `specs/010-storefront-hardening-handoff/`, com `spec.md`, `plan.md` (leia as Design Notes), `tasks.md`, `research.md` (R1 a R11), `data-model.md`, `contracts/public-hardening.md`, `quickstart.md` e `decisoes-autonomas.md` (D1 a D9; acrescente as suas a partir de D10).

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

Fontes: `AGENTS.md`, `.specify/memory/constitution.md`, `docs/arquitetura_plano.md` e os ADRs 012, 015, 016, 020 e 028 a 035 em `docs/decisions/`.

- **TDD**: escreva o teste, veja-o falhar pelo motivo esperado, implemente o mínimo, refatore. Teste de evidência que passa de primeira é validado por mutação temporária, desfeita e registrada. Confira com `git diff` que nenhuma mutação ficou. Testes só em `tests/`; unitários espelham `src/` e são ligados por `#[cfg(test)] #[path = "..."] mod tests;`; integração com alvo no `Cargo.toml`.
- **Fronteiras**: domínio sem Axum/SQLx; handlers finos; cada contexto toca só as próprias tabelas; `src/order_transactions.rs` compõe funções `*_on_connection` e não contém SQL. Os testes existentes de `architecture_boundaries` não podem ser alterados para passar.
- **Rust**: sem `unwrap`, `expect` ou `panic!` em caminhos de entrada, banco ou rede; dinheiro em `Decimal`; nenhuma dependência nova.
- **Tenant**: toda consulta com `tenant_id`, inclusive contagem e limpeza; nunca aceitar tenant do cliente.
- **Segurança**: nada de segredo, token, e-mail, telefone ou endereço em log, erro ou exemplo real; exemplos com dados fictícios.
- **Migrations**: não edite as anteriores; `0045` só cria índices.
- Nenhum gancho de teste no código de produção.

## Decisões do usuário (clarify)

1. Cotas gerais por endereço: 600 leituras e 120 escritas por minuto; as cotas de 30 por minuto ficam como estão.
2. No máximo 5 pedidos aguardando pagamento por comprador (e-mail de contato ou conta) em cada loja; confirmados, cancelados e vencidos não contam.
3. A vitrine desconta as reservas ativas neste ciclo, sem mudar o formato da resposta.
4. Vencidos são limpos aos poucos no uso, sem processo novo; pedidos nunca são apagados.

## Restrições surgidas no plano e no analyze

- O teto é conferido dentro da transação, logo após o número do pedido, cuja linha serializa a loja.
- `HEAD` conta como `GET`; caminho inexistente sob o prefixo da loja também consome a cota.
- Toda rota pública passa a exigir o endereço de conexão: testes por `oneshot` precisam de `ConnectInfo`, e servidores de teste, de `into_make_service_with_connect_info`.
- Os testes existentes usam `compradora.unica@example.com` como convidado: onde passarem de 5 pedidos abertos sem que isso seja o objeto, use e-mails distintos. Não torne o teto configurável.
- A limpeza roda fora da transação principal, não altera a resposta ao falhar e não pode distinguir conta existente de inexistente na recuperação.
- Cotações têm carência de 7 dias, porque o checkout revalida cotação vencida.
- O validador de contratos sobre `docs/` fica vermelho entre T030 e T034.

## Validação obrigatória

Testes focados do `quickstart.md` e depois **todos** os comandos de `.github/workflows/ci.yml`:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo check --locked
cargo test --locked
cargo audit
python scripts/validate-openapi.py
python -m unittest discover -s tests/scripts
```

- PostgreSQL, SeaweedFS e MailCatcher do Compose já estão ativos. Use a base `fdc_backend_p2c9_test`; crie-a se faltar e não toque nas demais bases nem no contêiner `clone-tabnews-ia-postgres-1`, que é de outro projeto. Os bancos dedicados que seus testes criarem precisam de nome único e ser removidos por eles. Variáveis da aplicação: bloco `env` do job `tests` do CI, trocando a base e somando os dois limites novos.
- `cargo-audit` já está instalado. Há um virtualenv com as dependências de `scripts/requirements-openapi.txt` em `/tmp/fdc-openapi-venv`; se faltar, crie outro **fora** do repositório.
- Rode também os testes `--ignored` listados no CI. Um `503` nos testes de foto costuma ser falta de volumes no SeaweedFS por buckets de teste órfãos: não apague buckets; registre como bloqueio de ambiente.
- `scripts/test-compose-persistence.sh` faz parte do CI: leia-o antes e só o rode se ele não afetar os serviços locais em uso; caso contrário, relate como não executado.
- Rode comandos longos em primeiro plano, com timeout alto, e relate o resultado real.

## Limites

- Só P2-41 a P2-45. Nada de pagamento, gateway simulado, e-mail/SMS externo, transportadora, CAPTCHA, worker, broker ou frontend.
- Sem commit, push, criação ou troca de branch, reset ou limpeza destrutiva. Não use `git checkout`, `git restore` ou `git stash` para desfazer mutações: reverta editando o trecho.
- Não remover, ignorar nem enfraquecer testes; adaptar um teste existente só quando um contrato documentado mudou, registrando a decisão.
- Não alterar a constituição nem `AGENTS.md`.
- Marcar `[x]` P2-41 a P2-45 só depois do aceite e dos gates. O relatório de saída só traz resultados de execuções reais.

## Formato do relatório final

1. Rodadas de implement/converge, uma linha por rodada.
2. Tarefas concluídas (IDs).
3. Tarefas pendentes e o motivo.
4. Arquivos alterados e criados.
5. Migrations.
6. Cada comando de validação da última rodada com o resultado real (contagem de testes) e o que não foi executado, com o motivo.
7. Defeitos encontrados pela evidência e como foram corrigidos.
8. Mutações temporárias feitas e confirmação de que foram desfeitas.
9. Decisões registradas (IDs e resumo).
10. Bloqueios externos.
