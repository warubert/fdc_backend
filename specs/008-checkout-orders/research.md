# Research — Checkout e pedidos sem pagamento integrado (Ciclo 7)

Cada item: decisão, justificativa e alternativas. As decisões tomadas sem o usuário estão também em [decisoes-autonomas.md](decisoes-autonomas.md).

## R1 — Dono do pedido e onde mora o checkout

- **Decisão**: o contexto `sales` (arquitetura §5.15) é dono de `sales_orders`, `sales_order_items` e `sales_order_counters`. O domínio puro do pedido (estados, transições, expiração efetiva, totais, snapshot, altura, impressão da requisição) fica em `src/sales/order.rs`; os casos de uso (`CheckoutService`: checkout, listagem, detalhe, cancelamento, materialização da expiração) e suas portas ficam em `src/sales/checkout.rs`; a persistência própria em `src/sales/infrastructure.rs` (funções `*_on_connection` e leituras).
- **Justificativa**: ADR-032 já criou `sales` para carrinho e checkout; a arquitetura separa pedido, pagamento e expedição, e pagamento continua fora.
- **Alternativas**: contexto novo `orders` (fragmenta Sales sem ganho); checkout no `storefront` (mistura publicação com venda).

## R2 — Transação única entre contextos (pedido + reserva + cupom + carrinho + altura no perfil)

- **Decisão**: porta `OrderTransactions` em `sales::application` (Unit of Work específico do pedido, sem expor `sqlx::Transaction`), implementada por `PgOrderTransactions` em um módulo de composição novo `src/order_transactions.rs`. Esse adapter abre a transação e chama, na ordem, funções de conexão de cada dono: `sales::infrastructure::*_on_connection` (carrinho, contador, pedido, itens), `inventory::infrastructure::reserve_variants_on_connection` / `release_reservations_on_connection`, `promotions::infrastructure::redeem_on_connection` / `release_redemption_on_connection` e `customers::infrastructure::set_height_on_connection`. O módulo não contém SQL próprio (teste de arquitetura).
- **Justificativa**: FR-020 exige atomicidade; o padrão `*_on_connection` já existe (registro do consumidor cria o cliente do CRM na mesma transação, ADR-031). O teste `sales_reaches_other_contexts_only_through_ports` proíbe `sales` de importar `inventory::infrastructure`/`promotions::infrastructure`; o adapter de composição respeita a regra: cada SQL continua no módulo do dono e Sales só conhece a porta.
- **Alternativas**: saga com compensação (mais estados, janela de inconsistência, viola FR-020); adapter dentro de `sales/infrastructure.rs` (viola o teste de arquitetura); `GenericUnitOfWork` (abstração genérica proibida pelo AGENTS.md).

## R3 — Reserva de estoque e disponibilidade

- **Decisão**: tabela `inventory_stock_reservations` (Inventory): `id`, `tenant_id`, `variant_id` (FK composta para `catalog_variants`), `reference_type = 'sales_order'`, `reference_id` (UUID do pedido, sem FK para não acoplar Inventory a Sales), `quantity` (1..99), `expires_at`, `released_at`, `release_reason` (`cancelled`, `expired`), `created_at`. Reserva **ativa** = `released_at IS NULL AND expires_at > now()`. Disponível = Σ saldo físico da variante − Σ reservas ativas, com piso zero.
- **Concorrência**: dentro da transação do checkout, `SELECT … FROM inventory_stock_balances WHERE tenant_id = $1 AND variant_id = ANY($2) ORDER BY variant_id, location_id FOR UPDATE` (ordem determinística evita deadlock), depois soma as reservas ativas das mesmas variantes e confere cada item; qualquer falta → nenhuma inserção e erro com as variantes faltantes (só para log). Variante sem linha de saldo tem disponível zero.
- **Suficiência do carrinho/cotação** (`StockSufficiencyReader`): passa a subtrair as reservas ativas (FR-022).
- **Ajuste administrativo abaixo do reservado**: aceito; o disponível fica zero; reservas mantidas (assumption da spec). `set_variant_stock` e movimentos manuais não mudam.
- **Justificativa**: §5.8 (reserva não é baixa física; disponibilidade = saldo − reservas), FR-004/FR-021; o lock nas linhas de saldo é o mesmo ponto de serialização dos ajustes.
- **Alternativas**: coluna `reserved` no saldo (perde rastreabilidade por pedido, exige atualizar na expiração); movimento `outbound` na reserva (viola "reserva não é baixa física"); `SERIALIZABLE` (retries em toda a transação).

## R4 — Expiração de 72 horas sem rotina externa

- **Decisão**: `sales_orders.expires_at = created_at + 72h` e reserva com o mesmo `expires_at`. Efeito imediato e lazy:
  - disponibilidade ignora reservas com `expires_at <= now()` (exato no instante);
  - leitura do pedido apresenta `awaiting_payment` com `expires_at <= now` como `expired`/pagamento `cancelled` (domínio: `Order::effective_status(now)`);
  - **materialização** idempotente (`UPDATE … WHERE status = 'awaiting_payment' AND expires_at <= now` + liberar reservas + devolver o uso do cupom, numa transação via `OrderTransactions::expire_due`): (a) do próprio pedido ao ser lido ou cancelado; (b) dos pedidos vencidos da loja, em lote de até 100, no início da transação do checkout, antes do resgate do cupom — assim o limite do cupom já não conta usos de pedidos vencidos quando importa.
- O instante de referência vem sempre do `Clock` da aplicação e é passado como parâmetro às consultas (disponibilidade, materialização, cancelamento, leitura), nunca `now()` do banco nessas comparações, para que os testes avancem o relógio 72 horas (SC-008).
- **Justificativa**: FR-005a pede efeito no instante e gravação única; o projeto não tem worker/outbox ainda (Ciclo 8, P2-39), e introduzir um agendador está fora do escopo. A avaliação de cupom no carrinho pode contar um uso de pedido vencido ainda não materializado — erro só no sentido conservador (nunca excede o limite).
- **Alternativas**: worker periódico (infra nova); `pg_cron` (extensão nova); não materializar (cupom ficaria preso para sempre).

## R5 — Idempotência do checkout

- **Decisão**: cabeçalho `Idempotency-Key` obrigatório (`^[A-Za-z0-9_-]{1,128}$`), escopo `(tenant_id, key)`, coluna `sales_orders.idempotency_key` com `UNIQUE (tenant_id, idempotency_key)` e `request_fingerprint BYTEA(32)` = SHA-256 do texto canônico da requisição (dono: hash do token do carrinho do convidado ou ID da conta; contato; endereço ou `address_id`; `quote_id`; `method_code`; alturas ordenadas por variante; `expected_total`). Fluxo: resolver loja → autenticar (se `Authorization`) → procurar pedido pela chave **antes** de resolver o carrinho (o carrinho é consumido). Encontrado: mesmo dono e mesma impressão → devolve o pedido (`200`, mesmo corpo do original, salvo a credencial do convidado — ver R6); dono ou impressão diferente → `409 idempotency_key_conflict`. Não encontrado → checkout completo; uma violação de unicidade na inserção (corrida com a mesma chave) relê e aplica a mesma regra.
- Falha sem gravação (indisponível, cupom, cotação, validação) não registra a chave: pode ser repetida.
- A chave do resgate do cupom é derivada: `order-<uuid do pedido sem hífens>` (formato do ADR-032).
- **Alternativas**: tabela separada de tentativas (mais um registro sem leitor além do pedido); impressão incluindo o carrinho (impossível depois do consumo).

## R6 — Credencial do pedido do convidado

- **Decisão**: token opaco de 256 bits (mesmo gerador de `src/credentials.rs`), hex de 64 caracteres, devolvido no `201` como `order_access_token`; banco guarda só `guest_access_token_hash` (SHA-256). Transporte: cabeçalho `X-Order-Token` (nunca URL). A repetição idempotente do convidado (que exige o mesmo `X-Cart-Token`, comparado pelo hash guardado em `guest_cart_token_hash`) **gera um novo token e substitui o hash** (rotação), para que a perda da primeira resposta seja recuperável; o token anterior deixa de valer. Consumidor autenticado não recebe token: acessa pela sessão.
- **Justificativa**: só o hash é guardado (FR-026), então o token original não pode ser devolvido de novo; quem repete tem o token do carrinho e a chave, ou seja, é o comprador.
- **Alternativas**: guardar o token cifrado (exige segredo/configuração nova); usar o próprio token do carrinho como credencial do pedido (mistura credenciais com ciclos de vida diferentes); vários tokens por pedido (tabela extra e limite arbitrário).

## R7 — Número do pedido

- **Decisão**: `sales_order_counters (tenant_id PK, last_number BIGINT)`; dentro da transação `INSERT … ON CONFLICT (tenant_id) DO UPDATE SET last_number = sales_order_counters.last_number + 1 RETURNING last_number`; `UNIQUE (tenant_id, number)`. Rollback do checkout desfaz o incremento (sem lacunas na prática, mas sem garantia documentada).
- **Alternativas**: sequência global (número não é por loja); `max(number)+1` (corrida).

## R8 — Revalidação do frete sem Sales conhecer Shipping

- **Decisão**: porta `CheckoutShipping` em `sales::application` (entrada: tenant, cart_id, impressão, subtotal após cupom, se há linha comprável, CEP do endereço do pedido, quote_id, method_code; saída: `Confirmed { quote_id, method_name, fee, earliest_date, latest_date, region_name? }` ou recusas `QuoteChanged`, `MethodUnavailable`, `NotAvailable`, `NotFound`, `NotQuotable`). Implementada em `src/shipping/infrastructure.rs` (`ShippingCheckoutAdapter`) chamando `ShippingQuoteService::revalidate`; `Requoted` sem mudança de tarifa e janela → `Confirmed` com a cotação nova; com mudança → `QuoteChanged`. A revalidação grava a nova cotação **antes** da transação do pedido (curta e sem rede). O pedido copia o snapshot do frete; não há FK para `shipping_quotes` (que são apagadas com o carrinho).
- **Justificativa**: o teste de arquitetura impõe que `sales` não contenha `shipping_`; Shipping já depende de `sales::application` (porta `CartQuoteSource`).
- **Alternativas**: Sales chamar `shipping::application` (viola o teste e o ADR-033).

## R9 — Erros do checkout no formato do ADR-016

- **Decisão**: erros com código e mensagem estáticos, sem detalhes dinâmicos: `422 cart_not_ready` (vazio, linha não comprável/indisponível ou disponibilidade degradada), `409 items_unavailable` (reserva falhou; o consumidor relê o carrinho, que mostra as linhas `unavailable`), `422 coupon_not_applicable` (existente), `409 shipping_quote_changed` (o consumidor recota), `422 shipping_method_unavailable`, `422 shipping_not_available` (existente), `404 not_found` (cotação/endereço/pedido), `409 checkout_total_changed` (o consumidor relê o carrinho e recota), `409 idempotency_key_conflict`, `409 cart_changed`, `409 order_not_cancellable`; chave de idempotência ausente ou malformada é `422 validation_error`. As variantes indisponíveis vão só para o log.
- **Justificativa**: precedente D12 do Ciclo 6; mudar o formato de erro global é mudança transversal fora do escopo. A spec é ajustada (FR-010/FR-011/FR-021).

## R10 — Altura

- **Decisão**: `catalog_products.requires_height BOOLEAN NOT NULL DEFAULT true` (produtos existentes ficam `true`); `ProductRequest.requires_height: Option<bool>` com ausente = `true` (substituição completa do produto, padrão do campo); exposto no Admin, no catálogo público (detalhe/listagem do produto) e nas linhas do carrinho (`PurchasableVariant.requires_height`). Checkout: `items: [{ variant_id, height_cm }]` opcional por linha; domínio `HeightCm` (50..=250, inteiro). `sales_order_items.height_cm SMALLINT NULL CHECK (height_cm BETWEEN 50 AND 250)` e `requires_height BOOLEAN` no snapshot com `CHECK (requires_height = (height_cm IS NOT NULL))`.
- Perfil: `customers.height_cm SMALLINT NULL CHECK (50..250)` (dono CRM). Checkout autenticado com alturas grava no perfil a altura do **primeiro item, na ordem do carrinho, que exige altura**, na mesma transação (via `customers::infrastructure::set_height_on_connection`). `GET /account` devolve `height_cm`; `PUT /account/profile` aceita `height_cm` opcional (ausente mantém; `null` remove; valor define). Anonimização zera. API Admin de clientes não expõe.
- **Alternativas**: salvar a média/última por item (ambíguo); exigir campo no `PUT` do perfil (quebra clientes existentes).

## R11 — Consumo do carrinho

- **Decisão**: `sales_carts.checked_out_at TIMESTAMPTZ NULL` e `checked_out_order_id UUID NULL` (preenchidos juntos); carrinho consumido é inexistente para todas as operações (como mesclado/expirado); índice único de carrinho ativo por conta passa a excluir consumidos (recriado na migration). Na transação: `SELECT … FOR UPDATE` do carrinho; se já consumido/mesclado/expirado → `404`; se o conteúdo (impressão do ADR-033: variantes, quantidades e cupom) difere do usado no recálculo → `409 cart_changed` (o consumidor relê o carrinho e tenta de novo). As cotações do carrinho permanecem até a remoção do carrinho.
- **Alternativas**: apagar o carrinho (apagaria as cotações e a prova da revalidação antes do commit; e quebraria a repetição pelo hash do token, que já está no pedido).

## R12 — Cancelamento e devolução do cupom

- **Decisão**: `POST /orders/{order_id}/cancel` (sem corpo). Domínio: `awaiting_payment` e não vencido → `cancelled` (pagamento `cancelled`), `cancel_reason = 'consumer_requested'`, `cancelled_at`. Transação via `OrderTransactions::cancel`: `UPDATE sales_orders … WHERE status = 'awaiting_payment' AND expires_at > now() RETURNING` (condicional, resolve a corrida com a expiração), liberar reservas do pedido (`release_reason = 'cancelled'`), `promotions_coupon_redemptions.released_at = now()` pela chave derivada. Já cancelado → devolve o pedido (idempotente, `200`); expirado → `409 order_not_cancellable`.
- Promotions: a contagem de usos (limite global e por cliente, e `redemption_count` do Admin) passa a ignorar usos com `released_at` preenchido; a idempotência do resgate continua pela chave (um uso devolvido não é reaproveitado pela mesma chave). Altera o ADR-032 (registrado no ADR novo).

## R13 — Contrato, limites e logs

- Rotas: `POST /api/v1/public/stores/{store_slug}/checkout`, `GET /…/orders` (bearer, `limit` 1..100 padrão 25, `offset`), `GET /…/orders/{order_id}` (bearer ou `X-Order-Token`), `POST /…/orders/{order_id}/cancel` (bearer ou `X-Order-Token`). Respostas `Cache-Control: no-store`. Corpo do checkout até 16 KiB.
- Limitador por endereço (ADR-015/020): cotas `checkout` (POST checkout) e `order_access` (GET detalhe e cancelamento com `X-Order-Token`, contra varredura de tokens).
- Logs: `order_id`, `number`, `tenant_id`, prefixo de CEP de 5 dígitos, motivo da recusa e IDs de variantes faltantes; nunca token, bearer, e-mail, telefone, nome ou endereço.

## R14 — Arredondamento e totais

- Preço unitário efetivo (duas casas, NUMERIC sem arredondamento na origem), `line_subtotal = unit_price × quantity` (exato, duas casas), desconto distribuído pelo maior resto em centavos (função existente `allocate_discount`), `line_total = line_subtotal − line_discount`, `subtotal = Σ line_subtotal`, `discount = Σ line_discount`, `shipping_fee` da modalidade revalidada (zero quando grátis), `total = subtotal − discount + shipping_fee`. Todas as colunas `NUMERIC(12,2)` com CHECKs de coerência (`discount <= subtotal`, `total = subtotal - discount + shipping_fee`).
