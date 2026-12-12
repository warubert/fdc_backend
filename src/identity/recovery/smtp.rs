use super::{RecoveryEmailError, RecoveryEmailSender};
use async_trait::async_trait;
use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    message::{Mailbox, header::ContentType},
};
use std::time::Duration;

pub struct SmtpRecoveryEmailSender {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: String,
}

impl SmtpRecoveryEmailSender {
    pub fn new(host: &str, port: u16, from: String) -> Self {
        let transport = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host)
            .port(port)
            .timeout(Some(Duration::from_secs(5)))
            .build();
        Self { transport, from }
    }
}

#[async_trait]
impl RecoveryEmailSender for SmtpRecoveryEmailSender {
    fn is_available(&self) -> bool {
        true
    }

    async fn send_reset_link(&self, email: &str, token: &str) -> Result<(), RecoveryEmailError> {
        let from: Mailbox = self.from.parse().map_err(|_| RecoveryEmailError::Failed)?;
        let to: Mailbox = email.parse().map_err(|_| RecoveryEmailError::Failed)?;
        let message = Message::builder()
            .from(from)
            .to(to)
            .subject("FDC password reset token")
            .header(ContentType::TEXT_PLAIN)
            .body(format!(
                "Use this one-time token to reset your FDC password:\n\n{token}\n\nThe token expires in one hour."
            ))
            .map_err(|_| RecoveryEmailError::Failed)?;

        self.transport
            .send(message)
            .await
            .map_err(|_| RecoveryEmailError::Failed)?;
        Ok(())
    }
}
