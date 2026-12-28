# Decisões autônomas — Parte 2, Ciclo 5 (carrinho, promoções e cupons)

Registro das decisões tomadas sem consulta ao usuário após o clarify (fase, contexto, opções, escolha, justificativa).

## D1 — Branch do ciclo (Fase 1)
- Contexto: AGENTS.md exige branch própria por ciclo, a partir de `origin/main` atualizado; o Ciclo 4 já estava integrado (PR #104).
- Opções: continuar na branch do Ciclo 4; criar nova branch.
- Escolha: `feat/parte-2-ciclo-5-carrinho-cupons` a partir de `origin/main` (aacc32e), sem upstream (para não apontar push para `main`).
- Justificativa: regra "Branch por ciclo" do AGENTS.md.

## D2 — Transporte do identificador do carrinho (Fase 4)
- Contexto: P2-21 pede identificador opaco; a spec não definia como trafega.
- Opções: UUID no path; token no path; token em cabeçalho; cookie.
- Escolha: token de 256 bits guardado como SHA-256, enviado em `X-Cart-Token`; consumidor autenticado usa só o Bearer; `Authorization` tem precedência e inválido dá `401`.
- Justificativa: não vaza em logs/URLs; coerente com ADR-031 (sem cookie).

## D3 — Expiração deslizante de 30 dias (Fase 4)
- Escolha: renovada em toda operação bem-sucedida; sem limpeza periódica (lacuna registrada no ADR-032).
- Justificativa: coerência com a sessão de 30 dias do ADR-031; menor mudança.

## D4 — Limites do carrinho (Fase 4)
- Escolha: 99 unidades por linha, 50 linhas; soma acima de 99 → `422`; 51ª linha → `409 cart_line_limit_reached`.
- Justificativa: limita carga e inferência de saldo; valores usuais de e-commerce.

## D5 — Linhas não compráveis sem dados do produto (Fase 4)
- Contexto: produto retirado/arquivado continua no carrinho.
- Opções: mostrar nome/preço antigos; mostrar só IDs e estado.
- Escolha: só `product_id`, `variant_id`, `quantity` e `not_purchasable`.
- Justificativa: rotas públicas não expõem dado de produto não publicado (Parte 2, regra 5).

## D6 — Arredondamento e distribuição do desconto (Fase 4)
- Escolha: half-up em duas casas para percentual; fixo limitado ao subtotal; distribuição por maior resto em centavos, desempate por ordem de inclusão.
- Justificativa: prática comercial brasileira; soma exata e determinística.

## D7 — Estratégia de concorrência do resgate (Fase 4)
- Opções: contador condicional; SERIALIZABLE com retry; advisory lock; `FOR UPDATE` na linha do cupom.
- Escolha: `FOR UPDATE` na linha do cupom + unique `(tenant_id, idempotency_key)`; idempotência compara código, cliente e subtotal.
- Justificativa: mais simples que cobre limite global e por cliente.

## D8 — Junção idempotente por marcação (Fase 4)
- Escolha: o carrinho de convidado recebe `merged_into_cart_id` em vez de ser apagado; repetir a junção pela mesma conta devolve o carrinho da conta sem somar de novo; excedente reportado em `capped_variant_ids`/`dropped_variant_ids`.
- Justificativa: FR-033 pede segurança sob repetição.

## D9 — Prioridade do ADR-010 (Fase 4)
- Escolha: não se aplica neste ciclo (um código informado, códigos únicos por loja); fica reservada para promoções automáticas; registrado no ADR-032.

## D10 — Contagem de usos no Admin (Fase 4)
- Escolha: campo aditivo `redemption_count` no esquema de cupom do Admin.
- Justificativa: FR-031 sem quebrar contrato.

## D11 — Inferência de saldo pela quantidade (Fase 4)
- Contexto: com "aceitar e marcar", variar a quantidade e ler o estado permite inferir o saldo.
- Escolha: aceitar o risco com teto de 99 por linha; rate limit no P2-42; registrado no ADR-032.

## D12 — Semântica de repetição dos comandos do carrinho (Fase 6, analyze rodada 1)
- Contexto: constituição IV e regra 6 da Parte 2 exigem idempotência definida para comandos repetíveis; a spec não definia.
- Opções: chave `Idempotency-Key` opcional em todos os comandos; documentar o comportamento de cada rota.
- Escolha: documentar (FR-037, research R12): adicionar é aditivo e não idempotente (repetição segura via `PUT` de quantidade absoluta); demais idempotentes ou com resposta definida; chave só no resgate, que consome recurso escasso.
- Justificativa: nenhum comando do carrinho consome estoque nem uso de cupom; menor mudança que cumpre a exigência de comportamento definido.

## D13 — GET do carrinho da conta não cria (Fase 6, analyze rodada 1)
- Contexto: US5-1 dizia "criado se não existir" e o contrato tinha `GET` → `404`.
- Escolha: `POST /cart` autenticado obtém ou cria; `GET` sem carrinho → `404`; spec ajustada.
- Justificativa: `GET` sem efeito colateral.

## Analyze — resumo
- Rodada 1: 10 itens (C0/H1/M5/L4) → corrigidos (D12, D13; testes de 413, log do token, cupom em carrinho vazio; CHECKs de `discount_type`/`discount_value`; textos).
- Rodada 2: 2 itens (C0/H0/M0/L2) → corrigidos (ordem FR-036/FR-037; variante inexistente no T012). Loop encerrado.
- LOW remanescente aceito: não há teste específico de que resgates sobrevivem à anonimização do cliente (a FK `RESTRICT` e a anonimização que preserva a linha do cliente garantem o comportamento; coberto indiretamente pelo teste de migration).

## D14 — FKs do registro de resgate (implement)
- Contexto: data-model previa `ON DELETE RESTRICT` nas FKs de cupom e cliente; com a cascata a partir de `tenants`, o `RESTRICT` (verificado de imediato) impede remover a loja.
- Opções: manter `RESTRICT`; `NO ACTION` com cascata por `tenant_id`; cascata também por cupom/cliente.
- Escolha: `tenant_id ... ON DELETE CASCADE` e FKs de cupom/cliente `NO ACTION` (verificadas ao fim do comando).
- Justificativa: continua impedindo apagar cupom ou cliente com resgate e preserva a remoção de tenant; coberto por teste de migration.

## D15 — Código de erro de validação (implement)
- Contexto: contrato e research citavam `validation_failed`; o código existente em toda a API é `validation_error`.
- Escolha: manter `validation_error` e corrigir contrato e research.
- Justificativa: não criar um segundo código para o mesmo erro.

## D16 — Detalhes internos diferentes do plano (implement)
- `CartLine` não tem `added_at`: a ordem de inclusão é a ordem da lista lida (`added_at, variant_id`).
- Resgate: em vez de rollback e nova tentativa, a transação relê a chave após o lock do cupom e usa `ON CONFLICT DO NOTHING` + releitura.
- `redemption_count` é lido em uma consulta agregada separada, em lote, e não em subconsulta.
- Junção: locks em ordem de ID e nova tentativa (até 5) quando o carrinho da conta muda entre a leitura e o lock; repetição só devolve o carrinho se o destino ainda for o ativo da conta, senão `404`.
- Justificativa: mesmo comportamento observável, menor mudança.

## D17 — Correções da revisão de código (pós-implement)
- Resposta após commit: comandos do carrinho já gravados devolvem resumo degradado (linhas `unavailable` sem preço ou cupom `not_applicable`, `availability_degraded = true`) em vez de `503`, para que repetir não some de novo nem perca o relatório da junção. `GET` continua podendo responder `503`. No Admin, a contagem de usos é lida antes de gravar o cupom.
- Rate limit: `POST /cart` e `PUT /cart/coupon` entram no limitador por IP existente (cotas `cart_create` e `cart_coupon`, `AUTH_RATE_LIMIT_PER_MINUTE`), antecipando parte do P2-42 para impedir criação em massa e teste de cupons por dicionário.
- `CartCredential` tem `Debug` manual que oculta o token e o bearer.
- Opções consideradas para o rate limit: só documentar a lacuna; limitar todas as rotas do carrinho; limitar só as duas rotas abusáveis. Escolhida a última, por reaproveitar o limitador sem afetar a navegação normal.

## Converge — resumo
- Converge rodada 1: 0 tarefas anexadas (Converged; todos os gates do CI e os testes `ignored` passando na mesma rodada).
