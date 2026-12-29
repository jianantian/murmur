use super::{DeviceVault, NativeError};
use jni::{
    JNIEnv, JavaVM,
    objects::{JByteArray, JObject, JObjectArray, JString, JValue},
};
use std::{mem::ManuallyDrop, path::PathBuf};
use zeroize::Zeroizing;

const KEYSTORE_PROVIDER: &str = "AndroidKeyStore";
const CIPHER_TRANSFORMATION: &str = "AES/GCM/NoPadding";
const PURPOSE_ENCRYPT_DECRYPT: i32 = 1 | 2;
const CIPHER_ENCRYPT_MODE: i32 = 1;
const CIPHER_DECRYPT_MODE: i32 = 2;
const GCM_TAG_BITS: i32 = 128;
const FORMAT_VERSION: u8 = 1;

/// Device-bound credential storage backed by Android Keystore (AES-256-GCM)
/// and `Context.getNoBackupFilesDir()` so tokens never leave the device.
pub struct AndroidVault {
    alias: &'static str,
    file_name: &'static str,
}

impl AndroidVault {
    pub fn new(settings: &super::Settings) -> Self {
        if settings.config.client_id == super::STAGING_COMPAT_CLIENT {
            Self {
                alias: "com.murmur.app.emblem.native.v1.staging-compat",
                file_name: "emblem_native_v1_staging_compat.bin",
            }
        } else if settings.config.client_id == super::STAGING_QA_CLIENT {
            Self {
                alias: "com.murmur.app.emblem.native.v1.staging-qa",
                file_name: "emblem_native_v1_staging_qa.bin",
            }
        } else if settings.config.development {
            Self {
                alias: "com.murmur.app.emblem.native.v1.development",
                file_name: "emblem_native_v1_dev.bin",
            }
        } else if settings.config.issuer == super::STAGING_ISSUER {
            Self {
                alias: "com.murmur.app.emblem.native.v1.staging",
                file_name: "emblem_native_v1_staging.bin",
            }
        } else {
            Self {
                alias: "com.murmur.app.emblem.native.v1.production",
                file_name: "emblem_native_v1_prod.bin",
            }
        }
    }

    /// Only the OS may attest a verified association. No GMS lookup or network probe.
    pub fn staging_links_verified() -> bool {
        Self::with_jni(|env, context| {
            env.with_local_frame(16, |env| Self::verified_in_context(env, context))
        })
        .unwrap_or(false)
    }

    fn verified_in_context(
        env: &mut JNIEnv<'_>,
        context: &JObject<'_>,
    ) -> jni::errors::Result<bool> {
        if env
            .get_static_field("android/os/Build$VERSION", "SDK_INT", "I")?
            .i()?
            < 31
        {
            return Ok(false);
        }
        let class = env.find_class("android/content/pm/verify/domain/DomainVerificationManager")?;
        let manager = env
            .call_method(
                context,
                "getSystemService",
                "(Ljava/lang/Class;)Ljava/lang/Object;",
                &[JValue::Object(&class)],
            )?
            .l()?;
        if manager.is_null() {
            return Ok(false);
        }
        let name = env
            .call_method(context, "getPackageName", "()Ljava/lang/String;", &[])?
            .l()?;
        let state = env.call_method(&manager, "getDomainVerificationUserState",
            "(Ljava/lang/String;)Landroid/content/pm/verify/domain/DomainVerificationUserState;",
            &[JValue::Object(&name)])?.l()?;
        if state.is_null()
            || !env
                .call_method(&state, "isLinkHandlingAllowed", "()Z", &[])?
                .z()?
        {
            return Ok(false);
        }
        let map = env
            .call_method(&state, "getHostToStateMap", "()Ljava/util/Map;", &[])?
            .l()?;
        let expected_host = reqwest::Url::parse(super::ONLINE_PRIMARY_CALLBACK)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or_default();
        if expected_host.is_empty() {
            return Ok(false);
        }
        let host = env.new_string(&expected_host)?;
        let entry = env
            .call_method(
                &map,
                "get",
                "(Ljava/lang/Object;)Ljava/lang/Object;",
                &[JValue::Object(&host)],
            )?
            .l()?;
        if entry.is_null() {
            return Ok(false);
        }
        let verified = env
            .get_static_field(
                "android/content/pm/verify/domain/DomainVerificationUserState",
                "DOMAIN_STATE_VERIFIED",
                "I",
            )?
            .i()?;
        Ok(env.call_method(&entry, "intValue", "()I", &[])?.i()? == verified)
    }

    fn with_jni<T>(
        f: impl FnOnce(&mut JNIEnv<'_>, &JObject<'_>) -> jni::errors::Result<T>,
    ) -> Result<T, NativeError> {
        let ctx = ndk_context::android_context();
        let vm_ptr = ctx.vm();
        let ctx_ptr = ctx.context();
        if vm_ptr.is_null() || ctx_ptr.is_null() {
            return Err(NativeError::Storage);
        }
        // SAFETY: NSH initializes `ndk_context` once with a valid process-lifetime
        // JavaVM pointer and a global Application Context reference.
        let vm = unsafe { JavaVM::from_raw(vm_ptr.cast()) }.map_err(|_| NativeError::Storage)?;
        let mut env = vm
            .attach_current_thread()
            .map_err(|_| NativeError::Storage)?;
        // Wrap the borrowed global ref in ManuallyDrop so Drop never calls DeleteLocalRef on it.
        let context = ManuallyDrop::new(unsafe { JObject::from_raw(ctx_ptr.cast()) });
        match f(&mut env, &context) {
            Ok(value) => Ok(value),
            Err(_) => {
                let _ = env.exception_clear();
                Err(NativeError::Storage)
            }
        }
    }

    fn vault_path(
        &self,
        env: &mut JNIEnv<'_>,
        context: &JObject<'_>,
    ) -> jni::errors::Result<PathBuf> {
        let dir = env
            .call_method(context, "getNoBackupFilesDir", "()Ljava/io/File;", &[])?
            .l()?;
        let path_obj = env
            .call_method(&dir, "getAbsolutePath", "()Ljava/lang/String;", &[])?
            .l()?;
        let path_jstr = JString::from(path_obj);
        let path: String = env.get_string(&path_jstr)?.into();
        Ok(PathBuf::from(path).join(self.file_name))
    }

    fn load_or_create_key<'local>(
        &self,
        env: &mut JNIEnv<'local>,
        create: bool,
    ) -> jni::errors::Result<Option<JObject<'local>>> {
        let provider = env.new_string(KEYSTORE_PROVIDER)?;
        let ks = env
            .call_static_method(
                "java/security/KeyStore",
                "getInstance",
                "(Ljava/lang/String;)Ljava/security/KeyStore;",
                &[JValue::Object(&provider)],
            )?
            .l()?;
        let null_obj = JObject::null();
        env.call_method(
            &ks,
            "load",
            "(Ljava/security/KeyStore$LoadStoreParameter;)V",
            &[JValue::Object(&null_obj)],
        )?;

        let alias = env.new_string(self.alias)?;
        let exists = env
            .call_method(
                &ks,
                "containsAlias",
                "(Ljava/lang/String;)Z",
                &[JValue::Object(&alias)],
            )?
            .z()?;

        if exists {
            let key = env
                .call_method(
                    &ks,
                    "getKey",
                    "(Ljava/lang/String;[C)Ljava/security/Key;",
                    &[JValue::Object(&alias), JValue::Object(&null_obj)],
                )?
                .l()?;
            if !key.is_null() {
                return Ok(Some(key));
            }
        }

        if !create {
            return Ok(None);
        }

        let alg = env.new_string("AES")?;
        let kg = env
            .call_static_method(
                "javax/crypto/KeyGenerator",
                "getInstance",
                "(Ljava/lang/String;Ljava/lang/String;)Ljavax/crypto/KeyGenerator;",
                &[JValue::Object(&alg), JValue::Object(&provider)],
            )?
            .l()?;

        let builder = env.new_object(
            "android/security/keystore/KeyGenParameterSpec$Builder",
            "(Ljava/lang/String;I)V",
            &[JValue::Object(&alias), JValue::Int(PURPOSE_ENCRYPT_DECRYPT)],
        )?;

        let modes = string_array(env, &["GCM"])?;
        let _ = env
            .call_method(
                &builder,
                "setBlockModes",
                "([Ljava/lang/String;)Landroid/security/keystore/KeyGenParameterSpec$Builder;",
                &[JValue::Object(&modes)],
            )?
            .l()?;

        let paddings = string_array(env, &["NoPadding"])?;
        let _ = env
            .call_method(
                &builder,
                "setEncryptionPaddings",
                "([Ljava/lang/String;)Landroid/security/keystore/KeyGenParameterSpec$Builder;",
                &[JValue::Object(&paddings)],
            )?
            .l()?;

        let _ = env
            .call_method(
                &builder,
                "setKeySize",
                "(I)Landroid/security/keystore/KeyGenParameterSpec$Builder;",
                &[JValue::Int(256)],
            )?
            .l()?;

        let spec = env
            .call_method(
                &builder,
                "build",
                "()Landroid/security/keystore/KeyGenParameterSpec;",
                &[],
            )?
            .l()?;

        env.call_method(
            &kg,
            "init",
            "(Ljava/security/spec/AlgorithmParameterSpec;)V",
            &[JValue::Object(&spec)],
        )?;

        let key = env
            .call_method(&kg, "generateKey", "()Ljavax/crypto/SecretKey;", &[])?
            .l()?;
        Ok(Some(key))
    }
}

fn string_array<'local>(
    env: &mut JNIEnv<'local>,
    values: &[&str],
) -> jni::errors::Result<JObjectArray<'local>> {
    let array = env.new_object_array(values.len() as i32, "java/lang/String", JObject::null())?;
    for (index, value) in values.iter().enumerate() {
        let item = env.new_string(value)?;
        env.set_object_array_element(&array, index as i32, item)?;
    }
    Ok(array)
}

impl DeviceVault for AndroidVault {
    fn read(&self) -> Result<Option<Zeroizing<Vec<u8>>>, NativeError> {
        Self::with_jni(|env, context| {
            let path = self.vault_path(env, context)?;
            let raw = match std::fs::read(&path) {
                Ok(bytes) => bytes,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(_) => return Err(jni::errors::Error::JavaException),
            };
            if raw.len() < 3 || raw[0] != FORMAT_VERSION {
                return Err(jni::errors::Error::JavaException);
            }
            let iv_len = raw[1] as usize;
            if iv_len == 0 || raw.len() <= 2 + iv_len {
                return Err(jni::errors::Error::JavaException);
            }
            let iv = &raw[2..2 + iv_len];
            let ciphertext = &raw[2 + iv_len..];

            let Some(key) = self.load_or_create_key(env, false)? else {
                return Err(jni::errors::Error::JavaException);
            };

            let transformation = env.new_string(CIPHER_TRANSFORMATION)?;
            let cipher = env
                .call_static_method(
                    "javax/crypto/Cipher",
                    "getInstance",
                    "(Ljava/lang/String;)Ljavax/crypto/Cipher;",
                    &[JValue::Object(&transformation)],
                )?
                .l()?;

            let iv_arr = env.byte_array_from_slice(iv)?;
            let gcm_spec = env.new_object(
                "javax/crypto/spec/GCMParameterSpec",
                "(I[B)V",
                &[JValue::Int(GCM_TAG_BITS), JValue::Object(&iv_arr)],
            )?;

            env.call_method(
                &cipher,
                "init",
                "(ILjava/security/Key;Ljava/security/spec/AlgorithmParameterSpec;)V",
                &[
                    JValue::Int(CIPHER_DECRYPT_MODE),
                    JValue::Object(&key),
                    JValue::Object(&gcm_spec),
                ],
            )?;

            let ct_arr = env.byte_array_from_slice(ciphertext)?;
            let plain_obj = env
                .call_method(&cipher, "doFinal", "([B)[B", &[JValue::Object(&ct_arr)])?
                .l()?;
            let plain = env.convert_byte_array(JByteArray::from(plain_obj))?;
            Ok(Some(Zeroizing::new(plain)))
        })
    }

    fn replace(&self, record: Option<&[u8]>) -> Result<(), NativeError> {
        Self::with_jni(|env, context| {
            let path = self.vault_path(env, context)?;
            let Some(bytes) = record else {
                return match std::fs::remove_file(&path) {
                    Ok(()) => Ok(()),
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
                    Err(_) => Err(jni::errors::Error::JavaException),
                };
            };

            let Some(key) = self.load_or_create_key(env, true)? else {
                return Err(jni::errors::Error::JavaException);
            };

            let transformation = env.new_string(CIPHER_TRANSFORMATION)?;
            let cipher = env
                .call_static_method(
                    "javax/crypto/Cipher",
                    "getInstance",
                    "(Ljava/lang/String;)Ljavax/crypto/Cipher;",
                    &[JValue::Object(&transformation)],
                )?
                .l()?;

            env.call_method(
                &cipher,
                "init",
                "(ILjava/security/Key;)V",
                &[JValue::Int(CIPHER_ENCRYPT_MODE), JValue::Object(&key)],
            )?;

            let iv_obj = env.call_method(&cipher, "getIV", "()[B", &[])?.l()?;
            let iv = env.convert_byte_array(JByteArray::from(iv_obj))?;
            if iv.is_empty() || iv.len() > u8::MAX as usize {
                return Err(jni::errors::Error::JavaException);
            }

            let plain_arr = env.byte_array_from_slice(bytes)?;
            let ct_obj = env
                .call_method(&cipher, "doFinal", "([B)[B", &[JValue::Object(&plain_arr)])?
                .l()?;
            let ct = env.convert_byte_array(JByteArray::from(ct_obj))?;

            let mut out = Vec::with_capacity(2 + iv.len() + ct.len());
            out.push(FORMAT_VERSION);
            out.push(iv.len() as u8);
            out.extend_from_slice(&iv);
            out.extend_from_slice(&ct);

            let tmp = path.with_extension("tmp");
            if std::fs::write(&tmp, &out).is_err() || std::fs::rename(&tmp, &path).is_err() {
                let _ = std::fs::remove_file(&tmp);
                return Err(jni::errors::Error::JavaException);
            }
            Ok(())
        })
    }
}
