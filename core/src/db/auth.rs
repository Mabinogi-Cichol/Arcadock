use std::collections::HashMap;

#[cfg(test)]
use rusqlite::OptionalExtension;
use rusqlite::{params, Connection, Row};

use crate::auth::{SessionRecord, UserRecord, UserRole};

use super::{decode_json, encode_json, invalid_text_value, query_all, Db, DbError};

impl Db {
    pub fn list_users(&self) -> Result<Vec<UserRecord>, DbError> {
        query_all(
            &*self.lock()?,
            "SELECT * FROM users ORDER BY rowid",
            [],
            read_user,
        )
    }

    #[cfg(test)]
    pub fn get_user(&self, id: &str) -> Result<Option<UserRecord>, DbError> {
        Ok(self
            .lock()?
            .query_row("SELECT * FROM users WHERE id = ?1", [id], read_user)
            .optional()?)
    }

    #[cfg(test)]
    pub fn get_user_by_username(&self, username: &str) -> Result<Option<UserRecord>, DbError> {
        Ok(self
            .lock()?
            .query_row(
                "SELECT * FROM users WHERE username = ?1",
                [username],
                read_user,
            )
            .optional()?)
    }

    #[cfg(test)]
    pub fn upsert_user(&self, user: &UserRecord) -> Result<(), DbError> {
        upsert_user(&*self.lock()?, user)
    }

    #[cfg(test)]
    pub fn delete_user(&self, id: &str) -> Result<bool, DbError> {
        Ok(self
            .lock()?
            .execute("DELETE FROM users WHERE id = ?1", [id])?
            != 0)
    }

    pub fn list_sessions(&self) -> Result<Vec<SessionRecord>, DbError> {
        query_all(
            &*self.lock()?,
            "SELECT * FROM sessions ORDER BY rowid",
            [],
            read_session,
        )
    }

    #[cfg(test)]
    pub fn get_session_by_token_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<SessionRecord>, DbError> {
        Ok(self
            .lock()?
            .query_row(
                "SELECT * FROM sessions WHERE token_hash = ?1",
                [token_hash],
                read_session,
            )
            .optional()?)
    }

    #[cfg(test)]
    pub fn upsert_session(&self, session: &SessionRecord) -> Result<(), DbError> {
        upsert_session(&*self.lock()?, session)
    }

    pub fn update_session_last_used(&self, id: &str, last_used_at: &str) -> Result<bool, DbError> {
        Ok(self.lock()?.execute(
            "UPDATE sessions SET last_used_at = ? WHERE id = ?",
            [last_used_at, id],
        )? != 0)
    }

    #[cfg(test)]
    pub fn delete_session(&self, id: &str) -> Result<bool, DbError> {
        Ok(self
            .lock()?
            .execute("DELETE FROM sessions WHERE id = ?1", [id])?
            != 0)
    }

    pub fn save_auth(
        &self,
        users: Option<(&[UserRecord], &[UserRecord])>,
        sessions: Option<(&[SessionRecord], &[SessionRecord])>,
    ) -> Result<(), DbError> {
        let mut connection = self.lock()?;
        let tx = connection.transaction()?;
        if let Some((previous, next)) = users {
            sync_auth_rows(
                &tx,
                previous,
                next,
                |user| &user.id,
                upsert_user,
                "DELETE FROM users WHERE id = ?1",
            )?;
        }
        if let Some((previous, next)) = sessions {
            sync_auth_rows(
                &tx,
                previous,
                next,
                |session| &session.id,
                upsert_session,
                "DELETE FROM sessions WHERE id = ?1",
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

fn sync_auth_rows<T: PartialEq>(
    connection: &Connection,
    previous: &[T],
    next: &[T],
    id: impl Fn(&T) -> &str,
    upsert: impl Fn(&Connection, &T) -> Result<(), DbError>,
    delete_sql: &str,
) -> Result<(), DbError> {
    let mut previous: HashMap<_, _> = previous.iter().map(|row| (id(row), row)).collect();
    for row in next {
        if previous.remove(id(row)) != Some(row) {
            upsert(connection, row)?;
        }
    }
    for id in previous.into_keys() {
        connection.execute(delete_sql, [id])?;
    }
    Ok(())
}

fn upsert_user(connection: &Connection, user: &UserRecord) -> Result<(), DbError> {
    let role = match user.role {
        UserRole::Admin => "admin",
        UserRole::User => "user",
    };
    connection.execute(
        "INSERT INTO users (id, username, display_name, role, disabled, password_hash,
             library_access_json, created_at, updated_at, preferences_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT (id) DO UPDATE SET username = excluded.username, display_name = excluded.display_name,
             role = excluded.role, disabled = excluded.disabled, password_hash = excluded.password_hash,
             library_access_json = excluded.library_access_json, updated_at = excluded.updated_at,
             preferences_json = excluded.preferences_json",
        params![user.id, user.username, user.display_name, role, user.disabled, user.password_hash,
            encode_json(&user.library_access)?, user.created_at, user.updated_at,
            encode_json(&user.preferences)?],
    )?;
    Ok(())
}

fn upsert_session(connection: &Connection, session: &SessionRecord) -> Result<(), DbError> {
    connection.execute(
        "INSERT INTO sessions (id, token_hash, user_id, remember_me, user_agent, created_at, last_used_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT (id) DO UPDATE SET token_hash = excluded.token_hash, user_id = excluded.user_id,
             remember_me = excluded.remember_me, user_agent = excluded.user_agent,
             last_used_at = excluded.last_used_at",
        params![session.id, session.token_hash, session.user_id, session.remember_me,
            session.user_agent, session.created_at, session.last_used_at],
    )?;
    Ok(())
}

fn read_user(row: &Row<'_>) -> rusqlite::Result<UserRecord> {
    let role = match row.get::<_, String>(3)?.as_str() {
        "admin" => UserRole::Admin,
        "user" => UserRole::User,
        value => return Err(invalid_text_value(3, "role", value)),
    };
    Ok(UserRecord {
        id: row.get(0)?,
        username: row.get(1)?,
        display_name: row.get(2)?,
        role,
        disabled: row.get(4)?,
        password_hash: row.get(5)?,
        library_access: decode_json(row, 6)?,
        created_at: row.get(7)?,
        updated_at: row.get(8)?,
        preferences: decode_json(row, row.as_ref().column_index("preferences_json")?)?,
    })
}

fn read_session(row: &Row<'_>) -> rusqlite::Result<SessionRecord> {
    Ok(SessionRecord {
        id: row.get(0)?,
        token_hash: row.get(1)?,
        user_id: row.get(2)?,
        remember_me: row.get(3)?,
        user_agent: row.get(4)?,
        created_at: row.get(5)?,
        last_used_at: row.get(6)?,
    })
}
