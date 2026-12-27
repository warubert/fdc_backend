# Backend — Parte 1: Operação Administrativa

> **Objetivo:** entregar as APIs necessárias para a operação administrativa da loja, sem construir o frontend Admin.
> **Ritmo:** sessões de 30–60 minutos. Divida qualquer tarefa que exceda esse limite sem pular teste ou segurança.
> **Estimativa:** 110 sessões (22 ciclos), mais os ciclos posteriores; estimativa de cadência, não prazo garantido.
> **Pré-requisito conceitual:** ler `arquitetura_plano.md` e seguir Clean Architecture, ownership por contexto e tenant isolation.
> **Simplificação (26/12/2026):** o [ADR-027](decisions/ADR-027-simplificacao-do-modelo.md) removeu recursos produtivos, ficha técnica, custeio, produção e valorização do estoque (Ciclos 16 a 25) e redefiniu produto e variante. A execução está no [plano de simplificação](plano_simplificacao.md) (Ciclo 27). Os Ciclos 16 a 25 ficam abaixo só como histórico.

## Resultado e fronteira

Ao final, o frontend Admin poderá ser iniciado sobre APIs autenticadas para gerir usuários e permissões, catálogo (produtos com descrição, preço, categorias e foto opcional; variantes com nome, preço próprio opcional, fotos, estoque, lista de materiais, mão de obra, máquina, perda e custo calculado), estoque de produtos acabados, matérias-primas/unidades com custo unitário e foto opcional, fornecedores/compras/recebimentos, cupons, clientes e notificações internas. Também haverá consulta administrativa de operação e métricas não dependentes de pedidos da loja. Nenhuma tela React será construída nesta etapa.

A identidade administrativa da loja é separada das contas de consumidor, que serão tratadas na Parte 2. A Parte 1 entrega CRUD administrativo de cupons; validação e resgate no checkout pertencem à Parte 2. Notificações internas são entregues nesta parte; envio por e-mail/SMS e outros provedores externos ficam para a Parte 3. Produção e custeio industrial, trazidos pelos Ciclos 16 a 22, foram removidos pelo [ADR-027](decisions/ADR-027-simplificacao-do-modelo.md). SaaS Management, trials, planos e cobrança da plataforma ficam fora destas três partes do MVP inicial.

## Critérios de saída

- Backend Rust/Axum, PostgreSQL/SQLx, migrations e execução local documentada.
- Configuração separada por ambiente, sem segredos versionados, pronta para receber valores de local, staging e produção.
- Login administrativo, memberships, autorização por permissões e testes de isolamento entre tenants.
- APIs documentadas para os cadastros administrativos listados acima.
- Alterações de estoque e recebimentos são rastreáveis; matéria-prima não é confundida com produto acabado.
- Cada variante tem lista de materiais, mão de obra, máquina e percentual de perda; o backend calcula custo e margem sobre o preço efetivo; custo e margem não aparecem fora das rotas administrativas autorizadas ([ADR-027](decisions/ADR-027-simplificacao-do-modelo.md)).
- Testes, CI, OpenAPI, logs sem segredos/PII desnecessária e instruções para iniciar o frontend Admin depois.
- Nenhuma interface frontend faz parte da entrega.

## Regras de execução para agentes

1. Trabalhar somente no item indicado pelo usuário e nesta parte; ler arquitetura e código próximo antes de editar.
2. Antes da alteração, informar hipótese, módulo/camadas, invariantes, tenant scope e teste focado.
3. Uma sessão deve produzir uma mudança pequena, testável e documentada; não antecipar dependências das Partes 2 e 3.
4. Domínio/aplicação não importam Axum, SQLx, SDKs externos ou DTOs HTTP. Handlers traduzem HTTP e chamam casos de uso.
5. Consultas e mutações administrativas sempre recebem tenant autorizado pelo backend; nunca confiar em `tenant_id` livre do cliente.
6. Marcar `[x]` apenas depois que o aceite e a validação passarem. Registrar bloqueios e decisões em ADRs.
7. Ao finalizar, informar arquivos/contextos, migration, testes/resultados, decisões pendentes e próxima sessão.

## Entregas diárias

### Ciclo 1 — Decisões e infraestrutura local (P1-01 a P1-05)

| Status    | Entrega                                                                           | Aceite                                                                                                             |
| --------- | --------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------ |
| [x] P1-01 | Registrar o escopo administrativo, limites de MVP e decisões que precisam de ADR. | Contratos e itens fora de escopo explícitos; perguntas de produto não são transformadas silenciosamente em regras. |
| [x] P1-02 | Verificar toolchain Rust/Cargo e fixar versão/MSRV e comandos de qualidade.       | Build reproduzível; incompatibilidades locais registradas sem atualizações arbitrárias.                            |
| [x] P1-03 | Criar esqueleto do crate, `main`, `lib` e composição de dependências.             | `cargo check` passa e `main` permanece fino.                                                                       |
| [x] P1-04 | Preparar Docker Compose local para PostgreSQL e storage compatível com S3.        | Serviços iniciam com healthcheck; dados persistem localmente; nenhum segredo real é versionado.                    |
| [x] P1-05 | Criar configuração tipada por ambiente e exemplo seguro de variáveis.             | Configuração local funciona; staging/prod podem usar fontes de segredo distintas sem alterar código.               |

**Gate:** uma pessoa consegue iniciar dependências locais seguindo instruções curtas; ambiente remoto ainda não é provisionado.

### Ciclo 2 — Base HTTP, persistência e qualidade (P1-06 a P1-10)

| Status    | Entrega                                                            | Aceite                                                                                                                  |
| --------- | ------------------------------------------------------------------ | ----------------------------------------------------------------------------------------------------------------------- |
| [x] P1-06 | Configurar Axum, roteador `/api/v1` e rotas de liveness/readiness. | Testes HTTP validam health; readiness verifica dependências sem expor detalhes sensíveis.                               |
| [x] P1-07 | Configurar SQLx, conexão por pool e convenção de migrations.       | Banco de teste conecta e aplica migration mínima; migrations de produção não rodam implicitamente no startup.           |
| [x] P1-08 | Definir erros da API e mapeamento de erros de aplicação.           | Validação, not found, conflito, autenticação/autorização e erro interno têm respostas consistentes sem SQL/stack trace. |
| [x] P1-09 | Configurar `tracing`, request ID e redação de campos sensíveis.    | Teste ou inspeção automatizada prova que senha, token e segredos não aparecem nos logs.                                 |
| [x] P1-10 | Configurar CI com fmt, clippy, testes e validação de migrations.   | Pipeline falha quando um gate falha e executa em pull requests.                                                         |

**Gate:** serviço inicia com banco local, testes executam localmente e CI valida as mesmas regras.

### Ciclo 3 — Identidade e autenticação administrativa (P1-11 a P1-15)

| Status    | Entrega                                                                          | Aceite                                                                                                                        |
| --------- | -------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------- |
| [x] P1-11 | Decidir e documentar autenticação administrativa, sessão, expiração e revogação. | ADR explicita armazenamento, cookies/tokens, CSRF/CORS e política de recuperação; credenciais nunca são persistidas em claro. |
| [x] P1-12 | Modelar `User`, `Tenant` e `Membership`, incluindo usuário multi-tenant.         | Regras de identidade e tenant ativo estão tipadas e testadas sem infraestrutura.                                              |
| [x] P1-13 | Criar migrations e constraints para usuário, tenant e membership.                | Unicidade/FKs impedem vínculos inválidos e duplicados.                                                                        |
| [x] P1-14 | Implementar cadastro administrativo inicial, login, logout e sessão revogável.   | Testes cobrem credencial válida/inválida, expiração, revogação e erros sem enumeração desnecessária.                          |
| [x] P1-15 | Expor endpoints de identidade atual e seleção de tenant autorizado.              | Tenant é resolvido por membership no backend; selecionar tenant de outro usuário é rejeitado.                                 |

**Gate:** usuários administrativos autenticados podem resolver apenas um tenant do qual são membros.

### Ciclo 4 — Autorização e gestão de equipe (P1-16 a P1-20)

| Status    | Entrega                                                                                        | Aceite                                                                                                    |
| --------- | ---------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------- |
| [x] P1-16 | Definir permissões administrativas por capacidade (catálogo, estoque, compras, clientes etc.). | Matriz mínima de permissões e papel proprietário documentada; permissões não se confundem com plano SaaS. |
| [x] P1-17 | Implementar verificação central de permissão em casos de uso.                                  | Testes cobrem permitido/negado; handlers não duplicam regras de autorização.                              |
| [x] P1-18 | Criar APIs para convidar/adicionar membro e atribuir papel, se decisão de onboarding permitir. | Usuário sem permissão não altera equipe; convites têm expiração/uso único ou fluxo aprovado documentado.  |
| [x] P1-19 | Criar auditoria mínima de ações administrativas sensíveis.                                     | Registro inclui ator, tenant, ação, entidade, instante e motivo quando aplicável; não inclui segredos.    |
| [x] P1-20 | Adicionar testes de isolamento com dois tenants para rotas protegidas.                         | Leitura/escrita cruzada falha mesmo com ID válido de outro tenant.                                        |

**Gate:** autorização centralizada e tenant scope testados antes dos CRUDs de negócio.

### Ciclo 5 — Catálogo administrativo (P1-21 a P1-25)

| Status    | Entrega                                                                       | Aceite                                                                                             |
| --------- | ----------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------- |
| [x] P1-21 | Definir políticas de SKU, slug, categoria e opções configuráveis de variante. | ADR cobre unicidade por tenant e combinação tamanho/cor sem impor moda a outros segmentos.         |
| [x] P1-22 | Modelar produto, variante, categoria e preço no domínio.                      | Produto/variante/preço são conceitos separados; dinheiro usa decimal e moeda, sem ponto flutuante. |
| [x] P1-23 | Criar migrations e constraints para catálogo.                                 | Constraints compostas protegem tenant e relações inválidas são rejeitadas pelo banco.              |
| [x] P1-24 | Implementar casos de uso de CRUD, ativação e arquivamento.                    | Regras de estado e autorização cobertas por testes unitários/de aplicação.                         |
| [x] P1-25 | Expor APIs administrativas para categorias, produtos, variantes e preço.      | OpenAPI e testes HTTP cobrem operações, validação, paginação básica e isolamento.                  |

**Gate:** o Admin consegue manter catálogo por API; publicação pública e CMS são da Parte 2.

### Ciclo 6 — Estoque de produtos acabados (P1-26 a P1-30)

| Status    | Entrega                                                                                | Aceite                                                                                                       |
| --------- | -------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------ |
| [x] P1-26 | Definir unidades, locais iniciais e política de estoque negativo de produtos acabados. | ADR define precisão, ajustes, motivos e se haverá um ou mais locais no MVP.                                  |
| [x] P1-27 | Modelar movimento e saldo derivado/controlado de estoque por variante.                 | Cada alteração tem movimento rastreável; não há edição arbitrária de saldo sem ajuste registrado.            |
| [x] P1-28 | Criar migrations, índices e constraints de inventário.                                 | Consultas por tenant/produto/local são indexadas e relações não cruzam tenants.                              |
| [x] P1-29 | Implementar entradas, saídas e ajustes administrativos com motivo.                     | Transações preservam integridade; ajuste inválido ou saldo negativo proibido é rejeitado.                    |
| [x] P1-30 | Expor consulta de saldo/movimentos e testes de concorrência.                           | API mostra dados do tenant autorizado; movimentos e saldos permanecem consistentes sob operação concorrente. |

**Gate:** estoque acabado pode ser conferido e corrigido com histórico auditável; reserva de checkout será aprofundada na Parte 2.

### Ciclo 7 — Matérias-primas e unidades (P1-31 a P1-35)

| Status    | Entrega                                                                        | Aceite                                                                                                       |
| --------- | ------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------ |
| [x] P1-31 | Modelar material, categoria de material e unidade de medida base.              | Material descreve insumo e não assume saldo; unidade é explícita e compatível.                               |
| [x] P1-32 | Modelar conversões permitidas entre unidades compatíveis.                      | Conversão incompatível é rejeitada; precisão e arredondamento são documentados.                              |
| [x] P1-33 | Criar migrations para materiais, unidades e conversões.                        | Unicidade/relacionamentos são tenant-scoped e verificáveis pelo PostgreSQL.                                  |
| [x] P1-34 | Implementar CRUD administrativo de materiais e conversões.                     | Testes cobrem material ativo/inativo, conversões válidas e autorização.                                      |
| [x] P1-35 | Implementar estoque e movimentos de matérias-primas sem misturar com acabados. | Consultas e movimentos mantêm identidade/unidade do material; nenhuma tabela de Catalog é alterada por fora. |

**Gate:** o Admin pode cadastrar insumos e controlar seu saldo sem necessidade de módulo de produção.

### Ciclo 8 — Fornecedores, compras e recebimento (P1-36 a P1-40)

| Status    | Entrega                                                                         | Aceite                                                                                              |
| --------- | ------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------- |
| [x] P1-36 | Modelar fornecedor e dados de contato mínimos.                                  | Dados pessoais/comerciais são minimizados e tenant-scoped.                                          |
| [x] P1-37 | Modelar pedido de compra e itens com quantidades/unidades e custo de aquisição. | Pedido não aumenta estoque antes de recebimento; valores monetários são decimais.                   |
| [x] P1-38 | Criar migrations de Procurement e relações com Materials.                       | FKs/constraints impedem item de material de outro tenant.                                           |
| [x] P1-39 | Implementar ciclo mínimo de pedido de compra, aprovação e recebimento parcial.  | Transições inválidas falham; recebimento parcial preserva saldo aberto e histórico.                 |
| [x] P1-40 | Integrar recebimento a movimentos de Inventory via caso de uso/porta.           | Recebimento e movimento são transacionais/idempotentes; Procurement não atualiza saldo diretamente. |

**Gate:** recebimentos parciais de fornecedores produzem movimentos auditáveis de matéria-prima.

### Ciclo 9 — Clientes administrativos (P1-41 a P1-45)

| Status    | Entrega                                                                      | Aceite                                                                                                      |
| --------- | ---------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------- |
| [x] P1-41 | Definir perfil de cliente CRM e fronteira entre cadastro e pedido.           | Customers é dono do perfil; pedido futuro mantém snapshots próprios.                                        |
| [x] P1-42 | Criar migrations para clientes, contatos e endereços.                        | Dados sensíveis são mínimos, tenant-scoped e protegidos por constraints.                                    |
| [x] P1-43 | Implementar CRUD/busca administrativa de clientes.                           | Paginação/filtros básicos; acesso exige permissão dedicada e tenant autorizado.                             |
| [x] P1-44 | Implementar correção/anonimização conforme política de retenção aprovada.    | Comportamento e limitações legais são documentados e testados sem apagar histórico transacional necessário. |
| [x] P1-45 | Adicionar testes de isolamento, autorização e minimização de dados pessoais. | Não há leitura cruzada nem exposição de dados pessoais em listagens sem necessidade.                        |

**Gate:** gestão de clientes está pronta para ser usada pela loja e para ser referenciada por pedidos da Parte 2.

### Ciclo 10 — Cupons e notificações internas (P1-46 a P1-50)

| Status    | Entrega                                                                                           | Aceite                                                                                               |
| --------- | ------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------- |
| [x] P1-46 | Modelar promoção/cupom administrativo: código, vigência, limites e estado.                        | Regras de desconto, cumulatividade e prioridade ficam explícitas; código é único no escopo definido. |
| [x] P1-47 | Criar migrations e CRUD administrativo de cupons.                                                 | Datas/limites/valores inválidos são rejeitados; alteração é auditável.                               |
| [x] P1-48 | Definir contrato de notificação interna e eventos administrativos geradores.                      | Inbox é independente de e-mail/SMS; evento e destinatário têm tenant e idempotência.                 |
| [x] P1-49 | Implementar persistência e API de listar/marcar notificações como lidas.                          | Paginação, autorização e isolamento funcionam; duplicidade de evento não duplica notificação.        |
| [x] P1-50 | Gerar notificações mínimas para eventos disponíveis nesta parte (ex.: estoque baixo/recebimento). | Regras/limiares são configuráveis ou explicitamente documentados; não há envio externo nessa etapa.  |

**Gate:** equipe administrativa pode gerir cupons e acompanhar notificações dentro da aplicação; validação/resgate de cupom no checkout será da Parte 2.

### Ciclo 11 — Operação e consultas administrativas (P1-51 a P1-55)

| Status    | Entrega                                                                                             | Aceite                                                                                    |
| --------- | --------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------- |
| [x] P1-51 | Definir consultas de operação para produtos, estoque baixo, matérias-primas e compras pendentes.    | Contratos e filtros são definidos sem acoplar domínio a uma tela específica.              |
| [x] P1-52 | Implementar endpoints agregados de inventário e compras para o Admin.                               | Queries respeitam tenant, paginação e índice; resultados conferem com fixtures.           |
| [x] P1-53 | Implementar consulta de atividade/auditoria acessível a papéis autorizados.                         | Segredos/PII não são expostos; histórico é imutável para usuário comum.                   |
| [x] P1-54 | Completar OpenAPI, erros e exemplos das APIs da Parte 1.                                            | Contrato reflete DTOs e restrições reais; documentação não promete endpoints da Parte 2.  |
| [x] P1-55 | Revisar limites entre Identity, Catalog, Inventory, Materials, Procurement, Customers e Promotions. | Teste arquitetural ou revisão documentada detecta acesso direto indevido entre contextos. |

**Gate:** as APIs administrativas principais estão documentadas e podem ser consumidas sem frontend.

### Ciclo 12 — Segurança, CI e entrega da Parte 1 (P1-56 a P1-60)

| Status    | Entrega                                                                                 | Aceite                                                                                                                 |
| --------- | --------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------- |
| [x] P1-56 | Rodar matriz automatizada cross-tenant em todos os endpoints administrativos entregues. | Tentativas de leitura/mutação cruzada falham sem revelar existência de recursos.                                       |
| [x] P1-57 | Revisar autorização, rate limits e validação de entrada nas rotas administrativas.      | Operações sensíveis exigem permissão; entradas inválidas não geram estados parciais.                                   |
| [x] P1-58 | Revisar logs, PII, segredos, migrations e configuração de local/staging/prod.           | Nenhum segredo versionado/logado; diferenças ambientais são configuração, não branches de código.                      |
| [x] P1-59 | Executar fmt, clippy, testes, migrations em banco limpo e smoke test local.             | Todos passam em CI; README permite repetir o fluxo.                                                                    |
| [x] P1-60 | Fechar relatório de saída e checklist para iniciar frontend Admin.                      | Lista APIs prontas, limitações, permissões, exemplos de contrato e decisões pendentes; não inclui tarefas de frontend. |

Relatório, evidências, limitações e checklist de handoff: [saída da Parte 1](saida-parte-1-admin.md).

### Ciclo 13 — Sessão administrativa renovável (P1-61 a P1-65)

Evolução pós-entrega solicitada para o frontend Admin manter a sessão ao recarregar a página sem guardar credenciais em armazenamento acessível a scripts. Altera o ADR-002 por meio do [ADR-014](decisions/ADR-014-sessao-renovavel-refresh-cookie.md).

| Status    | Entrega                                                                                 | Aceite                                                                                                                                          |
| --------- | --------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------- |
| [x] P1-61 | Registrar ADR de JWT de acesso curto com refresh token rotativo em cookie HttpOnly.     | ADR define validades, atributos do cookie, rotação/reuso, CSRF, CORS com credenciais e topologia same-site; alternativas ficam registradas.     |
| [x] P1-62 | Persistir refresh tokens por sessão como hash, com rotação atômica e detecção de reuso. | Migration cria `auth_refresh_tokens`; token reapresentado revoga a sessão; renovação concorrente é serializada; testes de aplicação com fakes.  |
| [x] P1-63 | Expor `POST /api/v1/auth/refresh` e emitir o cookie no login.                           | Login mantém o corpo e define o cookie; refresh exige `Origin` autorizada, rotaciona o cookie, preserva a loja ativa e limpa o cookie em `401`. |
| [x] P1-64 | Ajustar logout e CORS para a sessão por cookie.                                         | Logout por bearer ou cookie revoga a sessão e sempre limpa o cookie; CORS envia `Allow-Credentials` só para origens exatas.                     |
| [x] P1-65 | Atualizar OpenAPI, README e teste de integração HTTP + PostgreSQL do fluxo completo.    | Contrato documenta refresh, cookie e erros; teste cobre login, rotação, reuso, CSRF e logout; gates do CI passam.                               |

**Gate:** recarregar o Admin restaura a sessão dentro da validade absoluta de 30 dias sem expor o refresh token a JavaScript, e a revogação continua imediata.

### Ciclo 14 — Endurecimento de segurança (P1-66 a P1-70)

Evolução pós-entrega resultante de revisão de segurança. Altera o ADR-012 e complementa o ADR-003 por meio do [ADR-015](decisions/ADR-015-endurecimento-seguranca-admin.md).

| Status    | Entrega                                                                                       | Aceite                                                                                                                                                       |
| --------- | --------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| [x] P1-66 | Registrar ADR das correções de segurança e o ciclo no plano.                                  | ADR define proxies confiáveis, limite por conta, remoção de membro, reset sem enumeração, teto de paginação, readiness protegido e cabeçalhos de segurança. |
| [x] P1-67 | Endurecer configuração: segredo do limitador, proxies confiáveis, token de readiness.         | Valores de exemplo são recusados fora do local; `RATE_LIMIT_SECRET` é próprio; CIDRs inválidos falham na inicialização; testes unitários cobrem as regras.   |
| [x] P1-68 | Identificar o cliente atrás de proxies confiáveis e limitar por conta.                        | `X-Forwarded-For` só é usado a partir de proxy confiável; login e reset têm limite por e-mail; teste HTTP + PostgreSQL cobre forja, proxy e limite por conta. |
| [x] P1-69 | Remover membro da equipe por desativação lógica.                                              | Migration adiciona `removed_at`; remoção corta permissões e loja ativa na hora, é auditada e não atinge o proprietário; novo convite reativa; teste HTTP + PostgreSQL. |
| [x] P1-70 | Reset em segundo plano, teto de `offset`, readiness protegido, cabeçalhos e documentação.     | Reset responde igual para contas existentes e inexistentes; `offset` > 10.000 é recusado; readiness exige token; OpenAPI/README atualizados; gates do CI passam. |

**Gate:** as oito lacunas da revisão estão corrigidas e cobertas por testes, sem regressão de isolamento entre tenants.

### Ciclo 15 — Leituras de produto e conflitos de variante para o Admin (P1-71 a P1-74)

Evolução pós-entrega solicitada pelo frontend Admin (etapa de produtos e variantes). Registrada no [ADR-016](decisions/ADR-016-codigos-de-erro-refinados-e-categorias-do-produto.md).

| Status    | Entrega                                                                                     | Aceite                                                                                                                                                               |
| --------- | ------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| [x] P1-71 | Expor `GET /api/v1/admin/catalog/products/{product_id}/categories`.                         | Exige `catalog.products.read`; lista completa sem paginação, ordenada por `lower(name)` e `id`; `[]` sem categorias; `404` idêntico para produto estrangeiro/inexistente. |
| [x] P1-72 | Documentar e endurecer o `PUT` de categorias do produto.                                    | Lista vazia remove tudo; IDs repetidos aplicados uma vez; categoria inválida responde `404` sem alterar o estado; substituições concorrentes são serializadas.       |
| [x] P1-73 | Expor `GET /api/v1/admin/catalog/products/{product_id}`.                                    | Exige `catalog.products.read`; mesmo schema `Product` da listagem; lê rascunho, ativo e arquivado; `404` idêntico para produto estrangeiro/inexistente.              |
| [x] P1-74 | Distinguir conflitos de variante por código refinado em `ApiError`.                         | `409` com `duplicate_sku` ou `duplicate_variant_combination` em `POST`/`PUT` de variante; demais conflitos mantêm `conflict`; OpenAPI, testes e gates do CI passam. |

**Gate:** o Admin edita categorias a partir da leitura completa sem risco de apagar associações, lê o produto sem varrer a listagem e aponta o campo exato em conflitos de variante, sem regressão de isolamento entre tenants.

### Ciclo 16 — Escopo industrial e valorização do estoque (P1-75 a P1-80)

> **Removido pelo [ADR-027](decisions/ADR-027-simplificacao-do-modelo.md).** Os Ciclos 16 a 25 abaixo descrevem um escopo que saiu do sistema; ficam como histórico.

Evolução pós-entrega solicitada para calcular o custo de cada produto e controlar a fabricação. Hoje nada vincula matéria-prima e quantidade/unidade a produtos, e o estoque não tem valor. Os Ciclos 16 a 22 trazem para a Parte 1 os contextos Product Engineering, Resources, Production e Costing (arquitetura §5.9–§5.12, Fases 4 e 5). A ficha técnica, o roteiro e o custo são por variante, porque tamanho e cor podem consumir materiais, quantidades e tempos diferentes. Decisões registradas no [ADR-017](decisions/ADR-017-escopo-industrial-parte-1.md) (escopo industrial) e no [ADR-018](decisions/ADR-018-valorizacao-estoque.md) (valorização do estoque); este ciclo altera o ADR-008, que adiou a valorização do estoque.

| Status     | Entrega | Aceite |
| ---------- | ------- | ------ |
| [x] P1-75 | Registrar ADR do escopo industrial na Parte 1 e atualizar plano/arquitetura. | ADR define os contextos donos (Product Engineering, Resources, Production, Costing; valorização em Inventory) e as portas entre eles. Define a ordem dos ciclos, as permissões novas e os papéis que as recebem (ex.: `production_manager`, leitura de custo separada de leitura de catálogo) e o que fica fora (ex.: MRP/sugestão de compra, agenda de capacidade finita, facção/terceirização, lote/série, contabilidade/fiscal). Também decide se a Parte 2 depende destes ciclos ou pode começar em paralelo. |
| [x] P1-76 | Registrar ADR da valorização do estoque. | ADR define custo médio ponderado móvel por material e por variante acabada, a escala e o arredondamento em BRL e o rateio de frete/desconto do recebimento. Também define o tratamento de saldo zero, ajustes, saídas, estoque inicial sem custo e entradas manuais de acabado. Altera o ADR-008; alternativas registradas. |
| [x] P1-77 | Modelar custo médio e valor dos movimentos no domínio e criar migrations. | Movimentos de material e de acabado guardam custo unitário e valor de forma append-only; o custo médio é recalculado de forma determinística; decimal exato. Constraints e FKs compostas por tenant. Testes de domínio cobrem entrada, saída, ajuste e saldo zero. |
| [x] P1-78 | Valorizar recebimentos de compra pelo custo de aquisição. | O recebimento atualiza o custo médio na mesma transação do movimento, via porta de Inventory, com o custo rateado do ADR. É idempotente; recebimentos concorrentes do mesmo material mantêm saldo e custo consistentes (teste concorrente com PostgreSQL). |
| [x] P1-79 | Valorizar saídas, ajustes e estoque inicial. | Saídas e ajustes usam o custo médio vigente; entradas sem custo seguem a política do ADR; existe uma forma auditável de valorizar o saldo já existente, sem editar movimentos passados. |
| [x] P1-80 | Expor consulta de custo médio e estoque valorizado. | API administrativa por material, variante e total exige a permissão de custo do ADR; `404` idêntico para recurso estrangeiro; OpenAPI, teste de integração HTTP + PostgreSQL e gates do CI passam. |

**Gate:** todo movimento de estoque tem valor rastreável e o custo médio de materiais e acabados é consistente sob concorrência.

### Ciclo 17 — Recursos produtivos (P1-81 a P1-84)

| Status     | Entrega | Aceite |
| ---------- | ------- | ------ |
| [x] P1-81 | Registrar ADR de Resources. | ADR define colaborador (dados pessoais mínimos, sem exigir usuário do sistema), função, centro de trabalho e máquina. Define as taxas de mão de obra e de máquina (unidade de tempo e vigência), os componentes do custo de máquina (depreciação, energia, manutenção) sem dupla contagem com overhead, e as permissões, incluindo acesso restrito a dados de colaboradores. |
| [x] P1-82 | Modelar recursos e taxas com vigência no domínio e criar migrations. | Taxas são decimais, com vigência e sem sobreposição no mesmo recurso; taxa nova não reescreve a anterior; recursos podem ser ativados/inativados; unicidade e FKs compostas por tenant. |
| [x] P1-83 | Implementar casos de uso de recursos e taxas. | CRUD, ativação/inativação, inclusão de taxa vigente e consulta da taxa em uma data; testes de aplicação cobrem autorização, sobreposição de vigência e isolamento. |
| [x] P1-84 | Expor APIs administrativas de Resources. | OpenAPI, testes HTTP e teste de integração HTTP + PostgreSQL; dados de colaborador só com a permissão própria; gates do CI passam. |

**Gate:** o Admin mantém colaboradores, centros de trabalho, máquinas e taxas vigentes com histórico.

### Ciclo 18 — Ficha técnica e roteiro versionados por variante (P1-85 a P1-89)

Decisões registradas no [ADR-021](decisions/ADR-021-engenharia-do-produto.md) (Product Engineering).

| Status     | Entrega | Aceite |
| ---------- | ------- | ------ |
| [x] P1-85 | Registrar ADR de Product Engineering. | ADR define a ficha técnica por variante com versões (rascunho → aprovada → obsoleta), uma versão vigente por variante e versão aprovada imutável (mudanças criam nova revisão). Define itens (material, quantidade, unidade permitida, perda planejada) e roteiro (operações em sequência, centro de trabalho, máquina opcional, tempo de preparação e tempo por unidade). Também cobre a cópia de versão entre variantes, a embalagem de fabricação como material (embalagem de expedição fica fora) e as permissões. Variante sem ficha continua vendável. |
| [x] P1-86 | Modelar ficha, itens, roteiro e operações no domínio. | Material não se repete na mesma versão; quantidade positiva com seis casas sem arredondar (ADR-007) e normalizada na unidade-base; sequência de operações única; transições de versão válidas. Testes de domínio cobrem as invariantes. |
| [x] P1-87 | Criar migrations de Product Engineering. | FKs compostas para variante, material, conversão, centro de trabalho e máquina; uma versão vigente por variante garantida por constraint; referências usadas não podem ser removidas deixando órfãos; índices com `tenant_id`. |
| [x] P1-88 | Implementar casos de uso de versão da ficha. | Criar rascunho, editar, copiar, aprovar, revisar e tornar obsoleta. Aprovações concorrentes são serializadas; material ou recurso inativo é recusado; Catalog, Materials e Resources são acessados por portas. Testes de aplicação com fakes. |
| [x] P1-89 | Expor APIs administrativas da ficha técnica e do roteiro. | OpenAPI, testes HTTP, teste de integração HTTP + PostgreSQL e matriz cross-tenant; gates do CI passam. |

**Gate:** cada variante pode ter ficha técnica e roteiro versionados e aprovados, sem alterar versões já aprovadas.

### Ciclo 19 — Custo estimado e custo padrão (P1-90 a P1-94)

Decisões registradas no [ADR-022](decisions/ADR-022-custeio.md).

| Status     | Entrega | Aceite |
| ---------- | ------- | ------ |
| [x] P1-90 | Registrar ADR de Costing. | ADR define custo estimado, padrão e real e os componentes (materiais diretos, mão de obra, máquinas, overhead, embalagem). Define a política de overhead (base e taxa por tenant, sem dupla contagem com máquina), o tratamento de perda planejada, a escala e o arredondamento, os snapshots e o custo incompleto. Também define a margem contra o preço vigente por variante (ADR-005). |
| [x] P1-91 | Modelar o cálculo do custo estimado no domínio. | Usa a versão vigente da ficha e do roteiro, o custo médio de cada material e as taxas e overhead vigentes; composição por componente e por item, com a origem de cada valor; falta de custo ou taxa marca o resultado como incompleto em vez de assumir zero. Testes de domínio. |
| [x] P1-92 | Criar migrations da política de overhead e dos snapshots de custo. | Snapshots guardam versão da ficha, taxas, custos unitários e resultado; não são reescritos por mudanças posteriores; FKs compostas por tenant. |
| [x] P1-93 | Implementar casos de uso de estimativa, fixação de custo padrão e histórico. | Estimar sob demanda, fixar o padrão como snapshot e consultar o histórico; autorização e isolamento cobertos por testes de aplicação. |
| [x] P1-94 | Expor APIs de custo por variante e resumo por produto. | Custo de cada variante, menor/maior e margem estimada contra o preço vigente, com composição detalhada; somente rotas administrativas com permissão de custo; OpenAPI, teste de integração HTTP + PostgreSQL e gates do CI passam. |

**Gate:** o Admin consulta o custo estimado e o custo padrão de cada variante e produto, com composição auditável.

### Ciclo 20 — Ordens de produção: planejamento e reserva (P1-95 a P1-99)

Decisões registradas no [ADR-023](decisions/ADR-023-producao.md).

| Status     | Entrega | Aceite |
| ---------- | ------- | ------ |
| [x] P1-95 | Registrar ADR de Production. | ADR define estados da ordem (ex.: rascunho, planejada, liberada, em produção, pausada, concluída, encerrada, cancelada) e das operações; reserva de materiais na liberação; conclusão parcial; cancelamento e liberação de reservas. Define a política de refugo e retrabalho, a idempotência dos apontamentos e a valorização da entrada de acabado (custo padrão com variação ou ajuste ao custo real no encerramento). |
| [x] P1-96 | Modelar ordem e operações no domínio. | A ordem referencia variante, quantidade, prazo e snapshot da versão aprovada da ficha e do roteiro; transições inválidas falham; especificação de ordem iniciada não muda silenciosamente. Testes de domínio. |
| [x] P1-97 | Criar migrations de Production e de reservas de materiais em Inventory. | FKs compostas por tenant; reserva pertence a Inventory e não altera saldo físico; disponibilidade = saldo − reservas. |
| [x] P1-98 | Implementar criação, planejamento, liberação com reserva e cancelamento. | A liberação reserva materiais via porta de Inventory na mesma transação; liberações concorrentes não reservam além do disponível (teste concorrente com PostgreSQL); cancelar libera reservas de forma idempotente. |
| [x] P1-99 | Expor APIs administrativas de ordens de produção. | OpenAPI, testes HTTP, teste de integração HTTP + PostgreSQL e matriz cross-tenant; gates do CI passam. |

**Gate:** ordens de produção são planejadas e liberadas com materiais reservados, sem reserva excessiva sob concorrência.

### Ciclo 21 — Execução da produção e apontamentos (P1-100 a P1-104)

| Status     | Entrega | Aceite |
| ---------- | ------- | ------ |
| [x] P1-100 | Registrar consumo real de materiais. | Consumo gera saída valorizada pelo custo médio, por porta de Inventory, consumindo a reserva; consumo acima do planejado segue a política do ADR; idempotente por chave. |
| [x] P1-101 | Registrar mão de obra e uso de máquina. | Apontamentos de tempo por operação, colaborador, centro de trabalho e máquina guardam snapshot da taxa vigente; recurso inativo é recusado; idempotente. |
| [x] P1-102 | Registrar perdas, refugo e retrabalho. | Perdas de material e de peças são registradas separadamente do consumo planejado, conforme a política do ADR, com motivo e trilha de auditoria. |
| [x] P1-103 | Implementar iniciar, pausar e retomar ordem e operações. | Os estados da ordem e de cada operação são independentes da situação do estoque; transições inválidas falham; apontamentos em ordem pausada ou encerrada são recusados. |
| [x] P1-104 | Expor APIs de apontamento e testar concorrência. | OpenAPI, teste de integração HTTP + PostgreSQL com apontamentos concorrentes e repetidos; gates do CI passam. |

**Gate:** a execução registra consumo, tempo, máquinas e perdas reais com rastreabilidade e sem duplicidade.

### Ciclo 22 — Conclusão, custo real e fechamento do escopo industrial (P1-105 a P1-110)

| Status     | Entrega | Aceite |
| ---------- | ------- | ------ |
| [x] P1-105 | Registrar produção concluída. | Conclusão parcial ou total gera entrada de acabado por variante no Inventory, valorizada conforme o ADR; idempotente; não ultrapassa a quantidade permitida pela política. |
| [x] P1-106 | Apurar o custo real da ordem. | Soma materiais consumidos, mão de obra, máquinas, overhead e perdas a partir dos snapshots, com composição explicada por componente; decimal exato e arredondamento do ADR. |
| [x] P1-107 | Encerrar a ordem. | O encerramento libera reservas remanescentes, congela o custo real e aplica a valorização final do acabado conforme o ADR, sem editar movimentos passados; encerramento repetido ou concorrente é seguro. |
| [x] P1-108 | Comparar custo estimado/padrão com o real. | Variações por componente e por ordem são calculadas e consultáveis; o histórico preserva os snapshots usados. |
| [x] P1-109 | Expor relatórios administrativos de produção e custos. | Custo por ordem e por variante, estoque valorizado e produção por período, com paginação limitada, permissões de custo e índices com `tenant_id`; OpenAPI e testes HTTP. |
| [x] P1-110 | Fechar o escopo industrial. | Matriz cross-tenant em todos os endpoints novos; revisão de autorização, PII de colaboradores e logs; relatório de saída da Parte 1 atualizado; fluxo completo compra → produção → custo real coberto por teste de integração HTTP + PostgreSQL; gates do CI passam. |

**Gate:** o fluxo compra → ficha técnica → ordem → consumo/apontamentos → conclusão → custo real funciona de ponta a ponta, auditável e isolado por tenant.

### Ciclo 23 — Leitura de cadastros pelo gestor de produção (P1-111)

| Status     | Entrega | Aceite |
| ---------- | ------- | ------ |
| [x] P1-111 | Permitir que `production_manager` leia os cadastros de que as telas industriais dependem. | O papel recebe `catalog.read`, `materials.read` e `inventory.read`, sem `catalog.write`, `materials.manage` nem `inventory.stock.adjust`; consegue listar e consultar variantes, materiais, unidades e saldos para montar ficha técnica e ordens; escrita nesses contextos continua negada; ADR-003, relatório de saída e testes unitários e HTTP atualizados. Respostas de ficha técnica e produção continuam trazendo apenas IDs; enriquecê-las com nomes fica para decisão posterior. |

**Gate:** o `production_manager` seleciona variantes e materiais e vê seus nomes usando as rotas existentes, sem ganhar escrita fora de Resources, Engineering, Costing e Production.

### Ciclo 24 — Leitura de catálogo pelo gestor de estoque (P1-112)

| Status     | Entrega | Aceite |
| ---------- | ------- | ------ |
| [x] P1-112 | Permitir que `inventory_manager` localize e identifique variantes para operar o estoque. | O papel recebe `catalog.products.read`, sem `catalog.products.write`; consegue listar produtos e variantes (SKU e opções) e então consultar e movimentar o saldo pelas rotas existentes de Inventory; escrita no Catalog continua negada; produto e variante de outro tenant respondem como inexistentes. `procurement_manager` não recebe leitura de catálogo nem de saldos (compra somente materiais, ADR-008). Nenhuma rota ou contrato OpenAPI muda; ADR-003, relatório de saída e testes unitários e HTTP atualizados. |

**Gate:** o `inventory_manager` encontra a variante pelo catálogo e opera seu saldo usando as rotas existentes, sem ganhar escrita fora de Inventory.

### Ciclo 25 — Identificação de variantes e materiais nas listas de custo, produção e estoque (P1-113)

| Status     | Entrega | Aceite |
| ---------- | ------- | ------ |
| [x] P1-113 | Identificar as linhas das listas de estoque valorizado, custo por ordem, custo por variante e produção por dia. | Cada linha com variante traz `sku`, `product_id` e `product_name` atuais do catálogo da mesma loja, inclusive de variante ou produto arquivado; as linhas de material do estoque valorizado trazem `material_name` e `base_unit`. Os rótulos são lidos em lote pelas portas do Catalog e de Materials, com uma consulta por página e na mesma transação, nunca uma por linha nem por SQL das tabelas desses contextos no consumidor ([ADR-025](decisions/ADR-025-identificacao-de-variantes-e-materiais-em-listas.md)). OpenAPI com versão menor (inventory 1.4.0, costing 1.2.0, production 1.3.0); permissões inalteradas; testes HTTP + PostgreSQL dos campos novos e do isolamento por loja, e teste arquitetural das portas em lote. |

**Gate:** o painel identifica produto e SKU de cada linha das quatro listas sem consultas extras e sem consulta de variante por id.

### Ciclo 26 — E-mail de recuperação com link do painel e em português (P1-114)

| Status     | Entrega | Aceite |
| ---------- | ------- | ------ |
| [x] P1-114 | Enviar o e-mail de recuperação de senha com o link do painel Admin, em português. | Nova variável opcional `ADMIN_APP_URL` validada na inicialização (`http(s)` sem query, fragmento ou credenciais; `https` fora do local); com ela, o e-mail traz `{ADMIN_APP_URL}/redefinir-senha?token={token}`, e sem ela traz só o token. Assunto e corpo em português do Brasil, com o token também em texto e os avisos de validade de uma hora e de que pedir um novo token invalida o anterior; convite de equipe em português, sem link; token e link nunca em logs ([ADR-026](decisions/ADR-026-email-de-recuperacao-com-link-em-portugues.md)). O teste pelo MailCatcher confere o link e o texto; `.env.example` e README documentam a variável. Provedor real de e-mail fora do local continua pendente. |

**Gate:** a pessoa recebe no MailCatcher um e-mail em português com o link que abre a tela de redefinição do painel já com o token.

### Ciclo 27 — Simplificação do modelo (R1 a R8)

Executado conforme o [plano de simplificação](plano_simplificacao.md) e o [ADR-027](decisions/ADR-027-simplificacao-do-modelo.md). O status de cada entrega fica naquele plano; as mudanças de contrato para o frontend ficam em [frontend_simplificacao.md](frontend_simplificacao.md).

**Gate:** os ciclos R1 a R8 do plano de simplificação concluídos com os gates do CI.

**Status:** R1 a R8 concluídos em 27/12/2026 e integrados a `main` por pull requests com a CI aprovada, inclusive os testes opt-in de fotos e `scripts/test-compose-persistence.sh`. O R8 (foto opcional do material e do produto) foi pedido depois do R7.

## Handoff para a Parte 2

O início da Parte 2 exige a Parte 1 aprovada nos gates acima, inclusive o gate do Ciclo 27 (simplificação, [ADR-027](decisions/ADR-027-simplificacao-do-modelo.md)); suas rotas públicas não podem expor custo nem margem. As APIs já entregues continuam estáveis; mudanças incompatíveis precisam ser documentadas. A Parte 2 adicionará a superfície pública, login do consumidor, carrinho, cotação de frete, pedidos e os endpoints administrativos de vendas que dependem desses pedidos.
