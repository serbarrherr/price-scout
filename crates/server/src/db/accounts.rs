//! Users and their sessions.

use serde::Serialize;

use super::Database;
use crate::auth::TokenHash;

/// Sessions close after this long without use.
const SESSION_SECONDS: i64 = 90 * 24 * 60 * 60;
/// How precisely the last use is known, to avoid a write on every request.
const USE_PRECISION_SECONDS: i64 = 60 * 60;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, sqlx::FromRow)]
pub struct User {
    pub id: i64,
    pub name: String,
    pub is_admin: bool,
    pub active: bool,
    /// Set while the password is one that somebody else has seen.
    pub must_change_password: bool,
}

impl Database {
    pub async fn has_admin(&self) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users WHERE is_admin = 1)")
            .fetch_one(&self.pool)
            .await
    }

    /// Creates the administrator, who takes over the products tracked before
    /// there were accounts. Returns `false` if there is one already.
    pub async fn create_admin(
        &self,
        name: &str,
        password_hash: &str,
        now: i64,
    ) -> Result<bool, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let id: Option<i64> = sqlx::query_scalar(
            "INSERT INTO users (name, password_hash, is_admin, must_change_password, created_at)
             VALUES (?, ?, 1, 0, ?) ON CONFLICT DO NOTHING RETURNING id",
        )
        .bind(name)
        .bind(password_hash)
        .bind(now)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(id) = id else { return Ok(false) };
        sqlx::query(
            "INSERT INTO follows (user_id, product_id, since) SELECT ?, id, 0 FROM products",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(true)
    }

    /// Creates a user with a temporary password, or `None` if the name is taken.
    pub async fn create_user(
        &self,
        name: &str,
        password_hash: &str,
        now: i64,
    ) -> Result<Option<User>, sqlx::Error> {
        sqlx::query_as(
            "INSERT INTO users (name, password_hash, is_admin, must_change_password, created_at)
             VALUES (?, ?, 0, 1, ?) ON CONFLICT DO NOTHING
             RETURNING id, name, is_admin, active, must_change_password",
        )
        .bind(name)
        .bind(password_hash)
        .bind(now)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn users(&self) -> Result<Vec<User>, sqlx::Error> {
        sqlx::query_as(
            "SELECT id, name, is_admin, active, must_change_password FROM users
             ORDER BY is_admin DESC, name",
        )
        .fetch_all(&self.pool)
        .await
    }

    /// Password hash of an active user.
    pub async fn password_hash(&self, name: &str) -> Result<Option<String>, sqlx::Error> {
        sqlx::query_scalar("SELECT password_hash FROM users WHERE name = ? AND active = 1")
            .bind(name)
            .fetch_optional(&self.pool)
            .await
    }

    /// Sets the password a user has chosen and closes their other sessions.
    pub async fn change_password(
        &self,
        user_id: i64,
        password_hash: &str,
        current: &TokenHash,
    ) -> Result<(), sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("UPDATE users SET password_hash = ?, must_change_password = 0 WHERE id = ?")
            .bind(password_hash)
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM sessions WHERE user_id = ? AND token_hash <> ?")
            .bind(user_id)
            .bind(current.as_slice())
            .execute(&mut *tx)
            .await?;
        tx.commit().await
    }

    /// Gives a user a temporary password and closes all their sessions. Returns
    /// `false` if there is no such user, which includes the administrator.
    pub async fn reset_password(
        &self,
        user_id: i64,
        password_hash: &str,
    ) -> Result<bool, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let updated = sqlx::query(
            "UPDATE users SET password_hash = ?, must_change_password = 1
             WHERE id = ? AND is_admin = 0",
        )
        .bind(password_hash)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
        if updated.rows_affected() == 0 {
            return Ok(false);
        }
        close_sessions(&mut tx, user_id).await?;
        tx.commit().await?;
        Ok(true)
    }

    /// Like [`Self::reset_password`] for the administrator, whose name it returns.
    /// It is only reachable from the server's command line.
    pub async fn reset_admin_password(
        &self,
        password_hash: &str,
    ) -> Result<Option<String>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let admin: Option<(i64, String)> = sqlx::query_as(
            "UPDATE users SET password_hash = ?, must_change_password = 1
             WHERE is_admin = 1 RETURNING id, name",
        )
        .bind(password_hash)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((id, name)) = admin else {
            return Ok(None);
        };
        close_sessions(&mut tx, id).await?;
        tx.commit().await?;
        Ok(Some(name))
    }

    /// Blocks or restores a user's access. The administrator cannot be blocked.
    pub async fn set_active(&self, user_id: i64, active: bool) -> Result<bool, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let updated = sqlx::query("UPDATE users SET active = ? WHERE id = ? AND is_admin = 0")
            .bind(active)
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
        if updated.rows_affected() == 0 {
            return Ok(false);
        }
        if !active {
            close_sessions(&mut tx, user_id).await?;
        }
        tx.commit().await?;
        Ok(true)
    }

    /// Deletes a user, along with the products nobody else follows. The
    /// administrator cannot be deleted.
    pub async fn remove_user(&self, user_id: i64) -> Result<bool, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let removed = sqlx::query("DELETE FROM users WHERE id = ? AND is_admin = 0")
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
        if removed.rows_affected() == 0 {
            return Ok(false);
        }
        sqlx::query("DELETE FROM products WHERE id NOT IN (SELECT product_id FROM follows)")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(true)
    }

    /// Opens a session, provided that the password that was checked is still the
    /// user's and that they have not been blocked in the meantime.
    pub async fn open_session(
        &self,
        name: &str,
        checked_hash: &str,
        token: &TokenHash,
        now: i64,
    ) -> Result<Option<User>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("DELETE FROM sessions WHERE used_at < ?")
            .bind(now - SESSION_SECONDS)
            .execute(&mut *tx)
            .await?;
        let user: Option<User> = sqlx::query_as(
            "SELECT id, name, is_admin, active, must_change_password FROM users
             WHERE name = ? AND password_hash = ? AND active = 1",
        )
        .bind(name)
        .bind(checked_hash)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(user) = &user {
            sqlx::query("INSERT INTO sessions (token_hash, user_id, used_at) VALUES (?, ?, ?)")
                .bind(token.as_slice())
                .bind(user.id)
                .bind(now)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(user)
    }

    /// User of an open session, which counts as using it.
    pub async fn session_user(
        &self,
        token: &TokenHash,
        now: i64,
    ) -> Result<Option<User>, sqlx::Error> {
        let user: Option<User> = sqlx::query_as(
            "SELECT id, name, is_admin, active, must_change_password
             FROM sessions JOIN users ON users.id = user_id
             WHERE token_hash = ? AND used_at >= ? AND active = 1",
        )
        .bind(token.as_slice())
        .bind(now - SESSION_SECONDS)
        .fetch_optional(&self.pool)
        .await?;
        if user.is_some() {
            sqlx::query("UPDATE sessions SET used_at = ? WHERE token_hash = ? AND used_at < ?")
                .bind(now)
                .bind(token.as_slice())
                .bind(now - USE_PRECISION_SECONDS)
                .execute(&self.pool)
                .await?;
        }
        Ok(user)
    }

    pub async fn close_session(&self, token: &TokenHash) -> Result<(), sqlx::Error> {
        sqlx::query("DELETE FROM sessions WHERE token_hash = ?")
            .bind(token.as_slice())
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}

async fn close_sessions(tx: &mut sqlx::SqliteConnection, user_id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM sessions WHERE user_id = ?")
        .bind(user_id)
        .execute(tx)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 24 * 60 * 60;

    #[tokio::test]
    async fn there_is_only_one_admin() {
        let db = Database::in_memory().await.unwrap();
        assert!(!db.has_admin().await.unwrap());
        assert!(db.create_admin("ana", "h", 0).await.unwrap());
        assert!(!db.create_admin("eve", "h", 0).await.unwrap());
        assert!(db.has_admin().await.unwrap());

        let id = db.users().await.unwrap()[0].id;
        assert!(!db.remove_user(id).await.unwrap());
        assert!(!db.set_active(id, false).await.unwrap());
        assert!(!db.reset_password(id, "x").await.unwrap());
        assert_eq!(db.password_hash("ana").await.unwrap().unwrap(), "h");
    }

    #[tokio::test]
    async fn sessions_expire_unless_used() {
        let db = Database::in_memory().await.unwrap();
        db.create_admin("ana", "h", 0).await.unwrap();
        let token = [1; 32];
        assert!(
            db.open_session("ana", "h", &token, 0)
                .await
                .unwrap()
                .is_some()
        );

        for now in [60 * DAY, 120 * DAY] {
            assert!(db.session_user(&token, now).await.unwrap().is_some());
        }
        assert!(db.session_user(&token, 211 * DAY).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn a_login_loses_to_a_password_change_made_meanwhile() {
        let db = Database::in_memory().await.unwrap();
        db.create_admin("ana", "new", 0).await.unwrap();
        let session = db.open_session("ana", "old", &[1; 32], 0).await.unwrap();
        assert_eq!(session, None);
        assert!(db.session_user(&[1; 32], 0).await.unwrap().is_none());
    }
}
