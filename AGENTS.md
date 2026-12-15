# Instruções para Agentes de Desenvolvimento

Este arquivo é a fonte de verdade das instruções operacionais do repositório. Antes de planejar ou alterar código, leia a arquitetura e o plano da parte correspondente. Se uma regra neste arquivo divergir de uma decisão registrada posteriormente em ADR ou na documentação do produto, pare e esclareça a divergência em vez de escolher silenciosamente.

## Documentação de referência

- [Arquitetura, domínios e diretrizes](docs/arquitetura_plano.md)
- [Parte 1 — Backend administrativo](docs/backend_parte_1_admin.md)
- [Parte 2 — Backend da loja e vendas sem gateway](docs/backend_parte_2_loja.md)
- [Parte 3 — Pagamentos e integrações externas](docs/backend_parte_3_integracoes.md)

Os planos descrevem somente o backend. Não implemente telas, componentes ou fluxos de frontend como parte dessas entregas. Respeite as dependências: Parte 2 depende dos gates da Parte 1; Parte 3 depende dos gates das Partes 1 e 2. Trabalhe somente na sessão/tarefa solicitada e não avance para a próxima etapa por conta própria.

## Contexto do projeto

O produto é um SaaS de comércio e gestão para lojas, começando por moda. A arquitetura é um monólito modular Rust, com Axum, PostgreSQL e SQLx. O objetivo do MVP é construir em sequência as APIs administrativas, APIs da loja/fluxo de pedidos sem gateway e, por último, pagamentos e integrações aprovadas.

Os bounded contexts são donos de suas regras e dados. Identidade administrativa do lojista e identidade do consumidor são distintas. `Catalog` define produto e variante; `Storefront` decide publicação e organização; `Inventory` controla movimentos e disponibilidade; `Materials` define insumos; `Procurement` controla compras/recebimentos; `Sales` controla carrinho/pedidos; `Tenant Payments` controla pagamentos dos consumidores; `Platform Payments` (assinaturas SaaS) fica fora do MVP atual.

## Fluxo de trabalho

### Branch por ciclo

- Inicie cada novo ciclo de implementação em uma branch própria, criada a partir da versão atualizada de `origin/main`; não continue automaticamente na branch de outro ciclo.
- Antes de criar a branch, confirme que a árvore de trabalho está limpa, atualize as referências remotas e verifique que `main` contém os ciclos e dependências exigidos pelo plano.
- Se houver alterações locais não commitadas ou dependências ainda não integradas em `main`, pare e peça orientação. Não descarte alterações nem mude de base silenciosamente.

### Antes de editar

1. Identifique a parte e a sessão do plano que autorizam o trabalho. Leia o aceite, esta instrução, a arquitetura e os ADRs relevantes.
2. Inspecione arquivos próximos, testes, contratos e o estado atual do repositório. Preserve alterações do usuário; não reverta mudanças que não criou.
3. Formule uma hipótese local verificável: qual comportamento será alterado, quais camadas/contextos são donos dele e qual teste mais próximo pode refutar a hipótese.
4. Identifique invariantes, tenant scope, autorização, transação, concorrência, idempotência e efeitos externos envolvidos.
5. Se faltar uma decisão de produto, segurança, estado ou provedor que bloqueie a implementação, pare e apresente opções. Não invente uma política silenciosamente.

### Durante a implementação

- Faça a menor mudança coerente que satisfaça o aceite da sessão. Evite refatorações ou abstrações sem relação com a tarefa.
- Coloque regras de negócio no domínio ou caso de uso responsável; mantenha handlers HTTP finos.
- Atualize testes e OpenAPI/documentação quando o comportamento ou contrato mudar.
- Não remova, enfraqueça ou pule testes para fazer a implementação passar.
- Não marque uma sessão como concluída até o aceite verificável passar.

### Ao finalizar

Informe a sessão concluída, os contextos/camadas alterados, migrations, validações executadas e resultados, decisões pendentes e próxima sessão. Não declare pronto o que não foi testado; identifique bloqueios externos, especialmente aprovação de gateways.

## Arquitetura: DDD, Clean Architecture e SOLID

Use DDD pragmaticamente para proteger regras reais, não como cerimônia:

- Domain contém entidades, value objects, invariantes e transições; não importa Axum, SQLx, HTTP, DTOs, JWT, SDKs ou infraestrutura.
- Application contém casos de uso, autorização, coordenação e portas necessárias.
- Infrastructure implementa persistência e integrações externas.
- Presentation contém rotas, handlers, extractors e DTOs; valida formato, chama um caso de uso e mapeia sua resposta para HTTP.
- Dependências apontam para dentro. Um contexto não consulta nem altera tabelas privadas de outro contexto; use portas/casos de uso ou projeções explícitas.
- Defina agregados pela unidade de consistência e invariantes. Não crie agregados, eventos, serviços ou repositórios por formalismo.
- Prefira interfaces pequenas e específicas. Não crie `GenericRepository<T>`, traits para cada struct ou `shared` como depósito genérico sem necessidade comprovada.
- Aplique SOLID como guia de coesão, substituição e inversão de dependência; não como meta de maximizar quantidade de tipos/traits.
- Preserve o monólito modular. Não introduza microserviços, broker distribuído, Kubernetes ou framework extra sem requisito e decisão explícitos.

## Imagens de contêiner

- Use Docker Official Images do Docker Hub sempre que houver uma imagem oficial adequada para o serviço.
- Quando não existir Docker Official Image, use somente a imagem publicada pelo próprio projeto no registry indicado por sua documentação oficial; não substitua por imagens comunitárias.
- Fixe tags de versão explícitas; nunca use `latest`. Para deploys, prefira também fixar o digest da imagem.
- Registre no Compose ou ADR a origem oficial e a versão escolhida. Acesso aos registries é requisito de ambiente; autenticação deve ficar no credential store local do Docker, nunca em arquivos versionados ou variáveis do projeto.

## Boas práticas de Rust

- Use `Result` e erros tipados para falhas recuperáveis; não use `panic!`, `unwrap()` ou `expect()` em caminhos que dependem de entrada, banco, rede, configuração ou provedor.
- Use tipos próprios/newtypes para conceitos e IDs quando isso proteger invariantes. Evite strings/números sem significado para conceitos de domínio.
- Nunca use `f32`/`f64` para dinheiro. Use decimal exato e moeda explícita; documente escala e arredondamento.
- Mantenha `async` nas fronteiras de I/O; não torne regras puras de domínio assíncronas sem motivo.
- Entenda ownership e lifetimes; evite `clone()` indiscriminado para contornar empréstimos.
- Não exponha `sqlx::Transaction` ao domínio nem aos casos de uso. Defina uma fronteira de transação/Unit of Work apropriada à necessidade real.
- Prefira composição explícita no bootstrap e mantenha `main.rs` pequeno.
- Siga versões, lint e convenções efetivamente configuradas no repositório; não atualize dependências/toolchain sem necessidade da tarefa.

## PostgreSQL, SQLx e multi-tenancy

- Toda tabela de negócio pertencente a tenant deve carregar `tenant_id`; consultas/mutações recebem o escopo autorizado e nunca executam sem ele.
- O backend resolve tenant a partir de identidade e membership/autorização. Nunca confie em `tenant_id` livre enviado pelo cliente, URL ou payload de webhook.
- Use UUID para IDs públicos conforme arquitetura; use `NUMERIC`/decimal para valores exatos e `timestamptz` em UTC.
- Proteja integridade com constraints, FKs, índices e transações. Use FKs compostas (`tenant_id`, `id`) quando necessário para impedir referências cruzadas.
- Inclua `tenant_id` nos índices de consultas multi-tenant. Avalie migrations como alterações versionadas, revisáveis e compatíveis com deploy.
- Uma mudança de saldo deve ser rastreável por movimento. Não atualize estoque diretamente fora do contexto Inventory.
- Mantenha transações curtas. Não faça chamadas de rede/storage/gateway dentro de transações longas.
- Proteja operações concorrentes (estoque, cupom, checkout, recebimento, webhook) com transação, constraint, lock ou estratégia equivalente e teste o caso concorrente.

## Segurança e contratos HTTP

- Separe autenticação (quem é), autorização (o que pode fazer neste tenant) e entitlement/plano (recurso permitido); não substitua uma verificação pela outra.
- Toda rota administrativa requer identidade, tenant autorizado e permissão aplicável. Rotas públicas devem expor apenas dados publicados e necessários à compra.
- Nunca confie em preço, desconto, total, disponibilidade ou estado financeiro enviados pelo cliente. Recalcule no backend e preserve snapshots de pedidos.
- Defina chave, escopo e resultado de idempotência para comandos repetíveis; não trate qualquer erro de duplicidade como sucesso sem verificar a operação original.
- Valide entradas no backend, limite paginação/uploads e não revele SQL, stack traces, segredos ou existência de dados cross-tenant em erros.
- Segredos, tokens e credenciais não pertencem ao repositório, frontend, resposta HTTP ou logs. Use configuração segura/secret store e redação de logs.
- Webhooks precisam de autenticação/verificação oficial, persistência antes do processamento e consumidores idempotentes. Redirect do navegador nunca confirma pagamento.
- Documente APIs REST versionadas em `/api/v1` e mantenha OpenAPI/DTOs alinhados ao comportamento. Não serialize agregados de domínio diretamente como resposta pública.

## TDD e validação

Todo desenvolvimento de código, configuração executável e correção neste repositório deve seguir TDD (Red-Green-Refactor). Antes de alterar a implementação, escreva ou adapte um teste que expresse o comportamento ou a invariável; execute-o e confirme que falha pelo motivo esperado; implemente a menor mudança que o faça passar; então refatore sem mudar o contrato e execute os testes novamente. Não implemente comportamento antes de observar a falha inicial do teste. Para mudanças exclusivamente documentais ou de formatação, não crie testes artificiais: defina e execute uma verificação objetiva adequada ao artefato.

### Organização dos testes

- Mantenha todo o código de testes dentro de `tests/`; não escreva corpos de testes inline em arquivos de `src/`.
- Organize os testes unitários em `tests/unit/`, espelhando a estrutura de `src/` para que cada arquivo de teste tenha correspondência clara com o módulo testado.
- Quando um teste unitário precisar acessar itens privados do módulo, mantenha no arquivo de origem somente a declaração `#[cfg(test)]` com `#[path = "..."] mod tests;` apontando para o arquivo correspondente em `tests/unit/`.
- Organize testes de integração em `tests/integration/` e registre explicitamente seus alvos no `Cargo.toml` quando estiverem em subdiretórios que o Cargo não descobre automaticamente.
- Ao adicionar ou mover testes, preserve sua execução pelos comandos Cargo e atualize documentação ou configuração necessária; não deixe cópias duplicadas dos testes antigos.

### Gate obrigatório antes de push

Antes de cada `git push`, execute localmente todos os comandos do workflow `.github/workflows/ci.yml`. Não faça push se algum check falhar ou não puder ser executado; corrija o problema e rode novamente os checks. Se um gate estiver bloqueado por ambiente/dependência externa, pare e informe o bloqueio ao usuário.

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo check --locked
cargo test --locked
cargo audit
python scripts/validate-openapi.py
```

A validação dos contratos OpenAPI exige as dependências fixadas em `scripts/requirements-openapi.txt`; instale-as em um ambiente virtual fora do repositório, como descrito no README.

Se `cargo audit` não estiver instalado, instale a mesma versão fixada no CI e rode a auditoria:

```bash
cargo install cargo-audit --version 0.23.0 --locked
cargo audit
```

- Testes de domínio: rápidos, sem banco/rede, cobrindo invariantes e transições.
- Testes de aplicação: portas substituídas por fakes/doubles, cobrindo autorização, sequência, transação, idempotência e eventos.
- Testes de integração: PostgreSQL real para SQL, migrations, constraints, concorrência e tenant isolation.
- Sempre que a mudança cruzar uma fronteira real de infraestrutura ou contexto — por exemplo HTTP + PostgreSQL, SMTP, object storage ou integração entre módulos — crie um teste de integração local reproduzível quando essa fronteira fizer parte do aceite. O teste deve exercitar o caminho e os adapters reais relevantes; testes unitários com fakes continuam necessários para regras isoladas, mas não substituem essa validação.
- Documente pré-requisitos, variáveis e um comando exato para executar cada teste local. Se o teste exigir serviços externos ao processo, prefira os serviços locais aprovados no Compose; não use provedores remotos reais nem credenciais de produção.
- Isole os dados de teste em uma base/schema/instância dedicada, use identificadores exclusivos e limpe os registros criados. Nunca aponte testes destrutivos para a base principal ou remova dados preexistentes de serviços locais compartilhados.
- Não deixe teste pertinente silenciosamente desativado. Se precisar ser opt-in por depender de infraestrutura, marque-o explicitamente como ignorado, documente como iniciá-lo e executá-lo e, quando fizer parte do aceite ou de um gate, configure a CI para provisionar as dependências e rodá-lo explicitamente.
- Testes HTTP: status, validação, autorização e formato do contrato.
- Testes arquiteturais: impedir dependências proibidas, handlers com regra de negócio e acesso cruzado a contexto.
- Depois de editar, rode primeiro o teste mais estreito do trecho; em seguida, os gates aplicáveis do plano/CI, por exemplo `cargo fmt --check`, `cargo clippy` e `cargo test` quando o crate e esses comandos estiverem disponíveis.
- Se um teste falhar, corrija a mesma fatia e repita o teste focado antes de ampliar o escopo. Não alegue validação que não executou.

## Regras de domínio que não podem ser diluídas

- Produto, variante, publicação e estoque são conceitos distintos.
- Custo e preço são distintos; APIs públicas não expõem custo/margem.
- Materials define insumos; Inventory controla quantidade/movimento; Procurement recebe compras via contrato de Inventory.
- Pedido e pagamento têm estados separados. Histórico comercial/produtivo usa snapshots; dados atuais não reescrevem transações passadas.
- Credenciais de pagamentos do tenant nunca se misturam com Platform Payments. A plataforma não cobra comissão nem exige split no modelo inicial.
- Capacidades de gateways variam. Mercado Pago é o primeiro provedor avaliado/integrado, mas OAuth, contas conectadas, split, estornos e webhooks só podem ser implementados conforme capacidades oficialmente documentadas e aprovadas.
- Notificações internas podem existir sem serviço externo; e-mail/SMS e transportadora exigem adapters e decisão de escopo.

## Escopo e mudanças

Não expanda uma parte para antecipar funcionalidades de outra. Se o aceite de uma tarefa exigir alterar arquitetura, API pública, política comercial ou ordem das partes, explique o impacto e registre ADR/atualização do plano antes de implementar. Não faça commit, branch, reset ou limpeza destrutiva sem solicitação explícita.
