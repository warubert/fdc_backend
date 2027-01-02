# Relatório de saída — Parte 2: Loja e vendas sem gateway

**Status:** concluída e integrada em `main`. O Ciclo 9 entrou pelo PR #109, e os
ajustes posteriores, pelos PRs #110 e #111, todos com a CI aprovada. **Nenhum
pagamento é cobrado, simulado ou confirmado**: todo pedido termina com
`payment_status = pending`.

**Escopo:** APIs da loja e operação administrativa das vendas; não inclui
frontend, gateway, e-mail/SMS externo nem transportadora.

## APIs disponíveis

| Superfície | Contexto | Acesso | Contrato |
| --- | --- | --- | --- |
| Loja, páginas, banners, homepage, coleções | Content, Storefront | público | [Loja pública](./openapi-public-storefront.yaml) |
| Categorias, produtos, preços e fotos publicados | Catalog, Storefront, Inventory | público | [Loja pública](./openapi-public-storefront.yaml) |
| Conta, sessão e endereços do consumidor | Consumers, Customers | `Authorization` do consumidor, por loja | [Loja pública](./openapi-public-storefront.yaml) |
| Carrinho e cupom | Sales, Promotions | `X-Cart-Token` ou consumidor | [Loja pública](./openapi-public-storefront.yaml) |
| Cotação de entrega | Shipping | idem | [Loja pública](./openapi-public-storefront.yaml) |
| Checkout e pedidos | Sales | idem; pedido de convidado por `X-Order-Token` | [Loja pública](./openapi-public-storefront.yaml) |
| Preparação e publicação da vitrine | Content, Storefront | `storefront.content.*`, `storefront.settings.manage` | [Vitrine](./openapi-admin-storefront.yaml) |
| Regras de entrega | Shipping | `shipping.read`, `shipping.manage` | [Frete](./openapi-admin-shipping.yaml) |
| Pedidos, expedição e indicadores | Sales, Shipping | `sales.orders.read`, `sales.orders.manage` | [Pedidos](./openapi-admin-orders.yaml) |
| Cupons e avisos | Promotions, Notifications | `promotions.*`, `notifications.read` | [Cupons](./openapi-admin-promotions.yaml), [Avisos](./openapi-admin-notifications.yaml) |

`scripts/validate-openapi.py` confere que toda rota do código tem operação (menos
os dois healthchecks) e vice-versa, que os exemplos valem pelo schema e que os
contratos desta parte têm exemplos e documentam o `429`.

## Critérios de saída e evidência

Os critérios são os de [backend_parte_2_loja.md](./backend_parte_2_loja.md).

| Critério | Evidência |
| --- | --- |
| A API pública serve apenas o publicado | `storefront_public_api` (rascunho, agendado, arquivado e loja fechada); `store_journey_api` confere a ausência de custo, margem, fornecedor, saldo e rascunho |
| Consumidor e convidado com fluxo seguro; identidade sem permissões administrativas | `consumer_account_api`; `store_isolation_api::no_part_two_route_reaches_another_store` (sessão de consumidor em rota administrativa responde `401`); `store_journey_api` |
| Carrinho e checkout recalculam preço, disponibilidade, desconto e entrega | `cart_api`, `shipping_api`, `checkout_api` |
| Reserva, idempotência, snapshots, expiração e cancelamento testáveis em PostgreSQL | `checkout_api`; `order_consistency_api` (falha em cada gravação e no commit, repetição após resposta perdida e carga simultânea) |
| Cotação com tarifa e janela estimada, sem promessa | `shipping_api` |
| Admin com consultas, ações e métricas | `order_admin_api`; `store_journey_api` |
| Vitrine, reserva, cupom e pedido coerentes entre si | `store_journey_api`: última unidade cancelada, pedido vencido e loja que muda no meio da compra |
| OpenAPI, testes de integração, logs seguros e setup local | `tests/scripts/test_validate_openapi.py`; `store_journey_api::a_sale_goes_from_the_storefront_to_delivery_without_payment` (logs sem dados pessoais nem credenciais); [README](../README.md) |
| Nenhuma tela ou integração de pagamento | revisão do diff; nenhuma dependência nova |

## Isolamento entre lojas

`store_isolation_api` percorre uma tabela com todas as rotas da Parte 2 e falha se
uma rota declarada em `src/presentation` não estiver nela. Para cada linha:
identificador de outra loja responde como um inexistente; sem credencial, com
credencial inválida ou de outro tipo não há acesso; papel sem permissão recebe
`403`; listagens e indicadores trazem só dados próprios; `tenant_id` forjado é
ignorado; e o conteúdo da outra loja não muda. Loja fechada responde como
inexistente. As leituras de avisos não têm papel sem permissão a testar: todos os
papéis têm `notifications.read`. Fotos e imagens são testadas só na recusa, que
não depende do object storage.

### Mapa da matriz

A tabela do teste tem 106 linhas (o checkout entra como convidado e como
consumidor).

| Grupo de rotas | Linhas | Identidade | O que se tenta da outra loja |
| --- | --- | --- | --- |
| Loja pública: informações, páginas, banners, homepage, coleções, imagens, categorias, produtos e fotos | 12 | nenhuma | slug e identificadores publicados |
| Conta e endereços | 13 | nenhuma nas credenciais; consumidor no resto | sessão, e-mail, token e endereço |
| Carrinho, cupom, cotação, junção e checkout | 11 | carrinho, consumidor ou ambos | token de carrinho, variante, cupom, cotação e endereço salvo |
| Pedidos públicos | 3 | consumidor ou `X-Order-Token` | pedido e token |
| Admin: conteúdo, coleções, homepage, produtos, domínios e configurações da vitrine | 51 | equipe | página, banner, coleção, seção, produto e domínio |
| Admin: frete, pedidos, indicadores, cupons e avisos | 16 | equipe | pedido, cupom, aviso, configuração e números |

## Abuso, limpeza e consistência

| Operações | Limite por minuto e endereço |
| --- | --- |
| Cadastro, login e recuperação do consumidor | 30, e 10 por e-mail e loja nas três primeiras |
| Criar carrinho, cupom, cotação, checkout e pedido com `X-Order-Token` | 30 cada |
| Demais leituras da loja | 600 |
| Demais escritas da loja | 120 |

Além das cotas, cada comprador tem no máximo 5 pedidos aguardando pagamento por
loja.

Cotas, teto de 5 pedidos aguardando pagamento, disponibilidade com reservas e
limpeza de vencidos estão no
[ADR-036](./decisions/ADR-036-protecao-da-loja-publica-e-saida-da-parte-2.md),
com os riscos aceitos e o que cabe à borda. Evidência: `rate_limit_api`,
`checkout_api`, `storefront_public_api`, `cart_api`, `shipping_api` e
`consumer_account_api`.

Migration deste ciclo: `0045_storefront_hardening_indexes.sql`, só índices.
`migrations` cobre base vazia, dados anteriores à Parte 2 preservados e segunda
execução sem mudança.

## Dados pessoais e logs

- O pedido guarda nome, e-mail, telefone e endereço de entrega como instantâneo;
  a conta guarda nome, e-mail e o hash da senha. Credenciais de carrinho, pedido,
  sessão e recuperação são guardadas só como hash.
- Os logs da loja registram identificadores, número do pedido e os cinco
  primeiros dígitos do CEP; não registram corpo, cabeçalhos, e-mail, telefone,
  endereço nem tokens. `store_journey_api` confere isso na jornada.
- Carrinhos, cotações, sessões e tokens vencidos são apagados aos poucos; pedidos
  e histórico não são apagados. Não há rotina de exclusão ou anonimização de
  dados pessoais a pedido do titular: a política precisa ser decidida antes de
  dados reais.

## Validações executadas

Execução local em 2026-12-29, sobre a árvore de trabalho deste ciclo, com o
PostgreSQL, o SeaweedFS e o MailCatcher do Compose e a base de testes dedicada.

| Comando | Resultado |
| --- | --- |
| `cargo fmt --all -- --check` | passou |
| `cargo clippy --all-targets --locked -- -D warnings` | passou |
| `cargo check --locked` | passou |
| `cargo test --locked` | 598 passaram, 0 falharam, 10 opt-in ignorados (29 resultados) |
| `cargo audit` | passou (364 dependências) |
| `python scripts/validate-openapi.py` | 12 contratos válidos |
| `python -m unittest discover -s tests/scripts` | 7 passaram |
| Testes `--ignored` do CI (equipe, MailCatcher, readiness e object storage) | os 9 comandos passaram, 10 testes |
| `bash scripts/test-compose-persistence.sh` | passou |

Sob forte espera de disco na máquina local, o teste de adições simultâneas de
`cart_api` devolveu `503` (tempo de 2 s para obter conexão com o banco). Com o
disco normal a suíte inteira passa, e a comparação com e sem a cota geral não
mostrou diferença. É um sinal a observar sob carga real.

## Checklist para o frontend da loja

Conferido em 2027-01-01 por leitura do código da loja (repositório `fdc_storefront`,
`main` em `6f2b8e0`), sem nova execução da jornada.

- [x] Consumir só os contratos OpenAPI acima, sob `/api/v1`.
- [x] Guardar `cart_token` e `order_access_token` como segredos; enviá-los só nos
  cabeçalhos `X-Cart-Token` e `X-Order-Token`.
- [x] Enviar `Idempotency-Key` no checkout e repetir com a mesma chave após falha
  de rede ou `503`.
- [x] Tratar `429` respeitando `Retry-After`. Uma loja renderizada em servidor
  concentra as leituras num endereço: usar o cache das respostas e configurar
  `TRUSTED_PROXIES` (este último se faz na implantação).
- [x] Tratar `409 open_order_limit_reached` orientando o comprador a concluir ou
  cancelar um pedido.
- [x] Nunca apresentar um pedido como pago.
- [x] Usar os itens da homepage e das coleções como os da listagem: já trazem preço,
  foto e estado de compra.
- [x] No checkout, enviar uma entrada por altura, com `quantity`, quando peças
  iguais forem para pessoas de alturas diferentes; no pedido, não usar
  `variant_id` como chave de item.

## Ajustes depois do Ciclo 9

O [ADR-037](./decisions/ADR-037-ajustes-para-o-frontend-da-loja.md) registra os ajustes pedidos
pelo frontend da loja, com as migrations `0046_store_legal_identity.sql` e
`0047_order_items_by_height.sql`. As validações acima são as do Ciclo 9.

O [ADR-038](./decisions/ADR-038-topo-aviso-e-frete-gratis-na-loja.md) acrescenta a imagem do topo, a
faixa de aviso e quanto falta para o frete grátis, com a migration
`0048_store_header_and_announcement.sql`. **O painel precisa aceitar a posição `store_header` antes
que o primeiro banner desse tipo seja criado**, e passar a enviar `announcement` no `PUT` das
informações da loja. O painel já faz as duas coisas.

O [ADR-040](./decisions/ADR-040-tom-da-cor-nas-opcoes-da-variante.md) acrescenta o tom da cor às
opções da variante, com a migration `0050_option_colors.sql`.

O [ADR-041](./decisions/ADR-041-paginas-no-menu-da-loja.md) acrescenta às páginas a escolha de
aparecer no menu da loja, com a migration `0051_page_menu.sql`.

O [ADR-042](./decisions/ADR-042-custo-e-lucro-das-vendas.md) guarda o custo da peça em cada item
vendido e acrescenta custo e lucro estimado aos indicadores, com a migration
`0052_order_item_cost.sql`. **O backend precisa estar no ar antes do painel que mostra esses
números.**

## Pré-requisitos da Parte 3

- [x] CI desta entrega aprovada e integrada em `main`, para fechar os gates das
  Partes 1 e 2.
- [ ] Ciclo 1 da [Parte 3](./backend_parte_3_integracoes.md) (P3-01 a P3-05):
  aprovação e capacidades do Mercado Pago confirmadas na documentação oficial,
  modelo de ameaça, estados de pagamento e idempotência.
- [ ] Conta de teste do provedor; sem OAuth aprovado, não trocar por chave de API
  sem decisão.
- [ ] Provedor de e-mail, se a recuperação de acesso for usada fora do ambiente
  local.
- [ ] Antes de expor a loja: TLS, `TRUSTED_PROXIES` e a proteção de borda do
  ADR-036.

## Limitações e próximas decisões

- Pagamentos, webhooks, e-mail/SMS externo e transportadora são da Parte 3. Dela,
  a cotação de frete pelo SuperFrete já foi entregue
  ([ADR-039](./decisions/ADR-039-frete-pelo-superfrete-com-tabela-de-reserva.md)).
- A recuperação de acesso do consumidor depende de um provedor de e-mail fora do
  ambiente local.
- Os riscos aceitos do ADR-036 continuam abertos, entre eles o custo de uma
  gravação por leitura pública e o limite por endereço atrás de NAT.
