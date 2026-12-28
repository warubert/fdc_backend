# Research: Frete e estimativa de entrega (Parte 2 — Ciclo 6)

Decisões técnicas que resolvem as incógnitas do plano. As decisões de produto vêm do clarify (spec §Clarifications).

## R1 — Contexto dono e fronteiras

- **Decision**: contexto novo `shipping` (`src/shipping.rs`, `application.rs`, `infrastructure.rs`), dono de `shipping_*`. Lê o carrinho por porta `CartQuoteSource` (implementada por adapter sobre `sales::application::CartService`), o fuso por `StoreTimezoneReader` (implementada por `PgStorefrontRepository`, dono da configuração da loja) e o CEP do endereço salvo por `ConsumerPostalCodeReader` (adapter sobre o serviço de aplicação de Consumers, que já resolve sessão e endereço do próprio consumidor).
- **Rationale**: arquitetura §5.18 define Shipping como contexto de cotação/expedição; o Ciclo 8 (expedição) e a Parte 3 (transportadora) estendem o mesmo contexto. Sales não deve conhecer frete além do que o checkout pedir no Ciclo 7.
- **Alternatives**: colocar frete em Sales (mistura carrinho e logística, contraria §5.15 "separar pedido, pagamento e expedição"); em Storefront (regras de entrega não são publicação).

## R2 — Modelo das regras e versionamento

- **Decision**: `shipping_settings` (uma linha por loja: `version`, `preparation_days`, auditoria) + `shipping_regions` + `shipping_methods`, substituídos por inteiro a cada `PUT`. Versões antigas não são mantidas: a cotação guarda snapshot completo, então "mudança não altera cotações antigas" é garantido pelo snapshot, e `version` só detecta mudança na revalidação.
- **Rationale**: menor modelo que satisfaz P2-27/P2-29; evita tabelas de histórico que ninguém lê.
- **Alternatives**: manter cada versão (custo sem leitor); JSON da configuração (contraria a regra de não usar JSON genérico para conceitos centrais).

## R3 — Fuso e datas sem dependência nova

- **Decision**: o domínio mapeia os 16 fusos aceitos pela loja (`storefront::BRAZILIAN_TIMEZONES`) para offsets fixos: `America/Noronha` −120 min; `Belem`, `Fortaleza`, `Recife`, `Araguaina`, `Maceio`, `Bahia`, `Sao_Paulo`, `Santarem` −180; `Campo_Grande`, `Cuiaba`, `Porto_Velho`, `Boa_Vista`, `Manaus` −240; `Eirunepe`, `Rio_Branco` −300. Fuso desconhecido usa `America/Sao_Paulo` (padrão da loja). Data local = `floor((now_unix + offset·60) / 86400)` dias desde 1970-01-01, convertida para `AAAA-MM-DD` pelo algoritmo civil de Howard Hinnant (puro, testado com virada de mês, ano e bissexto). Um teste garante que todo fuso de `BRAZILIAN_TIMEZONES` tem offset.
- **Rationale**: o Brasil aboliu o horário de verão em 2019 (Decreto 9.772/2019); offsets fixos são exatos hoje e não exigem `chrono-tz`/tzdata. O ADR registra que a reintrodução do horário de verão exige revisar a tabela.
- **Alternatives**: `chrono` + `chrono-tz` (dependência nova sem necessidade); `AT TIME ZONE` no PostgreSQL (tira regra do domínio e dificulta teste puro).

## R4 — Contagem da janela

- **Decision**: dias corridos. `min_days = preparo + trânsito_mín`, `max_days = preparo + trânsito_máx`. Com `D` = data local da emissão: `earliest_date = D + max(1, min_days)`, `latest_date = D + max(1, max_days)`. Assim a contagem começa no dia seguinte e prazo total zero resulta no dia seguinte.
- **Rationale**: clarify (dias corridos a partir do dia seguinte); sem horário de corte nem feriados (fora do escopo, registrado no ADR).

## R5 — Sobreposição de faixas

- **Decision**: validação no domínio: ordenar regiões por CEP inicial e recusar se `start[i] <= end[i-1]`; o erro de domínio carrega os nomes das duas regiões, que vão só para o log (a resposta HTTP usa mensagem estática, ADR-016). A gravação é serializada pelo `FOR UPDATE` em `shipping_settings`, então duas gravações não se misturam. Sem `EXCLUDE USING gist` (exigiria a extensão `btree_gist`, não usada no projeto).
- **Rationale**: o conjunto é sempre substituído por inteiro numa transação travada; a validação vê o conjunto final. CHECKs de formato e `start <= end` ficam no banco.

## R6 — Frete grátis

- **Decision**: `fee = 0.00` e `free_shipping_applied = true` quando `free_shipping_min_subtotal` existe e `subtotal_after_discount >= free_shipping_min_subtotal`; senão `fee = configured_fee`. `subtotal_after_discount` é o `total` do resumo do carrinho (subtotal das linhas `purchasable` menos o desconto do cupom, ADR-032), em BRL com duas casas.

## R7 — Identificação, validade e imutabilidade da cotação

- **Decision**: ID UUID v4 (aleatório, opaco), sempre buscado com `tenant_id` e `cart_id`; validade fixa de 30 min (`expires_at = issued_at + 1800 s`); expirada quando `now >= expires_at`. O repositório só insere e lê cotações (nenhum `UPDATE`); um teste de arquitetura procura `UPDATE shipping_quote`. Cotação não é idempotente: repetir cria outra cotação, ambas válidas; é barata e limitada pela cota de rate limit.
- **Code das modalidades**: posição 1..5 da modalidade na região, como texto (`"1"`…); na recotação a modalidade escolhida é reencontrada pelo **nome** (comparação exata após trim), pois as regras são substituídas por inteiro e os IDs internos não sobrevivem.

## R8 — Impressão digital do carrinho

- **Decision**: `sales::cart_fingerprint_input(lines, coupon_code)` (domínio, puro) produz o texto canônico `variant_id:quantity` ordenado por `variant_id`, mais `|coupon:<código normalizado ou vazio>`, e a aplicação de Sales aplica SHA-256 (via `credentials::token_hash`, já usado para tokens) — 32 bytes. A revalidação compara impressão **e** subtotal após cupom (preço pode mudar sem o carrinho mudar).

## R9 — Destino por endereço salvo

- **Decision**: corpo com exatamente um de `postal_code` ou `address_id`. `address_id` exige `Authorization` (sem ela `401`); o adapter autentica a mesma sessão e lê o endereço do próprio consumidor (`404` para alheio/inexistente). O CEP do endereço já é validado como 8 dígitos (ADR-031).

## R10 — Rate limit e logs

- **Decision**: cota `shipping_quote` em `cart_operation` (`POST …/cart/shipping-quote`), mesmo limitador por endereço (`AUTH_RATE_LIMIT_PER_MINUTE`). Logs de cotação: tenant, resultado e CEP truncado aos 5 primeiros dígitos (prefixo de região, não identifica endereço).

## R11 — Permissões

- **Decision**: `shipping.read` e `shipping.manage`. Owner e Administrator recebem ambas; Auditor recebe `shipping.read`. Os demais papéis não recebem (o plano não cita gestor de entrega). Rotas: `GET`/`PUT /api/v1/admin/shipping/settings`.

## R12 — Limpeza e privacidade

- **Decision**: `shipping_quotes.cart_id` com FK composta para `sales_carts (tenant_id, id)` `ON DELETE CASCADE` (a anonimização apaga o carrinho e, com ele, as cotações); cotação não guarda dado pessoal além do CEP. FK de tenant `ON DELETE CASCADE`. Sem limpeza periódica de cotações expiradas (lacuna registrada, como a dos carrinhos no ADR-032).
- **Nota**: `sales_carts` já tem `UNIQUE (tenant_id, id)` (migration 0041), suficiente para a FK composta.
