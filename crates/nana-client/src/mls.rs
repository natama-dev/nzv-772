use crate::storage::SqliteStorage;
use nana_core::MEDIA_EXPORTER_LABEL;
use openmls::prelude::{tls_codec::*, *};
use openmls_basic_credential::SignatureKeyPair;
use openmls_rust_crypto::RustCrypto;
use openmls_traits::OpenMlsProvider;

pub struct NanaProvider {
    crypto: RustCrypto,
    storage: SqliteStorage,
}

impl NanaProvider {
    pub fn new(storage: SqliteStorage) -> Self {
        Self {
            crypto: RustCrypto::default(),
            storage,
        }
    }

    pub fn storage(&self) -> &SqliteStorage {
        &self.storage
    }
}

impl OpenMlsProvider for NanaProvider {
    type CryptoProvider = RustCrypto;
    type RandProvider = RustCrypto;
    type StorageProvider = SqliteStorage;

    fn storage(&self) -> &Self::StorageProvider {
        &self.storage
    }

    fn crypto(&self) -> &Self::CryptoProvider {
        &self.crypto
    }

    fn rand(&self) -> &Self::RandProvider {
        &self.crypto
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MlsReceived {
    Application(Vec<u8>),
    CommitMerged,
    Other,
}

const SIGNER_PUBLIC_KEY_META: &str = "mls_signer_public_key";
const GROUP_ID_META: &str = "mls_group_id";

pub struct MlsParty {
    provider: NanaProvider,
    signer: SignatureKeyPair,
    credential_with_key: CredentialWithKey,
    group: Option<MlsGroup>,
}

impl MlsParty {
    pub fn new(identity: &[u8]) -> Result<Self, String> {
        let storage = SqliteStorage::in_memory().map_err(|error| error.to_string())?;
        Self::from_storage(storage, identity)
    }

    pub fn open(path: &str, identity: &[u8]) -> Result<Self, String> {
        let storage = SqliteStorage::open(path).map_err(|error| error.to_string())?;
        Self::from_storage(storage, identity)
    }

    fn from_storage(storage: SqliteStorage, identity: &[u8]) -> Result<Self, String> {
        let ciphersuite = Ciphersuite::MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519;
        let provider = NanaProvider::new(storage);
        let signer = match provider
            .storage()
            .meta_get(SIGNER_PUBLIC_KEY_META)
            .map_err(|error| error.to_string())?
        {
            Some(public_key) => SignatureKeyPair::read(
                provider.storage(),
                &public_key,
                ciphersuite.signature_algorithm(),
            )
            .ok_or("stored signer not found")?,
            None => {
                let signer = SignatureKeyPair::new(ciphersuite.signature_algorithm())
                    .map_err(|error| error.to_string())?;
                signer
                    .store(provider.storage())
                    .map_err(|error| error.to_string())?;
                provider
                    .storage()
                    .meta_set(SIGNER_PUBLIC_KEY_META, signer.public())
                    .map_err(|error| error.to_string())?;
                signer
            }
        };
        let credential = BasicCredential::new(identity.to_vec());
        let credential_with_key = CredentialWithKey {
            credential: credential.into(),
            signature_key: signer.public().into(),
        };
        let group = match provider
            .storage()
            .meta_get(GROUP_ID_META)
            .map_err(|error| error.to_string())?
        {
            Some(group_id_bytes) => {
                let group_id = GroupId::from_slice(&group_id_bytes);
                MlsGroup::load(provider.storage(), &group_id)
                    .map_err(|error| error.to_string())?
            }
            None => None,
        };
        Ok(Self {
            provider,
            signer,
            credential_with_key,
            group,
        })
    }

    pub fn storage(&self) -> &SqliteStorage {
        self.provider.storage()
    }

    fn remember_group_id(&self) -> Result<(), String> {
        if let Some(group) = &self.group {
            self.provider
                .storage()
                .meta_set(GROUP_ID_META, group.group_id().as_slice())
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    pub fn create_key_package(&self) -> Result<Vec<u8>, String> {
        let ciphersuite = Ciphersuite::MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519;
        let bundle = KeyPackage::builder()
            .build(
                ciphersuite,
                &self.provider,
                &self.signer,
                self.credential_with_key.clone(),
            )
            .map_err(|error| error.to_string())?;
        bundle
            .key_package()
            .tls_serialize_detached()
            .map_err(|error| error.to_string())
    }

    pub fn create_group(&mut self) -> Result<(), String> {
        let ciphersuite = Ciphersuite::MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519;
        let config = MlsGroupCreateConfig::builder()
            .ciphersuite(ciphersuite)
            .use_ratchet_tree_extension(true)
            .build();
        let group = MlsGroup::new(
            &self.provider,
            &self.signer,
            &config,
            self.credential_with_key.clone(),
        )
        .map_err(|error| error.to_string())?;
        self.group = Some(group);
        self.remember_group_id()
    }

    pub fn add_partner(&mut self, key_package_bytes: &[u8]) -> Result<(Vec<u8>, Vec<u8>), String> {
        let key_package = KeyPackageIn::tls_deserialize_exact(key_package_bytes)
            .map_err(|error| error.to_string())?
            .validate(self.provider.crypto(), ProtocolVersion::Mls10)
            .map_err(|error| error.to_string())?;
        let group = self.group.as_mut().ok_or("group not created")?;
        let (commit, welcome, _group_info) = group
            .add_members(&self.provider, &self.signer, &[key_package])
            .map_err(|error| error.to_string())?;
        let welcome_bytes = welcome
            .tls_serialize_detached()
            .map_err(|error| error.to_string())?;
        let commit_bytes = commit
            .tls_serialize_detached()
            .map_err(|error| error.to_string())?;
        group
            .merge_pending_commit(&self.provider)
            .map_err(|error| error.to_string())?;
        Ok((welcome_bytes, commit_bytes))
    }

    pub fn join_group(&mut self, welcome_bytes: &[u8]) -> Result<(), String> {
        let message = MlsMessageIn::tls_deserialize_exact(welcome_bytes)
            .map_err(|error| error.to_string())?;
        let welcome = match message.extract() {
            MlsMessageBodyIn::Welcome(welcome) => welcome,
            _ => return Err("expected welcome message".to_string()),
        };
        let staged = StagedWelcome::new_from_welcome(
            &self.provider,
            &MlsGroupJoinConfig::default(),
            welcome,
            None,
        )
        .map_err(|error| error.to_string())?;
        let group = staged
            .into_group(&self.provider)
            .map_err(|error| error.to_string())?;
        self.group = Some(group);
        self.remember_group_id()
    }

    pub fn encrypt(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, String> {
        let group = self.group.as_mut().ok_or("group not joined")?;
        let message = group
            .create_message(&self.provider, &self.signer, plaintext)
            .map_err(|error| error.to_string())?;
        message
            .tls_serialize_detached()
            .map_err(|error| error.to_string())
    }

    pub fn decrypt(&mut self, bytes: &[u8]) -> Result<MlsReceived, String> {
        let message = MlsMessageIn::tls_deserialize_exact(bytes)
            .map_err(|error| error.to_string())?;
        let protocol_message = message
            .try_into_protocol_message()
            .map_err(|error| error.to_string())?;
        let group = self.group.as_mut().ok_or("group not joined")?;
        let processed = group
            .process_message(&self.provider, protocol_message)
            .map_err(|error| error.to_string())?;
        match processed.into_content() {
            ProcessedMessageContent::ApplicationMessage(app_message) => {
                Ok(MlsReceived::Application(app_message.into_bytes()))
            }
            ProcessedMessageContent::StagedCommitMessage(staged_commit) => {
                group
                    .merge_staged_commit(&self.provider, *staged_commit)
                    .map_err(|error| error.to_string())?;
                Ok(MlsReceived::CommitMerged)
            }
            _ => Ok(MlsReceived::Other),
        }
    }

    pub fn exporter_secret(&self, context: &[u8]) -> Result<Vec<u8>, String> {
        self.exporter_secret_label(MEDIA_EXPORTER_LABEL, context)
    }

    pub fn exporter_secret_label(&self, label: &str, context: &[u8]) -> Result<Vec<u8>, String> {
        let group = self.group.as_ref().ok_or("group not joined")?;
        group
            .export_secret(self.provider.crypto(), label, context, 32)
            .map_err(|error| error.to_string())
    }

    pub fn has_group(&self) -> bool {
        self.group.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_party_group_roundtrip_and_exporter() {
        let mut alice = MlsParty::new(b"account-1").unwrap();
        let mut bob = MlsParty::new(b"account-2").unwrap();
        let bob_package = bob.create_key_package().unwrap();
        alice.create_group().unwrap();
        let (welcome, _commit) = alice.add_partner(&bob_package).unwrap();
        bob.join_group(&welcome).unwrap();
        let from_alice = alice.encrypt(b"hello bob").unwrap();
        assert_eq!(
            bob.decrypt(&from_alice).unwrap(),
            MlsReceived::Application(b"hello bob".to_vec())
        );
        let from_bob = bob.encrypt(b"hello alice").unwrap();
        assert_eq!(
            alice.decrypt(&from_bob).unwrap(),
            MlsReceived::Application(b"hello alice".to_vec())
        );
        let secret_a = alice.exporter_secret(b"room-1").unwrap();
        let secret_b = bob.exporter_secret(b"room-1").unwrap();
        assert_eq!(secret_a, secret_b);
        assert_eq!(secret_a.len(), 32);
        assert_ne!(secret_a, alice.exporter_secret(b"room-2").unwrap());
    }

    #[test]
    fn group_survives_restart_with_durable_storage() {
        let dir = std::env::temp_dir().join(format!(
            "nana-mls-restart-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let alice_path = dir.join("alice.db").to_string_lossy().to_string();
        let bob_path = dir.join("bob.db").to_string_lossy().to_string();
        let mut alice = MlsParty::open(&alice_path, b"account-1").unwrap();
        let mut bob = MlsParty::open(&bob_path, b"account-2").unwrap();
        let bob_package = bob.create_key_package().unwrap();
        alice.create_group().unwrap();
        let (welcome, _commit) = alice.add_partner(&bob_package).unwrap();
        bob.join_group(&welcome).unwrap();
        let before = alice.encrypt(b"before restart").unwrap();
        assert_eq!(
            bob.decrypt(&before).unwrap(),
            MlsReceived::Application(b"before restart".to_vec())
        );
        drop(alice);
        drop(bob);
        let mut alice = MlsParty::open(&alice_path, b"account-1").unwrap();
        let mut bob = MlsParty::open(&bob_path, b"account-2").unwrap();
        assert!(alice.has_group());
        assert!(bob.has_group());
        let after_a = alice.encrypt(b"after restart a").unwrap();
        assert_eq!(
            bob.decrypt(&after_a).unwrap(),
            MlsReceived::Application(b"after restart a".to_vec())
        );
        let after_b = bob.encrypt(b"after restart b").unwrap();
        assert_eq!(
            alice.decrypt(&after_b).unwrap(),
            MlsReceived::Application(b"after restart b".to_vec())
        );
        assert_eq!(
            alice.exporter_secret(b"room").unwrap(),
            bob.exporter_secret(b"room").unwrap()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
