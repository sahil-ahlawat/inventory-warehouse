use anyhow::{Context, Result};
use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    message::{Mailbox, header::ContentType},
    transport::smtp::authentication::Credentials,
};

use crate::config::{Config, SmtpTlsMode};
use crate::error::{AppError, AppResult};
use crate::features::otp::OtpPurpose;

#[derive(Clone)]
pub struct EmailService {
    transport: Option<AsyncSmtpTransport<Tokio1Executor>>,
    from: Mailbox,
}

impl EmailService {
    pub fn new(config: &Config) -> Result<Self> {
        let from_addr = config
            .smtp_from
            .parse()
            .with_context(|| format!("invalid SMTP_FROM address: {}", config.smtp_from))?;
        let from = Mailbox::new(
            (!config.smtp_from_name.is_empty()).then(|| config.smtp_from_name.clone()),
            from_addr,
        );

        if config.smtp_host.trim().is_empty() {
            tracing::warn!(
                "SMTP_HOST is empty — running in dev mail mode (OTPs will be logged to stdout)"
            );
            return Ok(Self { transport: None, from });
        }

        let mut builder = match config.smtp_tls_mode {
            SmtpTlsMode::StartTls => {
                AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&config.smtp_host)
                    .context("failed to configure SMTP STARTTLS relay")?
            }
            SmtpTlsMode::Tls => AsyncSmtpTransport::<Tokio1Executor>::relay(&config.smtp_host)
                .context("failed to configure SMTP TLS relay")?,
            SmtpTlsMode::None => {
                AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&config.smtp_host)
            }
        }
        .port(config.smtp_port);

        if !config.smtp_user.is_empty() {
            builder = builder.credentials(Credentials::new(
                config.smtp_user.clone(),
                config.smtp_pass.clone(),
            ));
        }

        Ok(Self {
            transport: Some(builder.build()),
            from,
        })
    }

    pub async fn send_otp(
        &self,
        to_email: &str,
        purpose: OtpPurpose,
        code: &str,
        ttl_seconds: u64,
    ) -> AppResult<()> {
        let Some(transport) = &self.transport else {
            tracing::info!(
                target: "dev_mail",
                to = to_email,
                purpose = purpose.as_str(),
                otp_code = code,
                ttl_seconds,
                "DEV OTP EMAIL (SMTP_HOST not configured)"
            );
            return Ok(());
        };

        let to_addr = to_email
            .parse()
            .map_err(|_| AppError::BadRequest("invalid recipient email".into()))?;
        let minutes = (ttl_seconds / 60).max(1);
        let body = format!(
            "Your one-time verification code is:\n\n    {code}\n\nThis code expires in {minutes} minute(s). If you did not request it, you can ignore this email.\n"
        );

        let message = Message::builder()
            .from(self.from.clone())
            .to(Mailbox::new(None, to_addr))
            .subject(purpose.subject())
            .header(ContentType::TEXT_PLAIN)
            .body(body)
            .map_err(AppError::internal)?;

        transport.send(message).await.map_err(AppError::internal)?;
        Ok(())
    }
}
