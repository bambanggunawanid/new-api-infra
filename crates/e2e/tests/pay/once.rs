//! From the button to the credit, and never more than once (E21).

use blance_e2e::{PATIENCE, Slot};
use blance_testkit::{Browser, Look, eventually};

use crate::{ALL, MINUTE, Shop};

/// The same message 32 times at once to the server in this place, with what the edge adds.
async fn at_once(shop: &Shop, slot: Slot, order: &str) -> Vec<(u16, String)> {
    let (mut headers, body) = shop.till().callback(order).message();
    headers.insert("host", shop.site.trim_start_matches("http://").parse().unwrap());
    headers.insert("x-blance-door", "web".parse().unwrap());
    headers.insert("x-real-ip", "198.51.100.1".parse().unwrap());
    let url = format!("{}/api/pay/webhook/{}", shop.listeners(slot)[0], shop.by.name());
    let client = blance_testkit::plain_client();
    let send = |_| {
        let request = client.post(&url).headers(headers.clone()).body(body.clone());
        tokio::spawn(async move {
            let answer = request.send().await.unwrap();
            (answer.status().as_u16(), answer.text().await.unwrap())
        })
    };
    let sent: Vec<_> = (0..32).map(send).collect();
    let mut replies = Vec::new();
    for one in sent {
        replies.push(one.await.unwrap());
    }
    replies
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e21_64_callbacks_and_the_job_on_two_servers_credit_once_and_the_page_changes_by_itself() {
    let browser = Browser::start().await.expect("these tests need Chromium: set CHROMIUM to its path");
    for by in ALL {
        let mut shop = Shop::open(by).await;
        let order = shop.order().await;
        let green = shop.second_instance().await;
        let page = shop.window(&browser, Look::desktop(), &shop.budi).await;
        page.goto(&format!("{}/app/money/{order}", shop.site)).await;
        page.wait_for("#payment[data-state=pending]").await;

        shop.till().pay(&order);
        // Half of the messages arrive at the other server, as when customers are just being sent there.
        let site = shop.till().callback(&order);
        let (first, second, ()) =
            tokio::join!(site.send_at_once(32), at_once(&shop, green, &order), shop.advance(3 * MINUTE));
        assert!(first.iter().all(|reply| reply.status == 200 && reply.body == by.thanks()), "{by:?}: {first:?}");
        assert!(second.iter().all(|(status, body)| *status == 200 && body == by.thanks()), "{by:?}: {second:?}");

        page.wait_for("#payment[data-state=credited]").await;
        shop.is_state(&order, "credited").await;
        assert_eq!(shop.balance().await, 100_000, "{by:?}");
        assert_eq!(shop.count(&format!("ledger WHERE kind = 'topup' AND ref = '{order}'")).await, 1);
        let mails = || {
            let mails = shop.outside.mail.mails_to("budi@example.com");
            mails.iter().filter(|mail| mail.text().replace('\u{a0}', " ").contains("Rp 100.000")).count()
        };
        eventually(PATIENCE, || async { mails() == 1 }).await;
        // Later messages and later rounds change nothing.
        for _ in 0..3 {
            assert_eq!(shop.tell(&order).await.body, by.thanks());
            shop.advance(20 * MINUTE).await;
        }
        assert_eq!((shop.balance().await, mails()), (100_000, 1));
        // The deploy goes on: the first server ends, and the open page notices nothing.
        shop.switch_to(green).await;
        assert_eq!(shop.stop(Slot::Blue).await.code(), Some(0));
        shop.is_sound().await;
        page.assert_clean().await;
    }
}

#[tokio::test]
async fn e21_a_callback_that_never_comes_is_made_up_for_by_the_job() {
    for by in ALL {
        let mut shop = Shop::open(by).await;
        let order = shop.order().await;
        shop.till().pay(&order);
        // From two minutes on it asks every minute. The customer does not wait for the end of the order.
        shop.advance(3 * MINUTE).await;
        shop.is_state(&order, "credited").await;
        assert_eq!(shop.balance().await, 100_000, "{by:?}");
        shop.is_sound().await;
    }
}
