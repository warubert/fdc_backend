# Research — Ciclo 9

## R1. Onde aplicar os limites gerais
- **Decision**: estender o limitador existente (`src/presentation/rate_limit.rs`). Todo caminho sob `/api/v1/public/stores/` sem cota própria usa `store_read` (GET e HEAD) ou `store_write` (demais métodos), por endereço e somando todas as lojas. Caminho inexistente sob o prefixo também conta.
- **Rationale**: um só mecanismo, já atômico entre instâncias, com `503` em falha do banco (ADR-012, ADR-015). Classificar pelo prefixo faz uma rota nova nascer limitada.
- **Alternatives**: cache em memória por instância (quebra a cota compartilhada); lista de rotas (rota nova escaparia); cota por loja e endereço (permitiria multiplicar a cota varrendo lojas).
- **Custo**: uma gravação curta, sem flush durável, por leitura pública. Aceito no MVP; a borda pode absorver respostas com cache. Registrado no ADR.

## R2. Configuração
- **Decision**: `STORE_READ_RATE_LIMIT_PER_MINUTE` (padrão 600) e `STORE_WRITE_RATE_LIMIT_PER_MINUTE` (padrão 120), com a regra do ADR-020: inteiro de 1 a 100000, acima do padrão só em `APP_ENV=local`.
- **Rationale**: as suítes de integração partem de 127.0.0.1 e dividem a cota.

## R3. Desvios da cota
- `HEAD` executa o handler de `GET` no Axum: hoje o pedido com token de convidado lido por `HEAD` não consome `order_access`. **Decision**: `HEAD` é tratado como `GET`.
- O roteador compara o caminho sem decodificar segmentos fixos; `c%61rt` é `404`. Com o prefixo geral, essas grafias consomem a cota geral.
- Barra final e segmento vazio são `404` e consomem a cota geral.

## R4. Limite de pedidos abertos
- **Decision**: conferir dentro da transação do checkout, logo depois de `next_order_number_on_connection`. A linha do contador já serializa os checkouts da loja até o commit, então a contagem seguinte, em `READ COMMITTED`, enxerga os pedidos confirmados antes. Função `open_orders_on_connection` em Sales; o teto (5) e a decisão ficam em `sales/order.rs`. Recusa: `PlaceError::TooManyOpenOrders` → `409 open_order_limit_reached`.
- **Rationale**: nenhum lock novo; a expiração dos vencidos já roda antes; a recusa desfaz o número, a reserva e o cupom, e a chave não é gravada.
- **Repetição**: a busca pela chave vem antes; um checkout concluído continua respondendo o pedido original.
- **Comprador**: `lower(contact_email)` igual **ou** `consumer_account_id` igual.
- **Alternatives**: constraint (não expressa contagem); conferir fora da transação (corrida).

## R5. Disponibilidade na vitrine
- **Decision**: `purchasable_variants` recebe `now_unix` e desconta as reservas ativas com o mesmo predicado de `sufficient_variants`. O serviço do catálogo recebe o `Clock` já existente.
- **Rationale**: mudança restrita ao Inventory e à assinatura da porta. O cache curto da vitrine permanece, então a mudança aparece quando ele vence.

## R6. Limpeza de vencidos
- **Decision**: depois de gravar o registro novo, em comando próprio e fora da transação principal, apagar até 20 registros da mesma loja e do mesmo tipo, com `FOR UPDATE SKIP LOCKED`. Falha vira `warn` sem dados e não altera a resposta.
- **Carência**: carrinhos, sessões e tokens, 1 dia após vencer; cotações, 7 dias após vencer, porque o checkout ainda revalida cotação vencida (ADR-033/034).
- **Pontos de disparo**: criação de carrinho (convidado e conta), inserção de cotação, criação de sessão (login e registro) e de token de recuperação.
- **Segurança**: pedido não referencia carrinho nem cotação por FK; a repetição do checkout usa a chave gravada no pedido. Carrinho mesclado é apagado em cascata com o destino ou pelo próprio vencimento. O checkout segura o carrinho com `FOR UPDATE`, e `SKIP LOCKED` o pula.
- **Alternatives**: worker (rejeitado no ADR-034); comando manual (não escolhido no clarify).

## R7. Injeção de falhas
- **Decision**: alvo `order_consistency_api`, com banco dedicado criado e removido pelo teste. Nele, um gatilho de teste em cada tabela de negócio registra `(tabela, operação)` em `test_fault.writes` e lança erro quando a etapa é igual à de `test_fault.plan`. Uma execução bem-sucedida **descobre** as etapas gravadas; o teste repete a operação falhando em cada uma. Um gatilho de constraint adiado simula falha no commit.
- **Rationale**: a lista de etapas não fica desatualizada, e nenhum gancho de teste entra no código de produção. Um banco próprio evita que os gatilhos afetem suítes paralelas.
- **Comparação**: resumo do conteúdo de todas as tabelas de negócio antes e depois da falha.
- **Fora da matriz de falhas**: gravações independentes por desenho (contador do limitador, cotação revalidada, limpeza), testadas à parte.
- **Alternatives**: dublês de repositório (não provam a transação); derrubar o PostgreSQL (não determinístico).

## R8. Matriz de isolamento
- **Decision**: alvo `store_isolation_api`, dirigido por tabela: método, modelo do caminho, identidade, corpo válido e cenários. A completude compara a tabela com as rotas extraídas de `src/presentation/` por leitura do texto, como `architecture_boundaries` já faz.
- **Rationale**: sem dependência nova; rota sem linha na matriz falha.

## R9. Verificação dos contratos
- **Decision**: `scripts/validate-openapi.py` passa a conferir também: rotas do código × contratos (nos dois sentidos), exemplos válidos pelo schema em todos os contratos e presença de exemplos nos contratos da Parte 2. Testes em `tests/scripts/test_validate_openapi.py` com `unittest`, executados por uma etapa nova no job "OpenAPI contracts".
- **Rationale**: mesmo comando de gate; `openapi-schema-validator` já está fixado nas dependências.
- **Respostas binárias** (fotos): dispensadas de exemplo; só `application/json` conta.

## R10. CORS
- **Decision**: liberar `x-order-token`. Expor também os cabeçalhos de resposta que os contratos mandam o cliente ler; hoje só `Retry-After`.

## R11. Migrations
- **Decision**: migration `0045` só com índices. Testes: base vazia, 1..=36 com dados de catálogo, clientes, cupons e estoque → 37..=45, e reexecução do migrador sem mudança.
