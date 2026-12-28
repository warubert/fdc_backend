# Research — Carrinho, promoções e cupons (Parte 2, Ciclo 5)

Cada item: Decisão, Justificativa, Alternativas.

## R1 — Contexto dono do carrinho

- **Decisão**: novo contexto `sales` (`src/sales.rs`, `src/sales/application.rs`, `src/sales/infrastructure.rs`), dono de `sales_carts` e `sales_cart_items`. Os cálculos puros (linhas, subtotal, distribuição do desconto, prontidão) ficam no domínio `src/sales.rs`.
- **Justificativa**: arquitetura §5.15 atribui carrinho, checkout e pedidos a Sales; o Ciclo 7 continuará no mesmo contexto.
- **Alternativas**: colocar o carrinho no `storefront` (mistura publicação com compra) ou no `consumers` (carrinho de convidado não tem conta).

## R2 — Identificador do carrinho e transporte

- **Decisão**: cada carrinho tem um token opaco de 256 bits (`credentials::random_token_hex`, 64 hex minúsculos), guardado só como SHA-256 (`credentials::token_hash`), único globalmente. O convidado envia o token no cabeçalho `X-Cart-Token`; o consumidor autenticado usa `Authorization: Bearer <sessão>` (ADR-031) e acessa o carrinho da conta sem token. O token nunca aparece em URL, log ou erro; só é devolvido na criação do carrinho de convidado. O ID interno (UUID) nunca é exposto.
- **Regra de precedência**: se a requisição traz `Authorization`, ela é autenticada como consumidor e `X-Cart-Token` é ignorado (exceto na rota de junção, que usa os dois). `Authorization` inválido → `401` (não cai para convidado).
- **Justificativa**: token em path vazaria em logs de acesso e caches; hash protege contra vazamento da base; cabeçalho próprio separa o token de carrinho da credencial de sessão.
- **Alternativas**: UUID v4 como identificador (122 bits, guardado em claro); token na URL; cookie (o ADR-031 rejeitou cookie para lojas com domínio próprio).

## R3 — Expiração

- **Decisão**: `expires_at = última atividade + 30 dias`, renovado em toda operação bem-sucedida (leitura ou escrita) com uma atualização simples. Carrinho com `expires_at <= now()` é tratado como inexistente (`404`); a busca filtra por `expires_at > now()`. Criar carrinho da conta quando o existente expirou: o expirado é apagado e outro é criado na mesma transação. Sem limpeza periódica neste ciclo.
- **Justificativa**: simplicidade e coerência com a sessão de 30 dias do ADR-031.
- **Alternativas**: expiração absoluta; job de limpeza (fora de escopo, registrado como lacuna).

## R4 — Leitura de variante comprável (Sales ← Storefront/Catalog)

- **Decisão**: porta `PurchasableVariantReader` em `sales::application`, com `purchasable_variants(tenant_id, &[(product_id, variant_id)]) -> HashMap<variant_id, PurchasableVariant>` (`product_id`, `product_name`, `product_slug`, `variant_name`, `sku`, `options`, `price: Decimal`). Implementada por `PgStorefrontRepository` em `src/storefront/infrastructure.rs` (como `VariantAvailabilityReader` é implementada pelo Inventory), que lê as publicações do Storefront e chama uma nova função do Catalog `public_variants_on_connection(conn, tenant_id, published_ids, pairs)` em `src/catalog/infrastructure.rs`, numa transação `REPEATABLE READ READ ONLY` (padrão `snapshot()` existente). Só retorna variantes `active` de produtos `active` e publicados, cujo `product_id` casa com o informado e com preço efetivo não nulo.
- **Justificativa**: mesma composição do ADR-030; Sales não lê tabela de Catalog nem de Storefront; o Catalog não conhece publicação.
- **Alternativas**: Sales consultar `catalog_variants` diretamente (viola fronteira); reutilizar `product_detail` por slug (N consultas por carrinho).

## R5 — Disponibilidade com quantidade (Sales ← Inventory)

- **Decisão**: porta `StockSufficiencyReader` em `sales::application` com `sufficient_variants(tenant_id, &[(variant_id, quantity)]) -> Result<HashSet<variant_id>, StockUnavailable>`; implementada por `PgInventoryRepository` com `SUM(quantity) >= requested` agrupado por variante (mesma tabela da porta do ADR-030). Timeout de 2 s no serviço; erro ou timeout → todas as linhas `unavailable` e o resumo marca `availability_degraded` (a resposta já é `no-store`). Adicionar acima do saldo é aceito (clarify).
- **Justificativa**: responde só sim/não por linha; não permite descobrir o saldo por mensagem de erro; a resposta da leitura muda só o estado da linha.
- **Alternativas**: reusar `purchasable_variants` (só saldo > 0, não reflete quantidade); devolver saldo (proibido).
- **Risco aceito**: o consumidor pode inferir o saldo variando a quantidade e lendo o estado (busca binária). Mitigação: máximo de 99 por linha e rate limit do P2-42; a checagem autoritativa é a reserva do Ciclo 7. Registrado no ADR.

## R6 — Avaliação de cupom (Sales ← Promotions)

- **Decisão**: porta `CouponEvaluator` em `sales::application`, implementada por `PromotionsService`/adapter em `src/promotions/application.rs` + `infrastructure.rs`: `evaluate(tenant_id, raw_code, customer_id: Option<Uuid>, subtotal: Decimal, now_unix) -> Result<CouponEvaluation, CouponEvaluatorError>`, onde `CouponEvaluation = Applicable { code, kind, value, discount_amount } | NotApplicable(reason)`. A regra pura fica no domínio Promotions: `Coupon::applicability(now_unix, redemptions_total, redemptions_by_customer, has_customer) -> Result<(), NotApplicableReason>` e `CouponDiscount::amount_for(subtotal) -> Decimal`.
- **Regras**: código normalizado com a mesma função do cadastro; formato inválido → `NotApplicable(InvalidCode)` sem consulta. Aplicável se `status = active`, `starts_at <= now` (quando houver), `now < expires_at` (quando houver), `usos < usage_limit` (quando houver) e, se `per_customer_limit` existe, `customer_id` presente e `usos do cliente < per_customer_limit`. A contagem na avaliação é leitura sem lock (informativa); a autoritativa é a do resgate (R8).
- **Prioridade (ADR-010)**: o consumidor informa um código e códigos são únicos por loja; não há seleção entre candidatos neste ciclo. A ordem do ADR-010 fica reservada para quando houver promoções automáticas; registrado no ADR-032.
- **Erro público**: `422 coupon_not_applicable` único; o motivo é registrado com `tracing::info!(reason = ...)` sem código nem cliente (clarify).
- **Alternativas**: Sales ler `promotions_coupons` (viola fronteira); devolver motivos (enumeração).

## R7 — Cálculo e arredondamento

- **Decisão**: dinheiro em `rust_decimal::Decimal`, BRL, duas casas.
  - Total da linha = `preço unitário × quantidade` (exato, duas casas).
  - Subtotal = Σ totais das linhas `purchasable`.
  - Percentual: `desconto = round_half_up(subtotal × p / 100, 2)` (`RoundingStrategy::MidpointAwayFromZero`), limitado ao subtotal.
  - Fixo: `desconto = min(valor, subtotal)`.
  - Total = subtotal − desconto (≥ 0).
  - Distribuição: em centavos, parcela base `floor(desconto × linha / subtotal)`; os centavos restantes vão, um a um, às linhas com maior resto fracionário; empate pela ordem de inclusão da linha (`added_at`, depois `variant_id`). Soma das parcelas = desconto exatamente. Linhas não compráveis recebem `0.00`.
  - Total da linha após desconto = total da linha − parcela.
- **Justificativa**: half-up é o arredondamento comercial esperado no Brasil; maior resto é determinístico e fecha exatamente.
- **Alternativas**: banker's rounding (surpreende em valores comerciais); jogar a diferença na última linha (menos justo, depende da ordem).

## R8 — Resgate concorrente-seguro e idempotente

- **Decisão**: tabela `promotions_coupon_redemptions` (Promotions). Operação `redeem_coupon_on_connection(conn, RedeemCoupon { tenant_id, code, customer_id, subtotal, idempotency_key, now_unix })` em `src/promotions/infrastructure.rs` (pública no crate para o checkout do Ciclo 7) e caso de uso `CouponRedemptionService::redeem` (porta `CouponRedemptionRepository`) com transação própria. Sequência na transação:
  1. Procura resgate com `(tenant_id, idempotency_key)`. Se existe: mesmos `coupon_code`, `customer_id` e `subtotal` → devolve o resgate original (`replayed = true`), sem nova contagem; diferente → `IdempotencyConflict`.
  2. `SELECT … FROM promotions_coupons WHERE tenant_id = $1 AND code = $2 FOR UPDATE` (serializa resgates do mesmo cupom).
  3. Conta usos (total e do cliente) e aplica `Coupon::applicability` (mesma regra de R6).
  4. Calcula `discount_amount` (R7) e insere o resgate. Conflito na unique de idempotência (corrida entre mesma chave) → refaz o passo 1 após rollback (uma nova tentativa) ou responde `IdempotencyConflict` se divergir.
- **Idempotência**: escopo `(tenant_id, idempotency_key)`; chave 1–128 caracteres `[A-Za-z0-9_-]`; resultado guardado = o próprio resgate (cupom, cliente, subtotal, desconto, instante). Repetição após arquivamento do cupom devolve o original (passo 1 vem antes do passo 2).
- **Justificativa**: `FOR UPDATE` na linha do cupom é a estratégia mais simples que impede ultrapassar limites globais e por cliente; unique de idempotência impede duplicidade mesmo em corrida.
- **Alternativas**: contador na linha do cupom com `UPDATE … WHERE used < limit` (não cobre limite por cliente sem outra tabela); `SERIALIZABLE` com retry (mais complexo); advisory lock (menos explícito).
- **Sem rota pública** (clarify). Testes de integração usam o serviço com o repositório PostgreSQL real.

## R9 — Contagem de usos no Admin

- **Decisão**: `GET` de cupom e listagem passam a incluir `redemption_count` (inteiro ≥ 0), campo aditivo no contrato `openapi-admin-promotions.yaml`. Leitura por subconsulta agregada por `(tenant_id, coupon_id)`.
- **Justificativa**: FR-031; aditivo não quebra clientes.
- **Alternativas**: rota nova só para usos (mais superfície sem necessidade).

## R10 — Concorrência no carrinho

- **Decisão**: toda mutação do carrinho abre transação curta e trava a linha do carrinho (`SELECT … FOR UPDATE`), depois aplica a mudança; a unicidade `(tenant_id, cart_id, variant_id)` garante uma linha por variante. Adicionar: `INSERT … ON CONFLICT DO UPDATE SET quantity = sales_cart_items.quantity + EXCLUDED.quantity` com verificação prévia de máximo por linha (99) e de linhas (50) sob o lock. Leituras de Catalog/Inventory/Promotions acontecem **fora** da transação de escrita (antes da validação do item; depois para montar o resumo).
- **Carrinho da conta**: índice único parcial `(tenant_id, consumer_account_id) WHERE consumer_account_id IS NOT NULL AND merged_into_cart_id IS NULL`; criar com `INSERT … ON CONFLICT DO NOTHING` + releitura, para que dois "obter carrinho" concorrentes resultem em um carrinho.

## R11 — Junção de carrinhos no login

- **Decisão**: `POST /cart/merge` com `Authorization` e `X-Cart-Token`. Numa transação: trava o carrinho de convidado (por hash, não expirado, sem conta) e o da conta (criado se não existir), em ordem determinística de ID para evitar deadlock. Sem carrinho da conta: o de convidado recebe `consumer_account_id` (vira o da conta). Com carrinho da conta: para cada linha do convidado em ordem de inclusão, soma na linha existente limitando a 99 (marca `capped`) ou insere se houver vaga até 50 linhas (senão marca `dropped`); se o convidado tinha cupom, ele substitui o da conta; o carrinho de convidado recebe `merged_into_cart_id` e `merged_at` e deixa de ser acessível. Repetir a junção com o mesmo token pela mesma conta devolve o carrinho da conta sem somar de novo (`200`, sem `merge` report); por outra conta, `404`.
- **Resposta**: o carrinho da conta + `merge: { "capped_variant_ids": [...], "dropped_variant_ids": [...] }`.
- **Justificativa**: escolha do clarify; idempotente por marcação em vez de apagar.

## R12 — Contrato HTTP e erros

- Rotas em `/api/v1/public/stores/{store_slug}/cart…` (ver `contracts/cart-api.md`). `Cache-Control: no-store` em todas. Corpo limitado a 16 KiB.
- Erros: `404 not_found` (loja, carrinho, linha), `401` (sessão inválida), `422 validation_error`, `422 item_not_purchasable`, `409 cart_line_limit_reached`, `422 coupon_not_applicable`, `503` se o banco falhar. Códigos refinados via `ApiError::refined`.
- Campos de preço/total no corpo: o DTO de entrada não os declara e o `serde` ignora campos desconhecidos (sem `deny_unknown_fields`), cumprindo FR-010 (teste explícito).
- Linhas `not_purchasable` mostram só `product_id`, `variant_id`, `quantity` e o estado (sem nome nem preço), para não expor dados de produto retirado; linhas `unavailable` mostram nome e preço mas não entram no subtotal.

### Repetição dos comandos (constituição IV, Parte 2 regra 6)

| Comando | Comportamento na repetição |
|---|---|
| `POST /cart` convidado | não idempotente: cria outro carrinho; o anterior continua válido até expirar |
| `POST /cart` consumidor | idempotente: devolve o carrinho ativo da conta (`200`) |
| `POST /cart/items` | aditivo, não idempotente: soma de novo; repetição segura = `PUT /cart/items/{variant_id}` |
| `PUT /cart/items/{variant_id}` | idempotente (quantidade absoluta) |
| `DELETE /cart/items/{variant_id}` | segunda chamada `404`, sem efeito |
| `PUT /cart/coupon` mesmo código | idempotente |
| `DELETE /cart/coupon` | idempotente (`200` mesmo sem cupom) |
| `POST /cart/merge` | idempotente para a mesma conta (R11) |

Nenhum comando do carrinho consome recurso escasso (estoque ou uso de cupom), por isso não há chave de idempotência neste ciclo; o resgate de cupom, que consome, exige chave (R8).

## R13 — Anonimização e privacidade

- `sales_carts.consumer_account_id` tem FK composta para `consumer_accounts (tenant_id, id) ON DELETE CASCADE`: a anonimização do ADR-031, que apaga a conta, apaga o carrinho dela. `promotions_coupon_redemptions.customer_id` tem FK composta para `customers (tenant_id, id)`; a anonimização preserva a linha do cliente, então o histórico de uso permanece sem dado pessoal adicional.
- Token do carrinho, `Authorization` e códigos de cupom digitados não vão para logs.

## R14 — Testes

- Domínio (`tests/unit/sales.rs`, `tests/unit/promotions.rs`): cálculo, arredondamento, distribuição (propriedade soma = total), prontidão, aplicabilidade de cupom (fronteiras de vigência, limites, exige conta), normalização.
- Aplicação (`tests/unit/sales/application.rs`, `tests/unit/promotions/application.rs`): fakes das portas; recálculo ignora preço do cliente; falha de disponibilidade; cupom não aplicável não muda carrinho; junção.
- Integração (`tests/integration/cart_api.rs`, novo alvo; `tests/integration/promotions_notifications_api.rs` para `redemption_count`; `tests/integration/coupon_redemption.rs`, novo alvo): HTTP + PostgreSQL, isolamento entre lojas, mudança de preço/estoque/publicação, concorrência de adição e de resgate (≥ 20 tarefas), idempotência, junção concorrente, migrations e arquitetura.
