# ADR-002: Identidade administrativa e autenticação

## Status

Accepted. Validade do JWT, renovação, cookie e CSRF alterados pelo
[ADR-014](ADR-014-sessao-renovavel-refresh-cookie.md) (Ciclo 13): o login passa a
emitir um JWT de acesso de 15 minutos e um refresh token rotativo em cookie
HttpOnly; a sessão mantém validade absoluta de 30 dias.

## Contexto

O Ciclo 3 da Parte 1 introduz identidade administrativa multi-tenant, login,
logout, sessões revogáveis e seleção de tenant. A identidade administrativa é
distinta da identidade de consumidores. O backend não pode confiar em tenant
indicado pelo cliente sem validar membership.

## Decisão

- `User` é uma identidade global, identificada por e-mail normalizado. Senhas
  são armazenadas exclusivamente como hashes Argon2id; cadastro público não é
  habilitado.
- O primeiro lojista é criado por um comando operacional one-time que cria
  usuário, tenant e membership marcada como proprietária em uma única
  transação. O comando recusa-se a executar quando já existe tenant ou usuário
  administrativo. Essa marca não substitui a matriz de permissões definida no
  ADR-003 antes de P1-16.
- Login emite JWT bearer assinado com segredo fornecido pelo ambiente, válido
  por 30 dias sem renovação automática. O `jti` identifica uma sessão
  persistida no PostgreSQL; cada request autenticada valida assinatura,
  expiração e sessão ativa no banco. Logout revoga a sessão imediatamente.
- JWT não inclui tenant ativo nem permissões. A identidade e as memberships
  são carregadas do backend; seleção de tenant atualiza a sessão somente após
  confirmar que o usuário é membro daquele tenant. Papéis e permissões são
  definidos pelo ADR-003.
- Neste ciclo, isolamento é aplicado pela autorização do backend e por
  `tenant_id` explícito nas consultas tenant-scoped. RLS não é habilitado nas
  tabelas de identidade; sua adoção será decidida antes da primeira tabela de
  negócio multi-tenant.
- Bearer token não é uma credencial enviada automaticamente pelo navegador,
  portanto CSRF não é aplicável. CORS fica negado por padrão e aceita apenas
  origens exatas configuradas pelo ambiente; não há wildcard nem credenciais
  cross-origin.
- Recuperação de senha usa token aleatório de uso único, persistido como hash
  e com validade limitada. O caso de uso depende de uma porta de envio de
  e-mail e respostas públicas não enumeram contas. O ambiente local pode usar
  MailCatcher como sink SMTP de desenvolvimento, sem entrega externa. Staging
  e produção permanecem sem sender até a aprovação de um provedor real; sem
  sender configurado, o endpoint responde com indisponibilidade genérica.
- Credenciais, JWTs, tokens de recuperação e cabeçalhos de autorização nunca
  são registrados em logs ou respostas que não sejam a emissão do próprio
  bearer token no login.

## Consequências

- Revogação é imediata, ao custo de uma consulta de sessão por request
  autenticada; JWT não é usado como autorização autossuficiente.
- A validade fixa de 30 dias exige novo login após expiração. Não há refresh
  token nem renovação deslizante neste ciclo.
- A configuração do segredo de assinatura é obrigatória e externa ao
  repositório. Sua rotação invalida os JWTs existentes.
- A origem do frontend ainda não está definida. CORS só será habilitado para
  origens explicitamente configuradas.
- O fluxo real de recuperação depende da decisão e integração de provedor de
  e-mail, sem bloquear o restante da identidade administrativa. MailCatcher é
  exclusivo para desenvolvimento local e não representa aprovação de provedor.
- A membership limita o escopo do tenant; papéis e permissões detalhados são
  definidos pelo ADR-003.
- O gate de membership é exercido no caso de uso e repetido na mutação SQL. A
  estratégia de RLS será avaliada antes de adicionar dados de negócio por
  tenant.

## Alternativas consideradas

- Cookie de sessão HttpOnly: rejeitado para este ciclo por decisão de usar
  bearer token; exigiria proteção CSRF e política de cookies.
- JWT validado sem consulta ao banco: rejeitado porque não permite revogação
  imediata por sessão.
- JWT curto com refresh token rotacionável: adiado por acrescentar endpoints,
  armazenamento e regras de rotação não necessários ao aceite atual.
- Cadastro público: rejeitado até existir política de verificação e anti-abuso.
- Envio de recuperação por provedor escolhido implicitamente: rejeitado;
  dependências externas precisam de aprovação explícita.
