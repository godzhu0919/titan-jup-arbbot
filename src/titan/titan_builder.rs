use anyhow::{bail, Result};
use tokio::time::{sleep as tokio_sleep, Duration as TokioDuration};
use tracing::{debug, info, warn};

use crate::jupiter::client::JupiterClient;
use crate::jupiter::quote::{InstructionVersion, QuoteQuery};
use crate::jupiter::swap_instructions::Instruction;
use crate::titan::titan_dart::{fetch_dart_swap, TitanDartConfig};
use crate::titan::titan_instruction::{
    build_create_ata_instruction, build_titan_swap_instruction, is_titan_swap_route_v2_instruction,
    TitanAccountConfig, TitanSwapParams, BISONFI_PROGRAM_ID,
};
use crate::titan::titan_ws::{fetch_swap_route, TitanWsConfig};
use crate::utils::sol_tools::get_address;

const DEFAULT_REFERENCE_INPUT_MINT: &str = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";
const DEFAULT_REFERENCE_OUTPUT_MINT: &str = "So11111111111111111111111111111111111111112";
const CBTC_MINT: &str = "cbbtcf3aa214zXHbiAZQwf4122FBYbraNdFqgw4iMij";
const USDT_MINT: &str = "Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB";
const USD1_MINT: &str = "USD1ttGY1N17NEEHLmELoaybftRBUSErhqYiQzvEmuB";
const ETH_MINT: &str = "7vfCXTUXx5WJV5JADk17DUJ4ksgau7utNKj4b963voxs";
const DEFAULT_REFERENCE_SWAP_DATA_B64: &str =
    "+VtUIUUWAIeMSkwAAAAAAAEAAAAAAAAAAwAAAAACAAAANwEAAQDKmjsLNwABAgDKmjsL";
const BUILTIN_USDC_WSOL_SWAP_DATA: &str =
    "5ANk6eoetvR1DNQdxuvBs3FaVnDQtsALr4nYvCt8uqKA7YXCt8ksJkNCXU";
const BUILTIN_WSOL_USDC_SWAP_DATA: &str =
    "5ANk6eoetvQxP4mNCf2NFyGb8n5EvGWt7AG8FQxoQwEzEn3uzu95jcvJ58";
const BUILTIN_USDC_CBTC_SWAP_DATA: &str =
    "5ANk6eoetvQxU1HBnJeoS5gTCfE4ugzYyMtyyjxMxDhnUEjmYh7RgZEWjC";
const BUILTIN_WSOL_USDT_SWAP_DATA: &str =
    "5ANk6eoetvQzNf8n5Je4u8eXepJ6s1XLjdSpwVVDKjmC5ZARpst5Z8xYPk";
const BUILTIN_WSOL_USD1_SWAP_DATA: &str =
    "5ANk6eoetvR1Hj6upAqG1vUsFqHskjqKTe1mL6cL6KEkagzytYsVXBcYHx";
const BUILTIN_USDC_USDT_SWAP_DATA: &str =
    "5ANk6eoetvR1tUVyLa92rnZoLXjtm2T6pUUxwwoh8TfzKzupX5kB3s6dfx";
const BUILTIN_USDC_ETH_SWAP_DATA: &str =
    "5ANk6eoetvR1LWjRHWKYwfpyUbm7bXLHGmYCU23odNSmMveM685zuwTBo8";
const DEFAULT_REFERENCE_ALTS: &[&str] = &[
    "9Re4PV8SstkAFveSuVckncTJakQVS8aT3z8uZvWRY4QA",
    "edvM3tz11ENKhmoNwp8t7iNKKiF2nciCRdaZpAdZL7k",
    "24MSaP3phDW5gGiCP78SM5n9i8cvKYTotXBqCm7ZGuYb",
    "9YRsfnefNAQ3qQ6d3knZXAz7KzJPBsDu8Wk8MXyzECvf",
];
const DEFAULT_REFERENCE_POOL_ACCOUNTS: &[(&str, bool)] = &[
    ("3nnVbsCfN1mwUk2XSLCnjzY3bDDTdzpnKjvRmd8nESS2", true),
    ("4Aecq3W6shsF4GMG9Vhr7R6yzupd2Pk4eEnPRMw5N5EG", true),
    ("EW9diL91VgHY5i9qYScz53W3PihQPSnPoMtAKCo1Bs7J", true),
    ("D5YqVMoSxnqeZAKAUUE1Dm3bmjtdxQ5DCF356ozqN9cM", true),
    ("Gsu4WmGJf9z4RWiQ9onE9u29rSvh5XsAkVwUJ2bLrGQb", true),
    ("GfWfn6sXAqC6neKL2McGqcJoSx2AVA6wczLD4MxEhd7s", true),
    ("3EkDkxrgbogaEc5Gk6MSnahryC7Tn2CdCHVFPqXZFYNv", true),
    ("3nnVbsCfN1mwUk2XSLCnjzY3bDDTdzpnKjvRmd8nESS2", true),
    ("4Aecq3W6shsF4GMG9Vhr7R6yzupd2Pk4eEnPRMw5N5EG", true),
    ("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA", false),
    ("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA", false),
    ("Sysvar1nstructions1111111111111111111111111", false),
    ("D5YqVMoSxnqeZAKAUUE1Dm3bmjtdxQ5DCF356ozqN9cM", true),
    ("BiSoNHVpsVZW2F7rx2eQ59yQwKxzU5NvBcmKshCSUypi", false),
    ("D5YqVMoSxnqeZAKAUUE1Dm3bmjtdxQ5DCF356ozqN9cM", true),
    ("FJnaiidSLXFweWkgbinxEHRykVHsnkzDcYbNDR3RF5LN", true),
    ("C9jjhzojE16zJ296tEPinA35rB1okyMVspE7FnR4idMf", true),
    ("F2zDmA4GLsHtSDtEAFo9wWr5VBHLXtZjYzhRoGybWsFM", true),
    ("EW9diL91VgHY5i9qYScz53W3PihQPSnPoMtAKCo1Bs7J", true),
    ("4Aecq3W6shsF4GMG9Vhr7R6yzupd2Pk4eEnPRMw5N5EG", true),
    ("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA", false),
    ("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA", false),
    ("Sysvar1nstructions1111111111111111111111111", false),
    ("D5YqVMoSxnqeZAKAUUE1Dm3bmjtdxQ5DCF356ozqN9cM", true),
    ("BiSoNHVpsVZW2F7rx2eQ59yQwKxzU5NvBcmKshCSUypi", false),
];
const BUILTIN_USDC_WSOL_ALTS: &[&str] = &[
    "9Re4PV8SstkAFveSuVckncTJakQVS8aT3z8uZvWRY4QA",
    "edvM3tz11ENKhmoNwp8t7iNKKiF2nciCRdaZpAdZL7k",
    "9kXddG3kBLRx7JTmwmjetwN42HYf3HhB1Wev97yAUG8W",
    "AbgcrdPLhn9meAnmyfvFjhd89nQwPhk81Uo1x6UmCyNK",
];
const BUILTIN_WSOL_USDC_ALTS: &[&str] = &[
    "edvM3tz11ENKhmoNwp8t7iNKKiF2nciCRdaZpAdZL7k",
    "9Re4PV8SstkAFveSuVckncTJakQVS8aT3z8uZvWRY4QA",
    "9kXddG3kBLRx7JTmwmjetwN42HYf3HhB1Wev97yAUG8W",
    "EHSPrjTjq7yzUmMze3ciuxq8oDc5Bzmduaz1AJBwCEKq",
];
const BUILTIN_USDC_CBTC_ALTS: &[&str] = &[
    "G7tjf992UtkEgu7XfYdiQ5DNcvMK1cN4BaWznyYiTM7t",
    "3xNgJps1ngjeLuj586aAmYMoR6HD6hwqkLMDD1sjNRPm",
];
const BUILTIN_WSOL_USDT_ALTS: &[&str] = &[
    "9Re4PV8SstkAFveSuVckncTJakQVS8aT3z8uZvWRY4QA",
    "edvM3tz11ENKhmoNwp8t7iNKKiF2nciCRdaZpAdZL7k",
    "24MSaP3phDW5gGiCP78SM5n9i8cvKYTotXBqCm7ZGuYb",
];
const BUILTIN_WSOL_USD1_ALTS: &[&str] = &[
    "9Re4PV8SstkAFveSuVckncTJakQVS8aT3z8uZvWRY4QA",
    "edvM3tz11ENKhmoNwp8t7iNKKiF2nciCRdaZpAdZL7k",
    "EWu7xKSgV1APUmTAw1JZATVcfoGzPG2tB3Tc7R1G965F",
];
const BUILTIN_USDC_USDT_ALTS: &[&str] = &[
    "edvM3tz11ENKhmoNwp8t7iNKKiF2nciCRdaZpAdZL7k",
    "9Re4PV8SstkAFveSuVckncTJakQVS8aT3z8uZvWRY4QA",
    "FQhUkgYRq2LtFRsuMvuWK1fo3ned6uWpGhYvYyPdWpdj",
    "4tfrump6hwnjDTKHCjWUkoJTz15HnwgJ1WWJ267EjDPh",
];
const BUILTIN_USDC_ETH_ALTS: &[&str] = &[
    "HpZkwQHLVJZE864sq7eR2hDtpJ9LZH65ZqrYUBzuQVsT",
    "CmdAbggnZ18DeQ8UN3JMxKoWTULTo9cdEQ5KoLvmVudS",
];
const BUILTIN_USDC_WSOL_POOL_ACCOUNTS: &[(&str, bool)] = &[
    ("3nnVbsCfN1mwUk2XSLCnjzY3bDDTdzpnKjvRmd8nESS2", true),
    ("EW9diL91VgHY5i9qYScz53W3PihQPSnPoMtAKCo1Bs7J", true),
    ("D5YqVMoSxnqeZAKAUUE1Dm3bmjtdxQ5DCF356ozqN9cM", true),
    ("8FnX3xo2yYw3EUE6w3nQA4GfXGS9wpK6oj3veJpbFzLo", true),
    ("ATRsNGv2nDw7hSMfkUTBoVUDsFDwN7po7KbecyiGWNB4", true),
    ("2Y7HATmn9aJBcxCskE5V2U2epmjvkZmB51zTJBbhj4cU", true),
    ("EW9diL91VgHY5i9qYScz53W3PihQPSnPoMtAKCo1Bs7J", true),
    ("3nnVbsCfN1mwUk2XSLCnjzY3bDDTdzpnKjvRmd8nESS2", true),
    ("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA", false),
    ("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA", false),
    ("Sysvar1nstructions1111111111111111111111111", false),
    ("D5YqVMoSxnqeZAKAUUE1Dm3bmjtdxQ5DCF356ozqN9cM", true),
    ("BiSoNHVpsVZW2F7rx2eQ59yQwKxzU5NvBcmKshCSUypi", false),
];
const BUILTIN_WSOL_USDC_POOL_ACCOUNTS: &[(&str, bool)] = &[
    ("EW9diL91VgHY5i9qYScz53W3PihQPSnPoMtAKCo1Bs7J", true),
    ("3nnVbsCfN1mwUk2XSLCnjzY3bDDTdzpnKjvRmd8nESS2", true),
    ("D5YqVMoSxnqeZAKAUUE1Dm3bmjtdxQ5DCF356ozqN9cM", true),
    ("8FnX3xo2yYw3EUE6w3nQA4GfXGS9wpK6oj3veJpbFzLo", true),
    ("ATRsNGv2nDw7hSMfkUTBoVUDsFDwN7po7KbecyiGWNB4", true),
    ("2Y7HATmn9aJBcxCskE5V2U2epmjvkZmB51zTJBbhj4cU", true),
    ("EW9diL91VgHY5i9qYScz53W3PihQPSnPoMtAKCo1Bs7J", true),
    ("3nnVbsCfN1mwUk2XSLCnjzY3bDDTdzpnKjvRmd8nESS2", true),
    ("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA", false),
    ("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA", false),
    ("Sysvar1nstructions1111111111111111111111111", false),
    ("D5YqVMoSxnqeZAKAUUE1Dm3bmjtdxQ5DCF356ozqN9cM", true),
    ("BiSoNHVpsVZW2F7rx2eQ59yQwKxzU5NvBcmKshCSUypi", false),
];
const BUILTIN_USDC_CBTC_POOL_ACCOUNTS: &[(&str, bool)] = &[
    ("3nnVbsCfN1mwUk2XSLCnjzY3bDDTdzpnKjvRmd8nESS2", true),
    ("DxzCd13UK9S5ypM7zuqJPj5JMTKUNLbSfsa8Lbxtc8y8", true),
    ("D5YqVMoSxnqeZAKAUUE1Dm3bmjtdxQ5DCF356ozqN9cM", true),
    ("2vPjbPRnz7V1SLGr56CmLLc7JspzfSfccWp3Th5KbrMJ", true),
    ("2mWuBGXBcsPpkda9SHGXTMuj4ZxdgD5v3wbEGwtfkF5d", true),
    ("BRgjgFjYJuPaa4wwCnMiYJhCHqbzrrT9iGBG1Cyyj4Fw", true),
    ("DxzCd13UK9S5ypM7zuqJPj5JMTKUNLbSfsa8Lbxtc8y8", true),
    ("3nnVbsCfN1mwUk2XSLCnjzY3bDDTdzpnKjvRmd8nESS2", true),
    ("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA", false),
    ("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA", false),
    ("Sysvar1nstructions1111111111111111111111111", false),
    ("D5YqVMoSxnqeZAKAUUE1Dm3bmjtdxQ5DCF356ozqN9cM", true),
    ("BiSoNHVpsVZW2F7rx2eQ59yQwKxzU5NvBcmKshCSUypi", false),
];
const BUILTIN_WSOL_USDT_POOL_ACCOUNTS: &[(&str, bool)] = &[
    ("EW9diL91VgHY5i9qYScz53W3PihQPSnPoMtAKCo1Bs7J", true),
    ("4Aecq3W6shsF4GMG9Vhr7R6yzupd2Pk4eEnPRMw5N5EG", true),
    ("D5YqVMoSxnqeZAKAUUE1Dm3bmjtdxQ5DCF356ozqN9cM", true),
    ("FJnaiidSLXFweWkgbinxEHRykVHsnkzDcYbNDR3RF5LN", true),
    ("C9jjhzojE16zJ296tEPinA35rB1okyMVspE7FnR4idMf", true),
    ("F2zDmA4GLsHtSDtEAFo9wWr5VBHLXtZjYzhRoGybWsFM", true),
    ("EW9diL91VgHY5i9qYScz53W3PihQPSnPoMtAKCo1Bs7J", true),
    ("4Aecq3W6shsF4GMG9Vhr7R6yzupd2Pk4eEnPRMw5N5EG", true),
    ("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA", false),
    ("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA", false),
    ("Sysvar1nstructions1111111111111111111111111", false),
    ("D5YqVMoSxnqeZAKAUUE1Dm3bmjtdxQ5DCF356ozqN9cM", true),
    ("BiSoNHVpsVZW2F7rx2eQ59yQwKxzU5NvBcmKshCSUypi", false),
];
const BUILTIN_WSOL_USD1_POOL_ACCOUNTS: &[(&str, bool)] = &[
    ("EW9diL91VgHY5i9qYScz53W3PihQPSnPoMtAKCo1Bs7J", true),
    ("6T82i5r6mPwiJzJoZbLN3nMsvWwvcLPSMFQP1MuA88XC", true),
    ("D5YqVMoSxnqeZAKAUUE1Dm3bmjtdxQ5DCF356ozqN9cM", true),
    ("6b5LxeDVxqCGAhZjjjgieGP71c5GBt2cBwiafCFX6NMU", true),
    ("XRNgJkizFb5NsQdvZ5m6DZcEuHniqr6AkZrBghjKnJA", true),
    ("31u6Trjvb8RibaokKouRQ4a6iiNtgoqQxRnUqvoi7KJv", true),
    ("EW9diL91VgHY5i9qYScz53W3PihQPSnPoMtAKCo1Bs7J", true),
    ("6T82i5r6mPwiJzJoZbLN3nMsvWwvcLPSMFQP1MuA88XC", true),
    ("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA", false),
    ("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA", false),
    ("Sysvar1nstructions1111111111111111111111111", false),
    ("D5YqVMoSxnqeZAKAUUE1Dm3bmjtdxQ5DCF356ozqN9cM", true),
    ("BiSoNHVpsVZW2F7rx2eQ59yQwKxzU5NvBcmKshCSUypi", false),
];
const BUILTIN_USDC_USDT_POOL_ACCOUNTS: &[(&str, bool)] = &[
    ("3nnVbsCfN1mwUk2XSLCnjzY3bDDTdzpnKjvRmd8nESS2", true),
    ("4Aecq3W6shsF4GMG9Vhr7R6yzupd2Pk4eEnPRMw5N5EG", true),
    ("D5YqVMoSxnqeZAKAUUE1Dm3bmjtdxQ5DCF356ozqN9cM", true),
    ("Gsu4WmGJf9z4RWiQ9onE9u29rSvh5XsAkVwUJ2bLrGQb", true),
    ("GfWfn6sXAqC6neKL2McGqcJoSx2AVA6wczLD4MxEhd7s", true),
    ("3EkDkxrgbogaEc5Gk6MSnahryC7Tn2CdCHVFPqXZFYNv", true),
    ("3nnVbsCfN1mwUk2XSLCnjzY3bDDTdzpnKjvRmd8nESS2", true),
    ("4Aecq3W6shsF4GMG9Vhr7R6yzupd2Pk4eEnPRMw5N5EG", true),
    ("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA", false),
    ("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA", false),
    ("Sysvar1nstructions1111111111111111111111111", false),
    ("D5YqVMoSxnqeZAKAUUE1Dm3bmjtdxQ5DCF356ozqN9cM", true),
    ("BiSoNHVpsVZW2F7rx2eQ59yQwKxzU5NvBcmKshCSUypi", false),
];
const BUILTIN_USDC_ETH_POOL_ACCOUNTS: &[(&str, bool)] = &[
    ("3nnVbsCfN1mwUk2XSLCnjzY3bDDTdzpnKjvRmd8nESS2", true),
    ("428MeYEAVcvCy6nhUhhA2kWR2oUpfZTTGnVcro2gqsMF", true),
    ("D5YqVMoSxnqeZAKAUUE1Dm3bmjtdxQ5DCF356ozqN9cM", true),
    ("AfaA4CE8C2DWSHANCqvU9RWrxRiXCV7KKVSw4cHi68Wn", true),
    ("GgSbe8Pbbh2n35gLxB3yjCW8WVUtBQMcLR7Vc2a1Mrnu", true),
    ("FqgDBVQV1GNaty49eoQx1Hyt7receGYuPhSrkKpRCNXK", true),
    ("428MeYEAVcvCy6nhUhhA2kWR2oUpfZTTGnVcro2gqsMF", true),
    ("3nnVbsCfN1mwUk2XSLCnjzY3bDDTdzpnKjvRmd8nESS2", true),
    ("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA", false),
    ("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA", false),
    ("Sysvar1nstructions1111111111111111111111111", false),
    ("D5YqVMoSxnqeZAKAUUE1Dm3bmjtdxQ5DCF356ozqN9cM", true),
    ("BiSoNHVpsVZW2F7rx2eQ59yQwKxzU5NvBcmKshCSUypi", false),
];

#[derive(Debug, Clone)]
pub struct TitanQuote {
    pub input_mint: String,
    pub output_mint: String,
    pub in_amount: u64,
    pub out_amount: u64,
    pub price_impact_pct: String,
    pub executable: bool,
    pub route_name: String,
    pub instructions: Vec<Instruction>,
    pub address_lookup_table_addresses: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct TitanBuilder {
    bisonfi_pool_accounts: Vec<TitanAccountConfig>,
    address_lookup_table_addresses: Vec<String>,
    route_data_b64: Option<String>,
    raw_instruction_data_b64: Option<String>,
    fixed_input_mint: Option<String>,
    fixed_output_mint: Option<String>,
    manual_routes: Vec<ManualTitanRoute>,
    ws_config: Option<TitanWsConfig>,
    dart_config: Option<TitanDartConfig>,
}

#[derive(Debug, Clone)]
struct ManualTitanRoute {
    input_mint: String,
    output_mint: String,
    route_name: String,
    bisonfi_pool_accounts: Vec<TitanAccountConfig>,
    address_lookup_table_addresses: Vec<String>,
    raw_instruction_data_b64: String,
}

impl TitanBuilder {
    pub fn from_env() -> Self {
        let ws_config = TitanWsConfig::from_env();
        let dart_config = TitanDartConfig::from_env();
        let manual_routes = if !env_bool("TITAN_DISABLE_BUILTIN_ROUTES")
            && !env_bool("TITAN_DISABLE_MANUAL_ROUTES")
        {
            warn!("[TITAN_ROUTE] using_builtin_manual_routes=true source=captured_static_swap_route_v2");
            builtin_manual_routes()
        } else {
            if env_bool("TITAN_DISABLE_BUILTIN_ROUTES") {
                warn!(
                    "[TITAN_ROUTE] builtin manual routes disabled because TITAN_DISABLE_BUILTIN_ROUTES is set"
                );
            } else {
                info!("[TITAN_ROUTE] using_builtin_manual_routes=false reason=requires_realtime_titan_route_data");
            }
            Vec::new()
        };
        let mut bisonfi_pool_accounts = std::env::var("TITAN_BISONFI_POOL_ACCOUNTS")
            .ok()
            .map(|raw| parse_pool_accounts(&raw))
            .unwrap_or_default();
        let mut address_lookup_table_addresses = std::env::var("TITAN_ADDRESS_LOOKUP_TABLES")
            .ok()
            .map(|raw| parse_csv(&raw))
            .unwrap_or_default();

        let route_data_b64 = non_empty_env("TITAN_SWAP_ROUTE_DATA_B64");
        let mut raw_instruction_data_b64 = non_empty_env("TITAN_SWAP_DATA_B64");
        let use_reference_defaults = env_bool("TITAN_ENABLE_REFERENCE_ROUTE")
            && ws_config.is_none()
            && dart_config.is_none()
            && bisonfi_pool_accounts.is_empty()
            && route_data_b64.is_none()
            && raw_instruction_data_b64.is_none();

        let (fixed_input_mint, fixed_output_mint) = if use_reference_defaults {
            bisonfi_pool_accounts = default_reference_pool_accounts();
            address_lookup_table_addresses = DEFAULT_REFERENCE_ALTS
                .iter()
                .map(|value| value.to_string())
                .collect();
            raw_instruction_data_b64 = Some(DEFAULT_REFERENCE_SWAP_DATA_B64.to_string());
            (
                Some(DEFAULT_REFERENCE_INPUT_MINT.to_string()),
                Some(DEFAULT_REFERENCE_OUTPUT_MINT.to_string()),
            )
        } else {
            (None, None)
        };

        Self {
            bisonfi_pool_accounts,
            address_lookup_table_addresses,
            route_data_b64,
            raw_instruction_data_b64,
            fixed_input_mint,
            fixed_output_mint,
            manual_routes,
            ws_config,
            dart_config,
        }
    }

    pub fn address_lookup_table_addresses(&self) -> &[String] {
        &self.address_lookup_table_addresses
    }

    pub fn has_route_source(&self) -> bool {
        self.ws_config.is_some()
            || self.dart_config.is_some()
            || !self.manual_routes.is_empty()
            || (!self.bisonfi_pool_accounts.is_empty()
                && (self.route_data_b64.is_some() || self.raw_instruction_data_b64.is_some()))
    }

    pub fn has_manual_route_for(&self, input_mint: &str, output_mint: &str) -> bool {
        self.manual_route(input_mint, output_mint).is_some()
    }

    pub async fn quote_simulated(
        &self,
        jupiter_client: &JupiterClient,
        input_mint: &str,
        output_mint: &str,
        amount: u64,
        slippage_bps: u16,
        instruction_version: Option<InstructionVersion>,
    ) -> Result<TitanQuote> {
        if let Some(ws_config) = &self.ws_config {
            return self
                .quote_via_ws(ws_config, input_mint, output_mint, amount, slippage_bps)
                .await;
        }
        let has_manual_route = self.manual_route(input_mint, output_mint).is_some();
        let prefer_dart = env_bool("TITAN_PREFER_DART") || env_bool("TITAN_DART_FIRST");
        if (!has_manual_route || prefer_dart) && self.dart_config.is_some() {
            let dart_config = self.dart_config.as_ref().expect("checked is_some");
            match self
                .quote_via_dart(dart_config, input_mint, output_mint, amount, slippage_bps)
                .await
            {
                Ok(quote) => return Ok(quote),
                Err(err) => {
                    warn!(
                        "[TITAN_DART] quote_failed input={} output={} amount={} error={:#}",
                        input_mint, output_mint, amount, err
                    );
                    if !env_bool("TITAN_DART_FALLBACK_MANUAL") {
                        return Err(err);
                    }
                }
            }
        }

        let manual_route = self.manual_route(input_mint, output_mint);
        let executable = manual_route.is_some()
            || (self.has_global_route_source() && self.supports_pair(input_mint, output_mint));
        if !executable {
            bail!("未配置 Titan route: {}->{}", input_mint, output_mint);
        }
        let query = QuoteQuery {
            input_mint: input_mint.to_string(),
            output_mint: output_mint.to_string(),
            amount,
            slippage_bps: Some(slippage_bps),
            only_direct_routes: Some(false),
            dexes: Some("BisonFi".to_string()),
            max_accounts: Some(32),
            instruction_version,
            support_dynamic_intermediate_tokens: Some(true),
            ..Default::default()
        };
        let quote = quote_bisonfi_with_retries(
            jupiter_client,
            &query,
            parse_env_u64("TITAN_METIS_QUOTE_RETRIES").unwrap_or(0),
            parse_env_u64("TITAN_METIS_QUOTE_RETRY_DELAY_MS").unwrap_or(20),
        )
        .await?;
        let bisonfi_only = quote.route_plan.iter().all(|step| {
            step.swap_info
                .label
                .as_deref()
                .is_some_and(|label| label.eq_ignore_ascii_case("BisonFi"))
                || step.swap_info.amm_key == BISONFI_PROGRAM_ID
        });
        if !bisonfi_only {
            warn!(
                "[TITAN_ROUTE] skip reason=non_bisonfi input={} output={} amount={} labels={:?}",
                input_mint,
                output_mint,
                amount,
                quote
                    .route_plan
                    .iter()
                    .map(|step| step.swap_info.label.as_deref().unwrap_or("<unknown>"))
                    .collect::<Vec<_>>()
            );
            bail!("Titan route 非 BisonFi");
        }

        let out_amount = quote.out_amount.parse::<u64>()?;
        let route_source = if manual_route.is_some() {
            "manual"
        } else {
            "reference"
        };
        info!(
            "[TITAN_ROUTE] source={} input={} output={} amount_in={} out_amount={} price_impact_pct={} route=BisonFi executable={}",
            route_source,
            input_mint,
            output_mint,
            amount,
            out_amount,
            quote.price_impact_pct,
            executable
        );

        Ok(TitanQuote {
            input_mint: quote.input_mint,
            output_mint: quote.output_mint,
            in_amount: amount,
            out_amount,
            price_impact_pct: quote.price_impact_pct,
            executable,
            route_name: manual_route
                .map(|route| route.route_name.clone())
                .unwrap_or_else(|| "BisonFi".to_string()),
            instructions: Vec::new(),
            address_lookup_table_addresses: manual_route
                .map(|route| route.address_lookup_table_addresses.clone())
                .unwrap_or_else(|| self.address_lookup_table_addresses.clone()),
        })
    }

    async fn quote_via_dart(
        &self,
        dart_config: &TitanDartConfig,
        input_mint: &str,
        output_mint: &str,
        amount: u64,
        slippage_bps: u16,
    ) -> Result<TitanQuote> {
        let route = fetch_dart_swap(
            dart_config,
            get_address().as_str(),
            input_mint,
            output_mint,
            amount,
            slippage_bps,
        )
        .await?;
        info!(
            "[TITAN_ROUTE] source=dart input={} output={} amount_in={} out_amount={} slippage_bps={} provider={} executable=true instructions={} alts={}",
            input_mint,
            output_mint,
            route.input_amount,
            route.out_amount,
            route.slippage_bps,
            route.provider,
            route.instructions.len(),
            route.address_lookup_table_addresses.len()
        );
        validate_realtime_titan_v2_route("dart", &route.instructions)?;

        Ok(TitanQuote {
            input_mint: input_mint.to_string(),
            output_mint: output_mint.to_string(),
            in_amount: route.input_amount,
            out_amount: route.out_amount,
            price_impact_pct: "0".to_string(),
            executable: true,
            route_name: route.provider,
            instructions: route.instructions,
            address_lookup_table_addresses: route.address_lookup_table_addresses,
        })
    }

    async fn quote_via_ws(
        &self,
        ws_config: &TitanWsConfig,
        input_mint: &str,
        output_mint: &str,
        amount: u64,
        slippage_bps: u16,
    ) -> Result<TitanQuote> {
        let route = fetch_swap_route(
            ws_config,
            get_address().as_str(),
            input_mint,
            output_mint,
            amount,
            slippage_bps,
        )
        .await?;
        let price_impact_pct = format!("{:.6}", f64::from(route.slippage_bps) / 100.0);
        info!(
            "[TITAN_ROUTE] source=ws input={} output={} amount_in={} out_amount={} price_impact_pct={} route={} executable=true instructions={} alts={} compute_units_safe={:?}",
            input_mint,
            output_mint,
            amount,
            route.out_amount,
            price_impact_pct,
            route.route_name,
            route.instructions.len(),
            route.address_lookup_table_addresses.len(),
            route.compute_units_safe
        );
        validate_realtime_titan_v2_route("ws", &route.instructions)?;

        Ok(TitanQuote {
            input_mint: input_mint.to_string(),
            output_mint: output_mint.to_string(),
            in_amount: amount,
            out_amount: route.out_amount,
            price_impact_pct,
            executable: true,
            route_name: route.route_name,
            instructions: route.instructions,
            address_lookup_table_addresses: route.address_lookup_table_addresses,
        })
    }

    pub fn build_swap_instruction(
        &self,
        user_wallet: &str,
        quote: &TitanQuote,
    ) -> Result<Instruction> {
        if !quote.executable {
            bail!(
                "当前 Titan quote 仅可报价不可执行：{}->{} 需要提供自定义 Titan route",
                quote.input_mint,
                quote.output_mint
            );
        }

        let manual_route = self.manual_route(&quote.input_mint, &quote.output_mint);
        let instruction = build_titan_swap_instruction(&TitanSwapParams {
            user_wallet: user_wallet.to_string(),
            input_mint: quote.input_mint.clone(),
            output_mint: quote.output_mint.clone(),
            amount_in: quote.in_amount,
            bisonfi_pool_accounts: manual_route
                .map(|route| route.bisonfi_pool_accounts.clone())
                .unwrap_or_else(|| self.bisonfi_pool_accounts.clone()),
            route_data_b64: if manual_route.is_some() {
                None
            } else {
                self.route_data_b64.clone()
            },
            raw_instruction_data_b64: manual_route
                .map(|route| route.raw_instruction_data_b64.clone())
                .or_else(|| self.raw_instruction_data_b64.clone()),
        })?;

        info!(
            "[TITAN_SWAP] input={} output={} amount_in={} expected_out={} accounts={}",
            quote.input_mint,
            quote.output_mint,
            quote.in_amount,
            quote.out_amount,
            instruction.accounts.len()
        );

        Ok(instruction)
    }

    pub fn build_instruction_set(
        &self,
        user_wallet: &str,
        quote: &TitanQuote,
    ) -> Result<Vec<Instruction>> {
        if !quote.instructions.is_empty() {
            return Ok(quote.instructions.clone());
        }

        Ok(vec![
            build_create_ata_instruction(user_wallet, user_wallet, &quote.input_mint)?,
            build_create_ata_instruction(user_wallet, user_wallet, &quote.output_mint)?,
            self.build_swap_instruction(user_wallet, quote)?,
        ])
    }

    fn supports_pair(&self, input_mint: &str, output_mint: &str) -> bool {
        match (&self.fixed_input_mint, &self.fixed_output_mint) {
            (Some(fixed_input), Some(fixed_output)) => {
                fixed_input == input_mint && fixed_output == output_mint
            }
            _ => true,
        }
    }

    fn has_global_route_source(&self) -> bool {
        !self.bisonfi_pool_accounts.is_empty()
            && (self.route_data_b64.is_some() || self.raw_instruction_data_b64.is_some())
    }

    fn manual_route(&self, input_mint: &str, output_mint: &str) -> Option<&ManualTitanRoute> {
        self.manual_routes
            .iter()
            .find(|route| route.input_mint == input_mint && route.output_mint == output_mint)
    }
}

impl TitanWsConfig {
    fn from_env() -> Option<Self> {
        let url = non_empty_env("TITAN_WS_URL")?;
        Some(Self {
            url,
            auth_bearer: non_empty_env("TITAN_AUTH_BEARER"),
            timeout_ms: parse_env_u64("TITAN_QUOTE_TIMEOUT_MS").unwrap_or(800),
            providers: parse_env_csv("TITAN_PROVIDERS")
                .or_else(|| parse_env_csv("TITAN_PROVIDER_IDS")),
            dexes: parse_env_csv("TITAN_DEXES"),
            exclude_dexes: parse_env_csv("TITAN_EXCLUDE_DEXES"),
            quote_interval_ms: parse_env_u64("TITAN_QUOTE_INTERVAL_MS").unwrap_or(50),
            quote_num_quotes: parse_env_u32("TITAN_QUOTE_NUM_QUOTES").unwrap_or(1),
        })
    }
}

fn non_empty_env(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn env_bool(key: &str) -> bool {
    non_empty_env(key).is_some_and(|value| {
        matches!(
            value.to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

fn validate_realtime_titan_v2_route(source: &str, instructions: &[Instruction]) -> Result<()> {
    let has_titan_instruction = instructions.iter().any(|instruction| {
        instruction.program_id == crate::titan::titan_instruction::TITAN_ROUTER_PROGRAM_ID
    });
    let has_v2 = instructions.iter().any(is_titan_swap_route_v2_instruction);

    if !has_titan_instruction {
        bail!("Titan {source} route 未返回 Titan router 指令");
    }
    if !has_v2 && !env_bool("TITAN_ALLOW_NON_V2_ROUTE") {
        bail!(
            "Titan {source} route 不是 SwapRouteV2；如需允许其它版本，设置 TITAN_ALLOW_NON_V2_ROUTE=1"
        );
    }

    Ok(())
}

fn parse_pool_accounts(raw: &str) -> Vec<TitanAccountConfig> {
    raw.split(',')
        .filter_map(|item| {
            let mut parts = item.trim().split(':');
            let pubkey = parts.next()?.trim();
            if pubkey.is_empty() {
                return None;
            }
            let mut account = TitanAccountConfig::writable(pubkey.to_string());
            for flag in parts {
                match flag.trim().to_ascii_lowercase().as_str() {
                    "readonly" | "ro" => account.is_writable = false,
                    "writable" | "w" => account.is_writable = true,
                    "signer" | "s" => account.is_signer = true,
                    _ => {}
                }
            }
            Some(account)
        })
        .collect()
}

fn parse_csv(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToString::to_string)
        .collect()
}

fn parse_env_csv(key: &str) -> Option<Vec<String>> {
    non_empty_env(key)
        .map(|value| parse_csv(&value))
        .filter(|values| !values.is_empty())
}

fn parse_env_u64(key: &str) -> Option<u64> {
    non_empty_env(key)?.parse().ok()
}

fn parse_env_u32(key: &str) -> Option<u32> {
    non_empty_env(key)?.parse().ok()
}

fn default_reference_pool_accounts() -> Vec<TitanAccountConfig> {
    DEFAULT_REFERENCE_POOL_ACCOUNTS
        .iter()
        .map(|(pubkey, is_writable)| TitanAccountConfig {
            pubkey: (*pubkey).to_string(),
            is_signer: false,
            is_writable: *is_writable,
        })
        .collect()
}

fn builtin_manual_routes() -> Vec<ManualTitanRoute> {
    vec![
        ManualTitanRoute {
            input_mint: DEFAULT_REFERENCE_INPUT_MINT.to_string(),
            output_mint: DEFAULT_REFERENCE_OUTPUT_MINT.to_string(),
            route_name: "BisonFi:manual-wsol".to_string(),
            bisonfi_pool_accounts: route_pool_accounts(BUILTIN_USDC_WSOL_POOL_ACCOUNTS),
            address_lookup_table_addresses: route_alts(BUILTIN_USDC_WSOL_ALTS),
            raw_instruction_data_b64: BUILTIN_USDC_WSOL_SWAP_DATA.to_string(),
        },
        ManualTitanRoute {
            input_mint: DEFAULT_REFERENCE_OUTPUT_MINT.to_string(),
            output_mint: DEFAULT_REFERENCE_INPUT_MINT.to_string(),
            route_name: "BisonFi:manual-wsol-usdc".to_string(),
            bisonfi_pool_accounts: route_pool_accounts(BUILTIN_WSOL_USDC_POOL_ACCOUNTS),
            address_lookup_table_addresses: route_alts(BUILTIN_WSOL_USDC_ALTS),
            raw_instruction_data_b64: BUILTIN_WSOL_USDC_SWAP_DATA.to_string(),
        },
        ManualTitanRoute {
            input_mint: DEFAULT_REFERENCE_INPUT_MINT.to_string(),
            output_mint: CBTC_MINT.to_string(),
            route_name: "BisonFi:manual-cbtc".to_string(),
            bisonfi_pool_accounts: route_pool_accounts(BUILTIN_USDC_CBTC_POOL_ACCOUNTS),
            address_lookup_table_addresses: route_alts(BUILTIN_USDC_CBTC_ALTS),
            raw_instruction_data_b64: BUILTIN_USDC_CBTC_SWAP_DATA.to_string(),
        },
        ManualTitanRoute {
            input_mint: DEFAULT_REFERENCE_INPUT_MINT.to_string(),
            output_mint: ETH_MINT.to_string(),
            route_name: "BisonFi:manual-eth".to_string(),
            bisonfi_pool_accounts: route_pool_accounts(BUILTIN_USDC_ETH_POOL_ACCOUNTS),
            address_lookup_table_addresses: route_alts(BUILTIN_USDC_ETH_ALTS),
            raw_instruction_data_b64: BUILTIN_USDC_ETH_SWAP_DATA.to_string(),
        },
        ManualTitanRoute {
            input_mint: DEFAULT_REFERENCE_INPUT_MINT.to_string(),
            output_mint: USDT_MINT.to_string(),
            route_name: "BisonFi:manual-usdc-usdt".to_string(),
            bisonfi_pool_accounts: route_pool_accounts(BUILTIN_USDC_USDT_POOL_ACCOUNTS),
            address_lookup_table_addresses: route_alts(BUILTIN_USDC_USDT_ALTS),
            raw_instruction_data_b64: BUILTIN_USDC_USDT_SWAP_DATA.to_string(),
        },
        ManualTitanRoute {
            input_mint: DEFAULT_REFERENCE_OUTPUT_MINT.to_string(),
            output_mint: USDT_MINT.to_string(),
            route_name: "BisonFi:manual-wsol-usdt".to_string(),
            bisonfi_pool_accounts: route_pool_accounts(BUILTIN_WSOL_USDT_POOL_ACCOUNTS),
            address_lookup_table_addresses: route_alts(BUILTIN_WSOL_USDT_ALTS),
            raw_instruction_data_b64: BUILTIN_WSOL_USDT_SWAP_DATA.to_string(),
        },
        ManualTitanRoute {
            input_mint: DEFAULT_REFERENCE_OUTPUT_MINT.to_string(),
            output_mint: USD1_MINT.to_string(),
            route_name: "BisonFi:manual-wsol-usd1".to_string(),
            bisonfi_pool_accounts: route_pool_accounts(BUILTIN_WSOL_USD1_POOL_ACCOUNTS),
            address_lookup_table_addresses: route_alts(BUILTIN_WSOL_USD1_ALTS),
            raw_instruction_data_b64: BUILTIN_WSOL_USD1_SWAP_DATA.to_string(),
        },
    ]
}

fn route_pool_accounts(accounts: &[(&str, bool)]) -> Vec<TitanAccountConfig> {
    accounts
        .iter()
        .map(|(pubkey, is_writable)| TitanAccountConfig {
            pubkey: (*pubkey).to_string(),
            is_signer: false,
            is_writable: *is_writable,
        })
        .collect()
}

fn route_alts(alts: &[&str]) -> Vec<String> {
    alts.iter().map(|value| (*value).to_string()).collect()
}

async fn quote_bisonfi_with_retries(
    jupiter_client: &JupiterClient,
    query: &QuoteQuery,
    retries: u64,
    retry_delay_ms: u64,
) -> Result<crate::jupiter::quote::QuoteResponse> {
    let attempts = retries.saturating_add(1).max(1);
    let mut last_err: Option<anyhow::Error> = None;

    for attempt in 1..=attempts {
        match jupiter_client.quote(query).await {
            Ok(quote) => return Ok(quote),
            Err(err) => {
                if attempt < attempts {
                    debug!(
                        "[TITAN_ROUTE] quote_retry input={} output={} amount={} dexes={:?} attempt={}/{} error={}",
                        query.input_mint,
                        query.output_mint,
                        query.amount,
                        query.dexes,
                        attempt,
                        attempts,
                        err
                    );
                } else {
                    warn!(
                        "[TITAN_ROUTE] quote_retry input={} output={} amount={} dexes={:?} attempt={}/{} error={}",
                        query.input_mint,
                        query.output_mint,
                        query.amount,
                        query.dexes,
                        attempt,
                        attempts,
                        err
                    );
                }
                last_err = Some(err);
                if attempt < attempts {
                    tokio_sleep(TokioDuration::from_millis(retry_delay_ms)).await;
                }
            }
        }
    }

    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("Titan BisonFi quote failed")))
}
