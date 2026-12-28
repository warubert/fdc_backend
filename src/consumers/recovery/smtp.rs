//! Entrega por SMTP, configurada só em `APP_ENV=local` (ADR-031). O provedor real é da Parte 3.

use super::{ConsumerAccountNotifier, NotificationError};
use async_trait::async_trait;
use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    message::{Mailbox, header::ContentType},
};
use std::time::Duration;

/// Assunto e corpo em texto do e-mail.
pub(crate) struct ConsumerEmailContent {
    pub subject: &'static str,
    pub body: String,
}

/// E-mail de redefinição em português, sem link: o endereço da vitrine ainda não é conhecido.
/// O conteúdo carrega o token e nunca vai para logs.
pub(crate) fn consumer_password_reset_email(store_slug: &str, token: &str) -> ConsumerEmailContent {
    ConsumerEmailContent {
        subject: "Redefinição de senha da sua conta",
        body: format!(
            "Olá,\n\n\
             Recebemos um pedido para redefinir a senha da sua conta na loja {store_slug}.\n\n\
             Para criar uma nova senha, copie o código abaixo e cole na tela de redefinição de \
             senha da loja:\n\n\
             {token}\n\n\
             O código vale por uma hora e pode ser usado uma única vez. Se você pedir um novo \
             código, este deixa de valer.\n\n\
             Se você não pediu a redefinição, ignore este e-mail: sua senha continua a mesma.\n"
        ),
    }
}

pub struct SmtpConsumerAccountNotifier {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: String,
}

impl SmtpConsumerAccountNotifier {
    pub fn new(host: &str, port: u16, from: String) -> Self {
        let transport = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host)
            .port(port)
            .timeout(Some(Duration::from_secs(5)))
            .build();
        Self { transport, from }
    }
}

#[async_trait]
impl ConsumerAccountNotifier for SmtpConsumerAccountNotifier {
    fn is_available(&self) -> bool {
        true
    }

    async fn send_password_reset(
        &self,
        email: &str,
        store_slug: &str,
        token: &str,
    ) -> Result<(), NotificationError> {
        let ConsumerEmailContent { subject, body } =
            consumer_password_reset_email(store_slug, token);
        let from: Mailbox = self.from.parse().map_err(|_| NotificationError)?;
        let to: Mailbox = email.parse().map_err(|_| NotificationError)?;
        let message = Message::builder()
            .from(from)
            .to(to)
            .subject(subject)
            .header(ContentType::TEXT_PLAIN)
            .body(body)
            .map_err(|_| NotificationError)?;
        self.transport
            .send(message)
            .await
            .map_err(|_| NotificationError)?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/consumers/recovery/smtp.rs"]
mod tests;
