# ADR-038: Topo, faixa de aviso e quanto falta para o frete grátis

## Status

Accepted em 29/12/2026 (depois da Parte 2, Ciclo 9). Complementa o
[ADR-028](ADR-028-conteudo-e-identidade-publica-da-vitrine.md) e o
[ADR-029](ADR-029-midia-e-leitura-publica-da-vitrine.md) (imagem do topo e faixa de aviso) e altera
o [ADR-033](ADR-033-frete-e-estimativa-de-entrega.md) (o que a cotação pública expõe).

## Contexto

O layout aprovado da loja tem uma imagem de fundo no cabeçalho de todas as páginas, uma faixa de
aviso e a informação de quanto falta para o frete grátis. Nenhum dos três vinha da API.

## Decisão

### Imagem do topo

- É um banner na posição nova `store_header`. Imagem, rascunho, publicação, agendamento, permissões
  e auditoria são os do banner, sem regra nova.
- A loja a lê em `GET …/banners?placement=store_header`, em qualquer página. A resposta tem no máximo
  um item: o primeiro vigente na ordem dos banners (`sort_order`, criação, ID). Sem nenhum, `200` com
  `items: []`. O cache para no próximo início ou fim de qualquer banner dessa posição.
- `GET …/banners` sem filtro continua só com as posições da homepage: um cliente anterior não recebe
  a posição nova.
- `store_header` não vale em seção `hero_banners`: o domínio responde `422` e o banco recusa.
- `title` é obrigatório, como em todo banner, e serve de texto alternativo. A loja decide se usa
  `subtitle` e `target_url`.
- A posição de um banner não tem rascunho (ADR-028): trocar a de um banner publicado vale na hora.

### Faixa de aviso

- `announcement`, nas informações da loja: `text`, puro, de uma linha e até 120 caracteres, e
  `target_url` opcional, com a regra de destino dos banners. Texto em branco equivale a não ter
  faixa; destino sem texto responde `422`.
- Segue o rascunho e a publicação das informações da loja, sem agendamento próprio. Publicar a faixa
  publica também o que mais estiver no rascunho.
- O texto é livre: a API não confere se o valor citado é o das regras de frete.

### Quanto falta para o frete grátis

- Cada opção da cotação pública traz `free_shipping_remaining` (`Money` ou `null`): o mínimo da
  modalidade menos o subtotal dos itens compráveis após o cupom, a mesma base do cálculo do frete.
- É `null` quando a modalidade não tem mínimo ou o frete já saiu grátis. Quando existe, é maior que
  zero.
- A regra não muda: grátis quando o subtotal é maior ou igual ao mínimo. Para "mais de R$ 400,00", o
  mínimo é `400.01`.
- O valor sai do snapshot da cotação, sem coluna nova. **Somado ao subtotal, revela o mínimo da
  modalidade**, que o ADR-033 não expunha; é intencional, porque a loja anuncia a regra. Tarifa
  anterior ao frete grátis, faixas de CEP e versão das regras continuam fora da resposta.

## Consequências

- **Painel, posição nova:** o painel atual recusa posição desconhecida ao ler banners. Criado o
  primeiro `store_header`, a lista de banners sem filtro deixa de abrir nele. Atualize o painel antes.
- **Painel, faixa:** o `PUT` substitui as informações inteiras. Um painel que não envie `announcement`
  apaga a faixa do rascunho a cada gravação, e a loja a perde na publicação seguinte. O painel precisa
  reenviar o valor lido em `draft.announcement`, mesmo ao editar outro campo.
- Clientes que validam respostas com schema fechado precisam do contrato novo.
- O checkout não muda e não informa quanto falta.

## Alternativas consideradas

- Imagem do topo nas informações da loja, como o logo: não teria agendamento e perderia a imagem
  reserva pela ordem.
- Rota própria para o topo: outro contrato para o mesmo dado.
- Incluir `store_header` na lista sem filtro: quebraria clientes com a lista de posições fechada.
- Faixa como recurso próprio: evitaria a perda no `PUT`, mas criaria outro ciclo de rascunho e
  publicação para um texto; a razão social (ADR-037) já segue esta regra.
- Expor o mínimo da modalidade: a loja teria de fazer a conta e repetir a base de cálculo.

Contratos: [`openapi-public-storefront.yaml`](../openapi-public-storefront.yaml) e
[`openapi-admin-storefront.yaml`](../openapi-admin-storefront.yaml).
