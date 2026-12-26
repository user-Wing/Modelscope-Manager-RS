//! The keyring holds a random profile key. The database stores authenticated ciphertext.
use anyhow::{Context, Result, ensure};
use fs2::FileExt;
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
use std::{
    env, fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    sync::OnceLock,
};

pub fn linux_data_dir() -> PathBuf {
    env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| {
            PathBuf::from(env::var_os("HOME").expect("HOME is required")).join(".local/share")
        })
        .join("modelscope-manager")
}

fn profile_key(decrypt: bool) -> Result<&'static aead::LessSafeKey> {
    static KEY: OnceLock<aead::LessSafeKey> = OnceLock::new();
    if let Some(key) = KEY.get() {
        return Ok(key);
    }
    let data = linux_data_dir();
    fs::create_dir_all(&data)?;
    let lock = fs::File::open(&data)?;
    lock.lock_exclusive()?;
    let marker = data.join("key-id");
    let existing = marker.try_exists()?;
    ensure!(existing || !decrypt, "找不到密钥标识，请重新登录");
    let id = if existing {
        uuid::Uuid::parse_str(&fs::read_to_string(&marker)?)?
    } else {
        uuid::Uuid::new_v4()
    }
    .to_string();
    let mut command = Command::new("/usr/bin/secret-tool");
    if existing {
        command.arg("lookup");
    } else {
        command
            .args(["store", "--label=ModelScope Manager"])
            .stdin(Stdio::piped());
    }
    command.args(["application", "modelscope-manager", "profile", &id]);
    let key = if existing {
        let output = command.output().context("请安装 libsecret-tools")?;
        ensure!(output.status.success(), "请解锁系统密钥环并检查当前用户");
        output.stdout
    } else {
        let mut key = vec![0; 32];
        SystemRandom::new()
            .fill(&mut key)
            .map_err(|_| anyhow::anyhow!("随机密钥生成失败"))?;
        let mut child = command.spawn().context("请安装 libsecret-tools")?;
        child.stdin.take().unwrap().write_all(&key)?;
        ensure!(
            child.wait()?.success(),
            "无法保存密钥，请启动并解锁系统密钥环"
        );
        fs::write(marker, id)?;
        key
    };
    let key = aead::UnboundKey::new(&aead::AES_256_GCM, &key)
        .map_err(|_| anyhow::anyhow!("系统密钥环数据无效"))?;
    Ok(KEY.get_or_init(|| aead::LessSafeKey::new(key)))
}

pub fn linux_secret(bytes: &[u8], decrypt: bool, purpose: &[u8]) -> Result<Vec<u8>> {
    let key = profile_key(decrypt)?;
    let aad = aead::Aad::from(purpose);
    if decrypt {
        let (nonce, body) = bytes
            .split_at_checked(aead::NONCE_LEN)
            .context("凭据不完整")?;
        let mut body = body.to_vec();
        let nonce = aead::Nonce::assume_unique_for_key(nonce.try_into()?);
        Ok(key
            .open_in_place(nonce, aad, &mut body)
            .map_err(|_| anyhow::anyhow!("凭据验证失败"))?
            .to_vec())
    } else {
        let mut nonce = [0; aead::NONCE_LEN];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| anyhow::anyhow!("随机数生成失败"))?;
        let mut body = bytes.to_vec();
        key.seal_in_place_append_tag(aead::Nonce::assume_unique_for_key(nonce), aad, &mut body)
            .map_err(|_| anyhow::anyhow!("凭据加密失败"))?;
        Ok([nonce.as_slice(), &body].concat())
    }
}

#[cfg(test)]
#[test]
fn keyring_roundtrip_and_authentication() -> Result<()> {
    let mut sealed = linux_secret(b"fixture", false, b"import-url")?;
    assert_eq!(linux_secret(&sealed, true, b"import-url")?, b"fixture");
    assert!(linux_secret(&sealed, true, b"account").is_err());
    sealed[0] ^= 1;
    assert!(linux_secret(&sealed, true, b"import-url").is_err());
    Ok(())
}
