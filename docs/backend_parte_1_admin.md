# Backend — Parte 1: Operação Administrativa

> **Objetivo:** entregar as APIs necessárias para a operação administrativa da loja, sem construir o frontend Admin.
> **Ritmo:** sessões de 30–60 minutos. Divida qualquer tarefa que exceda esse limite sem pular teste ou segurança.
> **Estimativa:** 70 sessões (14 ciclos de 5); estimativa de cadência, não prazo garantido.
> **Pré-requisito conceitual:** ler `arquitetura_plano.md` e seguir Clean Architecture, ownership por contexto e tenant isolation.

## Resultado e fronteira

Ao final, o frontend Admin poderá ser iniciado sobre APIs autenticadas para gerir usuários e permissões, catálogo/categorias/variantes/preços, estoque de produtos acabados, matérias-primas/unidades, fornecedores/compras/recebimentos, cupons, clientes e notificações internas. Também haverá consulta administrativa de operação e métricas não dependentes de pedidos da loja. Nenhuma tela React será construída nesta etapa.

A identidade administrativa da loja é separada das contas de consumidor, que serão tratadas na Parte 2. A Parte 1 entrega CRUD administrativo de cupons; validação e resgate no checkout pertencem à Parte 2. Notificações internas são entregues nesta parte; envio por e-mail/SMS e outros provedores externos ficam para a Parte 3. SaaS Management, trials, planos, cobrança da plataforma, produção/BOM e custeio industrial ficam fora destas três partes do MVP inicial.

## Critérios de saída

- Backend Rust/Axum, PostgreSQL/SQLx, migrations e execução local documentada.
- Configuração separada por ambiente, sem segredos versionados, pronta para receber valores de local, staging e produção.
- Login administrativo, memberships, autorização por permissões e testes de isolamento entre tenants.
- APIs documentadas para os cadastros administrativos listados acima.
- Alterações de estoque e recebimentos são rastreáveis; matéria-prima não é confundida com produto acabado.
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

## Handoff para a Parte 2

O início da Parte 2 exige a Parte 1 aprovada nos gates acima. As APIs já entregues continuam estáveis; mudanças incompatíveis precisam ser documentadas. A Parte 2 adicionará a superfície pública, login do consumidor, carrinho, cotação de frete, pedidos e os endpoints administrativos de vendas que dependem desses pedidos.
