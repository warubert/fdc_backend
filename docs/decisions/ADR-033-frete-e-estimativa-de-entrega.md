# ADR-033: Frete e estimativa de entrega por regras da loja

## Status

Accepted em 28/12/2026 (Parte 2, Ciclo 6; P2-26 a P2-30).

Complementado pelo [ADR-036](ADR-036-protecao-da-loja-publica-e-saida-da-parte-2.md): cotações vencidas há mais de 7 dias são apagadas.

Alterado pelo [ADR-038](ADR-038-topo-aviso-e-frete-gratis-na-loja.md): a cotação pública passa a
informar quanto falta para o frete grátis de cada modalidade.

Alterado pelo [ADR-039](ADR-039-frete-pelo-superfrete-com-tabela-de-reserva.md): a loja pode cotar
pelo SuperFrete; a tabela por região passa a ser a reserva e `region_name` pode ser nulo.

## Contexto

A loja precisa informar quanto custa e quando chega uma entrega antes do checkout
(Ciclo 7), usando regras próprias. Não há transportadora nem serviço de consulta de
CEP (Parte 3 ou futura) e o catálogo não tem peso nem dimensões (ADR-027). O
carrinho recalcula preço, disponibilidade e cupom no servidor (ADR-032), a loja tem
um fuso brasileiro configurado (ADR-028) e o consumidor tem endereços salvos
(ADR-031).

## Decisões

### Contexto e fronteiras

- Novo contexto `shipping`, dono de `shipping_settings`, `shipping_regions`,
  `shipping_methods`, `shipping_quotes` e `shipping_quote_options`.
- Lê o carrinho (Sales), o fuso (Storefront) e o CEP de um endereço salvo
  (Consumers) somente por portas; Sales não conhece Shipping.

### Região, faixa e precedência

- A unidade de região é uma faixa fechada de CEP de 8 dígitos (início ≤ fim), com
  nome único na loja; até 200 regiões.
- Faixas sobrepostas, mesmo por um único CEP de borda, recusam a gravação inteira
  (`422 shipping_regions_overlap`; os nomes das regiões vão só para o log). Um CEP
  pertence a no máximo uma região: não existe regra de precedência.
- CEP fora de todas as faixas, ou loja sem regras: `422 shipping_not_available`,
  sem revelar as faixas atendidas.

### Modalidades, tarifa e frete grátis

- Cada região tem de 1 a 5 modalidades com nome único, tarifa fixa em BRL com duas
  casas, subtotal mínimo opcional para frete grátis e trânsito mínimo e máximo (0 a
  60 dias).
- O frete é zero quando o subtotal dos itens compráveis **após o cupom** é maior ou
  igual ao mínimo da modalidade.
- O `code` da modalidade é a posição dela na região, estável dentro da cotação. Na
  recotação a modalidade escolhida é reencontrada pelo nome.

### Configuração

- `PUT` substitui tudo numa transação que trava a linha de `shipping_settings`;
  gravações concorrentes não se misturam. A sobreposição é validada no domínio,
  sem a extensão `btree_gist`.
- Só mudança efetiva cria versão e audita (`shipping.settings.updated`). Versões
  antigas não são guardadas: a cotação carrega o próprio snapshot.
- Permissões `shipping.read` e `shipping.manage`: Owner e Administrator têm ambas,
  Auditor só a leitura.

### Prazo, fuso e estimativa

- Dias corridos. Janela = preparo da loja (0 a 30) + trânsito da modalidade,
  contada a partir do dia seguinte à emissão no fuso da loja; prazo total zero
  resulta no dia seguinte. Não há horário de corte nem calendário de feriados.
- O fuso é o da loja, por offset fixo dos 16 fusos brasileiros aceitos (fuso
  desconhecido usa `America/Sao_Paulo`). Premissa: o Brasil não tem horário de
  verão desde 2019 (Decreto 9.772/2019). Se ele voltar, a tabela de offsets precisa
  ser revisada.
- A janela é **estimativa, não garantia**: nenhum SLA é prometido e toda resposta
  traz `estimate_only: true`.

### Cotação, snapshot e revalidação

- `POST /api/v1/public/stores/{store_slug}/cart/shipping-quote`, com um CEP ou o ID
  de um endereço salvo do consumidor autenticado. Exige ao menos um item comprável
  (`422 cart_not_quotable`); disponibilidade não confirmada conta como não
  comprável.
- Cada chamada registra uma cotação imutável, válida por 30 minutos, com região,
  modalidades, CEP, versão das regras, fuso, subtotal após cupom e a impressão
  SHA-256 do conteúdo do carrinho (variantes, quantidades e cupom). Nada a
  reescreve.
- A operação interna de revalidação (sem rota) devolve a cotação original se ela
  vale e nada mudou; senão registra uma nova, com o motivo por prioridade
  (expirada, CEP, carrinho, regras) e se tarifa ou janela da modalidade mudaram, ou
  informa modalidade indisponível, CEP não atendido ou carrinho sem item. No
  instante da expiração a cotação já está expirada.

### Segurança, privacidade e abuso

- A loja vem do slug (público) ou da membership (Admin); o carrinho, da credencial
  do ADR-032. Cotação de outra loja ou carrinho é inexistente.
- A resposta pública não traz faixas, tarifa anterior ao frete grátis, versão,
  impressão do carrinho, custo ou estoque; usa `Cache-Control: no-store`.
- Cota própria `shipping_quote` no limitador por endereço (ADR-015/020), contra a
  varredura de CEPs.
- Logs levam só o prefixo de 5 dígitos do CEP; nunca token, bearer ou endereço.
- A cotação guarda só o CEP e a referência ao carrinho; é apagada com o carrinho e
  com a loja.

## Lacunas conhecidas

- Não há limpeza periódica de cotações expiradas (como a dos carrinhos, ADR-032).
- Sem feriados, horário de corte, peso, retirada em loja ou transportadora.
- Erros de validação do Admin não indicam o campo (formato do ADR-016).
- O snapshot no pedido é gravado pelo checkout (Ciclo 7).

## Alternativas rejeitadas

- Frete em Sales ou Storefront: mistura carrinho ou publicação com logística.
- `EXCLUDE USING gist` para sobreposição: exige extensão nova.
- `chrono-tz` ou `AT TIME ZONE`: dependência nova ou regra fora do domínio.
- Guardar cada versão das regras ou um JSON genérico: custo sem leitor.
- Precedência entre faixas sobrepostas: resultado menos previsível para o lojista.
