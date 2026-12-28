use {
    crate::common::helpers::{
        create_associated_token_account, execute_create_mint, mint_to, TestEnv, TOKEN_WRAP_CLI_BIN,
    },
    solana_account::{Account, AccountSharedData},
    solana_keypair::Keypair,
    solana_pubkey::Pubkey,
    solana_signer::Signer,
    solana_system_interface::instruction::create_account,
    solana_transaction::Transaction,
    spl_tlv_account_resolution::{account::ExtraAccountMeta, state::ExtraAccountMetaList},
    spl_token_2022_interface::{
        extension::{transfer_hook, ExtensionType, PodStateWithExtensions},
        instruction::initialize_mint,
        pod::PodAccount,
        state::Mint,
    },
    spl_token_wrap::{get_wrapped_mint_address, get_wrapped_mint_authority},
    spl_transfer_hook_interface::{
        get_extra_account_metas_address, instruction::ExecuteInstruction,
    },
    std::process::Command,
};

const COUNTER: Pubkey = Pubkey::new_from_array([2; 32]);

// Known in advance, because the test hook program cannot create its accounts
fn transfer_hook_mint() -> Keypair {
    Keypair::new_from_array([1; 32])
}

pub fn transfer_hook_accounts() -> Vec<(Pubkey, AccountSharedData)> {
    let extra_metas = [ExtraAccountMeta::new_with_pubkey(&COUNTER, false, true).unwrap()];
    let mut validation_data = vec![0; ExtraAccountMetaList::size_of(extra_metas.len()).unwrap()];
    ExtraAccountMetaList::init::<ExecuteInstruction>(&mut validation_data, &extra_metas).unwrap();

    let hook_program_id = test_transfer_hook::id();
    let validation_address =
        get_extra_account_metas_address(&transfer_hook_mint().pubkey(), &hook_program_id);
    [(COUNTER, vec![0]), (validation_address, validation_data)]
        .map(|(address, data)| {
            let account = Account {
                lamports: 1_000_000_000,
                data,
                owner: hook_program_id,
                ..Account::default()
            };
            (address, account.into())
        })
        .to_vec()
}

async fn create_transfer_hook_mint(env: &TestEnv) -> Pubkey {
    let token_program = spl_token_2022_interface::id();
    let mint = transfer_hook_mint();
    let space =
        ExtensionType::try_calculate_account_len::<Mint>(&[ExtensionType::TransferHook]).unwrap();
    let rent = env
        .rpc_client
        .get_minimum_balance_for_rent_exemption(space)
        .await
        .unwrap();
    let transaction = Transaction::new_signed_with_payer(
        &[
            create_account(
                &env.payer.pubkey(),
                &mint.pubkey(),
                rent,
                space as u64,
                &token_program,
            ),
            transfer_hook::instruction::initialize(
                &token_program,
                &mint.pubkey(),
                None,
                Some(test_transfer_hook::id()),
            )
            .unwrap(),
            initialize_mint(&token_program, &mint.pubkey(), &env.payer.pubkey(), None, 9).unwrap(),
        ],
        Some(&env.payer.pubkey()),
        &[env.payer.insecure_clone(), mint.insecure_clone()],
        env.rpc_client.get_latest_blockhash().await.unwrap(),
    );
    env.rpc_client
        .send_and_confirm_transaction(&transaction)
        .await
        .unwrap();
    mint.pubkey()
}

async fn assert_state(env: &TestEnv, balances: &[(Pubkey, u64)], hook_calls: u8) {
    for (address, amount) in balances {
        let data = env.rpc_client.get_account_data(address).await.unwrap();
        let state = PodStateWithExtensions::<PodAccount>::unpack(&data).unwrap();
        assert_eq!(u64::from(state.base.amount), *amount);
    }
    let counter = env.rpc_client.get_account_data(&COUNTER).await.unwrap();
    assert_eq!(counter, [hook_calls]);
}

pub async fn test_wrap_and_unwrap_with_transfer_hook(env: &TestEnv) {
    let unwrapped_token_program = spl_token_2022_interface::id();
    let wrapped_token_program = spl_token::id();
    let unwrapped_mint = create_transfer_hook_mint(env).await;
    execute_create_mint(env, &unwrapped_mint, &wrapped_token_program).await;

    let owner = env.payer.pubkey();
    let wrapped_mint = get_wrapped_mint_address(&unwrapped_mint, &wrapped_token_program);
    let escrow_owner = get_wrapped_mint_authority(&wrapped_mint);
    let unwrapped_account =
        create_associated_token_account(env, &unwrapped_token_program, &unwrapped_mint, &owner)
            .await;
    let escrow = create_associated_token_account(
        env,
        &unwrapped_token_program,
        &unwrapped_mint,
        &escrow_owner,
    )
    .await;
    let wrapped_account =
        create_associated_token_account(env, &wrapped_token_program, &wrapped_mint, &owner).await;
    mint_to(
        env,
        &unwrapped_token_program,
        &unwrapped_mint,
        &unwrapped_account,
        100,
    )
    .await;

    let status = Command::new(TOKEN_WRAP_CLI_BIN)
        .args([
            "wrap",
            "-C",
            &env.config_file_path,
            &unwrapped_account.to_string(),
            &wrapped_token_program.to_string(),
            "50",
        ])
        .status()
        .unwrap();
    assert!(status.success());
    assert_state(
        env,
        &[(unwrapped_account, 50), (escrow, 50), (wrapped_account, 50)],
        1,
    )
    .await;

    let status = Command::new(TOKEN_WRAP_CLI_BIN)
        .args([
            "unwrap",
            "-C",
            &env.config_file_path,
            &wrapped_account.to_string(),
            &unwrapped_account.to_string(),
            "20",
        ])
        .status()
        .unwrap();
    assert!(status.success());
    assert_state(
        env,
        &[(unwrapped_account, 70), (escrow, 30), (wrapped_account, 30)],
        2,
    )
    .await;
}
