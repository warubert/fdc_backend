# ADR-039: Frete pelo SuperFrete, com a tabela por região de reserva

## Status

Accepted em 30/12/2026 (Parte 3, P3-34). Altera o
[ADR-033](ADR-033-frete-e-estimativa-de-entrega.md) (origem da tarifa e região na cotação) e o
[ADR-027](ADR-027-simplificacao-do-modelo.md) (o produto passa a ter peso e medidas).

O provedor e a reserva pela tabela foram aprovados pelo responsável pelo produto em 30/12/2026, que
também pediu a entrega antes dos Ciclos 1 a 6 da Parte 3. Ela não depende de pagamentos.

## Contexto

O frete é um valor fixo por faixa de CEP. As lojas querem o valor calculado pelo endereço. A API dos
Correios exige contrato a faturar, que as lojas não têm. O SuperFrete cota Correios, Jadlog, Loggi e
J&T, sem mensalidade, e tem OAuth para plataformas com várias lojas.

## Decisão

### Quando cada origem vale

- A loja escolhe: tabela por região (padrão) ou SuperFrete. Sem ligar, nada muda.
- Ligado, a cotação usa o SuperFrete e **cai para a tabela por região** quando ele não dá uma
  cotação utilizável: loja sem conexão, produto sem peso e medidas, tempo esgotado, erro, resposta
  inválida ou nenhuma modalidade. Se a tabela também não atende o CEP, a resposta continua
  `422 shipping_not_available`.
- As duas origens nunca se misturam na mesma cotação. O motivo da reserva vai para o log, sem CEP
  completo nem credencial.
- Com o SuperFrete, CEP fora das regiões da tabela também é atendido.

### Peso e medidas

- Ficam no **produto** (Catalog), valem para todas as variantes e são opcionais: peso em gramas (1 a
  30.000) e altura, largura e comprimento em cm (1 a 200). Ou os quatro, ou nenhum.
- O `PUT` do produto é substituição completa: `package` ausente apaga as medidas.
- O carrinho vai como lista de produtos; quem calcula a caixa é o SuperFrete. Basta um item sem
  medidas para a cotação inteira usar a tabela.
- As medidas são lidas na emissão; mudá-las não invalida cotação já emitida (30 minutos).

### Tarifa, prazo e frete grátis

- A tarifa é o campo `price`, lido como decimal exato, nunca como ponto flutuante. `discount` já
  está descontado dele, pelo que o sandbox mostra (ver "Validação no sandbox").
- Não se contrata valor declarado, aviso de recebimento nem mão própria.
- A documentação não diz se o prazo é em dias úteis. Por segurança, é tratado como tal: o máximo ganha
  2 dias a cada 5 (ou fração); o mínimo não muda. O preparo da loja soma como na tabela.
- Até 10 modalidades, da mais barata para a mais cara. Prazo acima de 60 dias é descartado.
- O frete grátis tem um mínimo próprio, opcional, que vale **só para a modalidade mais barata**. Os
  mínimos da tabela não valem para o SuperFrete, porque são de modalidades da tabela.

### Snapshot e checkout

- A cotação do SuperFrete é gravada como as outras, sem região: `region_name` passa a poder ser `null`.
- A configuração fica em `shipping_settings` e usa a mesma versão das regras; mudá-la faz o checkout
  recotar, como já acontecia.
- Cotação vigente não consulta o SuperFrete de novo. Se precisar recotar e a origem mudar, a
  modalidade escolhida deixa de existir ou muda de valor, e o checkout pede nova escolha.
- As chamadas ficam fora de transação, com 2 s para conectar e 4 s no total, sem nova tentativa.

### Conexão da loja

- Há duas formas, e a loja usa uma só: **token colado no Admin** (aprovado em 30/12/2026 para lançar
  sem esperar o SuperFrete) e **OAuth**, opcional, que depende das credenciais da plataforma. Conectar
  de novo, por qualquer uma, substitui o token. O resto do sistema não sabe qual foi usada.
- **Risco aceito:** a documentação descreve o token manual para site próprio e o OAuth para
  plataformas com várias lojas. Não há proibição expressa, mas o SuperFrete pode não dar suporte.
  O OAuth segue como caminho preferido quando as credenciais chegarem.
- O token colado é provado com a cotação de um pacote fixo antes de ser guardado. Recusa (`4xx`) é
  `carrier_token_invalid`; fora do ar ou sem tarifa, `carrier_unavailable`. Nos dois casos a conexão
  anterior fica. A API nunca devolve o token.
- **CEP de origem:** ativado com a loja conectada, é conferido com a cotação do pacote fixo; se o
  SuperFrete não o conhece, `422 carrier_origin_not_found` e nada muda. Sem isso, a loja cairia
  sempre na tabela sem saber. Colar o token confere a origem já ativada. Se o SuperFrete estiver
  fora do ar, a configuração é salva sem conferir. A conexão por OAuth não confere.
- No OAuth, o início devolve a URL de autorização. O retorno cai numa página do **Admin**, que envia `code` e
  `state` ao backend com a sessão do usuário; não há callback público.
- `state` tem 256 bits, vale 10 minutos, uso único e só serve à loja e ao usuário que o pediram. No
  banco fica só o SHA-256. Não se prende à sessão porque ela pode ser renovada no caminho.
- O token é cifrado com AES-256-GCM, com a loja como dado autenticado. A chave vem do ambiente. Nem
  token nem segredo aparecem em resposta ou log. O token não expira, segundo a documentação.
- `401` marca a conexão como recusada: a loja vê o estado, usa a tabela e precisa reconectar.
- Desconectar apaga o token daqui. **Não há revogação documentada**: a loja deve revogar também no
  painel do SuperFrete.
- Trocar a chave torna os tokens ilegíveis: as lojas usam a tabela até reconectar.

### Configuração

- `SUPERFRETE_USER_AGENT` e `SUPERFRETE_CREDENTIALS_KEY` ligam a integração. As três do OAuth são
  opcionais, juntas. Sem nenhuma variável, a integração fica desligada e o resto funciona.
  Configuração parcial impede a inicialização.
- `APP_ENV=production` usa a produção do SuperFrete; os outros ambientes, o sandbox.

## Pendências externas

- Para o OAuth: pedir `client_id` e `client_secret` ao SuperFrete, informando a URL de retorno do
  Admin, e perguntar se aceitam o token manual em uma plataforma.
- Perguntar ao SuperFrete se o prazo é em dias úteis e por que o sandbox só devolve PAC e SEDEX.
- Confirmar por escrito que a loja não precisa de contrato com os Correios.

## Validação no sandbox

Feita em 30/12/2026 com o token de uma conta de teste, também pelo sistema completo:

- O contrato da cotação confere com o implementado. Só vieram PAC e SEDEX, das seis modalidades pedidas.
- `price` mais `discount` dá sempre um valor redondo (26,45 + 7,75 = 34,20), como um preço de tabela.
  Por isso `price` é tratado como o valor final.
- Token inválido: `401`. CEP ou medidas inválidos: `400` para o pedido inteiro, com o motivo por campo
  em `errors`; `correios.origin_postcode` é a origem. Nenhum item com `has_error` apareceu.
- Tempo de resposta: em geral de 1,2 a 1,6 s, com até 2,4 s. O limite de 4 s continua adequado.
- Não verificado: unidade do prazo, OAuth, produção.

## Alternativas rejeitadas

- Correios direto: exige contrato por loja.
- Melhor Envio: segue como alternativa; o token vence em 30 dias. A porta permite trocá-lo.
- Peso e medidas na variante: mais cadastro para uma diferença pequena entre tamanhos de roupa.
- Medidas padrão quando faltam: cobrariam um frete errado sem a loja perceber.

## Fora do escopo

Compra de etiqueta, rastreio automático e telas.

Contratos: [`openapi-admin-shipping.yaml`](../openapi-admin-shipping.yaml),
[`openapi-admin-catalog.yaml`](../openapi-admin-catalog.yaml) e
[`openapi-public-storefront.yaml`](../openapi-public-storefront.yaml).
