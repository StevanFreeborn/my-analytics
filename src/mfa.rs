use chrono::Utc;
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use totp_rs::{Algorithm, Secret, TOTP};
use uuid::Uuid;

pub const RECOVERY_CODE_COUNT: usize = 8;

pub fn generate_totp_secret() -> String {
  Secret::generate_secret().to_encoded().to_string()
}

fn build_totp(username: &str, secret_base32: &str) -> anyhow::Result<TOTP> {
  let secret = Secret::Encoded(secret_base32.to_string())
    .to_bytes()
    .map_err(|e| anyhow::anyhow!("Invalid TOTP secret: {e}"))?;

  TOTP::new(
    Algorithm::SHA1,
    6,
    1,
    30,
    secret,
    Some("My Analytics".to_string()),
    username.to_string(),
  )
  .map_err(|e| anyhow::anyhow!("Failed to build TOTP: {e}"))
}

pub fn generate_qr_data_uri(username: &str, secret_base32: &str) -> anyhow::Result<String> {
  let totp = build_totp(username, secret_base32)?;
  let b64 = totp
    .get_qr_base64()
    .map_err(|e| anyhow::anyhow!("Failed to generate QR code: {e}"))?;
  Ok(format!("data:image/png;base64,{b64}"))
}

pub fn generate_current_code(username: &str, secret_base32: &str) -> anyhow::Result<String> {
  let totp = build_totp(username, secret_base32)?;
  totp
    .generate_current()
    .map_err(|e| anyhow::anyhow!("Failed to generate TOTP code: {e}"))
}

pub fn verify_totp_code(username: &str, secret_base32: &str, code: &str) -> bool {
  verify_totp_code_with_step(username, secret_base32, code, None).is_some()
}

pub fn verify_totp_code_with_step(
  username: &str,
  secret_base32: &str,
  code: &str,
  last_step: Option<i64>,
) -> Option<i64> {
  let cleaned: String = code.chars().filter(|c| c.is_ascii_digit()).collect();
  if cleaned.len() != 6 {
    return None;
  }
  let totp = build_totp(username, secret_base32).ok()?;
  let now_secs = Utc::now().timestamp() as u64;
  let current_step = (now_secs / 30) as i64;

  for offset in [-1i64, 0, 1] {
    let candidate_step = current_step + offset;
    if candidate_step < 0 {
      continue;
    }
    if let Some(prev) = last_step
      && candidate_step <= prev
    {
      continue;
    }
    let step_time = (candidate_step as u64) * 30;
    if totp.generate(step_time) == cleaned {
      return Some(candidate_step);
    }
  }

  None
}

pub fn generate_recovery_codes(count: usize) -> Vec<String> {
  use argon2::password_hash::rand_core::{OsRng, RngCore};
  const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

  (0..count)
    .map(|_| {
      let mut bytes = [0u8; 10];
      OsRng.fill_bytes(&mut bytes);
      let chars: Vec<char> = bytes
        .iter()
        .map(|b| ALPHABET[(b & 0x1f) as usize] as char)
        .collect();
      let left: String = chars[0..5].iter().collect();
      let right: String = chars[5..10].iter().collect();
      format!("{left}-{right}")
    })
    .collect()
}

pub fn hash_recovery_code(code: &str) -> String {
  let normalized: String = code
    .chars()
    .filter(|c| c.is_ascii_alphanumeric())
    .map(|c| c.to_ascii_uppercase())
    .collect();
  let digest = Sha256::digest(normalized.as_bytes());
  crate::privacy::hex_encode(&digest)
}

pub async fn replace_recovery_codes_tx(
  tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
  user_id: &str,
) -> Result<Vec<String>, sqlx::Error> {
  sqlx::query("DELETE FROM recovery_codes WHERE user_id = ?")
    .bind(user_id)
    .execute(&mut **tx)
    .await?;

  let codes = generate_recovery_codes(RECOVERY_CODE_COUNT);
  let now = Utc::now().to_rfc3339();

  let mut qb: sqlx::QueryBuilder<sqlx::Sqlite> =
    sqlx::QueryBuilder::new("INSERT INTO recovery_codes (id, user_id, code_hash, created_at) ");
  qb.push_values(&codes, |mut b, code| {
    b.push_bind(Uuid::new_v4().to_string())
      .push_bind(user_id)
      .push_bind(hash_recovery_code(code))
      .push_bind(&now);
  });
  qb.build().execute(&mut **tx).await?;

  Ok(codes)
}

pub async fn replace_recovery_codes(
  pool: &SqlitePool,
  user_id: &str,
) -> Result<Vec<String>, sqlx::Error> {
  let mut tx = pool.begin().await?;
  let codes = replace_recovery_codes_tx(&mut tx, user_id).await?;
  tx.commit().await?;
  Ok(codes)
}

pub async fn consume_recovery_code(
  pool: &SqlitePool,
  user_id: &str,
  code: &str,
) -> Result<bool, sqlx::Error> {
  let hash = hash_recovery_code(code);
  let now = Utc::now().to_rfc3339();

  let affected = sqlx::query(
    "UPDATE recovery_codes SET used_at = ? WHERE user_id = ? AND code_hash = ? AND used_at IS NULL",
  )
  .bind(&now)
  .bind(user_id)
  .bind(&hash)
  .execute(pool)
  .await?
  .rows_affected();

  Ok(affected > 0)
}

pub async fn reset_mfa_for_user(pool: &SqlitePool, username: &str) -> Result<bool, sqlx::Error> {
  let mut tx = pool.begin().await?;

  let user_id: Option<String> = sqlx::query_scalar("SELECT id FROM users WHERE username = ?")
    .bind(username)
    .fetch_optional(&mut *tx)
    .await?;

  let Some(user_id) = user_id else {
    return Ok(false);
  };

  sqlx::query(
    "UPDATE users SET totp_secret = NULL, pending_totp_secret = NULL, mfa_enabled = 0, totp_last_step = NULL WHERE id = ?",
  )
  .bind(&user_id)
  .execute(&mut *tx)
  .await?;

  sqlx::query("DELETE FROM recovery_codes WHERE user_id = ?")
    .bind(&user_id)
    .execute(&mut *tx)
    .await?;

  sqlx::query("DELETE FROM sessions WHERE user_id = ?")
    .bind(&user_id)
    .execute(&mut *tx)
    .await?;

  tx.commit().await?;

  Ok(true)
}
