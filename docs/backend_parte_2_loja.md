# Backend — Parte 2: Loja Pública e Vendas sem Gateway

> **Objetivo:** entregar as APIs que permitem construir posteriormente a página da loja e completar o fluxo de pedido, sem implementar frontend nem pagamentos.
> **Ritmo:** sessões de 30–60 minutos. Dividir qualquer tarefa maior; não reduzir cobertura de testes/segurança.
> **Estimativa:** 45 sessões (9 ciclos de 5).
> **Pré-requisito:** Parte 1 aprovada, inclusive o gate do Ciclo 27 (simplificação do modelo, ciclos R1 a R8, [ADR-027](decisions/ADR-027-simplificacao-do-modelo.md)); rotas públicas não expõem custo, margem nem lista de materiais; consultar `backend_parte_1_admin.md` e `arquitetura_plano.md` antes de alterar contratos já entregues.

## Resultado e fronteira

Ao final, uma aplicação Storefront futura poderá consumir APIs de conteúdo publicado, banners, seções, coleções e catálogo com variantes, preços e disponibilidade. Consumidores poderão criar conta ou comprar como convidados, manter carrinho, validar cupom, obter tarifa e janela estimada de frete e concluir pedido. Um painel Admin futuro poderá listar e operar pedidos e consultar indicadores de vendas por APIs administrativas.

## Modelo do pedido (ADR-027)

- Um pedido pertence a um tenant e tem **um ou mais itens**.
- Cada item referencia um **produto** e uma **variante** desse produto (`product_id`, `variant_id`) e tem uma **quantidade** inteira maior que zero. A mesma variante aparece no máximo uma vez no carrinho, onde quantidades repetidas são somadas; no pedido, uma vez por altura ([ADR-037](decisions/ADR-037-ajustes-para-o-frontend-da-loja.md)).
- Cada item guarda um **snapshot** do momento da compra: nome do produto, nome, SKU e opções da variante, **preço unitário efetivo** (preço próprio da variante ou, sem ele, o do produto), moeda (BRL), desconto atribuído ao item e total da linha. Mudanças posteriores no catálogo não alteram o pedido.
- O backend recalcula o preço de cada item a partir do Catalog no checkout; preço, desconto e total enviados pelo cliente são ignorados. Só variantes ativas de produtos ativos e publicados podem ser compradas.
- Totais do pedido: subtotal (Σ totais das linhas), desconto de cupom, frete e total, todos com duas casas e regra de arredondamento documentada. Cada item guarda também o custo unitário do dia da venda, só para os indicadores da loja ([ADR-042](decisions/ADR-042-custo-e-lucro-das-vendas.md)); custo e margem nunca aparecem na API pública.
- **Foto no pedido (decidido na P2-31):** o pedido não guarda foto; a loja mostra a foto atual do catálogo, quando existir ([ADR-034](decisions/ADR-034-checkout-pedidos-e-reservas.md)).
- **Altura do cliente (decidido na P2-31):** é a de quem vai usar, obrigatória por item quando o produto exige (`requires_height`, padrão sim), em cm de 50 a 250; o perfil do consumidor só a sugere e o CRM não a mostra ([ADR-034](decisions/ADR-034-checkout-pedidos-e-reservas.md)). Peças iguais podem ter alturas diferentes, informadas no checkout ([ADR-037](decisions/ADR-037-ajustes-para-o-frontend-da-loja.md)).
- A disponibilidade vem do estoque da variante no Inventory. A reserva (P2-34) é um movimento ou registro do Inventory por item; a edição do estoque pela quantidade desejada (Parte 1, ciclo R4) continua alterando só o saldo físico.

Esta parte não cria interfaces React. Ela não chama gateway de pagamento: pedido fica em estado aguardando pagamento. A integração de pagamentos, e-mail/SMS e eventuais transportadoras fica na Parte 3. O CRM administrativo da Parte 1 continua dono do perfil de cliente; a autenticação de consumidor é uma identidade separada, vinculável ao perfil segundo regra explícita.

## Critérios de saída

- API pública serve apenas loja, páginas, seções, banners, coleções, produtos e preços publicados.
- Consumidor autenticado e convidado têm fluxo definido, seguro e testado; identidade do consumidor nunca herda permissões administrativas.
- Carrinho e checkout recalculam preço, disponibilidade, desconto e entrega no backend.
- Reserva de estoque, idempotência, snapshots de pedido e regras de expiração/cancelamento são testáveis em PostgreSQL.
- Cotação de entrega retorna tarifa e janela estimada baseada nas regras da loja; não promete prazo garantido nem depende de transportadora.
- API Admin oferece consultas/ações de pedidos e métricas básicas para gráficos, sem lógica de apresentação.
- OpenAPI, testes de integração, logs seguros e setup local correspondem ao código.
- Nenhuma tela frontend ou integração com pagamento é incluída.

## Regras para agentes

1. Executar somente uma sessão desta parte por vez e respeitar o gate da Parte 1.
2. Ler arquitetura, esta sessão e os tipos/portas existentes antes de editar; propor hipótese, escopo e teste de refutação.
3. Reutilizar contratos da Parte 1 por interfaces/casos de uso; não acessar tabelas internas de outro contexto.
4. Resolver tenant da loja pública por slug/domínio registrado no backend, nunca por tenant ID livre no request.
5. Não retornar custo, fornecedor, saldo físico exato, credenciais, dados internos ou conteúdo em rascunho.
6. Checkout é fonte autoritativa para preços e totais; toda operação repetível define chave e escopo de idempotência.
7. Pagamento não é implementado nesta parte. Não adicionar SDK, OAuth ou endpoint simulado de gateway.
8. Marcar `[x]` apenas depois do aceite, testes e documentação aplicáveis; reportar arquivos, migrations, resultados e próxima sessão.

## Entregas diárias

### Ciclo 1 — Conteúdo e edição da vitrine (P2-01 a P2-05)

| Status    | Entrega                                                                                                         | Aceite                                                                                                     |
| --------- | --------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------- |
| [x] P2-01 | Registrar modelo de conteúdo: informações da loja, páginas, banners, seções, coleções e publicação/agendamento. | Ownership, campos editáveis, status e transições registrados; sem JSON genérico para conceitos centrais.   |
| [x] P2-02 | Modelar configurações públicas da loja e identidade de slug/domínio.                                            | Unicidade por tenant e resolução pública têm regras explícitas; domínios não verificados não são ativados. |
| [x] P2-03 | Implementar casos de uso de informações, páginas e banners com draft/published/scheduled.                       | Conteúdo inválido ou agendamento contraditório falha; a publicação tem instante/ator auditável.            |
| [x] P2-04 | Implementar seções da homepage, ordenação e coleções de merchandising.                                          | Ordem pertence à vitrine; itens referenciam Catalog sem alterar dados do catálogo.                         |
| [x] P2-05 | Expor CRUD administrativo para configurar e publicar conteúdo.                                                  | Testes de autorização/tenant e OpenAPI cobrem rascunho, agendamento, publicação e retirada.                |

**Gate:** conteúdo pode ser preparado e publicado por API, sem editar tabelas de outros contextos.

### Ciclo 2 — Mídia e leitura pública de conteúdo (P2-06 a P2-10)

| Status    | Entrega                                                                            | Aceite                                                                                                   |
| --------- | ---------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------- |
| [x] P2-06 | Integrar referências de mídia ao módulo compartilhado `media` criado na Parte 1 (ciclo R8): validação de formato e tamanho, porta `PhotoStorage` e adapter S3, os mesmos das fotos de variante, produto e material, sem depender do Catalog. | Banco guarda chave/metadados e tenant, não binário; falha de storage não cria referência órfã publicada. |
| [x] P2-07 | Expor upload/associação de mídia com validação de tipo, tamanho e autorização.     | Conteúdo malformado/fora do limite é rejeitado; uma loja não acessa objetos privados de outra.           |
| [x] P2-08 | Implementar API pública de informações da loja, páginas e banners ativos.          | Somente conteúdo publicado e vigente é servido; rascunho/agendado não elegível permanece privado.        |
| [x] P2-09 | Implementar API pública de homepage, seções e coleções ordenadas.                  | Resposta não inclui referências privadas nem produtos inativos/não publicados.                           |
| [x] P2-10 | Documentar SEO/metadados e testes de cache/visibilidade sem expor conteúdo futuro. | OpenAPI descreve campos públicos; limites de cache respeitam publicação/agendamento.                     |

**Gate:** leitor público resolve a loja com segurança e recebe apenas conteúdo vigente.

### Ciclo 3 — Catálogo público e preço (P2-11 a P2-15)

| Status    | Entrega                                                              | Aceite                                                                                                      |
| --------- | -------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------- |
| [x] P2-11 | Implementar consulta pública de categorias e produtos publicados.    | Paginação/filtros básicos; tenant é resolvido por slug/domínio e não por ID escolhido pelo cliente.         |
| [x] P2-12 | Expor variantes (nome, opções, SKU), preço efetivo por variante, foto do produto e fotos publicadas da variante em ordem. | Moeda e decimais são explícitos; resposta pública nunca inclui custo, margem, materiais ou fornecedor; a forma pública de servir as fotos (rota pública ou URL assinada) e sua política de cache são decididas e registradas; a URL da foto do produto é fixa e a foto pode ser trocada, então não recebe o cache longo que serve às fotos da variante, cuja URL muda com o `photo_id`. |
| [x] P2-13 | Integrar leitura segura de disponibilidade com Inventory.            | API informa comprável/indisponível sem expor quantidade interna; timeout/falha é tratado conservadoramente. |
| [x] P2-14 | Implementar busca/filtros e ordenação permitidos para catálogo.      | Inputs são validados e limitados; consulta não permite acesso cross-tenant ou carga sem limites.            |
| [x] P2-15 | Implementar publicação/retirada de produto na vitrine por API Admin. | Só variantes e preços válidos são publicáveis; publicação é distinta de existência no Catalog.              |

**Gate:** consumidores conseguem descobrir produtos, variantes, preço e estado de compra sem obter dados internos.

### Ciclo 4 — Conta e perfil de consumidor (P2-16 a P2-20)

| Status    | Entrega                                                                           | Aceite                                                                                           |
| --------- | --------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------ |
| [x] P2-16 | Definir identidade e sessão do consumidor separadas de `User` administrativo.     | ADR explicita login, sessão, associação opcional ao CRM e proteção de dados pessoais.            |
| [x] P2-17 | Criar migrations e modelo de conta de consumidor/endereço.                        | Constraints e índices são tenant-scoped; conta não recebe permissões administrativas.            |
| [x] P2-18 | Implementar registro, login, logout e sessão do consumidor.                       | Hash seguro, expiração/revogação e respostas contra enumeração cobertos por testes.              |
| [x] P2-19 | Implementar atualização de perfil e endereços com autorização do próprio cliente. | Cliente não lê/altera perfil de outro; pedido futuro mantém snapshot imutável.                   |
| [x] P2-20 | Implementar recuperação de acesso por token de uso único e porta de notificação.  | Token expira e não é logado; entrega externa é delegada à Parte 3 sem revelar se a conta existe. |

**Gate:** login de consumidor funciona isolado do painel e preserva privacidade/tenant.

### Ciclo 5 — Carrinho, promoções e cupons (P2-21 a P2-25)

| Status    | Entrega                                                                               | Aceite                                                                                                     |
| --------- | ------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------- |
| [x] P2-21 | Modelar carrinho de convidado/autenticado, vínculo ao tenant e expiração.             | Identificador é opaco; carrinho de uma loja não pode conter item de outra.                                 |
| [x] P2-22 | Implementar adicionar, atualizar e remover item (produto, variante e quantidade) no carrinho. | A variante pertence ao produto e ao tenant; quantidade inteira positiva; a mesma variante soma quantidade em vez de duplicar a linha. |
| [x] P2-23 | Recalcular preço/subtotal no backend e verificar disponibilidade.                     | Preço enviado pelo consumidor é ignorado; alterações de preço/estoque são refletidas antes da confirmação. |
| [x] P2-24 | Implementar avaliação de cupom criado na Parte 1 (vigência, elegibilidade e limites). | Regras e prioridade documentadas; desconto aplicado como snapshot e não muda preço-base.                   |
| [x] P2-25 | Proteger resgate/limites contra concorrência e duplicidade.                           | Limites não são excedidos por requests simultâneos; repetição idempotente não duplica resgate.             |

**Gate:** carrinho e desconto são recalculados no servidor; nenhum total do cliente é autoridade.

### Ciclo 6 — Frete e estimativa de entrega (P2-26 a P2-30)

| Status    | Entrega                                                                        | Aceite                                                                                              |
| --------- | ------------------------------------------------------------------------------ | --------------------------------------------------------------------------------------------------- |
| [x] P2-26 | Definir unidade/região/CEP, faixas, tarifa e estimativa de preparo/transporte. | ADR define precedência, endereço não atendido, fuso e diferença entre estimativa e garantia.        |
| [x] P2-27 | Implementar configuração administrativa das regras de entrega por tenant.      | Faixas inválidas/sobrepostas são tratadas por regra explícita; mudança não altera cotações antigas. |
| [x] P2-28 | Implementar API de cotação pública com preço e janela estimada.                | Itens/endereço são validados; resposta identifica tarifa, intervalo e validade sem prometer SLA.    |
| [x] P2-29 | Persistir cotação e snapshot associado ao pedido/checkout.                     | Cotação expirada ou alterada é revalidada; histórico mantém preço e janela originais.               |
| [x] P2-30 | Testar CEPs de borda, regiões sem cobertura, prazo, expiração e isolamento.    | Testes reproduzem resultados e não dependem de carrier externo.                                     |

**Gate:** loja fornece custo e estimativa de entrega por regras próprias; integração com transportadora é futura/Parte 3.

### Ciclo 7 — Checkout e pedidos sem pagamento integrado (P2-31 a P2-35)

| Status    | Entrega                                                                                       | Aceite                                                                                            |
| --------- | --------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------- |
| [x] P2-31 | Definir estados/transições de checkout, pedido, pagamento pendente e reserva, com o pedido de vários itens descrito acima. | Pedido e pagamento são estados separados; expiração/cancelamento/retry têm regras explícitas; ADR registra o modelo de itens e totais, a decisão sobre foto no pedido e a decisão sobre altura do cliente. |
| [x] P2-32 | Implementar checkout para consumidor autenticado e convidado.                                 | Dados mínimos/endereço validados; tenant, preço, cupom, envio e disponibilidade são recalculados. |
| [x] P2-33 | Criar pedido com vários itens (produto, variante, quantidade e snapshot de nome, SKU, opções e preço unitário efetivo), endereço e cotação. | Pedido sem itens é rejeitado; variante de outro produto ou tenant é rejeitada; mudanças posteriores em catálogo/perfil/frete não reescrevem pedido. |
| [x] P2-34 | Integrar reserva de estoque por item, idempotência e transação do pedido.                     | Retry não duplica pedido/reserva; concorrência não vende além do disponível em nenhum item; falha em um item não reserva os outros. |
| [x] P2-35 | Implementar consulta do próprio pedido/status para consumidor e fluxo básico de cancelamento. | Autorização por sessão/token opaco é segura; pedido de terceiro não pode ser consultado.          |

**Gate:** jornada de checkout cria pedido aguardando pagamento, consistente e recuperável, sem SDK ou chamada de gateway.

### Ciclo 8 — APIs administrativas de vendas e notificações de pedido (P2-36 a P2-40)

| Status    | Entrega                                                                                                    | Aceite                                                                                              |
| --------- | ---------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------- |
| [x] P2-36 | Expor listagem e detalhe administrativo de pedidos com filtros/paginação.                                  | Tenant e permissões respeitados; snapshots e estados visíveis sem credenciais/dados desnecessários. |
| [x] P2-37 | Implementar operações administrativas válidas: transição, cancelamento e liberação de reserva.             | Operações são auditáveis/idempotentes e não afirmam pagamento recebido.                             |
| [x] P2-38 | Implementar expedição manual e histórico de tracking informado pelo lojista.                               | Eventos antigos não são sobrescritos; campos e transições são validados.                            |
| [x] P2-39 | Publicar eventos para inbox administrativo em novo pedido/cancelamento.                                    | Outbox/consumidor não duplica notificação; envio externo permanece delegado à Parte 3.              |
| [x] P2-40 | Expor indicadores agregados para período, quantidade/total, ticket médio, status e produtos mais vendidos. | Definições/fuso/filtros documentados; dados tenant-scoped conferem com pedidos de teste.            |

**Gate:** Admin futuro consegue operar pedidos, acompanhar expedição e obter dados para gráficos por APIs protegidas.

### Ciclo 9 — Segurança, contrato e handoff (P2-41 a P2-45)

| Status    | Entrega                                                                                                | Aceite                                                                                                                |
| --------- | ------------------------------------------------------------------------------------------------------ | --------------------------------------------------------------------------------------------------------------------- |
| [x] P2-41 | Testar isolamento entre tenants em CMS, catálogo público, sessão, carrinho, frete, pedidos e métricas. | Matriz de autorização cobre IDs válidos de outro tenant e usuário não autenticado.                                    |
| [x] P2-42 | Revisar abuso/rate limit em login, recuperação, carrinho, cupom, cotação e checkout.                   | Controles têm limites documentados e não permitem enumeração/uso excessivo.                                           |
| [x] P2-43 | Testar concorrência, idempotência, migrations e falhas entre pedido/reserva/outbox.                    | Falha/retry não deixa pedido sem estado recuperável nem movimento duplicado.                                          |
| [x] P2-44 | Completar OpenAPI, exemplos e documentação de contratos públicos/Admin.                                | Frontends futuros conseguem consumir contratos sem acessar banco ou SDK externo.                                      |
| [x] P2-45 | Executar jornada E2E sem gateway e fechar checklist/handoff.                                           | Conteúdo → catálogo → preço/estoque → frete → checkout → pedido → Admin/métricas passa; pagamento permanece pendente. |

### Ajustes pedidos pelo frontend da loja (depois do Ciclo 9)

Decididos no [ADR-037](decisions/ADR-037-ajustes-para-o-frontend-da-loja.md):

- [x] Produtos da homepage e das coleções com faixa de preço, foto e estado de compra.
- [x] Peças iguais com alturas diferentes no mesmo pedido, divididas no checkout.
- [x] Razão social e CNPJ nas informações da loja.

Decididos no [ADR-038](decisions/ADR-038-topo-aviso-e-frete-gratis-na-loja.md):

- [x] Imagem do topo da loja, como banner na posição `store_header`.
- [x] Faixa de aviso, com link opcional, nas informações da loja.
- [x] Quanto falta para o frete grátis em cada opção da cotação pública.

Decidido no [ADR-040](decisions/ADR-040-tom-da-cor-nas-opcoes-da-variante.md):

- [x] Tom da cor nas opções da variante, no Admin e no detalhe público do produto.

Decidido no [ADR-041](decisions/ADR-041-paginas-no-menu-da-loja.md):

- [x] Escolha, por página de conteúdo, de aparecer no menu da loja.

Decidido no [ADR-042](decisions/ADR-042-custo-e-lucro-das-vendas.md):

- [x] Custo da peça guardado na venda e lucro estimado nos indicadores do Admin.

## Handoff para a Parte 3

A Parte 3 começa com fluxo público, checkout, pedidos, regras de frete e APIs administrativas estáveis. Ela adicionará adaptadores de pagamento/serviços externos por portas, sem mover regras comerciais para handlers nem mudar snapshots já persistidos.
