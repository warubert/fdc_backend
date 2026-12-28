# Handover — Implementação da conta e perfil de consumidor (Parte 2, Ciclo 4)

Você é o agente responsável por **toda a implementação** desta feature. Você não vê a conversa que gerou estes artefatos: tudo o que precisa está aqui e nos arquivos citados.

## Objetivo

Implementar P2-16 a P2-20 do plano (`docs/backend_parte_2_loja.md`, Ciclo 4): um novo contexto `consumers` com conta de consumidor por loja (e-mail único por tenant, senha Argon2id), sessão por token opaco bearer de 30 dias guardado como hash e revogável, rotas públicas `/api/v1/public/stores/{store_slug}/account/…`; registro que cria atomicamente um cliente no CRM (Customers) e a conta vinculada; perfil (nome, telefone) e endereços de entrega brasileiros gravados **no CRM** por novos casos de uso do Customers, com `customers_addresses` estendido; recuperação de acesso por token de uso único de 1 hora com porta de notificação e adapter SMTP só local; anonimização do cliente apagando a conta. Resultado esperado: todas as tarefas de `tasks.md` marcadas `[X]`, todos os gates do CI passando, ADR-031 e OpenAPI atualizados.

## Localização

- Raiz do repositório: `/home/will/projetos/fdc/fdc_backend`
- Branch atual: `feat/parte-2-ciclo-4-conta-consumidor` (já criada a partir de `origin/main`; não troque de branch)
- `FEATURE_DIR`: `specs/005-consumer-account/`
- `specs/005-consumer-account/spec.md` (requisitos FR-001..FR-027, SC-001..SC-006, seção Clarifications)
- `specs/005-consumer-account/plan.md` (estrutura de arquivos e Constitution Check)
- `specs/005-consumer-account/tasks.md` (T001..T042, em ordem, TDD)
- `specs/005-consumer-account/research.md` (decisões técnicas R1..R12 — leia inteiro)
- `specs/005-consumer-account/data-model.md` (schema da migration `0040` e regras de domínio)
- `specs/005-consumer-account/contracts/consumer-account-api.md` (contrato HTTP)
- `specs/005-consumer-account/quickstart.md` (comandos e cenários de aceite)
- `specs/005-consumer-account/decisoes-autonomas.md` (decisões D1..D10 já tomadas; acrescente as suas)

## Comandos speckit

Leia cada arquivo **inteiro** e siga-o à risca (são instruções em Markdown; execute os scripts de `.specify/scripts/bash/` que eles mandarem; não existe `.specify/extensions.yml`, então não há hooks):

- implement: `/home/will/projetos/fdc/fdc_backend/.github/skills/speckit-implement/SKILL.md`
- converge: `/home/will/projetos/fdc/fdc_backend/.github/skills/speckit-converge/SKILL.md`

Onde esses comandos mandarem perguntar ou pedir confirmação ao usuário, **não pergunte**: aplique a regra de autonomia abaixo.

## Fluxo obrigatório

1. Rode o `implement`: execute as tarefas de `tasks.md` em ordem e marque-as `[X]` ao concluir.
2. Rode os testes e gates do projeto e corrija o que falhar.
3. Rode o `converge`.
4. Se o converge anexou tarefas ou algum gate falhou, volte ao passo 1 (implement sobre as tarefas pendentes). Registre uma linha por rodada no relatório: `Converge rodada N: X tarefas anexadas`.
5. Termine quando o converge reportar **Converged** e todos os gates passarem na mesma rodada, ou ao atingir o limite do passo 6.
6. No máximo 4 rodadas de converge. Se o converge anexar tarefas equivalentes às da rodada anterior por 2 rodadas seguidas, ou se o limite for atingido, escolha uma resolução definitiva, registre-a e encerre com o relatório indicando o que ficou pendente.

## Autonomia

Não pergunte nada ao usuário nem pare para pedir decisão. Decida pela opção mais conservadora e coerente com a documentação, a constituição, os ADRs, o spec e as decisões existentes, e registre cada decisão em `specs/005-consumer-account/decisoes-autonomas.md` (fase, contexto, opções, escolha, justificativa; continue a numeração a partir de D11). Só encerre sem convergir diante de um bloqueio externo impossível de contornar (serviço indisponível, credencial ausente, ferramenta que não pode ser instalada). Nesse caso, faça tudo o que for possível e descreva o bloqueio no relatório.

## Regras do projeto que não podem ser violadas

Fontes: `AGENTS.md` (canônico; `CLAUDE.md` aponta para ele), `.specify/memory/constitution.md`, `docs/arquitetura_plano.md` (§5.1, §5.14, §5.15) e os ADRs `docs/decisions/ADR-002`, `ADR-009`, `ADR-012`, `ADR-014`, `ADR-015`, `ADR-020`, `ADR-026`, `ADR-028`, `ADR-030`. Resumo:

- **TDD Red-Green-Refactor obrigatório**: para cada tarefa de implementação, escreva/adapte o teste antes, rode-o e confirme que falha pelo motivo esperado, implemente o mínimo, rode de novo, refatore. Não implemente comportamento antes de ver a falha.
- **Organização de testes**: nenhum corpo de teste em `src/`. Unitários em `tests/unit/` espelhando `src/`, ligados no fonte só por `#[cfg(test)] #[path = "..."] mod tests;`. Integração em `tests/integration/`, com `[[test]]` registrado em `Cargo.toml` (novo alvo `consumer_account_api`). Testes dependentes de infraestrutura externa ao PostgreSQL de teste (MailCatcher) ficam `#[ignore = "..."]` e são adicionados explicitamente ao `.github/workflows/ci.yml`.
- **Arquitetura**: domínio sem Axum/SQLx/HTTP; aplicação com casos de uso e portas; infraestrutura com SQL/SMTP; handlers finos. Um contexto não lê nem altera tabelas privadas de outro: `consumers` usa o Customers por casos de uso (`CustomersService`) e pelos adapters `*_on_connection` definidos nas tarefas; Customers chama `consumers` apenas pelo adapter de anonimização. `consumers` não importa `identity::application`, papéis nem permissões. Sem `GenericRepository`, sem traits para cada struct, sem `shared` genérico (o `src/credentials.rs` é a exceção justificada em research R2/D2).
- **Multi-tenancy**: toda tabela nova tem `tenant_id` e FKs compostas `(tenant_id, …)`; consultas sempre filtram pelo tenant resolvido pelo `StorefrontResolver` (slug); nunca aceitar `tenant_id` do cliente; sessão só vale para o tenant resolvido; o `customer_id` vem da sessão.
- **Segurança**: Argon2id; tokens de 256 bits guardados só como SHA-256; senha, token, hash e cabeçalho de autorização nunca em logs, erros ou respostas (exceto emitir o próprio `access_token`); `Debug` redigido; respostas sem enumeração no login e na recuperação; `404` indistinguível para loja não resolvida e recurso de outra conta/loja; nenhuma chamada SMTP dentro de transação; Argon2 fora de transação.
- **Rust**: sem `unwrap()`/`expect()`/`panic!` em caminhos de entrada, banco, rede ou configuração; erros tipados com `thiserror`; não atualizar dependências nem toolchain; nenhuma dependência nova.
- **Contratos**: REST em `/api/v1`; atualizar `docs/openapi-public-storefront.yaml` e `docs/openapi-admin-customers.yaml`; não serializar agregados de domínio diretamente.

## Decisões do clarify (do usuário — não reabrir)

1. Sessão = token opaco bearer (256 bits, hash SHA-256, 30 dias absolutos, revogável, `Authorization: Bearer`); a API não emite cookie nem exige CSRF.
2. Registro com e-mail já existente na loja → `409 email_already_registered`; enumeração no registro aceita e mitigada por limite por IP e por e-mail; login e recuperação sem enumeração.
3. O registro cria um cliente no CRM pela porta/adapter do Customers, na mesma transação, e a conta guarda a referência.
4. Recuperação: porta de notificação com adapter SMTP pelo MailCatcher só em `APP_ENV=local` (`config.rs` já só cria `local_smtp` no local); fora dele `503` genérico; e-mail em português com o token.
5. O CRM é dono de nome, telefone e endereços; `customers_addresses` ganha destinatário, número, bairro e padrão; contrato admin de clientes e ADR-009 alterados; a conta guarda só credenciais, loja e referência ao cliente.

## Restrições que surgiram no plan/analyze (ver `decisoes-autonomas.md` D1..D10)

- D3: e-mail do registro já usado por outro cliente do CRM sem conta → criar novo cliente **sem** contato de e-mail (`ON CONFLICT … DO NOTHING`), sem revelar o existente.
- D4: anonimização apaga a conta (sessões e tokens em cascata) na mesma transação.
- D5: `PUT` admin continua substituindo endereços (IDs mudam); no máximo um `is_default: true` por requisição (`422`).
- D6: telefone do perfil = contato de telefone principal do CRM; `null` remove só ele.
- D7: e-mail de recuperação sem link.
- D8: limites por IP e por e-mail nas quatro rotas de credencial do consumidor (hash de conta inclui o slug).
- D9: "tempo comparável" verificado pelo mecanismo (hash nos dois casos), sem teste de cronometragem.
- Endereço: CEP 8 dígitos (aceita `NNNNN-NNN`, grava só dígitos), UF entre as 27, país `BR`; até 10 endereços; o primeiro vira padrão; remover o padrão não promove outro; `address_id` não UUID → `404`.

## Ambiente local

- `docker compose up -d postgres mailcatcher` (serviços já definidos em `compose.yaml`).
- `TEST_DATABASE_URL` aponta para a base dedicada de testes (ver `README.md`); nunca use a base principal. Testes devem criar dados com identificadores únicos e limpar o que criarem.
- Validação de OpenAPI: ambiente virtual fora do repositório com `scripts/requirements-openapi.txt` (ver README).
- `cargo audit` ausente: `cargo install cargo-audit --version 0.23.0 --locked`.

## Validação obrigatória

Testes focados primeiro (ver `quickstart.md`), depois todos os gates do `.github/workflows/ci.yml`:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo check --locked
cargo test --locked
cargo audit
python scripts/validate-openapi.py
```

E os testes `--ignored` listados no workflow que dependem de serviços locais, incluindo o novo:

```bash
cargo test --locked --test consumer_account_api consumer_password_reset_flows_through_local_mailcatcher -- --ignored
cargo test --locked --test team_management -- --ignored
cargo test --locked --lib password_reset_flows_through_local_mailcatcher -- --ignored
```

(Os `--ignored` de SeaweedFS do workflow só precisam rodar se você tocar em código de mídia; se rodá-los, use `docker compose up -d seaweedfs` e veja a nota de buckets órfãos: 503 nos testes de foto costuma ser bucket de teste órfão esgotando volumes.)

## Limites

- Não sair do escopo do spec/`tasks.md` (sem carrinho, pedido, verificação de e-mail, exclusão de conta pelo consumidor, provedor de e-mail, frontend, pagamento).
- Não fazer commit, push nem criar/trocar branch.
- Não remover, pular nem enfraquecer testes existentes.
- Não alterar `.specify/memory/constitution.md`.
- Marcar `[x]` em P2-16..P2-20 de `docs/backend_parte_2_loja.md` só depois de todos os gates passarem (T042).

## Formato do relatório final

1. Número de rodadas de implement/converge (com a linha `Converge rodada N: X tarefas anexadas` de cada uma).
2. Tarefas concluídas (IDs).
3. Tarefas pendentes e o motivo.
4. Arquivos alterados/criados (agrupados por contexto/camada).
5. Migrations criadas.
6. Cada comando de validação executado na última rodada, com o resultado real (passou/falhou, número de testes, falhas).
7. Decisões que você registrou em `decisoes-autonomas.md` (IDs e resumo).
8. Bloqueios externos, se houver.
