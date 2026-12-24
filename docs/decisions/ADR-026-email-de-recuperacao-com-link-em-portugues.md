# ADR-026: E-mail de recuperação de senha com link do painel e em português

## Status

Accepted. Complementa o
[ADR-002](ADR-002-identidade-administrativa-autenticacao.md) e o
[ADR-015](ADR-015-endurecimento-seguranca-admin.md): token aleatório de uso
único, guardado como hash, válido por uma hora, envio em segundo plano e nunca
registrado em logs. Nada disso muda. O provedor real de e-mail para staging e
produção continua pendente de aprovação. Localmente, o envio segue pelo
MailCatcher.

## Contexto

O e-mail de recuperação (`src/identity/recovery/smtp.rs`) trazia só o token de
64 caracteres hexadecimais, em inglês, sem link. O painel Admin já aceita o
token pela URL `{ADMIN_APP_URL}/redefinir-senha?token={token}` e o retira do
endereço logo depois de lê-lo. O backend, porém, não sabia em que URL o painel
está publicado. O e-mail de convite de equipe também estava em inglês, e o
painel ainda não tem tela de aceite de convite.

## Decisões

- Nova variável opcional `ADMIN_APP_URL`, a URL pública do painel Admin
  (localmente `http://localhost:5173`). Ela é validada na inicialização:
  - precisa ser `http://` ou `https://` com host, e pode ter caminho;
  - não pode ter query, fragmento, credenciais (`@`), curinga, barra invertida,
    espaço nem caractere de controle;
  - fora de `APP_ENV=local`, precisa ser `https`, porque o link carrega o token.

  Valor inválido impede a inicialização. Uma barra final é removida. Vazia ou
  ausente, o comportamento anterior continua: o e-mail traz só o token.
- O e-mail de redefinição fica em português do Brasil, com o assunto
  "Redefinição de senha do FDC". Quando `ADMIN_APP_URL` existe, o corpo traz o
  link `{ADMIN_APP_URL}/redefinir-senha?token={token}`. Em todos os casos, traz
  também o token numa linha própria, para quem preferir copiar e colar. O corpo
  avisa que o link e o código valem por uma hora, são de uso único, e que pedir
  um novo código invalida o anterior. Isso já é o que acontece: ao criar um
  token, o repositório marca como usados os tokens pendentes da conta. O corpo
  também orienta a ignorar o e-mail se a pessoa não pediu a redefinição.
- O e-mail de convite também fica em português ("Convite para a equipe no
  FDC"), só com o token, porque o painel não tem tela de convite. O texto
  mantém a validade de 24 horas e a orientação de entrar na conta existente
  antes de aceitar.
- O texto das mensagens sai de funções puras (`password_reset_email` e
  `team_invitation_email`), testadas sem SMTP. O adapter SMTP só envia o
  resultado, em `text/plain; charset=utf-8`.
- Token e link não vão para logs, respostas HTTP nem mensagens de erro. A falha
  de envio continua registrando só o aviso genérico e removendo o token.

## Consequências

- O link põe o token na URL do navegador. O risco fica limitado porque o token
  vale uma hora e só uma vez, o painel o retira do endereço logo após a leitura
  (o que evita que ele fique no histórico e no `Referer` das navegações
  seguintes) e `https` é exigido fora do local. A política de `Referrer-Policy`
  da página do painel cabe ao repositório do frontend.
- Ainda não há envio fora do local. `ADMIN_APP_URL` já é validada em todos os
  ambientes, para que a configuração de staging e produção esteja certa quando
  um provedor for aprovado.
- O teste pelo MailCatcher (`password_reset_flows_through_local_mailcatcher`)
  confere o assunto, o link e o texto em português. Testes unitários cobrem a
  validação da variável e as duas mensagens.
