use super::{RecoveryEmailError, RecoveryEmailSender};
use crate::identity::team::{TeamInvitationEmailError, TeamInvitationEmailSender};
use async_trait::async_trait;
use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    message::{Mailbox, header::ContentType},
};
use std::time::Duration;

/// Assunto e corpo em texto de um e-mail transacional.
pub(crate) struct EmailContent {
    pub subject: &'static str,
    pub body: String,
}

/// Caminho da tela de redefinição do painel Admin, que lê o token da URL e o retira do
/// endereço logo em seguida (ADR-026).
const RESET_PASSWORD_PATH: &str = "/redefinir-senha";

/// E-mail de redefinição de senha em português (ADR-026): link do painel quando
/// `ADMIN_APP_URL` está configurada e, sempre, o token em linha própria para copiar e colar.
/// O conteúdo carrega o token e nunca vai para logs (ADR-002, ADR-015).
pub(crate) fn password_reset_email(token: &str, admin_app_url: Option<&str>) -> EmailContent {
    let instructions = match admin_app_url {
        Some(url) => format!(
            "Para criar uma nova senha, abra o link abaixo:\n\n\
             {url}{RESET_PASSWORD_PATH}?token={token}\n\n\
             Se preferir, copie o código abaixo e cole na tela de redefinição de senha:\n\n\
             {token}"
        ),
        None => format!(
            "Para criar uma nova senha, copie o código abaixo e cole na tela de redefinição de \
             senha:\n\n{token}"
        ),
    };
    EmailContent {
        subject: "Redefinição de senha do FDC",
        body: format!(
            "Olá,\n\n\
             Recebemos um pedido para redefinir a senha da sua conta no FDC.\n\n\
             {instructions}\n\n\
             O link e o código valem por uma hora e podem ser usados uma única vez. Se você \
             pedir um novo código, este deixa de valer.\n\n\
             Se você não pediu a redefinição, ignore este e-mail: sua senha continua a mesma.\n"
        ),
    }
}

/// E-mail de convite para a equipe em português, só com o token: o painel ainda não tem tela
/// de aceite de convite (ADR-026).
pub(crate) fn team_invitation_email(token: &str) -> EmailContent {
    EmailContent {
        subject: "Convite para a equipe no FDC",
        body: format!(
            "Olá,\n\n\
             Você recebeu um convite para entrar na equipe de uma loja no FDC. Use o código \
             abaixo para aceitar o convite:\n\n\
             {token}\n\n\
             O código vale por 24 horas e pode ser usado uma única vez. Se você já tem uma conta \
             no FDC, entre nela antes de aceitar o convite.\n\n\
             Se você não esperava este convite, ignore este e-mail.\n"
        ),
    }
}

pub struct SmtpRecoveryEmailSender {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: String,
    admin_app_url: Option<String>,
}

impl SmtpRecoveryEmailSender {
    pub fn new(host: &str, port: u16, from: String, admin_app_url: Option<String>) -> Self {
        let transport = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host)
            .port(port)
            .timeout(Some(Duration::from_secs(5)))
            .build();
        Self {
            transport,
            from,
            admin_app_url,
        }
    }

    async fn send_email(
        &self,
        email: &str,
        content: EmailContent,
    ) -> Result<(), RecoveryEmailError> {
        let EmailContent { subject, body } = content;
        let from: Mailbox = self.from.parse().map_err(|_| RecoveryEmailError::Failed)?;
        let to: Mailbox = email.parse().map_err(|_| RecoveryEmailError::Failed)?;
        let message = Message::builder()
            .from(from)
            .to(to)
            .subject(subject)
            .header(ContentType::TEXT_PLAIN)
            .body(body)
            .map_err(|_| RecoveryEmailError::Failed)?;

        self.transport
            .send(message)
            .await
            .map_err(|_| RecoveryEmailError::Failed)?;
        Ok(())
    }
}

#[async_trait]
impl RecoveryEmailSender for SmtpRecoveryEmailSender {
    fn is_available(&self) -> bool {
        true
    }

    async fn send_reset_link(&self, email: &str, token: &str) -> Result<(), RecoveryEmailError> {
        self.send_email(
            email,
            password_reset_email(token, self.admin_app_url.as_deref()),
        )
        .await
    }
}

#[async_trait]
impl TeamInvitationEmailSender for SmtpRecoveryEmailSender {
    fn is_available(&self) -> bool {
        true
    }

    async fn send_invitation(
        &self,
        email: &str,
        token: &str,
    ) -> Result<(), TeamInvitationEmailError> {
        self.send_email(email, team_invitation_email(token))
            .await
            .map_err(|_| TeamInvitationEmailError::Failed)
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/identity/recovery/smtp.rs"]
mod tests;
