# ADR-009: Clientes administrativos e retenção de dados

## Status

Accepted. Alterado pelo
[ADR-031](ADR-031-identidade-e-conta-do-consumidor.md): o endereço ganha
destinatário, número, bairro e marca de padrão (opcionais no contrato
administrativo, o que substitui a decisão de não guardar destinatário); o
registro de um consumidor cria um cliente; e a anonimização apaga também a conta
do consumidor.

## Contexto

O Ciclo 9 da Parte 1 adiciona cadastro administrativo de clientes. O perfil é
independente da identidade administrativa e deve continuar separado da
identidade de consumidores e do fluxo de pedidos da Parte 2. A operação precisa
permitir correção de dados e atender solicitações explícitas de anonimização
sem remover referências ou reescrever histórico comercial.

## Decisões

- `Customers` é dono do perfil administrativo. O perfil contém nome, contatos
  opcionais de e-mail/telefone e endereços postais opcionais. Não coletar CPF,
  data de nascimento, preferências ou consentimentos neste ciclo.
- Uma pessoa pode ter vários contatos e endereços. Cada contato pode ser
  marcado como principal por tipo. O e-mail é opcional, mas, quando informado,
  é único por tenant sem distinção entre maiúsculas/minúsculas. Telefones não
  são únicos.
- Endereços armazenam somente rótulo, rua, complemento opcional, cidade,
  região, código postal e código de país ISO 3166-1 alpha-2. Não armazenar nome
  de destinatário ou instruções de entrega no perfil.
- `customers.read` autoriza listagem e leitura; `customers.manage` autoriza
  criação, correção e anonimização. A identidade e o tenant são resolvidos pela
  sessão e membership; `tenant_id` não é aceito no payload.
- Listagens retornam somente ID, nome e estado. Contatos e endereços são
  retornados apenas na leitura individual autorizada.
- `PUT` substitui o perfil completo, incluindo seus contatos e endereços, em
  uma transação. Não há edição parcial de filhos neste ciclo.
- Não há exclusão ou anonimização automática por prazo. Anonimização ocorre
  somente por comando administrativo explícito; não se presume prazo ou
  interpretação legal.
- Anonimizar preserva a linha e o ID do cliente, marca seu estado como
  `anonymized`, substitui o nome por um valor genérico e remove contatos e
  endereços na mesma transação. O comando é idempotente. Um perfil anonimizado
  não pode ser editado e o e-mail removido pode ser reutilizado no tenant.
- Pedidos futuros podem guardar uma referência opcional ao cliente, mas são
  donos de seus próprios snapshots comerciais e de endereço. Correção ou
  anonimização do perfil nunca altera snapshots históricos.

## Consequências

- Chaves estrangeiras compostas, índices e constraints preservam isolamento
  por tenant e unicidade do e-mail no banco.
- A remoção de contatos e endereços libera os dados pessoais sem apagar a
  identidade referencial necessária para manter histórico.
- Um pedido de retenção/exclusão automática, novas categorias de contato ou
  novos dados pessoais requer decisão e avaliação próprias antes de alterar o
  contrato.

## Alternativas consideradas

- Reutilizar `users` para representar consumidores: rejeitado porque identidade
  administrativa e identidade de consumidor têm fronteiras diferentes.
- Excluir fisicamente o cliente: rejeitado porque referências e snapshots
  transacionais futuros devem continuar íntegros.
- Anonimizar automaticamente após um prazo presumido: rejeitado porque o plano
  não aprova prazo nem política legal.
- Expor contatos/endereço em toda listagem: rejeitado por não serem necessários
  para a identificação resumida do perfil.
