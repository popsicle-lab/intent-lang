//! System under test of the rust-cargo transfer fixture: the same in-memory
//! bank as `../bank_demo.py`, checked against the same `../transfer.intent`.
//!
//! `BANK_DEMO_BUGGY=1` injects a defect (one unit too much is debited); the
//! acceptance report must attribute it to `TransferSafe/debit`.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub owner: String,
    pub balance: i64,
    pub active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferError {
    NonPositiveAmount,
    InsufficientFunds,
    InactiveAccount,
}

/// Moves `amount` from `sender` to `receiver`. A rejected transfer changes
/// neither account.
pub fn transfer(
    sender: &mut Account,
    receiver: &mut Account,
    amount: i64,
) -> Result<(), TransferError> {
    if amount <= 0 {
        return Err(TransferError::NonPositiveAmount);
    }
    if sender.balance < amount {
        return Err(TransferError::InsufficientFunds);
    }
    if !(sender.active && receiver.active) {
        return Err(TransferError::InactiveAccount);
    }
    let debit = if std::env::var_os("BANK_DEMO_BUGGY").is_some_and(|v| v == "1") {
        amount + 1
    } else {
        amount
    };
    sender.balance -= debit;
    receiver.balance += amount;
    Ok(())
}
