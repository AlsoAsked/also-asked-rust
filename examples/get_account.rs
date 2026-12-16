//! Print the account's credits, plan and rate limit.
//!
//! Run it with `ALSOASKED_API_KEY` set to a sandbox key: `cargo run --example get_account`.

// snippet:start get_account op.getAccount
use alsoasked::Client;

#[tokio::main]
async fn main() -> Result<(), alsoasked::Error> {
    let client = Client::from_env()?;
    let account = client.get_account().await?;

    println!("Plan: {}", account.plan_type.as_str());
    println!(
        "Credits: {} (plan {}, pay as you go {})",
        account.credits, account.plan_credits, account.pay_as_you_go_credits
    );
    if let Some(rate_limit) = &account.meta.rate_limit {
        println!(
            "Rate limit: {} of {} left",
            rate_limit.remaining, rate_limit.limit
        );
    }
    Ok(())
}
// snippet:end
