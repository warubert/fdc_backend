# Handover — Implementação da Parte 2, Ciclo 6 (frete e estimativa de entrega)

Você é o agente de implementação deste ciclo. Você **não vê** a conversa que gerou estes artefatos; tudo o que precisa está aqui e nos arquivos citados. Você é dono de toda a implementação: roda o implement, valida, roda o converge e repete até convergir.

## Objetivo

Implementar P2-26 a P2-30 do `docs/backend_parte_2_loja.md`: novo contexto `shipping` com regras de entrega por loja (prazo de preparo + regiões por faixa de CEP sem sobreposição, cada uma com 1 a 5 modalidades com tarifa, frete grátis opcional acima do subtotal após cupom e trânsito em dias corridos), configuradas pelo Admin; cotação pública do carrinho para um CEP ou endereço salvo, com tarifa e janela em datas no fuso da loja, persistida como snapshot imutável válido por 30 minutos; e a operação interna de revalidação para o checkout do Ciclo 7. Resultado esperado: todas as tarefas de `tasks.md` marcadas `[X]`, gates do CI passando, ADR-033 e OpenAPI (pública e nova `openapi-admin-shipping.yaml`) atualizados.

## Localização

- Raiz do repositório: `/home/will/projetos/fdc/fdc_backend`
- Branch atual: `feat/parte-2-ciclo-6-frete` (criada a partir de `origin/main`). Não troque de branch.
- `FEATURE_DIR`: `specs/007-shipping-quotes/`
- `specs/007-shipping-quotes/spec.md` (inclui a seção Clarifications)
- `specs/007-shipping-quotes/plan.md`
- `specs/007-shipping-quotes/tasks.md`
- `specs/007-shipping-quotes/research.md` (R1–R12)
- `specs/007-shipping-quotes/data-model.md`
- `specs/007-shipping-quotes/contracts/shipping-api.md`
- `specs/007-shipping-quotes/quickstart.md`
- `specs/007-shipping-quotes/decisoes-autonomas.md` (D1–D14; acrescente as suas a partir de D15)

## Comandos speckit

Leia cada arquivo **inteiro** e siga-o à risca (onde ele pedir confirmação ao usuário, aplique a seção Autonomia abaixo):

- implement: `/home/will/projetos/fdc/fdc_backend/.github/skills/speckit-implement/SKILL.md`
- converge: `/home/will/projetos/fdc/fdc_backend/.github/skills/speckit-converge/SKILL.md`

Scripts ficam em `.specify/scripts/bash/`. `.specify/feature.json` já aponta para `specs/007-shipping-quotes`. Não há `.specify/extensions.yml` (sem hooks).

## Fluxo obrigatório

1. Rode o `implement`: execute as tarefas de `tasks.md` em ordem e marque-as `[X]` ao concluir.
2. Rode os testes e gates do projeto e corrija o que falhar.
3. Rode o `converge`.
4. Se o converge anexou tarefas ou algum gate falhou, volte ao passo 1 (implement sobre as tarefas pendentes). Registre uma linha por rodada no relatório: `Converge rodada N: X tarefas anexadas`.
5. Termine quando o converge reportar **Converged** e todos os gates passarem na mesma rodada, ou ao atingir o limite do passo 6.
6. No máximo 4 rodadas de converge. Se o converge anexar tarefas equivalentes às da rodada anterior por 2 rodadas seguidas, ou se o limite for atingido, escolha uma resolução definitiva, registre-a e encerre com o relatório indicando o que ficou pendente.

## Autonomia

Não pergunte nada ao usuário nem pare para pedir decisão. Decida pela opção mais conservadora e coerente com a documentação, a constituição, os ADRs, o spec e as decisões existentes, e registre cada decisão em `specs/007-shipping-quotes/decisoes-autonomas.md` (fase, contexto, opções, escolha, justificativa). Só encerre sem convergir diante de um bloqueio externo impossível de contornar (serviço indisponível, credencial ausente, ferramenta que não pode ser instalada). Nesse caso, faça tudo o que for possível e descreva o bloqueio no relatório.

## Regras do projeto que não podem ser violadas

Fontes: `AGENTS.md` (e `CLAUDE.md`, que aponta para ele), `.specify/memory/constitution.md`, `docs/arquitetura_plano.md` (§5.15 Sales, §5.18 Shipping), ADRs `docs/decisions/ADR-016` (códigos de erro refinados), `ADR-027`, `ADR-028`, `ADR-030`, `ADR-031`, `ADR-032`, `ADR-015`/`ADR-020` (limitador por endereço). Resumo:

- **TDD Red-Green-Refactor**: para cada tarefa de implementação, escreva/adapte primeiro o teste, rode-o e confirme que **falha pelo motivo esperado**, depois implemente o mínimo, rode de novo e refatore. Não implemente antes de ver a falha.
- **Organização dos testes**: todo teste em `tests/`. Unitários em `tests/unit/` espelhando `src/`, ligados por `#[cfg(test)] #[path = "..."] mod tests;` no fonte (sem corpo de teste em `src/`). Integração em `tests/integration/`, com alvo `[[test]]` registrado no `Cargo.toml`. Sem cópias duplicadas.
- **Arquitetura**: domínio (`src/shipping.rs`) sem Axum/SQLx/HTTP/DTO; regras no domínio/caso de uso; handlers finos; `shipping` não lê nem altera tabelas de outros contextos (`sales_*`, `storefront_*`, `consumer_*`, `customers*`, `catalog_*`, `inventory_*`, `promotions_*`) — usa portas implementadas pelos donos ou adapters em `shipping/infrastructure.rs` que chamam **serviços de aplicação** dos donos; FKs no schema são permitidas; Sales não conhece Shipping; sem `GenericRepository`, sem traits sem necessidade; não exponha `sqlx::Transaction` a domínio/casos de uso.
- **Rust**: sem `unwrap`/`expect`/`panic!` em caminhos de entrada, banco ou rede; erros tipados; dinheiro em `rust_decimal::Decimal` (nunca float), BRL explícito, duas casas; sem atualizar dependências; **nenhuma dependência nova** (fuso por tabela de offsets fixos, research R3).
- **Multi-tenancy**: toda tabela com `tenant_id`; tenant só pelo resolvedor do slug (público) ou pela membership (Admin); FKs compostas `(tenant_id, …)`; índices com `tenant_id`; transações curtas, sem I/O externo dentro delas; gravação concorrente das regras serializada por `FOR UPDATE` e testada.
- **Segurança**: valores de preço/tarifa/prazo/total enviados pelo cliente ignorados; `404` indistinguível para recurso de outra loja/conta; resposta pública sem faixas de CEP, versão das regras, impressão do carrinho, custo ou estoque; token do carrinho, bearer e CEP completo nunca em logs (CEP truncado a 5 dígitos); `Cache-Control: no-store`; corpo público ≤ 16 KiB, Admin ≤ 256 KiB; cota de rate limit `shipping_quote`.
- **Erros**: formato do ADR-016 (`ApiError::refined`, código e mensagem estáticos). Novos códigos: `shipping_regions_overlap`, `shipping_not_available`, `cart_not_quotable`. Validação Admin usa o `validation_error` genérico, sem detalhe de campo (decisão D12).
- **Contratos**: `/api/v1`; atualizar `docs/openapi-public-storefront.yaml`; criar `docs/openapi-admin-shipping.yaml`; DTOs distintos do domínio.
- **Testes de integração** com PostgreSQL real em base dedicada (`TEST_DATABASE_URL`, ver README), dados com identificadores exclusivos e limpeza; nunca a base principal; nada desativado silenciosamente; nenhum serviço externo (sem transportadora, sem consulta de CEP).
- **Escopo**: só P2-26..P2-30. Nada de checkout, pedido, gravação de snapshot no pedido, expedição/rastreio, transportadora, feriados, peso, retirada em loja, frontend ou pagamento.

## Decisões do clarify (do usuário)

1. Faixas de CEP sobrepostas → **recusar** a gravação inteira (`422 shipping_regions_overlap`); nenhum CEP pertence a duas regiões; sem regra de precedência.
2. Tarifa → **fixa por modalidade + frete grátis opcional** acima de um subtotal mínimo.
3. Modalidades → **várias por região** (nomeadas, cada uma com tarifa, frete grátis e prazo); a cotação devolve a lista; o checkout escolhe pelo código.
4. Prazos → **dias corridos**, contados a partir do dia seguinte à cotação no fuso da loja.
5. Frete grátis → compara com o **subtotal dos itens compráveis após o cupom** (o `total` do resumo do carrinho do ADR-032).

## Restrições surgidas no plano e no analyze

Ver `decisoes-autonomas.md` D2–D14. Principais: offsets fixos por fuso brasileiro (D2); sobreposição validada no domínio sob lock, sem `btree_gist` (D3); regras substituídas por inteiro, só `version` sobe, e `PUT` igual não versiona nem audita (D4/D5); `code` da modalidade = posição 1..5, reencontrada por nome na recotação (D6); `earliest = D + max(1, preparo+mín)`, `latest = D + max(1, preparo+máx)` (D7); validade fixa de 30 min, cotação não idempotente (D8); permissões `shipping.read`/`shipping.manage` para Owner/Administrator e leitura para Auditor (D9); disponibilidade degradada → `cart_not_quotable` (D10); erros sem detalhe dinâmico (D12); código de modalidade inexistente → `MethodUnavailable` (D13); impressão do carrinho = texto canônico no domínio de Sales + SHA-256 na aplicação, Sales devolve `QuoteBasis` próprio (D14); cotações nunca são atualizadas (teste de arquitetura procura `UPDATE shipping_quote`); migration `0042`; ADR-033 novo.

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
- Testes não relacionados que falharem também na linha de base (T001) devem ser registrados como preexistentes.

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
