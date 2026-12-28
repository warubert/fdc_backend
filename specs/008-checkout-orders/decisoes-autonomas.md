# Decisões autônomas — 008-checkout-orders

Decisões tomadas sem consulta ao usuário após o clarify (fase, contexto, opções, escolha, justificativa).

## D1 — Fase 1 (pré-clarify, por regra do projeto): branch do ciclo
- **Contexto**: AGENTS.md exige branch própria por ciclo a partir de `origin/main`; a sessão estava na branch do Ciclo 6 (já integrado em `main` via PR #106), árvore limpa.
- **Escolha**: criada `feat/parte-2-ciclo-7-checkout` a partir de `origin/main` (79864a5), sem upstream (para não apontar para `main`).
- **Justificativa**: regra explícita do projeto; nenhuma alteração local descartada.

## D2 — Plan: transação entre contextos por Unit of Work específico em módulo de composição
- **Contexto**: FR-020 exige pedido, reserva, uso de cupom, consumo do carrinho e altura no perfil numa transação; o teste `sales_reaches_other_contexts_only_through_ports` proíbe `sales` de importar `inventory::infrastructure`/`promotions::infrastructure`.
- **Opções**: saga com compensação; adapter em `sales/infrastructure.rs` (viola o teste); porta `OrderTransactions` de Sales implementada em `src/order_transactions.rs` chamando funções `*_on_connection` de cada dono.
- **Escolha**: a terceira; o módulo não contém SQL (novo teste de arquitetura).
- **Justificativa**: atomicidade real, SQL de cada tabela continua no dono, padrão já usado pelo ADR-031 (consumers → customers).

## D3 — Plan: erros do checkout sem detalhes dinâmicos  ⚠️ revisar
- **Contexto**: a spec inicial previa listar variantes indisponíveis e devolver nova cotação/resumo no erro; o formato do ADR-016 só tem código e mensagem estáticos (precedente D12 do Ciclo 6).
- **Escolha**: códigos refinados estáticos (`items_unavailable`, `shipping_quote_changed`, `checkout_total_changed`, `cart_changed`…); o consumidor relê o carrinho (linhas `unavailable`) ou recota. Variantes faltantes vão para o log. Spec ajustada (FR-010, FR-011, FR-021).
- **Justificativa**: não mudar o formato de erro global fora do escopo.

## D4 — Plan: expiração lazy com materialização idempotente
- **Opções**: worker periódico; `pg_cron`; lazy.
- **Escolha**: disponibilidade e estado efetivo decididos pelo instante do `Clock` (exatos no prazo); efeitos gravados uma vez ao ler/cancelar o pedido e em lote (≤100) no início da transação do checkout, antes do resgate do cupom.
- **Justificativa**: sem infra nova (worker/outbox são do Ciclo 8/P2-39); erro residual só conservador (uso de cupom de pedido vencido ainda não materializado conta na avaliação do carrinho até o próximo checkout da loja).

## D5 — Plan: repetição idempotente do convidado gera novo token do pedido
- **Contexto**: só o hash do `order_access_token` é guardado; a primeira resposta pode se perder.
- **Opções**: guardar token cifrado (segredo novo); usar o token do carrinho como credencial do pedido; vários tokens; rotação.
- **Escolha**: a repetição (que exige o mesmo `X-Cart-Token`, comparado pelo hash guardado, e a mesma chave/impressão) emite um token novo e substitui o hash; o anterior deixa de valer.
- **Justificativa**: recuperável e sem segredo novo; quem repete é o comprador.

## D6 — Plan: impressão da requisição sem o conteúdo do carrinho
- **Escolha**: a impressão cobre dono, contato, endereço (ou `address_id`), cotação, modalidade, alturas e `expected_total`; o carrinho entra pelo dono (hash do token ou conta) e pela cotação (ligada ao carrinho).
- **Justificativa**: o carrinho é consumido; a repetição precisa ser reconhecida sem ele.

## D7 — Plan: FK do item para a variante com `ON DELETE SET NULL (product_id, variant_id)`
- **Escolha**: a FK composta garante tenant/produto/variante na criação; remoção posterior da variante anula só as referências, preservando o snapshot.
- **Justificativa**: FR-014 ("garantido também no banco") sem impedir operações do Catalog nem reescrever o pedido; PG 17 suporta lista de colunas.

## D8 — Plan: número do pedido por contador por loja
- **Escolha**: `sales_order_counters` com `INSERT … ON CONFLICT DO UPDATE … RETURNING` na transação; serializa checkouts da mesma loja pelo tempo da transação curta.
- **Justificativa**: simples e correto; volume do MVP não justifica alternativa.

## D9 — Plan: altura salva no perfil = a do primeiro item que exige altura
- **Contexto**: o clarify decidiu salvar a altura no perfil, mas um pedido pode ter alturas diferentes por item.
- **Escolha**: grava a altura do primeiro item (ordem do carrinho) cujo produto exige altura; `PUT /account/profile` aceita `height_cm` opcional (ausente mantém, `null` remove); API Admin do CRM não expõe a altura; anonimização apaga.
- **Justificativa**: regra determinística e simples; minimização no Admin até haver decisão de produto.

## D10 — Plan: `requires_height` ausente no `PUT` de produto vale `true`
- **Contexto**: o `PUT` de produto é substituição completa (campos ausentes ficam no padrão).
- **Escolha**: ausente = `true` (padrão do clarify).
- **Justificativa**: coerente com a semântica de substituição; erro no sentido seguro (pede altura a mais, não a menos).

## D11 — Plan: cancelamento pelo consumidor devolve o uso do cupom; expiração também
- **Escolha**: `promotions_coupon_redemptions.released_at`; contagens e `redemption_count` ignoram devolvidos; a chave do resgate não é reaproveitada.
- **Justificativa**: assumption da spec e clarify (expiração devolve o uso); altera o ADR-032, registrado no ADR-034.

## D12 — Plan: convidado sem conta não acessa lista de pedidos
- **Escolha**: só o detalhe e o cancelamento por `X-Order-Token`; pedidos de convidado não são ligados a uma conta criada depois.
- **Justificativa**: evita vínculo por e-mail não verificado (ADR-031).

## D13 — Implement: a vitrine pública não desconta reservas

- **Fase**: implement. **Contexto**: a FR-022 manda o carrinho e a cotação descontarem reservas ativas; o `purchase_state` da vitrine pública (`VariantAvailabilityReader`) não é citado.
- **Opções**: (a) descontar também na vitrine; (b) manter a vitrine como está e registrar a lacuna.
- **Escolha**: (b). **Justificativa**: não sair do escopo; o checkout reserva com travamento e impede venda acima do saldo. Registrado no ADR-034.

## D14 — Implement: colunas e campos internos de `Sales` usam `delivery_*`

- **Fase**: implement. **Contexto**: o teste arquitetural existente proíbe `shipping_` nas fontes de `sales`; o data-model nomeava colunas `shipping_*`.
- **Opções**: (a) enfraquecer o teste; (b) renomear colunas e campos de `Sales` para `delivery_*`.
- **Escolha**: (b). **Justificativa**: o teste não pode ser enfraquecido. O contrato HTTP continua `shipping*` (mapeado na apresentação).

## D15 — Implement: resgate com desconto diferente do precificado

- **Fase**: implement. **Contexto**: os termos do cupom podem mudar entre o recálculo e o resgate dentro da transação.
- **Opções**: (a) gravar o desconto novo; (b) `coupon_not_applicable`; (c) `cart_changed`.
- **Escolha**: (c). **Justificativa**: nada é gravado com total diferente do apresentado; o cliente relê o carrinho.

## D16 — Implement: falha no checkout relê a chave de idempotência

- **Fase**: implement. **Contexto**: uma repetição concorrente da mesma chave pode consumir o carrinho antes da perdedora, que veria `404` ou outra recusa.
- **Escolha**: em qualquer falha de preparação ou gravação, reler o pedido pela chave e aplicar a regra de repetição. **Justificativa**: cumpre "mesma chave, um pedido" sem lock adicional.

## D17 — Implement: opções do item em JSONB montadas pelo SQL

- **Fase**: implement. **Contexto**: `serde_json` é só dependência de teste e não se adicionam dependências.
- **Escolha**: gravar com `jsonb_agg` sobre `unnest` e ler com `jsonb_array_elements`.

## D18 — Implement: adapter de endereços usa as portas do Consumers

- **Fase**: implement. **Contexto**: a T021 cita `ConsumersService`, que exige um principal de sessão que o checkout não repassa.
- **Escolha**: `ConsumerCheckoutAddressBook` sobre `ConsumerAccountRepository` e `CustomerProfilePort`, sempre pelo cliente e conta autenticados.

## D19 — Implement: a listagem grava as expirações da página

- **Fase**: implement. **Contexto**: a listagem precisa apresentar vencidos como `expired`.
- **Escolha**: materializar os vencidos da página (≤ 100 transações curtas) e reler. **Justificativa**: mesmo caminho da leitura individual.

## D20 — Implement: desempate da listagem

- **Fase**: implement. **Contexto**: `created_at` tem precisão de segundo (relógio injetado).
- **Escolha**: manter o contrato (`created_at DESC, id DESC`); o teste não supõe ordem de criação dentro do mesmo segundo.
