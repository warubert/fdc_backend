# Handover — Implementação da Parte 2, Ciclo 5 (carrinho, promoções e cupons)

Você é o agente de implementação deste ciclo. Você **não vê** a conversa que gerou estes artefatos; tudo o que precisa está aqui e nos arquivos citados. Você é dono de toda a implementação: roda o implement, valida, roda o converge e repete até convergir.

## Objetivo

Implementar P2-21 a P2-25 do `docs/backend_parte_2_loja.md`: novo contexto `sales` com carrinho por loja (convidado por token opaco em `X-Cart-Token`; consumidor pela sessão bearer do ADR-031), linhas por variante com preço e disponibilidade recalculados no servidor a cada resposta, aplicação de um cupom avaliado pelo Promotions com erro público único, e a operação interna de resgate de cupom concorrente-segura e idempotente, com `redemption_count` no Admin. Resultado esperado: todas as tarefas de `tasks.md` marcadas `[X]`, gates do CI passando, ADR-032 e OpenAPI atualizados.

## Localização

- Raiz do repositório: `/home/will/projetos/fdc/fdc_backend`
- Branch atual: `feat/parte-2-ciclo-5-carrinho-cupons` (criada a partir de `origin/main`, sem upstream). Não troque de branch.
- `FEATURE_DIR`: `specs/006-cart-coupons/`
- `specs/006-cart-coupons/spec.md` (inclui a seção Clarifications)
- `specs/006-cart-coupons/plan.md`
- `specs/006-cart-coupons/tasks.md`
- `specs/006-cart-coupons/research.md` (R1–R14; R12 traz a tabela de repetição dos comandos)
- `specs/006-cart-coupons/data-model.md`
- `specs/006-cart-coupons/contracts/cart-api.md`
- `specs/006-cart-coupons/quickstart.md`
- `specs/006-cart-coupons/decisoes-autonomas.md` (D1–D13 e resumo do analyze; acrescente as suas)

## Comandos speckit

Leia cada arquivo **inteiro** e siga-o à risca (onde ele pedir confirmação ao usuário, aplique a seção Autonomia abaixo):

- implement: `/home/will/projetos/fdc/fdc_backend/.github/skills/speckit-implement/SKILL.md`
- converge: `/home/will/projetos/fdc/fdc_backend/.github/skills/speckit-converge/SKILL.md`

Scripts ficam em `.specify/scripts/bash/`. `.specify/feature.json` já aponta para `specs/006-cart-coupons`. Não há `.specify/extensions.yml` (sem hooks).

## Fluxo obrigatório

1. Rode o `implement`: execute as tarefas de `tasks.md` em ordem e marque-as `[X]` ao concluir.
2. Rode os testes e gates do projeto e corrija o que falhar.
3. Rode o `converge`.
4. Se o converge anexou tarefas ou algum gate falhou, volte ao passo 1 (implement sobre as tarefas pendentes). Registre uma linha por rodada no relatório: `Converge rodada N: X tarefas anexadas`.
5. Termine quando o converge reportar **Converged** e todos os gates passarem na mesma rodada, ou ao atingir o limite do passo 6.
6. No máximo 4 rodadas de converge. Se o converge anexar tarefas equivalentes às da rodada anterior por 2 rodadas seguidas, ou se o limite for atingido, escolha uma resolução definitiva, registre-a e encerre com o relatório indicando o que ficou pendente.

## Autonomia

Não pergunte nada ao usuário nem pare para pedir decisão. Decida pela opção mais conservadora e coerente com a documentação, a constituição, os ADRs, o spec e as decisões existentes, e registre cada decisão em `specs/006-cart-coupons/decisoes-autonomas.md` (fase, contexto, opções, escolha, justificativa). Só encerre sem convergir diante de um bloqueio externo impossível de contornar (serviço indisponível, credencial ausente, ferramenta que não pode ser instalada). Nesse caso, faça tudo o que for possível e descreva o bloqueio no relatório.

## Regras do projeto que não podem ser violadas

Fontes: `AGENTS.md` (e `CLAUDE.md`, que aponta para ele), `.specify/memory/constitution.md`, `docs/arquitetura_plano.md` (§5.5 Promotions, §5.15 Sales), ADRs `docs/decisions/ADR-010`, `ADR-027`, `ADR-028`, `ADR-029`, `ADR-030`, `ADR-031`. Resumo:

- **TDD Red-Green-Refactor**: para cada tarefa de implementação, escreva/adapte primeiro o teste, rode-o e confirme que **falha pelo motivo esperado**, depois implemente o mínimo, rode de novo e refatore. Não implemente antes de ver a falha.
- **Organização dos testes**: todo teste em `tests/`. Unitários em `tests/unit/` espelhando `src/`, ligados por `#[cfg(test)] #[path = "..."] mod tests;` no fonte (sem corpo de teste em `src/`). Integração em `tests/integration/`, com alvo `[[test]]` registrado no `Cargo.toml`. Sem cópias duplicadas.
- **Arquitetura**: domínio sem Axum/SQLx/HTTP/DTO; regras no domínio/caso de uso; handlers finos; um contexto não lê nem altera tabelas de outro (use portas/adapters explícitos, padrão `*_on_connection` já usado entre Storefront e Catalog); sem `GenericRepository`, sem traits sem necessidade; não exponha `sqlx::Transaction` a domínio/casos de uso.
- **Rust**: sem `unwrap`/`expect`/`panic!` em caminhos de entrada, banco ou rede; erros tipados; dinheiro em `rust_decimal::Decimal` (nunca float), BRL explícito, duas casas, arredondamento documentado; sem atualizar dependências; nenhuma dependência nova.
- **Multi-tenancy**: toda tabela de negócio com `tenant_id`; tenant só pelo resolvedor do slug; FKs compostas `(tenant_id, …)`; índices com `tenant_id`; transações curtas, sem I/O externo dentro delas; concorrência protegida e testada (adição ao carrinho, resgate de cupom, junção).
- **Segurança**: preço/desconto/total do cliente ignorados; `404` indistinguível para recurso de outra loja/conta; resposta pública sem custo, margem, estoque, IDs de tenant/cliente/carrinho; token do carrinho, bearer e código de cupom digitado nunca em logs; `Cache-Control: no-store`; corpo ≤ 16 KiB.
- **Contratos**: `/api/v1`; atualizar `docs/openapi-public-storefront.yaml` e `docs/openapi-admin-promotions.yaml`; DTOs distintos do domínio.
- **Testes de integração** com PostgreSQL real em base dedicada (`TEST_DATABASE_URL`, ver README), dados com identificadores exclusivos e limpeza; nunca a base principal; nada desativado silenciosamente.
- **Escopo**: só P2-21..P2-25. Nada de checkout, pedido, reserva de estoque, frete, promoções automáticas, rota pública de resgate, frontend ou pagamento.

## Decisões do clarify (do usuário)

1. Login com carrinho de convidado e carrinho da conta existente → **juntar** (soma por variante até 99, linhas novas até 50, excedente descartado e informado, cupom do convidado prevalece; convidado deixa de valer). Sem carrinho da conta, o de convidado vira o da conta.
2. Cupom com limite por consumidor → **exige consumidor autenticado**; convidado recebe `422 coupon_not_applicable`.
3. Resgate → **só operação interna** do Promotions (porta, persistência, idempotência, testes concorrentes), sem rota pública; aplicar cupom no carrinho não consome uso.
4. Cupom não aplicável → **erro único** `422 coupon_not_applicable`; motivo só em log, sem o código digitado nem dado pessoal.
5. Quantidade acima do saldo → **aceitar e marcar** a linha como `unavailable`, sem revelar saldo; carrinho não fica pronto para confirmação.

## Restrições surgidas no plano e no analyze

Ver `decisoes-autonomas.md` D2–D13. Principais: token de 256 bits só como SHA-256 em `X-Cart-Token`; `Authorization` tem precedência e inválido → `401`; expiração deslizante de 30 dias; 99 por linha / 50 linhas; linhas `not_purchasable` só com IDs, quantidade e estado; half-up + maior resto; resgate com `FOR UPDATE` na linha do cupom e unique `(tenant_id, idempotency_key)` comparando código, cliente e subtotal; junção marcada com `merged_into_cart_id` (idempotente); `redemption_count` aditivo no Admin; `GET /cart` não cria; semântica de repetição de cada rota em research R12 (FR-037); ADR-032 novo e ADR-010 marcado como alterado; migration `0041`.

## Validação obrigatória

Primeiro os testes focados (quickstart.md), depois os gates do `.github/workflows/ci.yml`:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo check --locked
cargo test --locked
cargo audit
python scripts/validate-openapi.py
```

- PostgreSQL local: `docker compose up -d postgres`; `TEST_DATABASE_URL` conforme README.
- `cargo audit` ausente: `cargo install cargo-audit --version 0.23.0 --locked`.
- OpenAPI: dependências de `scripts/requirements-openapi.txt` em virtualenv **fora** do repositório (ver README).
- Se um teste de foto falhar com `503` (SeaweedFS sem volumes), a causa conhecida são buckets de teste órfãos no SeaweedFS local esgotando volumes; limpe apenas buckets de teste órfãos, nunca dados preexistentes que não sejam de teste, e registre a ação.
- Rode testes não relacionados que falharem também na linha de base (T001) e registre se a falha é preexistente.

## Limites

- Não sair do escopo do spec/`tasks.md`.
- Não fazer commit, push nem criar/trocar branch.
- Não remover, ignorar nem enfraquecer testes existentes.
- Não alterar a constituição.
- Só marcar `[x]` em `docs/backend_parte_2_loja.md` depois que o aceite e os gates passarem.

## Formato do relatório final

1. Número de rodadas de implement/converge e uma linha por rodada (`Converge rodada N: X tarefas anexadas`).
2. Tarefas concluídas (IDs).
3. Tarefas pendentes e o motivo.
4. Arquivos alterados/criados.
5. Migrations.
6. Cada comando de validação executado na última rodada, com o resultado real (passou/falhou, contagem de testes quando houver).
7. Decisões que você registrou em `decisoes-autonomas.md` (IDs e resumo).
8. Bloqueios externos.
