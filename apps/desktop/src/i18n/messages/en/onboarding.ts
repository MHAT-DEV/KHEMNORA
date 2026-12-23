// First-launch vault setup: create, open, unlock, convert and recover.
export const onboarding = {
  "onboarding.title": "Set up your vault",
  "onboarding.subtitle":
    "Your knowledge stays on this device. Create or open a vault before KHEMNORA starts.",
  "onboarding.pathLabel": "Vault location",
  "onboarding.pathHint":
    "The folder that holds the database, configuration and backups.",
  "onboarding.createEncryptedTitle": "Create an encrypted vault",
  "onboarding.createEncryptedBody":
    "Recommended. The database is encrypted at rest. A recovery key is shown once; the everyday key stays in the Windows credential store.",
  "onboarding.createEncrypted": "Create encrypted vault",
  "onboarding.openExistingTitle": "Open an existing vault",
  "onboarding.openExistingBody":
    "Use this for a vault made by an earlier KHEMNORA version, the CLI or another installation.",
  "onboarding.openExisting": "Open vault",
  "onboarding.lockedTitle": "Unlock your vault",
  "onboarding.lockedBody":
    "This vault is encrypted. Unlock it with your recovery key, or with the Windows credential if this is the same user account that created it.",
  "onboarding.recoveryKeyLabel": "Recovery key",
  "onboarding.recoveryKeyPlaceholder":
    "64 hex characters; dashes and spaces are ignored",
  "onboarding.unlock": "Unlock",
  "onboarding.unlockWithCredential": "Use Windows credential",
  "onboarding.legacyTitle": "This vault is not encrypted",
  "onboarding.legacyBody":
    "The existing database is stored in plaintext. You can open it as-is, or convert it now. Conversion keeps a verified plaintext backup and the original vault, and shows a recovery key once.",
  "onboarding.openLegacy": "Open without encrypting",
  "onboarding.convert": "Encrypt this vault",
  "onboarding.convertConfirm":
    "I understand a recovery key will be shown once and that a plaintext backup is kept.",
  "onboarding.interruptedTitle": "Vault recovery needed",
  "onboarding.interruptedBody":
    "KHEMNORA found files from an unfinished operation. Recovery never deletes a database; it restores or promotes what is already there.",
  "onboarding.recover": "Run recovery",
  "onboarding.recoverDone": "Recovery finished",
  "onboarding.plaintextAdvanced": "Advanced: create an unencrypted vault",
  "onboarding.plaintextWarning":
    "An unencrypted vault can be read by anything that can read your user files. Use it only for compatibility.",
  "onboarding.plaintextConfirm":
    "I understand this vault will not be encrypted at rest.",
  "onboarding.createPlaintext": "Create unencrypted vault",
  "onboarding.recoveryTitle": "Save your recovery key",
  "onboarding.recoveryBody":
    "This key is the only way to open the vault if the Windows credential is lost. It is shown once and never stored by KHEMNORA.",
  "onboarding.recoveryStored":
    "I stored the recovery key in a safe place.",
  "onboarding.continue": "Continue",
  "onboarding.copy": "Copy key",
  "onboarding.copied": "Copied",
  "onboarding.backupKept": "Plaintext backup kept at {path}",
  "onboarding.originalKept": "Original vault kept at {path}",
  "onboarding.plaintextCreatedTitle": "Unencrypted vault created",
  "onboarding.plaintextCreatedBody":
    "You can convert it to encrypted storage later from vault recovery.",
  "onboarding.retry": "Retry",
  "onboarding.busy": "Working…",
  "onboarding.pathRequired": "Choose a vault folder first.",
  "onboarding.stateUninitialized": "No vault yet",
  "onboarding.stateEncrypted": "Encrypted vault",
  "onboarding.statePlaintext": "Unencrypted vault",
  "onboarding.stateInterrupted": "Interrupted operation",
  "onboarding.stateNeedsRecovery": "Recovery needed",
};
