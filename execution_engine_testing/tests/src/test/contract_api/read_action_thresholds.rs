use std::collections::BTreeMap;

use casper_engine_test_support::{
    ChainspecConfig, ExecuteRequestBuilder, LmdbWasmTestBuilder, DEFAULT_ACCOUNTS,
    DEFAULT_ACCOUNT_ADDR, DEFAULT_CHAINSPEC_REGISTRY, DEFAULT_GENESIS_CONFIG_HASH,
    DEFAULT_PROPOSER_ADDR, DEFAULT_PROTOCOL_VERSION,
};
use casper_execution_engine::{engine_state::Error, execution::ExecError};
use casper_storage::data_access_layer::GenesisRequest;
use casper_types::{
    account::AccountHash,
    addressable_entity::{ActionThresholds, ActionType, AssociatedKeys, Weight},
    bytesrepr::ToBytes,
    runtime_args, AddressableEntityHash, ApiError, CLValue, Gas, HostFunction, HostFunctionCostsV1,
    Key, OpcodeCosts, RuntimeArgs, StoredValue, WasmConfig, WasmV1Config,
};

use crate::GenesisConfigBuilder;

const CONTRACT: &str = "read_action_thresholds.wasm";

fn initialize(entities: bool) -> LmdbWasmTestBuilder {
    let config = GenesisConfigBuilder::default()
        .with_accounts(DEFAULT_ACCOUNTS.clone())
        .with_enable_addressable_entity(entities)
        .build();
    let request = GenesisRequest::new(
        DEFAULT_GENESIS_CONFIG_HASH,
        DEFAULT_PROTOCOL_VERSION,
        config,
        DEFAULT_CHAINSPEC_REGISTRY.clone(),
    );
    let mut builder = LmdbWasmTestBuilder::new_temporary_with_config(
        ChainspecConfig::default().with_enable_addressable_entity(entities),
    );
    builder.run_genesis(request);
    assert!(
        matches!(
            builder.query(None, Key::Account(*DEFAULT_ACCOUNT_ADDR), &[]).unwrap(),
            StoredValue::Account(_) if !entities
        ) || matches!(
            builder.query(None, Key::Account(*DEFAULT_ACCOUNT_ADDR), &[]).unwrap(),
            StoredValue::CLValue(_) if entities
        )
    );
    builder
}

fn run_mode(builder: &mut LmdbWasmTestBuilder, mode: &str) {
    let request = ExecuteRequestBuilder::standard(
        *DEFAULT_ACCOUNT_ADDR,
        CONTRACT,
        runtime_args! { "mode" => mode },
    )
    .build();
    builder.exec(request).expect_success().commit();
}

fn read_args(
    target: AccountHash,
    thresholds: &ActionThresholds,
    keys: &AssociatedKeys,
    keys_first: bool,
    signers: Vec<AccountHash>,
    authorized: bool,
) -> RuntimeArgs {
    runtime_args! {
        "mode" => "read",
        "account-hash" => target,
        "expected-thresholds" => thresholds.clone(),
        "expected-keys" => keys.clone(),
        "keys-first" => keys_first,
        "signers" => signers,
        "expected-authorized" => authorized,
    }
}

fn configured_keys() -> AssociatedKeys {
    AssociatedKeys::from(BTreeMap::from([
        (*DEFAULT_ACCOUNT_ADDR, Weight::new(10)),
        (AccountHash::new([42; 32]), Weight::new(2)),
        (AccountHash::new([43; 32]), Weight::new(3)),
        (AccountHash::new([44; 32]), Weight::new(0)),
    ]))
}

fn reader_hash(builder: &LmdbWasmTestBuilder) -> AddressableEntityHash {
    let account = builder
        .get_entity_with_named_keys_by_account_hash(*DEFAULT_ACCOUNT_ADDR)
        .unwrap();
    AddressableEntityHash::new(
        account
            .named_keys()
            .get("threshold-reader")
            .unwrap()
            .into_hash_addr()
            .unwrap(),
    )
}

#[ignore]
#[test]
fn read_action_thresholds_from_session_and_relayer_contract_in_both_representations() {
    for entities in [false, true] {
        let mut builder = initialize(entities);
        let target = *DEFAULT_ACCOUNT_ADDR;
        let relayer = *DEFAULT_PROPOSER_ADDR;
        let defaults = ActionThresholds::default();
        let default_keys = AssociatedKeys::new(target, Weight::new(1));
        // Read another account from session code, in both wrapper orders.
        for keys_first in [false, true] {
            let request = ExecuteRequestBuilder::standard(
                relayer,
                CONTRACT,
                read_args(
                    target,
                    &defaults,
                    &default_keys,
                    keys_first,
                    vec![target],
                    true,
                ),
            )
            .build();
            builder.exec(request).expect_success().commit();
        }

        run_mode(&mut builder, "configure");
        if entities {
            // The account-facing setter exposes only the legacy action types. Set the third
            // entity field directly so the reader must preserve three distinct values.
            let redirect = builder.query(None, Key::Account(target), &[]).unwrap();
            let key: Key = redirect.into_cl_value().unwrap().into_t().unwrap();
            let mut entity = builder
                .query(None, key, &[])
                .unwrap()
                .into_addressable_entity()
                .unwrap();
            entity
                .set_action_threshold(ActionType::UpgradeManagement, Weight::new(3))
                .unwrap();
            builder.write_data_and_commit(std::iter::once((
                key,
                StoredValue::AddressableEntity(entity),
            )));
        }
        let mut thresholds = ActionThresholds::new(
            Weight::new(2),
            Weight::new(if entities { 3 } else { 1 }),
            Weight::new(5),
        )
        .unwrap();
        let mut keys = configured_keys();
        // The unrelated caller still has default thresholds and keys.
        let request = ExecuteRequestBuilder::standard(
            relayer,
            CONTRACT,
            read_args(
                target,
                &thresholds,
                &keys,
                false,
                vec![AccountHash::new([42; 32])],
                true,
            ),
        )
        .build();
        builder.exec(request).expect_success().commit();
        run_mode(&mut builder, "install");
        let hash = reader_hash(&builder);
        let signer = AccountHash::new([42; 32]);
        let removed = AccountHash::new([43; 32]);
        let zero = AccountHash::new([44; 32]);
        for keys_first in [false, true] {
            for (signers, authorized) in [
                (vec![signer], true),
                (vec![signer, removed], true),
                (vec![], false),
                (vec![zero], false),
                // Membership is checked independently of accumulated weight.
                (vec![signer, AccountHash::new([99; 32])], false),
            ] {
                let request = ExecuteRequestBuilder::contract_call_by_hash(
                    relayer,
                    hash,
                    "read_action_thresholds",
                    read_args(target, &thresholds, &keys, keys_first, signers, authorized),
                )
                .build();
                builder.exec(request).expect_success().commit();
            }
        }
        // Changing account permissions between executions must affect the next contract read.
        run_mode(&mut builder, "set-deployment");
        thresholds.set_deployment_threshold(Weight::new(3)).unwrap();
        for (signers, authorized) in [(vec![signer, signer], false), (vec![removed], true)] {
            let request = ExecuteRequestBuilder::contract_call_by_hash(
                relayer,
                hash,
                "read_action_thresholds",
                read_args(target, &thresholds, &keys, false, signers, authorized),
            )
            .build();
            builder.exec(request).expect_success().commit();
        }
        run_mode(&mut builder, "remove-signer");
        keys.remove_key(&removed).unwrap();
        let request = ExecuteRequestBuilder::contract_call_by_hash(
            relayer,
            hash,
            "read_action_thresholds",
            read_args(target, &thresholds, &keys, true, vec![removed], false),
        )
        .build();
        builder.exec(request).expect_success().commit();
    }
}

#[ignore]
#[test]
fn read_action_thresholds_missing_account_reverts_wrapper() {
    for entities in [false, true] {
        let mut builder = initialize(entities);
        let args = read_args(
            AccountHash::new([99; 32]),
            &ActionThresholds::default(),
            &AssociatedKeys::default(),
            false,
            vec![],
            false,
        );
        let request =
            ExecuteRequestBuilder::standard(*DEFAULT_ACCOUNT_ADDR, CONTRACT, args.clone()).build();
        builder.exec(request).expect_failure();
        assert!(matches!(
            builder.get_error(),
            Some(Error::Exec(ExecError::Revert(ApiError::ValueNotFound)))
        ));
        run_mode(&mut builder, "install");
        let request = ExecuteRequestBuilder::contract_call_by_hash(
            *DEFAULT_PROPOSER_ADDR,
            reader_hash(&builder),
            "read_action_thresholds",
            args,
        )
        .build();
        builder.exec(request).expect_failure();
        assert!(matches!(
            builder.get_error(),
            Some(Error::Exec(ExecError::Revert(ApiError::ValueNotFound)))
        ));
    }
}

fn raw_wasm(target: AccountHash, body: &str) -> Vec<u8> {
    let missing = "\\63".repeat(32);
    let input: String = target
        .value()
        .iter()
        .map(|byte| format!("\\{byte:02x}"))
        .collect();
    let named_key: String = Key::Hash([77; 32])
        .to_bytes()
        .unwrap()
        .iter()
        .map(|byte| format!("\\{byte:02x}"))
        .collect();
    wat::parse_str(format!(
        r#"(module
        (import "env" "casper_read_action_thresholds" (func $read (param i32 i32 i32) (result i32)))
        (import "env" "casper_read_host_buffer" (func $buffer (param i32 i32 i32) (result i32)))
        (import "env" "casper_put_key" (func $put_key (param i32 i32 i32 i32)))
        (memory 1 1)
        (data (i32.const 0) "{input}")
        (data (i32.const 128) "{missing}")
        (data (i32.const 512) "\0c\00\00\00raw-rollback")
        (data (i32.const 544) "{named_key}")
        (func (export "call") {body})
    )"#
    ))
    .unwrap()
}

fn execute_raw(builder: &mut LmdbWasmTestBuilder, target: AccountHash, body: &str) {
    let request = ExecuteRequestBuilder::module_bytes(
        *DEFAULT_PROPOSER_ADDR,
        raw_wasm(target, body),
        RuntimeArgs::new(),
    )
    .build();
    builder.exec(request);
}

fn check_i32(expression: &str, expected: u32) -> String {
    format!("(if (i32.ne {expression} (i32.const {expected})) (then unreachable))")
}

#[ignore]
#[test]
fn read_action_thresholds_raw_payload_and_occupied_buffer() {
    for entities in [false, true] {
        let mut builder = initialize(entities);
        run_mode(&mut builder, "configure");
        let mut body = check_i32(
            "(call $read (i32.const 0) (i32.const 32) (i32.const 1024))",
            0,
        );
        body += &check_i32("(i32.load (i32.const 1024))", 3);
        body += "(i32.store (i32.const 1028) (i32.const 123456))";
        body += &check_i32(
            "(call $read (i32.const 0) (i32.const 32) (i32.const 1028))",
            u32::from(ApiError::HostBufferFull),
        );
        body += &check_i32("(i32.load (i32.const 1028))", 123456);
        // While occupied, even a missing account must return HostBufferFull before lookup.
        body += &check_i32(
            "(call $read (i32.const 128) (i32.const 32) (i32.const 1028))",
            u32::from(ApiError::HostBufferFull),
        );
        body += &check_i32(
            "(call $buffer (i32.const 2048) (i32.const 3) (i32.const 1032))",
            0,
        );
        body += &check_i32("(i32.load (i32.const 1032))", 3);
        for (offset, value) in [2, 1, 5].iter().enumerate() {
            body += &check_i32(
                &format!("(i32.load8_u (i32.const {}))", 2048 + offset),
                *value,
            );
        }
        body += &check_i32(
            "(call $read (i32.const 0) (i32.const 32) (i32.const 1024))",
            0,
        );
        builder
            .exec(
                ExecuteRequestBuilder::module_bytes(
                    *DEFAULT_PROPOSER_ADDR,
                    raw_wasm(*DEFAULT_ACCOUNT_ADDR, &body),
                    RuntimeArgs::new(),
                )
                .build(),
            )
            .expect_success();
    }
}

#[ignore]
#[test]
fn read_action_thresholds_raw_missing_account_leaves_outputs_empty() {
    let mut builder = initialize(false);
    let mut body = String::from("(i32.store (i32.const 1024) (i32.const 123456))");
    body += &check_i32(
        "(call $read (i32.const 0) (i32.const 32) (i32.const 1024))",
        u32::from(ApiError::ValueNotFound),
    );
    body += &check_i32("(i32.load (i32.const 1024))", 123456);
    body += &check_i32(
        "(call $buffer (i32.const 2048) (i32.const 3) (i32.const 1028))",
        u32::from(ApiError::HostBufferEmpty),
    );
    execute_raw(&mut builder, AccountHash::new([99; 32]), &body);
    builder.expect_success();
}

#[ignore]
#[test]
fn read_action_thresholds_raw_invalid_lengths_and_memory_trap() {
    let mut builder = initialize(false);
    for length in [0, 1, 31, 33, 64] {
        execute_raw(
            &mut builder,
            *DEFAULT_ACCOUNT_ADDR,
            &format!("(drop (call $read (i32.const 0) (i32.const {length}) (i32.const 1024)))"),
        );
        builder.expect_failure();
        assert!(matches!(
            builder.get_error(),
            Some(Error::Exec(ExecError::BytesRepr(_)))
        ));
    }
    for (input, output) in [(65535, 1024), (u32::MAX, 1024), (0, 65533), (0, u32::MAX)] {
        execute_raw(
            &mut builder,
            *DEFAULT_ACCOUNT_ADDR,
            &format!(
                "(call $put_key (i32.const 512) (i32.const 16) (i32.const 544) (i32.const 33))
                (drop (call $read (i32.const {input}) (i32.const 32) (i32.const {output})))"
            ),
        );
        builder.expect_failure();
        assert!(matches!(
            builder.get_error(),
            Some(Error::Exec(ExecError::Interpreter(_)))
        ));
        builder.commit();
        assert!(builder
            .get_entity_with_named_keys_by_account_hash(*DEFAULT_PROPOSER_ADDR)
            .unwrap()
            .named_keys()
            .get("raw-rollback")
            .is_none());
    }
}

#[ignore]
#[test]
fn read_action_thresholds_charges_read_value_gas_before_memory_access() {
    use num_traits::Zero;

    let mut builder = initialize(false);
    let wasm = builder.chainspec().wasm_config;
    let costs = HostFunctionCostsV1 {
        read_value: HostFunction::new(1000, [2, 3, 5]),
        ..HostFunctionCostsV1::zero()
    };
    let v1 = WasmV1Config::new(
        wasm.v1().max_memory(),
        wasm.v1().max_stack_height(),
        OpcodeCosts::zero(),
        costs,
    );
    let chainspec = builder
        .chainspec()
        .clone()
        .with_wasm_config(WasmConfig::new(wasm.messages_limits(), v1, *wasm.v2()));
    builder.with_chainspec(chainspec);
    // Verify that all three argument weights participate in the reused schedule.
    let expected = 1000 + 3 * 32 + 5 * 1024;
    let body = check_i32(
        "(call $read (i32.const 0) (i32.const 32) (i32.const 1024))",
        0,
    );
    let mut request = ExecuteRequestBuilder::module_bytes(
        *DEFAULT_PROPOSER_ADDR,
        raw_wasm(*DEFAULT_ACCOUNT_ADDR, &body),
        RuntimeArgs::new(),
    )
    .build();
    request.session.gas_limit = Gas::new(expected);
    builder.exec(request).expect_success();
    assert_eq!(builder.last_exec_gas_consumed(), Gas::new(expected));

    let body = "(drop (call $read (i32.const 65535) (i32.const 32) (i32.const 1024)))";
    let expected = expected + 2 * 65535;
    let mut request = ExecuteRequestBuilder::module_bytes(
        *DEFAULT_PROPOSER_ADDR,
        raw_wasm(*DEFAULT_ACCOUNT_ADDR, body),
        RuntimeArgs::new(),
    )
    .build();
    request.session.gas_limit = Gas::new(expected - 1);
    builder.exec(request).expect_failure();
    assert!(matches!(
        builder.get_error(),
        Some(Error::Exec(ExecError::GasLimit))
    ));
}

#[ignore]
#[test]
fn read_action_thresholds_invalid_account_records_propagate_execution_errors() {
    let mut builder = initialize(false);
    let target = AccountHash::new([99; 32]);
    let missing_target = Key::AddressableEntity(casper_types::EntityAddr::new_account([98; 32]));
    let wrong_target = Key::Hash([97; 32]);
    builder.write_data_and_commit(std::iter::once((
        wrong_target,
        StoredValue::CLValue(CLValue::from_t(42u8).unwrap()),
    )));
    for (record, expected) in [
        (
            StoredValue::CLValue(CLValue::from_t(42u8).unwrap()),
            "cl-value",
        ),
        (
            StoredValue::CLValue(CLValue::from_t(missing_target).unwrap()),
            "missing-target",
        ),
        (
            StoredValue::CLValue(CLValue::from_t(wrong_target).unwrap()),
            "wrong-target",
        ),
        (
            StoredValue::ContractWasm(casper_types::ContractWasm::new(vec![])),
            "unexpected",
        ),
    ] {
        builder.write_data_and_commit(std::iter::once((Key::Account(target), record)));
        execute_raw(
            &mut builder,
            target,
            "(drop (call $read (i32.const 0) (i32.const 32) (i32.const 1024)))",
        );
        builder.expect_failure();
        match (expected, builder.get_error()) {
            ("cl-value", Some(Error::Exec(ExecError::CLValue(_))))
            | ("missing-target", Some(Error::Exec(ExecError::KeyNotFound(_))))
            | (
                "wrong-target",
                Some(Error::Exec(ExecError::TrackingCopy(
                    casper_storage::tracking_copy::TrackingCopyError::TypeMismatch(_),
                ))),
            )
            | ("unexpected", Some(Error::Exec(ExecError::UnexpectedKeyVariant(_)))) => (),
            (_, error) => panic!("unexpected error for {expected}: {error:?}"),
        }
    }
}
