//! A queue job that stores its key with the job and passes it on every run.
//!
//! Run it with `ALSOASKED_API_KEY` set to a sandbox key: `cargo run --example queue_job`.

// snippet:start queue_job op.performSearch helper.newIdempotencyKey
use alsoasked::{Client, IdempotencyKey};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

#[derive(Debug)]
struct SearchJob {
    terms: Vec<String>,
    idempotency_key: IdempotencyKey,
}

async fn run_search(client: Client, job: SearchJob) -> Result<(), alsoasked::Error> {
    let search = client
        .perform_search(job.terms)
        .idempotency_key(job.idempotency_key)
        .await?;
    let status = search.status.as_ref().map_or("unknown", |s| s.as_str());
    println!("Search {}: {}", search.id, status);
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = Client::from_env()?;
    let (sender, receiver) = mpsc::channel::<SearchJob>(8);
    let receiver = std::sync::Arc::new(tokio::sync::Mutex::new(receiver));
    let mut workers = JoinSet::new();
    for _ in 0..2 {
        let client = client.clone();
        let receiver = receiver.clone();
        workers.spawn(async move {
            loop {
                let job = {
                    let mut guard = receiver.lock().await;
                    guard.recv().await
                };
                let Some(job) = job else { break };
                if let Err(error) = run_search(client.clone(), job).await {
                    eprintln!("job failed: {error}");
                }
            }
        });
    }

    // Once, when you create the job. Store the key with the job.
    let term = "When to plant out broad beans?".to_owned();
    let job = SearchJob {
        terms: vec![term],
        idempotency_key: client.new_idempotency_key(),
    };
    sender.send(job).await?;
    drop(sender);
    while workers.join_next().await.is_some() {}
    Ok(())
}
// snippet:end
