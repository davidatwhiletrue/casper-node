#![no_main]
#![no_std]

extern crate alloc;

use alloc::{collections::BTreeSet, string::String, vec, vec::Vec};
use casper_contract::{
    contract_api::{account, runtime, storage},
    unwrap_or_revert::UnwrapOrRevert,
};
use casper_types::{
    account::{AccountHash, ActionType, Weight},
    addressable_entity::{ActionThresholds, AssociatedKeys},
    ApiError, CLType, CLTyped, EntityEntryPoint, EntryPointAccess, EntryPointPayment,
    EntryPointType, EntryPoints, Parameter,
};

const ENTRY_POINT: &str = "read_action_thresholds";

/// Exercises both wrappers and the spending-weight composition without signature verification.
#[no_mangle]
pub extern "C" fn read_action_thresholds() {
    let target = runtime::get_named_arg::<AccountHash>("account-hash");
    let keys_first: bool = runtime::get_named_arg("keys-first");
    let (keys, thresholds) = if keys_first {
        (
            runtime::read_associated_keys(target),
            runtime::read_action_thresholds(target),
        )
    } else {
        let thresholds = runtime::read_action_thresholds(target);
        (runtime::read_associated_keys(target), thresholds)
    };
    if thresholds != runtime::get_named_arg::<ActionThresholds>("expected-thresholds") {
        runtime::revert(ApiError::User(1));
    }
    if keys != runtime::get_named_arg::<AssociatedKeys>("expected-keys") {
        runtime::revert(ApiError::User(2));
    }
    let signers: Vec<AccountHash> = runtime::get_named_arg("signers");
    let distinct: BTreeSet<_> = signers.into_iter().collect();
    let authorized = distinct.iter().all(|signer| keys.contains_key(signer))
        && keys.calculate_keys_weight(&distinct) >= *thresholds.deployment();
    if authorized != runtime::get_named_arg::<bool>("expected-authorized") {
        runtime::revert(ApiError::User(3));
    }
}

#[no_mangle]
pub extern "C" fn call() {
    let mode: String = runtime::get_named_arg("mode");
    match mode.as_str() {
        "read" => read_action_thresholds(),
        "install" => {
            let mut entry_points = EntryPoints::new();
            entry_points.add_entry_point(EntityEntryPoint::new(
                ENTRY_POINT,
                vec![
                    Parameter::new("account-hash", AccountHash::cl_type()),
                    Parameter::new("keys-first", CLType::Bool),
                    Parameter::new("expected-thresholds", ActionThresholds::cl_type()),
                    Parameter::new("expected-keys", AssociatedKeys::cl_type()),
                    Parameter::new("signers", Vec::<AccountHash>::cl_type()),
                    Parameter::new("expected-authorized", CLType::Bool),
                ],
                CLType::Unit,
                EntryPointAccess::Public,
                EntryPointType::Called,
                EntryPointPayment::Caller,
            ));
            let (hash, _) = storage::new_contract(entry_points, None, None, None, None);
            runtime::put_key("threshold-reader", hash.into());
        }
        "configure" => {
            account::update_associated_key(runtime::get_caller(), Weight::new(10))
                .unwrap_or_revert();
            for (hash, weight) in [(42, 2), (43, 3), (44, 0)] {
                account::add_associated_key(AccountHash::new([hash; 32]), Weight::new(weight))
                    .unwrap_or_revert();
            }
            account::set_action_threshold(ActionType::KeyManagement, Weight::new(5))
                .unwrap_or_revert();
            account::set_action_threshold(ActionType::Deployment, Weight::new(2))
                .unwrap_or_revert();
        }
        "set-deployment" => {
            account::set_action_threshold(ActionType::Deployment, Weight::new(3))
                .unwrap_or_revert();
        }
        "remove-signer" => {
            account::remove_associated_key(AccountHash::new([43; 32])).unwrap_or_revert();
        }
        _ => runtime::revert(ApiError::InvalidArgument),
    }
}
