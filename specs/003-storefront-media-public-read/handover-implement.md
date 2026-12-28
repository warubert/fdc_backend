# Handover — implementação da Parte 2, Ciclo 2 (mídia e leitura pública de conteúdo)

Você é o agente de implementação desta feature e **não vê a conversa que a planejou**. Este documento é autossuficiente. Você é dono de toda a implementação: roda o `implement`, valida, roda o `converge` e repete até convergir.

## Objetivo

Implementar P2-06 a P2-10 do plano `docs/backend_parte_2_loja.md` (Ciclo 2): imagens de conteúdo (imagem do banner, obrigatória para publicar/agendar, e logo opcional das informações da loja) guardadas no object storage pelo módulo compartilhado `media`, com registros próprios do Content (`content_images`) referenciados por versão rascunho/publicada e rotas administrativas de envio/leitura/remoção; e a primeira API pública da Parte 2 em `/api/v1/public/stores/{store_slug}/…` (informações da loja, páginas e banners vigentes, homepage com seções resolvidas, coleções publicadas com produtos `active`, imagens publicadas com cache imutável), com `Cache-Control` de até 60 s limitado pelo próximo agendamento, `404` indistinguível com `no-store`, ADR-029 e OpenAPI pública nova. Resultado esperado: todas as tarefas de `tasks.md` marcadas `[X]`, gates do CI passando e o gate do ciclo atendido ("leitor público resolve a loja com segurança e recebe apenas conteúdo vigente").

## Localização

- Raiz do repositório: `/home/will/projetos/fdc/fdc_backend`
- Branch atual (já criada a partir de `origin/main`): `feat/parte-2-ciclo-2-midia-leitura-publica`
- `FEATURE_DIR`: `/home/will/projetos/fdc/fdc_backend/specs/003-storefront-media-public-read`
  - `spec.md` — requisitos FR-001…FR-024, histórias US1–US4, clarificações
  - `plan.md` — estrutura, arquivos, notas de desenho
  - `tasks.md` — 30 tarefas em ordem (TDD)
  - `research.md` — decisões R1–R15 (inclui R10a)
  - `data-model.md` — tabela `content_images`, colunas novas, CHECK, projeções públicas (fonte canônica de campos)
  - `contracts/admin-content-images.md` e `contracts/public-storefront-api.md` — rotas, payloads, cabeçalhos, erros
  - `quickstart.md` — comandos de validação por cenário
  - `decisoes-autonomas.md` — decisões já tomadas (D1–D8); acrescente as suas a partir de D9
- `.specify/feature.json` já aponta para `specs/003-storefront-media-public-read`.
- Referência do ciclo anterior (código já em `main`): `specs/002-storefront-content-admin/`, `src/content*`, `src/storefront*`, `src/presentation/storefront/`, `docs/decisions/ADR-028-conteudo-e-identidade-publica-da-vitrine.md`.
- Padrão de foto a copiar: `src/media.rs`, `src/media/infrastructure.rs`, `MaterialsService::set_material_photo` em `src/materials/application.rs`, rotas de foto em `src/presentation/catalog.rs` (`DefaultBodyLimit::max(PHOTO_MAX_BYTES)`, mapeamento `photo_too_large`/`unsupported_photo_type`), teste `#[ignore]` `product_photo_is_stored_in_object_storage` em `tests/integration/catalog_api.rs` (bucket temporário, fluxo em `tokio::spawn`, limpeza sempre).

## Comandos speckit

Leia cada arquivo **inteiro** e siga-o à risca (scripts em `.specify/scripts/bash/`; não há `.specify/extensions.yml`, então não há hooks):

- implement: `/home/will/projetos/fdc/fdc_backend/.github/skills/speckit-implement/SKILL.md`
- converge: `/home/will/projetos/fdc/fdc_backend/.github/skills/speckit-converge/SKILL.md`

Quando um comando mandar perguntar algo ao usuário ou pedir confirmação, aplique a seção **Autonomia**. Se um comando sugerir commit, não faça (ver **Limites**).

## Fluxo obrigatório

1. Rode o `implement`: execute as tarefas de `tasks.md` em ordem e marque-as `[X]` ao concluir.
2. Rode os testes e gates do projeto e corrija o que falhar.
3. Rode o `converge`.
4. Se o converge anexou tarefas ou algum gate falhou, volte ao passo 1 (implement sobre as tarefas pendentes). Registre uma linha por rodada no relatório: `Converge rodada N: X tarefas anexadas`.
5. Termine quando o converge reportar **Converged** e todos os gates passarem na mesma rodada, ou ao atingir o limite do passo 6.
6. No máximo 4 rodadas de converge. Se o converge anexar tarefas equivalentes às da rodada anterior por 2 rodadas seguidas, ou se o limite for atingido, escolha uma resolução definitiva, registre-a e encerre com o relatório indicando o que ficou pendente.

## Autonomia

Não pergunte nada ao usuário nem pare para pedir decisão. Decida pela opção mais conservadora e coerente com a documentação, a constituição, os ADRs, o spec e as decisões existentes, e registre cada decisão em `decisoes-autonomas.md` (fase, contexto, opções, escolha, justificativa), continuando a numeração (D9, D10…). Só encerre sem convergir diante de um bloqueio externo impossível de contornar (serviço indisponível, credencial ausente, ferramenta que não pode ser instalada). Nesse caso, faça tudo o que for possível e descreva o bloqueio no relatório.

## Regras do projeto que não podem ser violadas

Fontes: `AGENTS.md` (canônico; `CLAUDE.md` aponta para ele), `.specify/memory/constitution.md`, `docs/arquitetura_plano.md` (§5.3, §5.4), ADRs em `docs/decisions/` — especialmente ADR-016 (erros refinados via `ApiError::refined`), ADR-027 (módulo `media`, fotos no S3), ADR-028 (conteúdo, estados, vigência, resolução pública, permissões).

- **TDD Red-Green-Refactor obrigatório**: escreva/adapte o teste, rode e confirme que falha pelo motivo esperado, implemente o mínimo, rode de novo, refatore.
- **Organização dos testes**: todo código de teste em `tests/`. Unitários em `tests/unit/` espelhando `src/`; em `src/` só `#[cfg(test)] #[path = "..."] mod tests;`. Integração em `tests/integration/` com `[[test]]` explícito no `Cargo.toml`. Sem cópias duplicadas.
- **Arquitetura**: domínio sem Axum/SQLx/HTTP/DTO; aplicação com casos de uso, autorização e portas; infraestrutura com SQLx; handlers finos (um caso de uso por handler). Content é dono das imagens; `media` não conhece contextos. Storefront lê banners vigentes e produtos públicos só pelos adapters `content::infrastructure::published_banners_on_connection` e `catalog::infrastructure::active_product_summaries_on_connection`. Leituras públicas do Content resolvem a loja pela porta `PublicStoreResolution` implementada para `StorefrontResolver` (research R10a). Domínios `content`/`storefront` não se importam (teste arquitetural existente).
- **Rust**: sem `unwrap()`/`expect()`/`panic!` em caminhos de entrada, banco, rede, storage ou configuração; erros tipados; nada de `sqlx::Transaction` fora da infraestrutura; **nenhuma dependência nova**.
- **Storage**: nunca chamar o storage dentro de transação; enviar antes, gravar referência depois; apagar o objeto enviado se a gravação falhar; apagar objetos antigos só após o commit e só se nenhuma versão os referencia; falha ao apagar → `tracing::warn!` sem vazar chave em resposta.
- **Multi-tenancy**: `tenant_id` em toda tabela; FKs compostas `(tenant_id, id)`; FKs sem cascata com `NO ACTION` (nunca `RESTRICT`); índices com `tenant_id`; recurso de outro tenant responde igual a inexistente. Rotas públicas resolvem o tenant só pelo slug; nunca aceitam/leem ID de tenant.
- **Público**: respostas sem `tenant_id`, chave de storage, status, autor, instantes de auditoria, rascunho, custo, preço ou estoque; produtos só `id`/`name`/`slug`; corpo de texto puro.
- **Testes de integração**: PostgreSQL real em base dedicada (`TEST_DATABASE_URL`, nunca a principal), IDs únicos, limpeza garantida mesmo em falha. Testes comuns **semeiam imagens por SQL** no fixture (linha em `content_images` + `image_id`/`logo_image_id`), sem bucket; fluxos com upload real ficam em teste `#[ignore]` com SeaweedFS, adicionado ao job da CI.

## Decisões do clarify (2026-12-27)

1. Itens com imagem neste ciclo: imagem do banner (obrigatória para publicar/agendar) e logo opcional das informações da loja; páginas sem imagem.
2. Produto elegível em seções/coleções públicas: status `active` no Catalog (P2-15 acrescentará publicação na vitrine no Ciclo 3); projeção só ID, nome e slug.
3. Imagens públicas: rota pública do backend (`/api/v1/public/stores/{store_slug}/images/{image_id}`) que confere publicação/vigência e lê do storage; ID muda a cada envio → `Cache-Control: public, max-age=31536000, immutable`; bucket privado.
4. Cache das respostas de conteúdo: `max-age` ≤ 60 s, reduzido até o próximo início/fim de agendamento relevante; `404` público com `no-store`.

## Restrições que surgiram no plan/analyze

Leia `decisoes-autonomas.md` (D1–D8). Resumo: rotas públicas só por slug (sem rota por `Host`); `content_images` referenciada por versão com coleta de órfãs; ADR-029 novo + nota no ADR-028; homepage não publicada → `200 { sections: [] }`, informações não publicadas → 404; imagem já cacheada pode continuar acessível após retirada (documentar no ADR-029); envio/remoção de imagem sem auditoria; testes comuns semeiam imagens por SQL; porta `PublicStoreResolution`. Erros: vazio → `422 validation_error`, grande → `422 photo_too_large`, tipo → `422 unsupported_photo_type`, storage → `503`; parâmetros públicos inválidos → `422 validation_error`. `DELETE` de imagem repetido → `404`.

## Validação obrigatória

Serviços locais via `docker compose up -d` (PostgreSQL `127.0.0.1:5432`, usuário `fdc`, senha `fdc_local_password`; SeaweedFS S3 em `127.0.0.1:8333`). Não há `.env`: exporte as variáveis de `.env.example` necessárias e aponte para a base dedicada (crie `fdc_backend_test` se não existir; nunca a principal):

```bash
export TEST_DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test
export DATABASE_URL=$TEST_DATABASE_URL
export TEST_S3_ENDPOINT=http://127.0.0.1:8333
export TEST_S3_ACCESS_KEY_ID=fdc-local-access-key
export TEST_S3_SECRET_ACCESS_KEY=fdc-local-secret-key
```

Testes focados: os comandos de `quickstart.md`. Gate completo do CI (`.github/workflows/ci.yml`), todos obrigatórios na última rodada:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo check --locked
cargo test --locked
cargo audit
python scripts/validate-openapi.py
```

E os testes `#[ignore]` com SeaweedFS: os novos deste ciclo (`cargo test --locked --test storefront_admin_api content_images_are_stored_in_object_storage -- --ignored` e o público, se separado) e os de foto existentes (`catalog_api variant_photos_are_stored_in_object_storage`, `catalog_api product_photo_is_stored_in_object_storage`, `materials_api material_photo_is_stored_in_object_storage`).

- `cargo audit`: se ausente, `cargo install cargo-audit --version 0.23.0 --locked`.
- OpenAPI: instale `scripts/requirements-openapi.txt` em um virtualenv **fora** do repositório (ex.: `/tmp/fdc-openapi-venv`, como no README) e rode o script com esse Python.
- 503 no upload do SeaweedFS local: causa conhecida são buckets de teste órfãos esgotando volumes (disco quase cheio). Verifique buckets com `weed shell` (`s3.bucket.list`) no contêiner e apague **somente** buckets de teste `fdc-*` temporários criados por testes (nunca `fdc-local`). Não é regressão do ciclo; descreva no relatório se não conseguir contornar.

## Limites

- Não sair do escopo do spec/`tasks.md`: nada de catálogo público/preço/fotos do catálogo/disponibilidade (Ciclo 3), publicação de produto (P2-15), rota por domínio, rate limit novo, consumidor, carrinho, frete, pedido, pagamento ou frontend.
- **Não fazer commit, push nem criar branch** (a branch do ciclo já existe). Não usar `git reset`, `git checkout --`, `git stash` ou limpeza destrutiva.
- Não remover, ignorar nem enfraquecer testes existentes (os testes do Ciclo 1 que esperam `409 banner_image_required` para banner **sem** imagem continuam válidos; adapte só os que dependiam de "nenhum banner é publicável", mantendo a intenção); não alterar a constituição; não atualizar dependências/toolchain.
- Marcar `[x]` em `docs/backend_parte_2_loja.md` (T030) só depois do gate completo passar.

## Formato do relatório final

1. Número de rodadas de implement e de converge (uma linha `Converge rodada N: X tarefas anexadas` por rodada) e se convergiu.
2. Tarefas concluídas (IDs) e tarefas pendentes com o motivo.
3. Arquivos criados/alterados, agrupados por camada/contexto.
4. Migrations criadas.
5. Cada comando de validação executado na **última rodada** com o resultado real (passou/falhou, contagem de testes, ignorados), incluindo os `#[ignore]` com SeaweedFS; diga o que não foi executado e por quê.
6. Decisões registradas em `decisoes-autonomas.md` durante a implementação (IDs e uma linha cada).
7. Bloqueios externos, se houver.
