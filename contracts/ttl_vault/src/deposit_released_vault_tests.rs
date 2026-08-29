//! Tests for Issue #1282: deposit must reject vaults that are no longer in
//! active (Locked) state.
//!
//! Covered states:
//!   * `ReleaseStatus::Released`       → `ContractError::AlreadyReleased`
//!   * `ReleaseStatus::Cancelled`      → `ContractError::AlreadyReleased`
//!   * `ReleaseStatus::EmergencyFrozen`→ `ContractError::VaultFrozen`

#![cfg(test)]

extern crate alloc;

use super::*;
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token::StellarAssetClient,
    Address, Env,
};

// ---------------------------------------------------------------------------
// Shared setup
// ---------------------------------------------------------------------------

fn setup() -> (
    Env,
    Address, // owner
    Address, // beneficiary
    Address, // admin
    Address, // token_address
    TtlVaultContractClient<'static>,
) {
    let env = Env::default();
    env.mock_all_auths();

    let owner = Address::generate(&env);
    let beneficiary = Address::generate(&env);
    let admin = Address::generate(&env);

    let token_admin = Address::generate(&env);
    let token_address = env
        .register_stellar_asset_contract_v2(token_admin)
        .address();
    // Mint enough for initial deposit + the attempted deposit after release
    StellarAssetClient::new(&env, &token_address).mint(&owner, &10_000_000);

    let contract_address = env.register_contract(None, TtlVaultContract);
    let client = TtlVaultContractClient::new(&env, &contract_address);
    client.initialize(&token_address, &admin);

    let client: TtlVaultContractClient<'static> = unsafe { core::mem::transmute(client) };

    (env, owner, beneficiary, admin, token_address, client)
}

// ---------------------------------------------------------------------------
// Released vault
// ---------------------------------------------------------------------------

/// Issue #1282: deposit into a Released vault must be rejected with AlreadyReleased.
///
/// Steps:
///   1. Create a vault with a short check-in interval.
///   2. Make an initial deposit.
///   3. Advance the ledger past the check-in deadline so the vault has expired.
///   4. Call `trigger_release` — vault status becomes `Released`.
///   5. Attempt another deposit and assert it fails with `AlreadyReleased`.
#[test]
#[should_panic(expected = "AlreadyReleased")]
fn test_deposit_on_released_vault_returns_already_released() {
    let (env, owner, beneficiary, _admin, _token_address, client) = setup();

    // Short interval so we can expire it easily
    let interval = 1_000u64;
    let vault_id = client.create_vault(&owner, &beneficiary, &interval, &None);

    // Fund the vault before releasing it
    client.deposit(&vault_id, &owner, &1_000_000i128);

    // Expire the vault: advance ledger timestamp past last_check_in + interval
    env.ledger()
        .with_mut(|l| l.timestamp = l.timestamp + interval + 1);

    // Release the vault
    client.trigger_release(&vault_id);
    assert_eq!(
        client.get_vault(&vault_id).status,
        ReleaseStatus::Released,
        "Vault should be in Released state after trigger_release"
    );

    // Attempt deposit — must panic with AlreadyReleased
    client.deposit(&vault_id, &owner, &500_000i128);
}

/// Issue #1282: try_deposit on a Released vault returns Err(AlreadyReleased)
/// without panicking, confirming the error code is correct.
#[test]
fn test_try_deposit_on_released_vault_returns_err_already_released() {
    let (env, owner, beneficiary, _admin, _token_address, client) = setup();

    let interval = 1_000u64;
    let vault_id = client.create_vault(&owner, &beneficiary, &interval, &None);

    client.deposit(&vault_id, &owner, &1_000_000i128);

    env.ledger()
        .with_mut(|l| l.timestamp = l.timestamp + interval + 1);
    client.trigger_release(&vault_id);

    let result = client.try_deposit(&vault_id, &owner, &500_000i128);
    assert!(
        result.is_err(),
        "Deposit into Released vault must return an error"
    );
    assert_eq!(
        result.unwrap_err().unwrap(),
        soroban_sdk::Error::from_contract_error(ContractError::AlreadyReleased as u32),
        "Error must be AlreadyReleased"
    );
}

// ---------------------------------------------------------------------------
// Cancelled vault
// ---------------------------------------------------------------------------

/// Issue #1282: deposit into a Cancelled vault must be rejected with AlreadyReleased.
///
/// Steps:
///   1. Create a vault.
///   2. Call `cancel_vault` as the owner — vault status becomes `Cancelled`.
///   3. Attempt a deposit and assert it fails with `AlreadyReleased`.
#[test]
#[should_panic(expected = "AlreadyReleased")]
fn test_deposit_on_cancelled_vault_returns_already_released() {
    let (env, owner, beneficiary, _admin, _token_address, client) = setup();

    let interval = 1_000u64;
    let vault_id = client.create_vault(&owner, &beneficiary, &interval, &None);

    // Cancel the vault as owner (no prior deposit needed for cancellation)
    client.cancel_vault(&vault_id, &owner);
    assert_eq!(
        client.get_vault(&vault_id).status,
        ReleaseStatus::Cancelled,
        "Vault should be in Cancelled state after cancel_vault"
    );

    // Attempt deposit — must panic with AlreadyReleased
    client.deposit(&vault_id, &owner, &500_000i128);
}

/// Issue #1282: try_deposit on a Cancelled vault returns Err(AlreadyReleased).
#[test]
fn test_try_deposit_on_cancelled_vault_returns_err_already_released() {
    let (_env, owner, beneficiary, _admin, _token_address, client) = setup();

    let interval = 1_000u64;
    let vault_id = client.create_vault(&owner, &beneficiary, &interval, &None);

    client.cancel_vault(&vault_id, &owner);

    let result = client.try_deposit(&vault_id, &owner, &500_000i128);
    assert!(
        result.is_err(),
        "Deposit into Cancelled vault must return an error"
    );
    assert_eq!(
        result.unwrap_err().unwrap(),
        soroban_sdk::Error::from_contract_error(ContractError::AlreadyReleased as u32),
        "Error must be AlreadyReleased"
    );
}

// ---------------------------------------------------------------------------
// EmergencyFrozen vault
// ---------------------------------------------------------------------------

/// Issue #1282: deposit into an EmergencyFrozen vault must be rejected with VaultFrozen,
/// NOT the misleading AlreadyReleased error that the generic != Locked guard would give.
///
/// EmergencyFrozen is set by directly writing the vault status (the contract has no
/// public entry-point that transitions a vault into this state — it is a reserved
/// sentinel — so direct storage manipulation mirrors the pattern used in
/// vault_archiving_tests.rs).
#[test]
#[should_panic(expected = "VaultFrozen")]
fn test_deposit_on_emergency_frozen_vault_returns_vault_frozen() {
    let (env, owner, beneficiary, _admin, _token_address, client) = setup();

    let interval = 1_000u64;
    let vault_id = client.create_vault(&owner, &beneficiary, &interval, &None);

    // Directly set the vault status to EmergencyFrozen via storage (same technique
    // used by vault_archiving_tests.rs to place a vault in a terminal state).
    let mut vault = client.get_vault(&vault_id);
    vault.status = ReleaseStatus::EmergencyFrozen;
    env.as_contract(&client.address, || {
        let key = StorageKey::Vault(vault_id);
        env.storage().persistent().set(&key, &vault);
    });

    assert_eq!(
        client.get_vault(&vault_id).status,
        ReleaseStatus::EmergencyFrozen,
        "Vault should be in EmergencyFrozen state"
    );

    // Attempt deposit — must panic with VaultFrozen, not AlreadyReleased
    client.deposit(&vault_id, &owner, &500_000i128);
}

/// Issue #1282: try_deposit on an EmergencyFrozen vault returns Err(VaultFrozen).
#[test]
fn test_try_deposit_on_emergency_frozen_vault_returns_err_vault_frozen() {
    let (env, owner, beneficiary, _admin, _token_address, client) = setup();

    let interval = 1_000u64;
    let vault_id = client.create_vault(&owner, &beneficiary, &interval, &None);

    let mut vault = client.get_vault(&vault_id);
    vault.status = ReleaseStatus::EmergencyFrozen;
    env.as_contract(&client.address, || {
        let key = StorageKey::Vault(vault_id);
        env.storage().persistent().set(&key, &vault);
    });

    let result = client.try_deposit(&vault_id, &owner, &500_000i128);
    assert!(
        result.is_err(),
        "Deposit into EmergencyFrozen vault must return an error"
    );
    assert_eq!(
        result.unwrap_err().unwrap(),
        soroban_sdk::Error::from_contract_error(ContractError::VaultFrozen as u32),
        "Error must be VaultFrozen, not AlreadyReleased"
    );
}

// ---------------------------------------------------------------------------
// Positive control: active vault accepts deposit
// ---------------------------------------------------------------------------

/// Sanity check: a vault in Locked (active) state must still accept deposits.
/// This guards against over-eager guards that break the happy path.
#[test]
fn test_deposit_on_active_vault_succeeds() {
    let (_env, owner, beneficiary, _admin, _token_address, client) = setup();

    let interval = 1_000u64;
    let vault_id = client.create_vault(&owner, &beneficiary, &interval, &None);

    assert_eq!(
        client.get_vault(&vault_id).status,
        ReleaseStatus::Locked,
        "New vault must be in Locked state"
    );

    client.deposit(&vault_id, &owner, &1_000_000i128);

    assert_eq!(
        client.get_vault(&vault_id).balance,
        1_000_000i128,
        "Balance must reflect the deposit"
    );
}
