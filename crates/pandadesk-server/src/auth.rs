//! 服务端登录鉴权：用户名与 argon2id 密码哈希取自配置（`[auth]` 段），
//! 不再有任何写死的默认账号。token 为 32 位十六进制随机串，内存 HashMap
//! 持有并落盘到状态目录，服务重启后仍认。

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use rand_core::OsRng;
use serde::{Deserialize, Serialize};

use crate::config::AuthSection;

const TOKEN_TTL_SECS: u64 = 7 * 24 * 3600;

/// 把明文密码转成 argon2id PHC 串。
pub fn hash_password(password: &str) -> Result<String, String> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|err| format!("argon2 哈希失败: {err}"))
}

/// 校验明文密码与 PHC 串。
pub fn verify_password(password: &str, phc: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(phc) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredToken {
    user: String,
    expiry: u64,
}

#[derive(Default, Serialize, Deserialize)]
struct TokenFile {
    tokens: HashMap<String, StoredToken>,
}

pub struct AuthManager {
    dir: PathBuf,
    username: RwLock<String>,
    password_hash: RwLock<String>,
    inner: Mutex<HashMap<String, StoredToken>>,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn random_token() -> String {
    let mut bytes = [0u8; 16];
    let entropy = fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes).map(|_| ()));
    if entropy.is_err() {
        let t = now_secs();
        bytes[..8].copy_from_slice(&t.to_le_bytes());
        bytes[8..16].copy_from_slice(&(std::process::id() as u64).to_le_bytes());
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl AuthManager {
    pub fn load(dir: PathBuf, auth: &AuthSection) -> Self {
        let mut tokens: HashMap<String, StoredToken> = fs::read_to_string(dir.join("tokens.json"))
            .ok()
            .and_then(|text| serde_json::from_str::<TokenFile>(&text).ok())
            .map(|file| file.tokens)
            .unwrap_or_default();

        let now = now_secs();
        tokens.retain(|_, entry| entry.expiry > now);

        let manager = Self {
            dir,
            username: RwLock::new(auth.username.clone()),
            password_hash: RwLock::new(auth.password_hash.clone()),
            inner: Mutex::new(tokens),
        };
        manager.persist();
        manager
    }

    /// 首次安装完成后写入账号（配置由调用方落盘）。
    pub fn set_credentials(&self, username: &str, password_hash: &str) {
        *self.username.write().unwrap() = username.to_string();
        *self.password_hash.write().unwrap() = password_hash.to_string();
    }

    pub fn username(&self) -> String {
        self.username.read().unwrap().clone()
    }

    /// 校验账密；成功返回 `(token, user, expires_in_secs)`。
    pub fn login(&self, user: &str, password: &str) -> Option<(String, String, u64)> {
        let expected_user = self.username();
        let phc = self.password_hash.read().unwrap().clone();
        if phc.is_empty() {
            // 未初始化时拒绝任何登录，避免"空密码即放行"。
            return None;
        }
        if !user.eq_ignore_ascii_case(&expected_user) {
            return None;
        }
        if !verify_password(password, &phc) {
            return None;
        }
        let token = random_token();
        let expiry = now_secs() + TOKEN_TTL_SECS;
        self.inner.lock().unwrap().insert(
            token.clone(),
            StoredToken {
                user: expected_user.clone(),
                expiry,
            },
        );
        self.persist();
        Some((token, expected_user, TOKEN_TTL_SECS))
    }

    /// 校验 token，返回用户名；过期或不存在返回 None。
    pub fn verify(&self, token: &str) -> Option<String> {
        let mut guard = self.inner.lock().unwrap();
        let now = now_secs();
        let Some(entry) = guard.get(token).cloned() else {
            return None;
        };
        if entry.expiry <= now {
            guard.remove(token);
            self.persist();
            return None;
        }
        Some(entry.user)
    }

    pub fn logout(&self, token: &str) {
        if self.inner.lock().unwrap().remove(token).is_some() {
            self.persist();
        }
    }

    fn persist(&self) {
        let file = TokenFile {
            tokens: self.inner.lock().unwrap().clone(),
        };
        let Ok(text) = serde_json::to_string_pretty(&file) else {
            return;
        };
        let tmp = self.dir.join("tokens.json.tmp");
        let final_path = self.dir.join("tokens.json");
        if fs::write(&tmp, text.as_bytes()).is_err() {
            return;
        }
        let _ = fs::rename(&tmp, &final_path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_and_verify() {
        let hash = hash_password("correct horse battery staple").unwrap();
        assert!(hash.starts_with("$argon2"));
        assert!(verify_password("correct horse battery staple", &hash));
        assert!(!verify_password("wrong", &hash));
    }

    #[test]
    fn empty_hash_rejects_everything() {
        let dir = std::env::temp_dir().join(format!("pd-auth-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let auth = AuthSection::default();
        let mgr = AuthManager::load(dir.clone(), &auth);
        assert!(mgr.login("admin", "").is_none());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn login_roundtrip() {
        let dir = std::env::temp_dir().join(format!("pd-auth2-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let auth = AuthSection {
            username: "simalth".into(),
            password_hash: hash_password("pandadesk-test").unwrap(),
        };
        let mgr = AuthManager::load(dir.clone(), &auth);
        let (token, user, _) = mgr.login("SIMALTH", "pandadesk-test").expect("应登录成功");
        assert_eq!(user, "simalth");
        assert_eq!(mgr.verify(&token).as_deref(), Some("simalth"));
        assert!(mgr.login("simalth", "bad").is_none());
        let _ = fs::remove_dir_all(dir);
    }
}
