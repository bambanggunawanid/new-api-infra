//! `cargo xtask try`: the whole service on this computer, to look at and to click through. Everything outside is a stand-in:
//! the model answers with a fixed text, a payment arrives some seconds after it was started, and mails are printed here.
#![allow(
    clippy::print_stdout,
    clippy::unwrap_used,
    reason = "it talks to whoever has started it, and a fault may end it"
)]

use std::time::Duration;

use blance_common::{Clock as _, SystemClock};
use blance_e2e::{PASSWORD, Plan, Slot, Stack};

#[tokio::main]
async fn main() {
    let stack = Plan::default().start().await;
    // The tests live on a day of their own. An authenticator app needs the real time.
    stack.advance(SystemClock.now().since(stack.now())).await;
    let rina = stack.customer("rina").await;
    let key = stack.db.key(&rina.buyer).await.secret.expose().clone();
    let invited = stack.command(Slot::Blue, &["operator", "invite", "owner"]).await.good();
    let link = invited.lines().find(|line| line.starts_with("http")).unwrap_or_default();
    println!(
        "\nWebsite      {site}\n             user name rina, password \"{PASSWORD}\"\nOperators    {link}\n\
         Model API    {api}, key {key}\n             \
         curl {api}/v1/messages -H 'x-api-key: {key}' -H 'content-type: application/json' \\\n               \
         -d '{{\"model\":\"small-1\",\"max_tokens\":100,\"messages\":[{{\"role\":\"user\",\"content\":\"Halo\"}}]}}'\n\n\
         Payments arrive by themselves after some seconds. Mails are printed here. Ctrl-C ends it.\n",
        site = stack.site,
        api = stack.api,
    );
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        () = outside(&stack) => {}
    }
}

/// What people outside would do: pay, and read their mail.
async fn outside(stack: &Stack) {
    let mut read = 0;
    loop {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let waiting = "SELECT coalesce((SELECT id FROM orders WHERE state = 'pending' LIMIT 1), '')";
        let order = stack.db.one::<String>(waiting).await;
        if !order.is_empty() {
            stack.outside.tripay.pay(&order);
            stack.outside.tripay.callback(&order).send().await;
        }
        for mail in stack.outside.mail.mails().iter().skip(read) {
            println!("--- mail to {}\n{}\n", mail.to.join(", "), mail.text());
            read += 1;
        }
    }
}
