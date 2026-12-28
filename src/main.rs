use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use chrono::Local;
use clap::{Args, Parser, Subcommand};
use zeroize::Zeroizing;

use dsc_signer::ltv::{self, LtvError};
use dsc_signer::output::save;
use dsc_signer::pdf::fields;
use dsc_signer::pdf::sign::{Target, prepare};
use dsc_signer::signer::{Signer, signers};
use dsc_signer::signing::sign_pdf;
use dsc_signer::token::client::TokenClient;
use dsc_signer::token::types::{PinState, TokenError};
use dsc_signer::token::{drivers, worker};

const WATCH_INTERVAL: Duration = Duration::from_secs(2);

/// Sign PDF files with a DSC token.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// Use this PKCS#11 driver and not the known drivers. You can repeat this option.
    #[arg(long, global = true)]
    driver: Vec<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show the people who can sign with the connected tokens.
    Signers {
        #[arg(long)]
        json: bool,
    },
    /// Show each token when you connect or remove it.
    Watch,
    /// Show the signature fields of a PDF.
    Fields {
        pdf: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Sign one field of a PDF and save a new file.
    Sign(SignArgs),
    #[command(hide = true)]
    Worker { driver: PathBuf, app: u32 },
}

#[derive(Args)]
struct SignArgs {
    pdf: PathBuf,
    /// The field to sign. Not necessary if only one field is empty.
    #[arg(long, conflicts_with = "new_box")]
    field: Option<String>,
    /// Make a new field: page,left,bottom,right,top in PDF points.
    #[arg(long, value_parser = parse_box)]
    new_box: Option<(u32, [f32; 4])>,
    /// Part of the name, or the token serial number. Not necessary with one signer.
    #[arg(long)]
    signer: Option<String>,
    /// The new file. The default adds "-signed" to the name.
    #[arg(long, short)]
    output: Option<PathBuf>,
    /// Read the PIN from the standard input, for scripts.
    #[arg(long)]
    pin_stdin: bool,
    /// Try the PIN also when one more wrong PIN locks the token.
    #[arg(long)]
    allow_final_try: bool,
    /// Add long-term validation data. This asks the CA through the internet.
    #[arg(long)]
    ltv: bool,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    if let Command::Worker { driver, app } = &cli.command {
        return worker::run(driver, *app);
    }
    let drivers = if cli.driver.is_empty() {
        drivers::installed()
    } else {
        cli.driver
    };
    let client = TokenClient::new(std::env::current_exe()?, drivers);
    match cli.command {
        Command::Signers { json } => show_signers(&client, json),
        Command::Watch => watch(&client),
        Command::Fields { pdf, json } => show_fields(&pdf, json),
        Command::Sign(args) => sign(&client, args),
        Command::Worker { .. } => unreachable!("handled above"),
    }
}

fn show_signers(client: &TokenClient, json: bool) -> Result<()> {
    let scan = client.scan();
    let found = signers(&scan.tokens);
    if json {
        println!("{}", serde_json::to_string_pretty(&found)?);
        return Ok(());
    }
    if found.is_empty() {
        println!("No token with a signing certificate is connected.");
        for (driver, error) in &scan.failures {
            eprintln!("{}: {error}", driver.display());
        }
    }
    for signer in &found {
        println!("{}", describe(signer));
    }
    Ok(())
}

fn watch(client: &TokenClient) -> Result<()> {
    let mut known: Vec<Signer> = Vec::new();
    println!("Connect a token. Press Control-C to stop.");
    loop {
        let current = signers(&client.scan().tokens);
        let is_in = |signer: &Signer, list: &[Signer]| {
            list.iter().any(|other| {
                other.token_serial == signer.token_serial
                    && other.certificate.der == signer.certificate.der
            })
        };
        for signer in current.iter().filter(|signer| !is_in(signer, &known)) {
            println!("Connected: {}", describe(signer));
        }
        for signer in known.iter().filter(|signer| !is_in(signer, &current)) {
            println!("Removed: {}", signer.certificate.name);
        }
        std::io::stdout().flush()?;
        known = current;
        thread::sleep(WATCH_INTERVAL);
    }
}

fn describe(signer: &Signer) -> String {
    let certificate = &signer.certificate;
    let mut text = format!(
        "{}, valid until {}, token {} ({})",
        certificate.name,
        certificate
            .valid_until
            .with_timezone(&Local)
            .format("%Y-%m-%d"),
        signer.token_label,
        signer.token_serial,
    );
    if !signer.is_valid {
        text.push_str(" - certificate is not valid now");
    }
    match signer.pin_state {
        PinState::Ok => {}
        PinState::Low => text.push_str(" - a wrong PIN was entered before"),
        PinState::FinalTry => text.push_str(" - one more wrong PIN locks the token"),
        PinState::Locked => text.push_str(" - token is locked"),
    }
    text
}

fn show_fields(path: &Path, json: bool) -> Result<()> {
    let found = fields::signature_fields(&fields::load(&read(path)?)?)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&found)?);
        return Ok(());
    }
    if found.is_empty() {
        println!("This PDF has no signature fields. Use --new-box to make one.");
    }
    for field in found {
        let state = if field.signed { "signed" } else { "empty" };
        let page = field
            .page
            .map_or("no page".into(), |page| format!("page {page}"));
        println!("{} ({page}): {state}", field.name);
    }
    Ok(())
}

fn sign(client: &TokenClient, args: SignArgs) -> Result<()> {
    let pdf = read(&args.pdf)?;
    let output = args
        .output
        .clone()
        .unwrap_or_else(|| signed_name(&args.pdf));
    if output.exists() {
        bail!("The file {} already exists.", output.display());
    }
    let target = match (args.field, args.new_box) {
        (Some(name), _) => Target::Field(name),
        (None, Some((page, rect))) => Target::NewBox { page, rect },
        (None, None) => only_empty_field(&pdf)?,
    };

    let mut found = signers(&client.scan().tokens);
    found.retain(|signer| signer.is_valid);
    if let Some(wanted) = &args.signer {
        found.retain(|signer| {
            signer.token_serial == *wanted
                || signer
                    .certificate
                    .name
                    .to_lowercase()
                    .contains(&wanted.to_lowercase())
        });
    }
    let signer = match found.as_slice() {
        [] => bail!("No connected token has a valid certificate for this signature."),
        [signer] => signer,
        many => {
            let names: Vec<_> = many.iter().map(describe).collect();
            bail!("Select one signer with --signer:\n{}", names.join("\n"));
        }
    };
    match signer.pin_state {
        PinState::Locked => return Err(TokenError::PinLocked.into()),
        PinState::FinalTry if !args.allow_final_try => return Err(TokenError::FinalTry.into()),
        _ => {}
    }

    // Prepare before the PIN question, so a PDF problem never needs a PIN.
    prepare(&pdf, &target, &signer.chain, Local::now(), None)?;
    let validation = match args.ltv.then(|| ltv::collect(&signer.chain)).transpose() {
        Err(LtvError::Unavailable(reason)) => {
            eprintln!("Warning: the signature will have no long-term validation data. {reason}");
            None
        }
        other => other?,
    };
    let pin = read_pin(&signer.certificate.name, args.pin_stdin)?;
    let signed = sign_pdf(
        client,
        &pdf,
        &target,
        signer,
        &pin,
        args.allow_final_try,
        validation.as_ref(),
    )?;
    save(&args.pdf, &output, &signed.content)
        .with_context(|| format!("The app cannot save {}", output.display()))?;
    println!(
        "{} signed \"{}\". Saved {}.",
        signer.certificate.name,
        signed.field,
        output.display()
    );
    Ok(())
}

fn only_empty_field(pdf: &[u8]) -> Result<Target> {
    let empty: Vec<_> = fields::signature_fields(&fields::load(pdf)?)?
        .into_iter()
        .filter(|field| !field.signed)
        .map(|field| field.name)
        .collect();
    match empty.as_slice() {
        [] => bail!("This PDF has no empty signature field. Use --new-box to make one."),
        [name] => Ok(Target::Field(name.clone())),
        names => bail!("Select one field with --field: {}", names.join(", ")),
    }
}

fn read_pin(name: &str, from_stdin: bool) -> Result<Zeroizing<String>> {
    let pin = if from_stdin {
        let mut input = Zeroizing::new(String::new());
        std::io::stdin().read_to_string(&mut input)?;
        Zeroizing::new(input.trim_end_matches(['\r', '\n']).to_owned())
    } else {
        Zeroizing::new(rpassword::prompt_password(format!("PIN for {name}: "))?)
    };
    // Some tokens count an empty PIN as a wrong PIN.
    if pin.is_empty() {
        bail!("The PIN is empty.");
    }
    Ok(pin)
}

fn read(path: &Path) -> Result<Vec<u8>> {
    std::fs::read(path).with_context(|| format!("The app cannot read {}", path.display()))
}

fn signed_name(path: &Path) -> PathBuf {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!("{stem}-signed.pdf"))
}

fn parse_box(value: &str) -> Result<(u32, [f32; 4]), String> {
    let parts: Vec<_> = value.split(',').map(str::trim).collect();
    let [page, rect @ ..] = parts.as_slice() else {
        return Err("use page,left,bottom,right,top".into());
    };
    let page = page.parse().map_err(|_| "the page is not a number")?;
    let rect: Result<Vec<f32>, _> = rect.iter().map(|number| number.parse()).collect();
    let rect = rect
        .ok()
        .and_then(|rect| rect.try_into().ok())
        .ok_or("use page,left,bottom,right,top")?;
    Ok((page, rect))
}
